//! Embedded network observations. Provisioning remains a firmware operation
//! through the local MiIO or MSmart client. No credentials enter subprocesses.
use std::{io, net::IpAddr, path::Path, process::Stdio, time::Duration};
use tokio::{io::AsyncReadExt, process::Command, time::timeout};
use valetudo_drivers::wifi::{Link, Wifi, parse_link};

const PATH: &str = "/usr/sbin:/usr/bin:/sbin:/bin:/usr/local/sbin:/usr/local/bin";
const LIMIT: usize = 128 * 1024 - 1;

#[derive(Clone)]
pub(super) struct LinuxWifi {
    iw: std::path::PathBuf,
    ip: std::path::PathBuf,
}

impl LinuxWifi {
    pub(super) fn system() -> Result<Self, crate::Error> {
        if !cfg!(target_os = "linux") {
            return Err("linuxWifi requires a Linux host".into());
        }
        Ok(Self {
            iw: "iw".into(),
            ip: "ip".into(),
        })
    }

    pub(super) fn provider(&self) -> Wifi {
        let link = self.clone();
        let scan = self.iw.clone();
        Wifi::asynchronous(
            move || {
                let tools = link.clone();
                async move {
                    timeout(Duration::from_secs(5), tools.link())
                        .await
                        .unwrap_or_default()
                }
            },
            move || {
                let iw = scan.clone();
                async move { output(&iw, &["dev", "wlan0", "scan"]).await }
            },
        )
    }

    async fn link(&self) -> Link {
        let stdout = output(&self.iw, &["dev", "wlan0", "link"])
            .await
            .unwrap_or_default();
        let addresses = if parse_link(&stdout)["state"] == "connected" {
            addresses(
                &output(&self.ip, &["addr", "show"])
                    .await
                    .unwrap_or_default(),
            )
        } else {
            vec![]
        };
        Link { stdout, addresses }
    }
}

// Continue draining the pipe after reaching the cap. Stopping early could
// block the child on a full pipe until the scan watchdog fires.
async fn output(program: &Path, args: &[&str]) -> io::Result<String> {
    let mut child = Command::new(program)
        .args(args)
        .env_clear()
        .env("PATH", PATH)
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()?;
    let mut stdout = child
        .stdout
        .take()
        .ok_or_else(|| io::Error::other("Missing Wi-Fi output pipe"))?;
    let mut bytes = Vec::new();
    (&mut stdout)
        .take(LIMIT as u64)
        .read_to_end(&mut bytes)
        .await?;
    tokio::io::copy(&mut stdout, &mut tokio::io::sink()).await?;
    child.wait().await?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

// Both BusyBox and iproute2 put link-layer metadata before the addresses.
// Tools.GET_NETWORK_INTERFACES excludes devices whose MAC starts with 00:00.
fn addresses(text: &str) -> Vec<String> {
    let mut include = false;
    let mut result = vec![];
    for line in text.lines() {
        let mut parts = line.split_ascii_whitespace();
        match parts.next() {
            Some(index) if index.ends_with(':') => include = false,
            Some(key) if key.starts_with("link/") => {
                include = parts.next().is_some_and(|mac| !mac.starts_with("00:00"));
            }
            Some("inet" | "inet6") if include => {
                if let Some(addr) = parts
                    .next()
                    .and_then(|s| s.split('/').next())
                    .and_then(|s| s.parse::<IpAddr>().ok())
                {
                    result.push(addr.to_string());
                }
            }
            _ => {}
        }
    }
    result
}

#[cfg(all(test, unix))]
mod tests {
    use super::super::Device;
    use super::*;
    use serde_json::json;
    use std::{fs, os::unix::fs::PermissionsExt, path::PathBuf};

    fn script(dir: &Path, name: &str, body: &str) -> PathBuf {
        let path = dir.join(name);
        fs::write(&path, format!("#!/bin/sh\nset -eu\n{body}\n")).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
        path
    }

    fn fake(dir: &Path) -> LinuxWifi {
        let iw = script(
            dir,
            "iw",
            r#"
case "$*" in
    "dev wlan0 link") printf 'Connected to 02:00:00:00:00:01 (on wlan0)\n SSID: Lab\n signal: -58 dBm\n';;
    "dev wlan0 scan") printf 'BSS 02:00:00:00:00:01(on wlan0)\n SSID: Lab\n signal: -58 dBm\n';;
    *) exit 1;;
esac
"#,
        );
        let ip = script(
            dir,
            "ip",
            r#"
[ "$*" = "addr show" ]
cat <<'END'
1: lo: <LOOPBACK>
    link/loopback 00:00:00:00:00:00
    inet 127.0.0.1/8 scope host lo
2: wlan0: <UP>
    link/ether 02:00:00:00:00:01
    inet6 2001:db8::42/64 scope global
    inet 192.0.2.4/24 brd 192.0.2.255 scope global wlan0
    inet 192.0.2.4/24
3: mock: <UP>
    link/ether 00:00:34:56:78:90
    inet 192.0.2.5/24
END
"#,
        );
        LinuxWifi { iw, ip }
    }

    #[test]
    fn requires_explicit_opt_in() {
        let device =
            Device::parse_with_wifi(json!({"files":{}}), || panic!("unexpected host access"))
                .unwrap();
        assert!(device.linux_wifi.is_none());
        #[cfg(feature = "midea")]
        assert!(device.provisioning_peer.is_none());
        for field in ["link", "scan", "addresses"] {
            let source = if field == "addresses" {
                json!(["192.0.2.5"])
            } else {
                json!("captured")
            };
            assert!(
                Device::parse_with_wifi(
                    json!({"files":{},"linuxWifi":true,(field):source}),
                    || panic!("mixed providers")
                )
                .is_err()
            );
        }
        let dir = tempfile::tempdir().unwrap();
        let device = Device::parse_with_wifi(json!({"files":{},"linuxWifi":true}), || {
            Ok(fake(dir.path()))
        })
        .unwrap();
        assert!(device.linux_wifi.is_some());
        #[cfg(feature = "midea")]
        assert_eq!(
            device.provisioning_peer,
            Some("127.0.0.1:9999".parse().unwrap())
        );
    }

    #[tokio::test]
    async fn scans_and_status_use_live_commands_and_bound_memory() {
        let dir = tempfile::tempdir().unwrap();
        let tools = fake(dir.path());
        let mut wifi = tools.provider();
        let status = wifi.status().await;
        assert_eq!(status["details"]["signal"], -58);
        assert_eq!(
            status["details"]["ips"],
            json!(["192.0.2.4", "2001:db8::42"])
        );
        let networks = wifi.scan().await;
        assert_eq!(networks[0]["details"]["ssid"], "Lab");
        fs::remove_file(&tools.iw).unwrap();
        assert_eq!(wifi.scan().await, networks);
        assert_eq!(wifi.status().await["state"], "unknown");
        let large = script(dir.path(), "large", "head -c 500000 /dev/zero");
        assert_eq!(output(&large, &[]).await.unwrap().len(), LIMIT);
    }

    #[cfg(feature = "dreame")]
    #[tokio::test]
    async fn runtime_attaches_live_observations_to_embedded_capabilities() {
        let dir = tempfile::tempdir().unwrap();
        let settings = dir.path().join("settings.json");
        let local = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let device=Device::parse_with_wifi(json!({
            "files":{"/data/config/miio/device.conf":"model=dreame.vacuum.r2240\ndid=9\nkey=test"},
            "linuxWifi":true
        }),||Ok(fake(dir.path()))).unwrap();
        fs::write(
            &settings,
            json!({
                "embedded":true,
                "networkAdvertisement":{"enabled":false},
                "robot":{"implementation":"auto","implementationSpecificConfig":{
                    "deviceId":9,"localSecret":"29".repeat(16),"cloudSecret":"2a".repeat(16),
                    "localPort":local.local_addr().unwrap().port(),"cloudPort":0,"uploadPort":0
                }}
            })
            .to_string(),
        )
        .unwrap();
        let app =
            crate::Application::bind_embedded(&settings, Some(0), Default::default(), Some(device))
                .await
                .unwrap();
        for (capability, key) in [
            ("WifiConfigurationCapability", "/details/ssid"),
            ("WifiScanCapability", "/0/details/ssid"),
        ] {
            let path = format!("/api/v2/robot/capabilities/{capability}");
            let (code, value) = app
                .server
                .request("GET", &path, &serde_json::Value::Null)
                .await
                .unwrap();
            assert_eq!(code, 200);
            assert_eq!(value.pointer(key), Some(&json!("Lab")));
        }
        app.session.unwrap().shutdown().await.unwrap();
    }
}

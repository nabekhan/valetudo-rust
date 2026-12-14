//! Parse the selected implementation's standalone inputs before opening sockets.
//! A private transport document can replace inline settings on embedded devices.
mod firmware;
use crate::{Error, Value};
use serde::Deserialize;
use std::net::Ipv4Addr;
use tokio::net::TcpListener;
use valetudo_drivers::live::{self, Transport};
#[cfg(any(feature = "roborock", feature = "dreame", feature = "viomi"))]
use valetudo_drivers::miio;
#[cfg(feature = "midea")]
use valetudo_drivers::msmart;
use valetudo_robot::registry::Family;
use valetudo_services::Services;

#[cfg(any(feature = "roborock", feature = "dreame", feature = "viomi"))]
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct MiioSettings {
    device_id: Value,
    local_secret: String,
    cloud_secret: String,
    #[serde(default = "localhost")]
    ip: Ipv4Addr,
    local_port: u16,
    #[serde(default = "localhost")]
    dummycloud_ip: Ipv4Addr,
    #[serde(default = "localhost")]
    dummycloud_bind_ip: Ipv4Addr,
    #[serde(default = "cloud_port")]
    cloud_port: u16,
    #[serde(default = "upload_port")]
    upload_port: u16,
    map_upload_url_prefix: Option<String>,
}

const fn localhost() -> Ipv4Addr {
    Ipv4Addr::LOCALHOST
}
#[cfg(any(feature = "roborock", feature = "dreame", feature = "viomi"))]
const fn cloud_port() -> u16 {
    miio::CLOUD_PORT
}
#[cfg(any(feature = "roborock", feature = "dreame", feature = "viomi"))]
const fn upload_port() -> u16 {
    miio::UPLOAD_PORT
}

#[cfg(any(feature = "roborock", feature = "dreame", feature = "viomi"))]
fn secret(text: &str) -> Result<[u8; 16], Error> {
    if (text.len() == 16 || (text.len() == 32 && text.bytes().all(|b| b.is_ascii_hexdigit())))
        && text.is_ascii()
        && !text.bytes().any(|b| b.is_ascii_control())
        && let Some(key) = miio::secret(text.as_bytes())
        && key != [0; 16]
        && key != [b'0'; 16]
        && !text.trim().is_empty()
    {
        return Ok(key);
    }
    Err("Invalid MiIO secret, expected 16 ASCII bytes or 32 hex digits".into())
}

#[cfg(any(feature = "roborock", feature = "dreame", feature = "viomi"))]
impl MiioSettings {
    fn transport(self) -> Result<Selection, Error> {
        if self.local_port == 0
            || !self.ip.is_loopback()
            || !self.dummycloud_ip.is_loopback()
            || self.dummycloud_ip != self.dummycloud_bind_ip
        {
            return Err(
                "MiIO requires a loopback peer port and matching loopback cloud addresses".into(),
            );
        }
        let id = match self.device_id {
            Value::Number(n) => n.as_i64(),
            Value::String(text) => text.parse::<i64>().ok(),
            _ => None,
        }
        .filter(|&n| n != 0 && (i64::from(i32::MIN)..=i64::from(u32::MAX)).contains(&n))
        .ok_or("Invalid MiIO deviceId")?;
        let mut cfg = miio::Config::new(
            id as u32,
            secret(&self.local_secret)?,
            secret(&self.cloud_secret)?,
        );
        cfg.local_peer = (self.ip, self.local_port).into();
        cfg.cloud_bind = (self.dummycloud_bind_ip, self.cloud_port).into();
        if cfg.local_peer == cfg.cloud_bind {
            return Err("MiIO peer and cloud ports conflict".into());
        }
        cfg.advertised_ip = self.dummycloud_ip;
        cfg.advertised_port = None;
        if let Some(prefix) = self.map_upload_url_prefix
            && (self.upload_port == 0
                || prefix != format!("http://{}:{}", self.dummycloud_ip, self.upload_port))
        {
            return Err("mapUploadUrlPrefix must match the local upload listener".into());
        }
        Ok(Selection::Miio(cfg, self.upload_port))
    }
}

#[cfg(feature = "midea")]
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct MSmartSettings {
    ca_pem: String,
    key_pem: String,
    mqtt_port: u16,
    https_port: u16,
}

#[cfg(feature = "midea")]
impl MSmartSettings {
    fn transport(self) -> Result<Selection, Error> {
        if self.mqtt_port != 0 && self.https_port == self.mqtt_port {
            return Err("MSmart MQTT and HTTPS ports conflict".into());
        }
        let tls = msmart::local_tls(&self.ca_pem, &self.key_pem)
            .map_err(|_| "Invalid MSmart signing certificate or key")?;
        let mut cfg = msmart::Config::local(tls, msmart::Registration::generate()?);
        cfg.mqtt = (localhost(), self.mqtt_port).into();
        cfg.https = (localhost(), self.https_port).into();
        Ok(Selection::MSmart(cfg))
    }
}

pub(super) enum Selection {
    #[cfg(any(feature = "roborock", feature = "dreame", feature = "viomi"))]
    Miio(miio::Config, u16),
    #[cfg(feature = "midea")]
    MSmart(msmart::Config),
}

// Reopen on each generation so an atomic replacement rotates the transport
// without copying its contents into service configuration or Phoenix state.
fn private_settings(path: &std::path::Path) -> Result<Value, Error> {
    use rustix::fs::{Mode, OFlags, open};
    use std::{fs::File, io::Read, os::unix::fs::MetadataExt};
    let file = File::from(open(
        path,
        OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::NONBLOCK,
        Mode::empty(),
    )?);
    let meta = file.metadata()?;
    if !meta.is_file()
        || meta.nlink() != 1
        || meta.mode() & 0o077 != 0
        || ![0, rustix::process::geteuid().as_raw()].contains(&meta.uid())
    {
        return Err(
            "Transport file must be a private regular file owned by root or the service user"
                .into(),
        );
    }
    const MAX: u64 = 256 * 1024;
    let mut bytes = Vec::new();
    file.take(MAX + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX {
        return Err("Transport file too large".into());
    }
    serde_json::from_slice(&bytes).map_err(|_| "Invalid private transport document".into())
}

impl Selection {
    pub(super) fn parse(
        services: &Services,
        path: Option<&std::path::Path>,
        root: Option<&std::path::Path>,
    ) -> Result<Option<Self>, Error> {
        let settings = &services.config()["robot"]["implementationSpecificConfig"];
        let private;
        let settings = if let Some(path) = path {
            if services.config()["embedded"] != true
                || !settings.as_object().is_some_and(|obj| obj.is_empty())
            {
                return Err("Private transport settings require embedded mode and empty implementationSpecificConfig".into());
            }
            private = private_settings(path)?;
            &private
        } else {
            settings
        };
        if let Some(root) = root.filter(|_| path.is_none() && services.config()["embedded"] == true)
        {
            return firmware::load(root, services.profile(), settings.clone()).map(Some);
        }
        Self::configured(services.profile().family(), settings)
    }
    fn configured(family: Family, settings: &Value) -> Result<Option<Self>, Error> {
        // Do not forward serde errors that can contain private input values.
        match family {
            #[cfg(feature = "simulator")]
            Family::Mock if settings.as_object().is_some_and(|m| m.is_empty()) => Ok(None),
            #[cfg(feature = "simulator")]
            Family::Mock => Err("MockValetudoRobot does not accept transport settings".into()),
            #[cfg(any(feature = "roborock", feature = "dreame", feature = "viomi"))]
            Family::Roborock | Family::Dreame | Family::Viomi => {
                MiioSettings::deserialize(settings)
                    .map_err(|_| "Invalid or incomplete MiIO transport settings")?
                    .transport()
                    .map(Some)
            }
            #[cfg(feature = "midea")]
            Family::Midea => MSmartSettings::deserialize(settings)
                .map_err(|_| "Invalid or incomplete MSmart transport settings")?
                .transport()
                .map(Some),
            #[cfg(not(all(
                feature = "simulator",
                feature = "midea",
                any(feature = "roborock", feature = "dreame", feature = "viomi")
            )))]
            _ => Err("Robot implementation is not available in this build".into()),
        }
    }

    pub(super) async fn bind(
        self,
        config: live::Config,
        device: Option<std::sync::Arc<crate::device::Device>>,
        services: std::sync::Arc<tokio::sync::Mutex<Services>>,
    ) -> Result<(live::Session, Option<TcpListener>), Error> {
        let (transport, uploads) = match self {
            #[cfg(any(feature = "roborock", feature = "dreame", feature = "viomi"))]
            Self::Miio(mut cfg, port) => {
                let listener = TcpListener::bind((cfg.advertised_ip, port)).await?;
                cfg.map_upload_url_prefix = Some(format!("http://{}", listener.local_addr()?));
                (Transport::Miio(cfg), Some(listener))
            }
            #[cfg(feature = "midea")]
            Self::MSmart(cfg) => (Transport::MSmart(cfg), None),
        };
        let session = live::Session::bind_with_events(
            config,
            transport,
            move |driver| {
                if let Some(device) = device {
                    device.attach(driver)?;
                }
                Ok(())
            },
            async move |update: &live::Update| match update {
                live::Update::Raise(event) => services
                    .lock()
                    .await
                    .rehydrate_events(&Value::Array(vec![event.clone()])),
                live::Update::Processed(id) => services.lock().await.mark_processed(id),
                _ => {}
            },
        )
        .await?;
        Ok((session, uploads))
    }
}

#[cfg(test)]
mod transport_tests {
    use super::*;
    use std::{
        fs,
        os::unix::fs::{PermissionsExt, symlink},
    };
    #[test]
    fn private_settings_detect_rotation_and_refuse_exposure() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("transport");
        let replace = |data: &str| {
            let temp = dir.path().join("next");
            fs::write(&temp, data).unwrap();
            fs::set_permissions(&temp, fs::Permissions::from_mode(0o600)).unwrap();
            fs::rename(temp, &file).unwrap();
        };
        replace(r#"{"deviceId":1}"#);
        assert_eq!(private_settings(&file).unwrap()["deviceId"], 1);
        replace(r#"{"deviceId":2}"#);
        assert_eq!(private_settings(&file).unwrap()["deviceId"], 2);
        let other = dir.path().join("other");
        symlink(&file, &other).unwrap();
        assert!(private_settings(&other).is_err());
        replace("sensitive");
        assert!(
            !private_settings(&file)
                .unwrap_err()
                .to_string()
                .contains("sensitive")
        );
        replace("{}");
        fs::set_permissions(&file, fs::Permissions::from_mode(0o644)).unwrap();
        assert!(private_settings(&file).is_err());
    }
}

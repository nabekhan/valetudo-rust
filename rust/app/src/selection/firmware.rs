//! Populate only absent fields in a transient transport configuration.
//! Paths are fixed by the selected model. No HTTP or JSON path is accepted.
use super::{Error, Family, Selection, Value};
use std::{io::Read, path::Path};
use valetudo_robot::registry::ModelProfile;
fn read(path: &Path) -> Result<String, Error> {
    use rustix::fs::{Mode, OFlags, open};
    let file = std::fs::File::from(open(
        path,
        OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
        Mode::empty(),
    )?);
    if !file.metadata()?.is_file() {
        return Err("Expected regular firmware file".into());
    }
    let mut text = String::new();
    file.take(65537).read_to_string(&mut text)?;
    if text.len() > 65536 {
        return Err("Firmware input too large".into());
    }
    Ok(text.trim_end().to_owned())
}

pub(super) fn load(
    root: &Path,
    profile: &ModelProfile,
    mut settings: Value,
) -> Result<Selection, Error> {
    let fields = settings
        .as_object_mut()
        .ok_or("Expected transport object")?;
    #[cfg(feature = "midea")]
    if profile.family() == Family::Midea {
        for (name, file) in [
            ("caPem", "etc/ssl/valetudo/ca.pem"),
            ("keyPem", "etc/ssl/valetudo/ca.key"),
        ] {
            if !fields.contains_key(name) {
                fields.insert(name.into(), read(&root.join(file))?.into());
            }
        }
        fields.entry("mqttPort").or_insert(8883.into());
        fields.entry("httpsPort").or_insert(443.into());
        return Selection::configured(profile.family(), &settings)?
            .ok_or_else(|| "Missing MSmart configuration".into());
    }
    #[cfg(any(feature = "roborock", feature = "dreame", feature = "viomi"))]
    {
        let model = profile.implementation.trim_end_matches("ValetudoRobot");
        let (conf, token) = match profile.family() {
            Family::Roborock => {
                let reserve = "mnt/reserve/device.conf";
                let conf = if model == "RoborockS5Max" && root.join(reserve).try_exists()? {
                    reserve
                } else {
                    "mnt/default/device.conf"
                };
                let token = if model == "RoborockM1S" {
                    "data/miio/device.token"
                } else {
                    "mnt/data/miio/device.token"
                };
                (conf, token)
            }
            Family::Dreame => (
                "data/config/miio/device.conf",
                "data/config/miio/device.token",
            ),
            Family::Viomi => ("etc/miio/device.conf", "etc/miio/device.token"),
            _ => return Err("Unsupported embedded model".into()),
        };
        fields
            .entry("localPort")
            .or_insert(super::miio::LOCAL_PORT.into());
        let token = root.join(token);
        let refresh = !fields.contains_key("localSecret");
        if refresh {
            fields.insert("localSecret".into(), read(&token)?.into());
        }
        if !fields.contains_key("cloudSecret")
            && matches!(
                model,
                "DreameL10SUltra"
                    | "DreameD10SPlus"
                    | "DreameS10Plus"
                    | "DreameD10SPro"
                    | "DreameL10Ultra"
                    | "DreameL10SPro"
                    | "DreameX10Plus"
                    | "DreameW10Pro"
                    | "DreameX30Ultra"
                    | "DreameX40Master"
                    | "DreameL20Ultra"
                    | "DreameL40Ultra"
                    | "DreameMovaS20Ultra"
                    | "DreameMovaZ60UltraRoller"
                    | "DreameMovaP10ProUltra"
                    | "DreameL10SProUltraHeat"
                    | "DreameX40Ultra"
                    | "DreameMovaV50Ultra"
            )
        {
            fields.insert(
                "cloudSecret".into(),
                read(&root.join("mnt/private/ULI/factory/key.txt"))?.into(),
            );
        }
        if !fields.contains_key("cloudSecret") || !fields.contains_key("deviceId") {
            let doc = read(&root.join(conf))?;
            for line in doc.lines() {
                let Some((k, v)) = line.split_once('=') else {
                    continue;
                };
                let key = match k.trim() {
                    "did" => "deviceId",
                    "key" => "cloudSecret",
                    _ => continue,
                };
                fields.entry(key).or_insert_with(|| v.trim().into());
            }
        }
        let mut selection = Selection::configured(profile.family(), &settings)?
            .ok_or("Missing MiIO configuration")?;
        if refresh {
            let cfg = match &mut selection {
                Selection::Miio(cfg, _) => cfg,
                #[cfg(feature = "midea")]
                Selection::MSmart(_) => return Err("Unexpected transport".into()),
            };
            let mut last = cfg.local_secret;
            cfg.token_provider = Some(Box::new(move || {
                if let Ok(valid) = read(&token).and_then(|s| super::secret(&s)) {
                    last = valid;
                }
                last
            }));
        }
        Ok(selection)
    }
    #[cfg(not(any(feature = "roborock", feature = "dreame", feature = "viomi")))]
    Err("Unsupported embedded model".into())
}

#[cfg(all(test, feature = "universal"))]
mod tests {
    use super::*;
    use serde_json::json;
    use std::fs;
    #[test]
    fn imports_and_refreshes_without_persisting_or_overriding() {
        for (name, conf, token) in [
            (
                "RoborockS5Max",
                "mnt/reserve/device.conf",
                "mnt/data/miio/device.token",
            ),
            (
                "RoborockM1S",
                "mnt/default/device.conf",
                "data/miio/device.token",
            ),
            (
                "DreameX40Ultra",
                "data/config/miio/device.conf",
                "data/config/miio/device.token",
            ),
            ("ViomiV8", "etc/miio/device.conf", "etc/miio/device.token"),
        ] {
            let tmp = tempfile::tempdir().unwrap();
            let root = tmp.path();
            let profile = valetudo_robot::registry::profiles()
                .iter()
                .find(|p| p.implementation == format!("{name}ValetudoRobot"))
                .unwrap();
            let put = |key: &str, text: String| {
                let path = root.join(key);
                fs::create_dir_all(path.parent().unwrap()).unwrap();
                fs::write(path, text).unwrap();
            };
            put(conf, format!("did=123\nkey={}\n", "21".repeat(16)));
            put(token, format!("{}\n", "22".repeat(16)));
            put("mnt/private/ULI/factory/key.txt", "23".repeat(16));
            let Selection::Miio(mut cfg, port) = load(root, profile, json!({})).unwrap() else {
                panic!()
            };
            assert_eq!(cfg.device_id, 123);
            assert_eq!((cfg.local_peer.port(), port), (54321, 8079));
            assert_eq!(
                cfg.cloud_secret,
                [if name == "DreameX40Ultra" { 35 } else { 33 }; 16]
            );
            let mut refresh = cfg.token_provider.take().unwrap();
            assert_eq!(refresh(), [34; 16]);
            put(token, "24".repeat(16));
            assert_eq!(refresh(), [36; 16]);
            put(token, "bad".into());
            assert_eq!(refresh(), [36; 16]);
            assert!(load(root, profile, json!({})).is_err());
            let Selection::Miio(cfg, _) = load(
                root,
                profile,
                json!({"localSecret":"25".repeat(16),"localPort":1234}),
            )
            .unwrap() else {
                panic!()
            };
            assert!(cfg.token_provider.is_none());
            assert_eq!(cfg.local_peer.port(), 1234);
        }
    }

    #[test]
    fn midea_uses_firmware_ca_and_ports() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let dir = root.join("etc/ssl/valetudo");
        fs::create_dir_all(&dir).unwrap();
        let profile = valetudo_robot::registry::profiles()
            .iter()
            .find(|p| p.family() == Family::Midea)
            .unwrap();
        let mut params = rcgen::CertificateParams::default();
        params.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
        let key = rcgen::KeyPair::generate().unwrap();
        let ca = params.self_signed(&key).unwrap();
        fs::write(dir.join("ca.key"), key.serialize_pem()).unwrap();
        fs::write(dir.join("ca.pem"), ca.pem()).unwrap();
        let Selection::MSmart(cfg) = load(root, profile, json!({})).unwrap() else {
            panic!()
        };
        assert_eq!((cfg.mqtt.port(), cfg.https.port()), (8883, 443));
    }
}

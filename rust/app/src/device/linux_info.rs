//! The registry drives model selection and version extraction. Only these
//! firmware paths may be read, with no root or filename taken from JSON.
use std::{fs, io::Read, path::PathBuf};

const MARKER: &str = "/etc/dustbuilder_backport";
const MAX_BYTES: u64 = 64 * 1024;

pub(super) fn is_selector(path: &str) -> bool {
    matches!(
        path,
        "/mnt/default/device.conf"
            | "/mnt/reserve/device.conf"
            | "/etc/miio/device.conf"
            | "/data/config/miio/device.conf"
            | "/oem/midea/device.sn8"
            | MARKER
    )
}

pub(super) struct LinuxInfo {
    root: PathBuf,
}

impl LinuxInfo {
    pub(super) fn root(&self) -> &std::path::Path {
        &self.root
    }
    pub(super) fn system() -> Result<Self, crate::Error> {
        if !cfg!(target_os = "linux") {
            return Err("linuxDeviceInfo requires a Linux host".into());
        }
        Ok(Self { root: "/".into() })
    }
    pub(super) fn selector(&self, key: &str) -> Option<String> {
        if !is_selector(key) {
            return None;
        }
        self.read(key)
    }
    pub(super) fn version(&self, key: &str) -> Option<String> {
        match key {
            "/etc/os-release"
            | "/etc/rr-info"
            | "/etc/YMsave01/os-release"
            | "/etc/version.conf" => self.read(key),
            _ => None,
        }
    }
    #[cfg(feature = "viomi")]
    pub(super) fn carpet(&self) -> Option<String> {
        self.read(valetudo_drivers::viomi::Viomi::CARPET_CONFIG_PATH)
    }
    #[cfg(feature = "midea")]
    pub(super) fn has_ai_model(&self) -> bool {
        self.root
            .join("userdata/ai_models/cod-detect-large.bin")
            .is_file()
    }
    fn read(&self, key: &str) -> Option<String> {
        let path = self.root.join(key.strip_prefix('/')?);
        let meta = fs::metadata(&path).ok()?;
        if key == MARKER {
            return Some(String::new());
        }
        if !meta.is_file() || meta.len() > MAX_BYTES {
            return None;
        }
        let mut text = String::new();
        let n = fs::File::open(path)
            .ok()?
            .take(MAX_BYTES + 1)
            .read_to_string(&mut text)
            .ok()?;
        (n as u64 <= MAX_BYTES).then_some(text)
    }
}

#[cfg(test)]
mod tests {
    use super::super::Device;
    use super::*;
    use serde_json::json;

    #[test]
    fn fixture_has_no_host_fallback() {
        for flag in ["linuxWifi", "linuxDeviceInfo"] {
            assert!(Device::parse_fixture(json!({"files":{},(flag):true})).is_err());
        }
        assert!(Device::parse_fixture(json!({"files":{}})).is_ok());
        assert!(Device::parse_fixture(json!({})).is_err());
    }

    #[test]
    fn only_known_regular_files_and_marker_are_read() {
        let dir = tempfile::tempdir().unwrap();
        let host = LinuxInfo {
            root: dir.path().into(),
        };
        fs::create_dir(dir.path().join("etc")).unwrap();
        fs::write(dir.path().join("private"), "private").unwrap();
        fs::write(
            dir.path().join("etc/os-release"),
            vec![65; MAX_BYTES as usize + 1],
        )
        .unwrap();
        fs::write(dir.path().join("etc/dustbuilder_backport"), "marker").unwrap();
        assert!(host.version("/private").is_none());
        assert!(host.selector("/etc/../private").is_none());
        assert!(host.version("/etc/os-release").is_none());
        assert!(host.selector("/etc/os-release").is_none());
        assert_eq!(host.selector(MARKER).as_deref(), Some(""));
        assert!(host.version(MARKER).is_none());
    }

    #[cfg(feature = "universal")]
    #[test]
    fn registry_detects_linux_files_without_retaining_transport_keys() {
        for (model_file, id, version_file, version, expected, marker) in [
            (
                "mnt/default/device.conf",
                "roborock.vacuum.a14",
                "etc/os-release",
                "ROBOROCK_VERSION=01.02_0304",
                "RoborockS7ValetudoRobot",
                false,
            ),
            (
                "mnt/reserve/device.conf",
                "roborock.vacuum.s5e",
                "etc/os-release",
                "ROBOROCK_VERSION=01.02_0304",
                "RoborockS5MaxValetudoRobot",
                false,
            ),
            (
                "mnt/default/device.conf",
                "roborock.vacuum.a51",
                "etc/rr-info",
                "Version:0304",
                "RoborockS8ValetudoRobot",
                false,
            ),
            (
                "etc/miio/device.conf",
                "viomi.vacuum.v8",
                "etc/YMsave01/os-release",
                "VIOMI_VERSION=01.02_0304",
                "ViomiV8ValetudoRobot",
                false,
            ),
            (
                "data/config/miio/device.conf",
                "dreame.vacuum.p2187",
                "etc/os-release",
                r#"{"fw_arm_ver":"1_0304"}"#,
                "DreameD9ProValetudoRobot",
                false,
            ),
            (
                "data/config/miio/device.conf",
                "dreame.vacuum.p2187",
                "etc/os-release",
                r#"{"fw_arm_ver":"1_0304"}"#,
                "DreameD9ProPlusValetudoRobot",
                true,
            ),
            (
                "oem/midea/device.sn8",
                "750Y000D",
                "etc/version.conf",
                "robot_0304",
                "MideaJ12UltraValetudoRobot",
                false,
            ),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let write = |key: &str, text: &str| {
                let path = dir.path().join(key);
                fs::create_dir_all(path.parent().unwrap()).unwrap();
                fs::write(path, text).unwrap();
            };
            let text = if model_file.ends_with(".sn8") {
                id.to_owned()
            } else {
                format!("model={id}\ndid=123\nkey=syntheticSecret\n")
            };
            write(model_file, &text);
            write(version_file, version);
            if marker {
                write("etc/dustbuilder_backport", "")
            }
            let device = Device::parse_with_sources(
                json!({"linuxDeviceInfo":true}),
                || panic!("unexpected Wi-Fi process"),
                || {
                    Ok(LinuxInfo {
                        root: dir.path().into(),
                    })
                },
            )
            .unwrap();
            fs::remove_file(dir.path().join(model_file)).unwrap();
            assert!(device.files.is_empty());
            assert!(!format!("{:?}", device.info()).contains("syntheticSecret"));
            assert!(device.read(&format!("/{model_file}")).is_none());
            let profile = valetudo_robot::registry::resolve("auto", true, device.info()).unwrap();
            assert_eq!(profile.implementation, expected);
            assert_eq!(
                profile.properties(true, |key| device.read(key)),
                json!({"firmwareVersion":"0304"})
            );
        }
    }
}

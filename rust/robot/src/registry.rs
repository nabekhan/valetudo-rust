//! ValetudoRobotFactory's implementation selection and static model declarations.
//! All input is provided by the caller. Loading the registry never opens device files.
use serde::Deserialize;
use serde_json::{Value, json};
use std::{collections::HashMap, sync::LazyLock};

const RESERVE: &str = "/mnt/reserve/device.conf";
const BACKPORT: &str = "/etc/dustbuilder_backport";
const SN8: &str = "/oem/midea/device.sn8";

#[derive(Debug, Deserialize)]
struct Registry {
    catalog: Vec<CapabilityProfile>,
    models: Vec<ModelProfile>,
}

static REGISTRY: LazyLock<Registry> = LazyLock::new(|| {
    serde_json::from_str(include_str!(concat!(env!("OUT_DIR"), "/profiles.json")))
        .expect("invalid bundled model registry")
});

/// The declaration of a vendor setting. Its current value requires a live device.
#[derive(Debug, Deserialize)]
pub struct Quirk {
    pub id: String,
    pub title: String,
    pub description: String,
    pub options: Vec<String>,
}

/// Capabilities can have different properties, preset values or drivers for each model.
#[derive(Debug, Deserialize)]
pub struct CapabilityProfile {
    pub name: String,
    pub driver: String,
    pub properties: Value,
    #[serde(default)]
    pub presets: Vec<String>,
    #[serde(default)]
    values: Vec<Value>,
    #[serde(default)]
    pub quirks: Vec<Quirk>,
}

impl CapabilityProfile {
    /// Map a user-facing preset to its vendor representation.
    #[must_use]
    pub fn preset_value(&self, name: &str) -> Option<&Value> {
        self.values
            .get(self.presets.iter().position(|p| p == name)?)
    }
    /// Look up the first preset with this exact wire value.
    #[must_use]
    pub fn preset_name(&self, value: &Value) -> Option<&str> {
        self.presets
            .get(self.values.iter().position(|v| v == value)?)
            .map(String::as_str)
    }
}

#[derive(Debug, Deserialize)]
struct Detection {
    file: Option<String>,
    ids: Vec<String>,
    backport: Option<bool>,
    #[serde(default)]
    reserve: bool,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
enum Firmware {
    Mock,
    Roborock,
    RrInfo,
    Dreame,
    Viomi,
    Midea,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelProfile {
    pub implementation: String,
    pub manufacturer: String,
    pub model_name: String,
    pub model_details: Value,
    detection: Detection,
    firmware: Firmware,
    standalone: Vec<usize>,
    embedded: Vec<usize>,
}

/// Adapter family of a resolved model, independent of the displayed brand.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Family {
    Mock,
    Roborock,
    Dreame,
    Viomi,
    Midea,
}

impl ModelProfile {
    /// Select the adapter from the bundled model declaration.
    #[must_use]
    pub fn family(&self) -> Family {
        match self.firmware {
            Firmware::Mock => Family::Mock,
            Firmware::Roborock | Firmware::RrInfo => Family::Roborock,
            Firmware::Dreame => Family::Dreame,
            Firmware::Viomi => Family::Viomi,
            Firmware::Midea => Family::Midea,
        }
    }

    #[must_use]
    pub fn identity(&self) -> Value {
        json!({
            "manufacturer":self.manufacturer,
            "modelName":self.model_name,
            "modelDetails":self.model_details,
            "implementation":self.implementation
        })
    }

    /// Model IDs or Midea SN8 codes recognized by the original detection handler.
    #[must_use]
    pub fn ids(&self) -> &[String] {
        &self.detection.ids
    }

    /// Ordered as registered by the vendor's base classes and concrete model.
    pub fn capabilities(
        &self,
        embedded: bool,
    ) -> impl ExactSizeIterator<Item = &'static CapabilityProfile> + '_ {
        let indices = if embedded {
            &self.embedded
        } else {
            &self.standalone
        };
        indices.iter().map(|&index| &REGISTRY.catalog[index])
    }

    #[must_use]
    pub fn capability(&self, embedded: bool, name: &str) -> Option<&'static CapabilityProfile> {
        self.capabilities(embedded).find(|c| c.name == name)
    }

    /// Read only the relevant firmware data for the selected model.
    pub fn properties(
        &self,
        embedded: bool,
        mut read: impl FnMut(&str) -> Option<String>,
    ) -> Value {
        if matches!(self.firmware, Firmware::Mock) {
            return json!({"firmwareVersion":env!("CARGO_PKG_VERSION")});
        }
        if !embedded {
            return json!({});
        }
        let version = match self.firmware {
            Firmware::Roborock => read("/etc/os-release")
                .and_then(|text| numeric_version(&text, "ROBOROCK_VERSION=", true)),
            Firmware::RrInfo => {
                read("/etc/rr-info").and_then(|text| numeric_version(&text, "Version:", false))
            }
            Firmware::Viomi => read("/etc/YMsave01/os-release")
                .and_then(|text| numeric_version(&text, "VIOMI_VERSION=", true)),
            Firmware::Dreame => read("/etc/os-release").and_then(|text| {
                let data: Value = serde_json::from_str(&text).ok()?;
                data["fw_arm_ver"]
                    .as_str()?
                    .split('_')
                    .nth(1)
                    .map(str::to_owned)
            }),
            Firmware::Midea => read("/etc/version.conf")
                .and_then(|text| text.trim().rsplit('_').next().map(str::to_owned)),
            Firmware::Mock => None,
        };
        match version {
            Some(v) if !v.is_empty() || matches!(self.firmware, Firmware::Dreame) => {
                json!({"firmwareVersion":v})
            }
            _ => json!({}),
        }
    }
}

fn numeric_version(text: &str, prefix: &str, split: bool) -> Option<String> {
    let version = text
        .lines()
        .filter_map(|line| line.strip_prefix(prefix))
        .find(|v| {
            v.bytes()
                .all(|b| b.is_ascii_digit() || b == b'.' || b == b'_')
        })?;
    if split {
        version.split('_').nth(1).map(str::to_owned)
    } else {
        Some(version.to_owned())
    }
}

/// Registry order matters when more than one vendor's device files are present.
#[must_use]
pub fn profiles() -> &'static [ModelProfile] {
    &REGISTRY.models
}

/// Parses only the model identifier, while requiring did and key just like READ_DEVICE_CONF.
/// No key or device ID is retained.
#[must_use]
pub fn device_model(text: &str) -> Option<&str> {
    let mut model = None;
    let mut did = false;
    let mut key = false;
    for line in text.split('\n') {
        let Some((field, value)) = line.split_once('=') else {
            continue;
        };
        let content = value.strip_prefix('-').unwrap_or(value);
        if content.is_empty()
            || !content
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b':'))
        {
            continue;
        }
        match field {
            "model" => model = Some(value),
            "did" => did = true,
            "key" => key = true,
            _ => {}
        }
    }
    model.filter(|_| key && did)
}

/// An offline snapshot of the model selectors, without transport credentials.
#[derive(Default, Debug)]
pub struct DeviceInfo {
    models: HashMap<String, String>,
    reserve: bool,
    backport: bool,
}

impl DeviceInfo {
    /// The callback returns file contents, including an empty string for an existing
    /// marker file, or None if the file does not exist.
    pub fn from_files(mut read: impl FnMut(&str) -> Option<String>) -> Self {
        let mut models = HashMap::new();
        let mut reserve = false;
        let paths: &[&str] = &[
            #[cfg(feature = "roborock")]
            "/mnt/default/device.conf",
            #[cfg(feature = "roborock")]
            RESERVE,
            #[cfg(feature = "viomi")]
            "/etc/miio/device.conf",
            #[cfg(feature = "dreame")]
            "/data/config/miio/device.conf",
            #[cfg(feature = "midea")]
            SN8,
        ];
        for &file in paths {
            let Some(text) = read(file) else {
                continue;
            };
            reserve |= file == RESERVE;
            let model = if file == SN8 {
                Some(text.trim())
            } else {
                device_model(&text)
            };
            if let Some(model) = model {
                models.insert(file.to_owned(), model.to_owned());
            }
        }
        Self {
            models,
            reserve,
            backport: cfg!(feature = "dreame") && read(BACKPORT).is_some(),
        }
    }

    fn matches(&self, detection: &Detection) -> bool {
        if detection
            .backport
            .is_some_and(|required| required != self.backport)
        {
            return false;
        }
        let Some(file) = detection.file.as_deref() else {
            return false;
        };
        let path = if detection.reserve && self.reserve {
            RESERVE
        } else {
            file
        };
        self.models
            .get(path)
            .is_some_and(|id| detection.ids.contains(id))
    }
}

/// Select a model by implementation or by the embedded auto-detection rules.
///
/// # Errors
/// Returns the factory's original error when selection is impossible.
pub fn resolve(
    implementation: &str,
    embedded: bool,
    info: &DeviceInfo,
) -> Result<&'static ModelProfile, String> {
    if implementation != "auto" {
        return profiles()
            .iter()
            .find(|p| p.implementation == implementation)
            .ok_or_else(|| format!("Couldn't find implementation \"{implementation}\""));
    }
    if !embedded {
        return Err("Implementation \"auto\" only works in embedded mode.".into());
    }
    profiles()
        .iter()
        .find(|profile| info.matches(&profile.detection))
        .ok_or_else(|| "Couldn't find a suitable ValetudoRobot implementation.".to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn every_registration_and_detection_rule() {
        let mut detections = 0;
        let expected = [
            (Family::Roborock, cfg!(feature = "roborock"), 15, 20),
            (Family::Viomi, cfg!(feature = "viomi"), 3, 4),
            (Family::Dreame, cfg!(feature = "dreame"), 31, 57),
            (Family::Midea, cfg!(feature = "midea"), 6, 11),
            (Family::Mock, cfg!(feature = "simulator"), 1, 0),
        ];
        let mut expected_detections = 0;
        for (family, enabled, count, ids) in expected {
            assert_eq!(
                profiles().iter().filter(|p| p.family() == family).count(),
                if enabled { count } else { 0 }
            );
            if enabled {
                expected_detections += ids;
            }
        }
        let mut referenced = HashSet::new();
        for profile in profiles() {
            referenced.extend(profile.standalone.iter().chain(&profile.embedded).copied());
            let explicit = resolve(&profile.implementation, false, &DeviceInfo::default()).unwrap();
            assert!(std::ptr::eq(explicit, profile));
            for embedded in [false, true] {
                let mut names = HashSet::new();
                for cap in profile.capabilities(embedded) {
                    assert!(names.insert(&cap.name));
                    assert!(cap.properties.is_object());
                    assert_eq!(cap.presets.len(), cap.values.len());
                    for (name, value) in cap.presets.iter().zip(&cap.values) {
                        assert_eq!(cap.preset_value(name), Some(value));
                    }
                }
                assert!(names.iter().any(|name| *name == "BasicControlCapability"));
            }
            for id in profile.ids() {
                let info = DeviceInfo::from_files(|path| {
                    if Some(path) == profile.detection.file.as_deref() {
                        return Some(if path == SN8 {
                            format!(" {id}\n")
                        } else {
                            format!("did=1\nkey=test\nmodel={id}\n")
                        });
                    }
                    (path == BACKPORT && profile.detection.backport == Some(true)).then(String::new)
                });
                let auto = resolve("auto", true, &info).unwrap();
                assert_eq!(auto.implementation, profile.implementation, "{id}");
                detections += 1;
            }
        }
        assert_eq!(detections, expected_detections);
        assert_eq!(
            referenced.len(),
            REGISTRY.catalog.len(),
            "unused capability bundled"
        );
    }

    #[test]
    fn reserve_override_and_invalid_inputs() {
        let s5 = "did=123\nkey=test\nmodel=roborock.vacuum.s5e";
        let default = "/mnt/default/device.conf";
        let info = DeviceInfo::from_files(|p| match p {
            RESERVE => Some("invalid".into()),
            path if path == default => Some(s5.into()),
            _ => None,
        });
        assert!(resolve("auto", true, &info).is_err());
        let info = DeviceInfo::from_files(|p| (p == RESERVE).then(|| s5.to_owned()));
        if cfg!(feature = "roborock") {
            assert_eq!(resolve("auto", true, &info).unwrap().model_name, "S5 Max");
        } else {
            assert!(resolve("auto", true, &info).is_err());
        }
        assert!(resolve("auto", false, &info).is_err());
        assert!(resolve("unknown", true, &info).is_err());
        assert_eq!(device_model("did=1\nmodel=test"), None);
        assert_eq!(device_model("key=bad-key\ndid=1\nmodel=test"), None);
        assert_eq!(device_model("did=1\nkey=2\nmodel=x\nmodel=y"), Some("y"));
    }

    #[test]
    fn firmware_properties() {
        for profile in profiles() {
            let (path, contents, expected) = match profile.firmware {
                Firmware::Mock => continue,
                Firmware::RrInfo => ("/etc/rr-info", "Version:01.02_0304\n", "01.02_0304"),
                Firmware::Roborock => ("/etc/os-release", "ROBOROCK_VERSION=01.02_0304\n", "0304"),
                Firmware::Viomi => (
                    "/etc/YMsave01/os-release",
                    "VIOMI_VERSION=01.02_0304\n",
                    "0304",
                ),
                Firmware::Dreame => ("/etc/os-release", r#"{"fw_arm_ver":"01.02_0304"}"#, "0304"),
                Firmware::Midea => ("/etc/version.conf", "device_01.02_0304\n", "0304"),
            };
            assert_eq!(
                profile.properties(true, |p| (path == p).then(|| contents.to_owned())),
                json!({"firmwareVersion":expected})
            );
            assert_eq!(profile.properties(true, |_| None), json!({}));
            assert_eq!(
                profile.properties(false, |_| panic!("unexpected read")),
                json!({})
            );
        }
    }
}

use crate::{Error, Response, status};
use serde_json::{Value, json};
use std::{
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
    sync::LazyLock,
};
use tempfile::NamedTempFile;

const SCHEMAS: &str = include_str!("../../../backend/lib/doc/Configuration.openapi.json");
const DEFAULTS: &str = include_str!("../../../backend/lib/res/default_config.json");

static SCHEMA: LazyLock<Value> =
    LazyLock::new(|| serde_json::from_str(SCHEMAS).expect("bundled config schemas"));
fn validator(name: &str) -> jsonschema::Validator {
    let mut schema = SCHEMA.clone();
    schema["$ref"] = json!(format!("#/components/schemas/{name}"));
    jsonschema::validator_for(&schema).expect("valid bundled schema")
}
static CONFIG: LazyLock<jsonschema::Validator> = LazyLock::new(|| validator("Configuration"));
pub(super) static TIMER: LazyLock<jsonschema::Validator> =
    LazyLock::new(|| validator("ValetudoTimer"));

pub(super) fn defaults() -> Value {
    serde_json::from_str(DEFAULTS).expect("bundled defaults")
}

fn remove_extras(value: &mut Value, schema: &Value) {
    let schema = schema["$ref"]
        .as_str()
        .and_then(|r| SCHEMA.pointer(r.trim_start_matches('#')))
        .unwrap_or(schema);
    if let Some(map) = value.as_object_mut() {
        if schema["additionalProperties"] == false {
            map.retain(|key, _| schema["properties"].get(key).is_some());
        }
        for (k, v) in map {
            if let Some(child) = schema["properties"].get(k) {
                remove_extras(v, child);
            }
        }
    }
}

fn merge(base: &mut Value, incoming: Value) {
    match (base.as_object_mut(), incoming) {
        (Some(map), Value::Object(src)) => {
            for (key, value) in src {
                merge(map.entry(key).or_insert(Value::Null), value);
            }
        }
        (_, value) => *base = value,
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Mode {
    Standalone,
    EmbeddedFixture,
    VendorFixture,
}

fn migrate(parsed: &mut Value, version: &Value) {
    if parsed.is_object() && parsed["_version"] != *version {
        for (parent, key) in [
            ("/mqtt", "interfaces"),
            ("/mqtt/customizations", "provideMapData"),
        ] {
            if let Some(map) = parsed.pointer_mut(parent).and_then(Value::as_object_mut) {
                map.shift_remove(key);
            }
        }
        parsed["_version"] = version.clone();
    }
}

/// Standalone service callers require schema-valid snapshots. Express installs
/// its own per-route checks when the optional OpenAPI bundle is absent.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Validation {
    Schema,
    Router,
}

pub(super) struct Configuration {
    path: PathBuf,
    pub settings: Value,
}

impl Configuration {
    /// Migrate known legacy keys in memory, with no writes, backup or fallback.
    pub fn existing(path: &Path, version: &Value, mode: Mode) -> Result<Self, Error> {
        let mut parsed: Value = serde_json::from_slice(&fs::read(path)?)?;
        if mode == Mode::EmbeddedFixture {
            if parsed["embedded"] != true
                || parsed["robot"]["implementation"] != "MockValetudoRobot"
            {
                return Err(
                    "Service fixtures require an explicit embedded MockValetudoRobot".into(),
                );
            }
        } else if mode == Mode::VendorFixture {
            if parsed["embedded"] != true {
                return Err("Device fixtures require embedded=true".into());
            }
        } else if parsed["embedded"] != false {
            return Err(
                "Refusing embedded physical settings. This runtime requires embedded=false".into(),
            );
        }
        migrate(&mut parsed, version);
        if !CONFIG.is_valid(&parsed) || !parsed["robot"]["implementation"].is_string() {
            return Err("Invalid configuration or missing robot implementation".into());
        }
        let mut settings = defaults();
        merge(&mut settings, parsed);
        settings["_version"] = version.clone();
        Ok(Self {
            path: path.into(),
            settings,
        })
    }

    pub fn device(path: &Path, version: &Value) -> Result<Self, Error> {
        let mut current = Self {
            path: path.into(),
            settings: defaults(),
        };
        match fs::symlink_metadata(path) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                let parent = path.parent().unwrap_or(Path::new("."));
                fs::create_dir_all(parent)?;
                let mut file = NamedTempFile::new_in(parent)?;
                serde_json::to_writer_pretty(&mut file, &current.settings)?;
                file.as_file().sync_all()?;
                file.persist_noclobber(path)?;
                return Ok(current);
            }
            Err(error) => return Err(error.into()),
            Ok(meta) if !meta.is_file() => return Err("Expected regular device settings".into()),
            Ok(_) => {}
        }
        let input = fs::read(path)?;
        let mut parsed: Value = serde_json::from_slice(&input)?;
        migrate(&mut parsed, version);
        remove_extras(
            &mut parsed,
            &SCHEMA["components"]["schemas"]["Configuration"],
        );
        if parsed["embedded"] != true || !CONFIG.is_valid(&parsed) {
            return Err("Invalid embedded device configuration".into());
        }
        merge(&mut current.settings, parsed);
        if serde_json::to_vec_pretty(&current.settings)? != input {
            current.save(&current.settings)?;
        }
        Ok(current)
    }

    pub fn load(path: &Path, version: &Value) -> Result<Self, Error> {
        let mut config = Self {
            path: path.into(),
            settings: defaults(),
        };
        let input = match fs::read(path) {
            Ok(data) => data,
            Err(err) if err.kind() == io::ErrorKind::NotFound => {
                if let Some(parent) = path.parent() {
                    fs::create_dir_all(parent)?;
                }
                config.save(&config.settings)?;
                return Ok(config);
            }
            Err(err) => return Err(err.into()),
        };
        let mut parsed = serde_json::from_slice::<Value>(&input).unwrap_or(Value::Null);
        migrate(&mut parsed, version);
        remove_extras(
            &mut parsed,
            &SCHEMA["components"]["schemas"]["Configuration"],
        );
        if CONFIG.is_valid(&parsed) {
            merge(&mut config.settings, parsed);
        } else {
            let mut backup = path.as_os_str().to_owned();
            backup.push(".backup");
            // Never overwrite a prior recovery copy.
            let mut copy = NamedTempFile::new_in(path.parent().unwrap_or(Path::new(".")))?;
            copy.write_all(&input)?;
            copy.as_file().sync_all()?;
            copy.persist_noclobber(backup)?;
            config.settings["_version"] = version.clone();
        }
        if serde_json::to_vec_pretty(&config.settings)? != input {
            config.save(&config.settings)?;
        }
        Ok(config)
    }

    fn save(&self, settings: &Value) -> io::Result<()> {
        let parent = self.path.parent().unwrap_or(Path::new("."));
        let mut file = NamedTempFile::new_in(parent)?;
        serde_json::to_writer_pretty(&mut file, settings)?;
        file.as_file().sync_all()?;
        file.persist(&self.path)?;
        Ok(())
    }

    pub fn commit(&mut self, settings: Value, validation: Validation) -> Response {
        if validation == Validation::Schema && !CONFIG.is_valid(&settings) {
            return status(400);
        }
        if let Err(err) = self.save(&settings) {
            eprintln!("Cannot persist Valetudo configuration: {err}");
            if validation == Validation::Schema {
                return status(500);
            }
            // Configuration.persist logs I/O errors but still publishes the change.
        }
        self.settings = settings;
        status(200)
    }
}

const PRIVATE: [&str; 4] = [
    "/connection/authentication/credentials/username",
    "/connection/authentication/credentials/password",
    "/connection/authentication/clientCertificate/certificate",
    "/connection/authentication/clientCertificate/key",
];
const REDACTED: &str = "<redacted>";

pub fn public_mqtt(mut mqtt: Value) -> Value {
    for key in PRIVATE {
        if let Some(value) = mqtt.pointer_mut(key)
            // The fallback router accepts non-string leaves. Match the JS
            // truthiness check before exposing even malformed credentials.
            && match value {
                Value::Null | Value::Bool(false) => false,
                Value::Number(n) => n.as_f64() != Some(0.0),
                Value::String(s) => !s.is_empty(),
                _ => true,
            }
        {
            *value = json!(REDACTED);
        }
    }
    mqtt
}

// MAP_MQTT_CONFIG projects only these fields. Missing nested objects throw
// in Express, while missing leaf properties are omitted during serialization.
fn mqtt_fields(shape: &Value, body: &Value) -> Option<Value> {
    let mut result = json!({});
    for (key, field) in shape.as_object()? {
        if field.is_object() {
            let source = body.get(key).filter(|v| !v.is_null())?;
            result[key] = mqtt_fields(field, source)?;
        } else if let Some(value) = body.get(key) {
            result[key] = value.clone();
        }
    }
    Some(result)
}

pub fn update_mqtt(old: &Value, body: &Value, validation: Validation) -> Option<Value> {
    static MQTT: LazyLock<jsonschema::Validator> = LazyLock::new(|| validator("MqttConfigDTO"));
    let mut next = defaults()["mqtt"].take();
    match validation {
        Validation::Schema => {
            if !MQTT.is_valid(body) {
                return None;
            }
            merge(&mut next, body.clone());
        }
        Validation::Router => {
            next = mqtt_fields(&next, body)?;
            if !next["optionalExposedCapabilities"].is_array() {
                next["optionalExposedCapabilities"] = json!([]);
            }
        }
    }
    for key in PRIVATE {
        if let Some(value) = next.pointer_mut(key)
            && *value == REDACTED
        {
            if let Some(previous) = old.pointer(key) {
                *value = previous.clone();
            } else {
                // JS restores undefined here, which JSON.stringify omits.
                let (parent, field) = key.rsplit_once('/')?;
                next.pointer_mut(parent)?
                    .as_object_mut()?
                    .shift_remove(field);
            }
        }
    }
    let mut seen = std::collections::HashSet::new();
    next["optionalExposedCapabilities"]
        .as_array_mut()?
        .retain(|v| seen.insert(v.clone()));
    Some(next)
}

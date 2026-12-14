//! Homie 4 descriptions, exact subscriptions and payload translation.
use serde::Deserialize;
use serde_json::{Value, json};
use std::{collections::HashSet, sync::LazyLock};
use valetudo_robot::{DynRobot, registry::CapabilityProfile};

#[derive(Clone, Deserialize)]
pub(crate) struct Node {
    pub name: String,
    pub label: String,
    pub kind: String,
    pub properties: Vec<Property>,
    #[serde(default)]
    optional: bool,
}

#[derive(Clone, Deserialize)]
pub(crate) struct Property {
    pub name: String,
    pub label: String,
    datatype: String,
    pub format: Option<String>,
    pub unit: Option<String>,
    #[serde(default)]
    pub settable: bool,
    #[serde(default)]
    pub command: bool,
}

static SCHEMA: LazyLock<Vec<Node>> = LazyLock::new(|| {
    serde_json::from_str(include_str!("schema.json")).expect("valid bundled Homie schema")
});

pub(crate) struct Topics {
    pub id: String,
    pub base: String,
    pub name: String,
    pub hostname: String,
    pub nodes: Vec<Node>,
    pub denied: HashSet<String>,
}

pub(crate) type Messages = Vec<(String, String)>;

impl Property {
    pub fn accepts(&self, value: &str) -> bool {
        self.datatype != "enum"
            || self
                .format
                .as_deref()
                .is_some_and(|list| list.split(',').any(|v| v == value))
    }
}

impl Topics {
    pub fn new(config: &Value, system_id: &str, name: &str, hostname: &str) -> Self {
        let id = config["identity"]["identifier"]
            .as_str()
            .filter(|s| !s.is_empty())
            .unwrap_or(system_id)
            .to_owned();
        let prefix = config["customizations"]["topicPrefix"]
            .as_str()
            .filter(|s| !s.is_empty())
            .unwrap_or("valetudo");
        let optional = config["optionalExposedCapabilities"].as_array();
        Self {
            id: id.clone(),
            base: format!("{prefix}/{id}"),
            name: name.into(),
            hostname: hostname.into(),
            denied: HashSet::new(),
            nodes: SCHEMA
                .iter()
                .filter(|n| {
                    !n.optional || optional.is_some_and(|caps| caps.iter().any(|c| c == &n.name))
                })
                .cloned()
                .collect(),
        }
    }
    /// Subscribe only to commands registered on this model. Use the model's
    /// actual preset names for both Homie validation and HA discovery.
    pub fn select(&mut self, robot: &DynRobot) {
        let details = &robot.0.identity()["modelDetails"];
        self.select_capabilities(robot.0.capabilities(), |name| {
            robot.0.capability_profile(name)
        });
        self.observe_status(details, &robot.0.attributes());
    }

    pub fn select_capabilities(
        &mut self,
        capabilities: &[&str],
        profile: impl Fn(&str) -> Option<&'static CapabilityProfile>,
    ) {
        self.nodes.retain_mut(|node| {
            if node.kind != "Capability" {
                return node.kind != "Status";
            }
            if !capabilities.contains(&node.name.as_str()) {
                return false;
            }
            let Some(profile) = profile(&node.name) else {
                return true;
            };
            match node.name.as_str() {
                "ConsumableMonitoringCapability" => {
                    if let Some(items) = profile.properties["availableConsumables"].as_array() {
                        node.properties = items.iter().flat_map(consumable).collect();
                    }
                }
                "CurrentStatisticsCapability" | "TotalStatisticsCapability" => {
                    if let Some(keys) = profile.properties["availableStatistics"].as_array() {
                        node.properties
                            .retain(|p| keys.iter().any(|key| key == &p.name));
                        node.properties
                            .sort_by_key(|p| keys.iter().position(|key| key == &p.name));
                    }
                }
                "CarpetSensorModeControlCapability" => {
                    if let Some(modes) = profile.properties["supportedModes"].as_array() {
                        node.properties[0].format = Some(
                            modes
                                .iter()
                                .filter_map(Value::as_str)
                                .collect::<Vec<_>>()
                                .join(","),
                        );
                    }
                }
                _ => {
                    if let Some(property) = node.properties.iter_mut().find(|p| p.name == "preset")
                    {
                        property.format = Some(profile.presets.join(","));
                    }
                }
            }
            true
        });
        // RobotMqttHandle iterates the capability registry in insertion order.
        self.nodes
            .sort_by_key(|n| capabilities.iter().position(|&key| key == n.name));
    }

    pub fn has(&self, name: &str) -> bool {
        self.nodes.iter().any(|node| node.name == name)
    }

    /// Status nodes survive later snapshots in which the attribute is absent.
    pub fn observe_status(&mut self, details: &Value, attributes: &Value) -> bool {
        let before = self.nodes.len();
        for attr in attributes.as_array().into_iter().flatten() {
            let Some(name) = attr["__class"].as_str() else {
                continue;
            };
            if self.has(name) {
                continue;
            }
            let Some(mut node) = SCHEMA
                .iter()
                .find(|node| node.kind == "Status" && node.name == name)
                .cloned()
            else {
                continue;
            };
            let components = match name {
                "AttachmentStateAttribute" => details["supportedAttachments"].as_array(),
                "DockComponentStateAttribute" => details["supportedDockComponents"].as_array(),
                _ => None,
            };
            if let Some(components) = components {
                node.properties
                    .retain(|p| components.iter().any(|key| key == &p.name));
                node.properties
                    .sort_by_key(|p| components.iter().position(|key| key == &p.name));
            }
            self.nodes.push(node);
        }
        self.nodes.len() != before
    }

    pub fn topic(&self, relative: &str) -> String {
        format!("{}/{relative}", self.base)
    }
    pub fn hass(&self, suffix: &str) -> String {
        format!("{}/hass/{}_{suffix}", self.base, self.id)
    }

    pub fn subscriptions(&self) -> Vec<String> {
        let mut output = Vec::new();
        for node in &self.nodes {
            for prop in &node.properties {
                if prop.settable {
                    output.push(self.topic(&format!("{}/{}/set", node.name, prop.name)));
                }
            }
        }
        output.push(self.hass("vacuum/command"));
        output
    }
    pub fn active_subscriptions(&self) -> Vec<String> {
        self.subscriptions()
            .into_iter()
            .filter(|topic| !self.denied.contains(topic))
            .collect()
    }
    pub fn metadata(&self) -> Messages {
        let mut result = vec![
            (self.topic("$homie"), "4.0.0".into()),
            (self.topic("$name"), self.name.clone()),
            (
                self.topic("$nodes"),
                self.nodes
                    .iter()
                    .map(|n| n.name.as_str())
                    .collect::<Vec<_>>()
                    .join(","),
            ),
            (self.topic("$extensions"), String::new()),
            (self.topic("$implementation"), "Valetudo".into()),
        ];
        for node in &self.nodes {
            let topic = self.topic(&node.name);
            result.push((format!("{topic}/$name"), node.label.clone()));
            result.push((format!("{topic}/$type"), node.kind.clone()));
            result.push((
                format!("{topic}/$properties"),
                node.properties
                    .iter()
                    .map(|p| p.name.as_str())
                    .collect::<Vec<_>>()
                    .join(","),
            ));
            for prop in &node.properties {
                let base = format!("{topic}/{}", prop.name);
                for (key, value) in [
                    ("$name", prop.label.clone()),
                    ("$datatype", prop.datatype.clone()),
                    ("$settable", prop.settable.to_string()),
                    ("$retained", (!prop.command).to_string()),
                ] {
                    result.push((format!("{base}/{key}"), value));
                }
                if let Some(unit) = &prop.unit {
                    result.push((format!("{base}/$unit"), unit.clone()));
                }
                if let Some(format) = &prop.format {
                    result.push((format!("{base}/$format"), format.clone()));
                }
            }
        }
        result
    }

    pub fn command(&self, topic: &str, payload: &str, robot: &mut DynRobot) -> Option<Command> {
        if self.denied.contains(topic) {
            return None;
        }
        let (node, property, echo) = if topic == self.hass("vacuum/command") {
            ("BasicControlCapability", "operation", None)
        } else {
            let relative = topic
                .strip_prefix(&self.base)?
                .strip_prefix('/')?
                .strip_suffix("/set")?;
            let (name, key) = relative.split_once('/')?;
            let node = self.nodes.iter().find(|n| n.name == name)?;
            let prop = node
                .properties
                .iter()
                .find(|p| p.name == key && p.settable)?;
            if !prop.accepts(payload) {
                return None;
            }
            (name, key, prop.command.then(|| self.topic(relative)))
        };
        let mut path = format!("/api/v2/robot/capabilities/{node}");
        let parse = || serde_json::from_str::<Value>(payload).ok();
        let body = match property {
            "operation" => match payload {
                "START" | "STOP" | "HOME" | "PAUSE" if self.has("BasicControlCapability") => {
                    json!({"action":payload.to_ascii_lowercase()})
                }
                "LOCATE" if self.has("LocateCapability") => {
                    path = "/api/v2/robot/capabilities/LocateCapability".into();
                    json!({"action":"locate"})
                }
                _ => return None,
            },
            "preset" => {
                path.push_str("/preset");
                json!({"name":payload})
            }
            "enabled" => json!({"action":if payload=="ON"{"enable"}else{"disable"}}),
            "mode" => json!({"mode":payload}),
            "locate" => json!({"action":"locate"}),
            "trigger" => json!({"action":"trigger"}),
            "value" => {
                // Homie uses parseInt(value, 10), followed by a 0..=100 check.
                let number = payload.trim_start();
                let digits = number.strip_prefix(['+', '-']).unwrap_or(number);
                let count = digits.bytes().take_while(u8::is_ascii_digit).count();
                let volume = digits[..count].parse::<u8>().ok()?;
                if volume > 100 || (number.starts_with('-') && volume != 0) {
                    return None;
                }
                json!({"action":"set_volume","value":volume})
            }
            "go" => {
                let data = parse()?;
                let point = &data["coordinates"];
                if !point["x"].is_number() || !point["y"].is_number() {
                    return None;
                }
                json!({"action":"goto","coordinates":{"x":point["x"],"y":point["y"]}})
            }
            "clean" => {
                let request = parse()?;
                let ids = request["segment_ids"]
                    .as_array()
                    .filter(|a| !a.is_empty())?;
                let (200, segments) = robot.request("GET", &path, &Value::Null)? else {
                    return None;
                };
                let mut validated = Vec::new();
                for id in ids {
                    let id = segment_id(id)?;
                    if !segments.as_array()?.iter().any(|s| s["id"] == id) {
                        return None;
                    }
                    validated.push(id);
                }
                let mut body = json!({"action":"start_segment_action","segment_ids":validated});
                if request["iterations"].is_number() {
                    body["iterations"] = request["iterations"].clone();
                }
                if request["customOrder"] == true {
                    body["customOrder"] = true.into();
                }
                body
            }
            "start" => {
                let request = parse()?;
                let zones = request["zones"].as_array()?;
                if zones.iter().any(|z| {
                    ["pA", "pB", "pC", "pD"].iter().any(|k| {
                        let point = &z["points"][k];
                        !point["x"].is_number() || !point["y"].is_number()
                    })
                }) {
                    return None;
                }
                json!({"action":"clean","zones":zones,"iterations":request.get("iterations").filter(|v|!v.is_null()).cloned().unwrap_or(json!(1))})
            }
            "valetudo_events/interact" => {
                let request = parse()?;
                let id = request["id"].as_str().filter(|s| {
                    !s.is_empty()
                        && s.bytes()
                            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
                })?;
                path = format!("/api/v2/events/{id}/interact");
                json!({"interaction":request["interaction"].as_str().filter(|s|!s.is_empty())?})
            }
            reset if reset.ends_with("/reset") => {
                let key = reset.strip_suffix("/reset")?;
                let (kind, sub) = key.split_once('-').unwrap_or((key, "none"));
                path.push_str(&format!("/{kind}/{sub}"));
                json!({"action":"reset"})
            }
            _ => return None,
        };
        Some(Command {
            path,
            body,
            echo: echo.map(|topic| (topic, payload.to_owned())),
        })
    }
}

pub fn segment_id(value: &Value) -> Option<String> {
    if let Some(s) = value.as_str() {
        return Some(s.to_owned());
    }
    let number = value.as_number()?;
    if number.is_f64() {
        let n = number.as_f64()?;
        return Some(if n == 0.0 {
            "0".to_owned()
        } else {
            n.to_string()
        });
    }
    Some(number.to_string())
}

pub fn consumable_key(item: &Value) -> String {
    let kind = item["type"].as_str().unwrap_or_default();
    let sub = item["subType"].as_str().unwrap_or("none");
    if sub == "none" {
        kind.to_owned()
    } else {
        format!("{kind}-{sub}")
    }
}

fn consumable(item: &Value) -> [Property; 2] {
    let name = consumable_key(item);
    let kind = item["type"].as_str().unwrap_or_default();
    let sub = item["subType"].as_str().unwrap_or("none");
    let prefix = match sub {
        "all" | "none" => String::new(),
        "side_right" => "Right ".to_owned(),
        "side_left" => "Left ".to_owned(),
        _ => format!("{} ", title(sub)),
    };
    let percent = item["unit"] == "percent";
    [
        Property {
            name: name.clone(),
            label: format!("{prefix}{}", title(kind)),
            datatype: "integer".into(),
            format: percent.then(|| "0:100".into()),
            unit: percent.then(|| "%".into()),
            settable: false,
            command: false,
        },
        Property {
            name: format!("{name}/reset"),
            label: "Reset the consumable".into(),
            datatype: "enum".into(),
            format: Some("PERFORM".into()),
            unit: None,
            settable: true,
            command: true,
        },
    ]
}

fn title(text: &str) -> String {
    let mut name = text.to_owned();
    if let Some(first) = name.get_mut(..1) {
        first.make_ascii_uppercase();
    }
    name
}

/// Validated command for the host. Complete it only after dispatch succeeds.
pub struct Command {
    pub path: String,
    pub body: Value,
    pub(crate) echo: Option<(String, String)>,
}

#[test]
fn selected_models_provide_their_own_mqtt_capabilities() {
    use valetudo_robot::registry::{Family, profiles};

    let models = profiles();
    for (family, enabled) in [
        (Family::Roborock, cfg!(feature = "roborock")),
        (Family::Dreame, cfg!(feature = "dreame")),
        (Family::Midea, cfg!(feature = "midea")),
        (Family::Viomi, cfg!(feature = "viomi")),
        (Family::Mock, cfg!(feature = "simulator")),
    ] {
        assert_eq!(models.iter().any(|m| m.family() == family), enabled);
    }

    for model in models {
        let capabilities: Vec<_> = model.capabilities(true).map(|c| c.name.as_str()).collect();
        let config = json!({"optionalExposedCapabilities":capabilities});
        let mut topics = Topics::new(&config, "unit", "Lab", "lab.local");
        topics.select_capabilities(&capabilities, |name| model.capability(true, name));
        let filters = topics.subscriptions();
        assert!(filters.contains(&topics.topic("BasicControlCapability/operation/set")));
        for node in topics.nodes.iter().filter(|node| node.kind == "Capability") {
            assert!(
                capabilities.contains(&node.name.as_str()),
                "{}",
                model.implementation
            );
        }
    }
}

//! Render live robot data into Homie values and Home Assistant state anchors.
use crate::topics::{Messages, Topics, consumable_key, segment_id};
use flate2::{Compression, write::ZlibEncoder};
use serde_json::{Value, json};
use std::io::{self, BufWriter, Write};
use valetudo_robot::DynRobot;

fn field(v: &Value, key: &str) -> String {
    v.get(key)
        .filter(|v| !v.is_null())
        .map(|v| {
            v.as_str()
                .map(str::to_owned)
                .unwrap_or_else(|| v.to_string())
        })
        .unwrap_or_default()
}

// Homie integer properties use JavaScript Math.round (ties toward +infinity).
fn integer(value: f64) -> String {
    let rounded = if value.fract() == -0.5 {
        value.ceil()
    } else {
        value.round()
    };
    if rounded == 0.0 {
        "0".into()
    } else {
        rounded.to_string()
    }
}

impl Topics {
    pub fn event_readings(&self, events: &Value) -> Messages {
        let mut result = Messages::new();
        let active: serde_json::Map<_, _> = events
            .as_array()
            .into_iter()
            .flatten()
            .filter(|e| e["processed"] != true)
            .filter_map(|e| Some((e["id"].as_str()?.to_owned(), e.clone())))
            .collect();
        result.push((self.hass("sensor_ValetudoEvents"), active.len().to_string()));
        result.push((
            self.topic("ValetudoEvents/valetudo_events"),
            Value::Object(active).to_string(),
        ));
        result
    }

    pub fn readings(
        &self,
        robot: &mut DynRobot,
        events: &Value,
        segments: &Value,
        refresh_capabilities: bool,
    ) -> (Messages, Option<Value>) {
        let mut result = self.event_readings(events);

        if segments.is_null() {
            result.push((self.topic("MapData/segments"), "{}".into()));
        } else {
            result.push((self.topic("MapData/segments"), segments.to_string()));
            result.push((
                self.hass("sensor_MapSegments"),
                segments.as_object().map_or(0, |s| s.len()).to_string(),
            ));
        }
        let attrs = robot.0.attributes();
        let attrs = attrs.as_array().map_or(&[][..], Vec::as_slice);
        let mut state = String::new();
        let mut fan = String::new();
        for node in self.nodes.iter().filter(|n| n.kind == "Status") {
            let name = node.name.as_str();
            let mut add = |key: &str, value: String| {
                if node
                    .properties
                    .iter()
                    .any(|p| p.name == key && p.accepts(&value))
                {
                    result.push((self.topic(&format!("{name}/{key}")), value));
                }
            };
            if matches!(
                name,
                "AttachmentStateAttribute" | "DockComponentStateAttribute"
            ) {
                for prop in &node.properties {
                    let attr = attrs
                        .iter()
                        .find(|a| a["__class"] == name && a["type"] == prop.name);
                    let value = if name == "AttachmentStateAttribute" {
                        attr.is_some_and(|a| a["attached"] == true).to_string()
                    } else {
                        attr.and_then(|a| a["value"].as_str())
                            .unwrap_or("unknown")
                            .to_owned()
                    };
                    add(&prop.name, value);
                }
                continue;
            }
            let Some(attr) = attrs.iter().find(|a| a["__class"] == name) else {
                if name == "StatusStateAttribute" {
                    add("error_description", "Unknown".into());
                    add("error", no_error());
                }
                continue;
            };
            match name {
                "DockStatusStateAttribute" => add("status", field(attr, "value")),
                "BatteryStateAttribute" => {
                    if let Some(level) = attr["level"].as_f64() {
                        add("level", integer(level));
                    }
                    add("status", field(attr, "flag"));
                }
                "StatusStateAttribute" => {
                    state = field(attr, "value");
                    add("status", state.clone());
                    add("flag", field(attr, "flag"));
                    if state == "error" {
                        add(
                            "error_description",
                            attr["error"]["message"]
                                .as_str()
                                .unwrap_or("Unknown error")
                                .into(),
                        );
                        let error = &attr["error"];
                        add("error",json!({"severity":error["severity"],"subsystem":error["subsystem"],"message":error["message"]}).to_string());
                    } else {
                        add("error_description", "No error".into());
                        add("error", no_error());
                    }
                }
                _ => {}
            }
        }
        for attr in attrs
            .iter()
            .filter(|a| a["__class"] == "PresetSelectionStateAttribute")
        {
            let preset = field(attr, "value");
            let capability = match attr["type"].as_str() {
                Some("fan_speed") => {
                    fan.clone_from(&preset);
                    "FanSpeedControlCapability"
                }
                Some("water_grade") => "WaterUsageControlCapability",
                Some("operation_mode") => "OperationModeControlCapability",
                _ => continue,
            };
            if self.nodes.iter().any(|n| {
                n.name == capability
                    && n.properties
                        .iter()
                        .any(|p| p.name == "preset" && p.accepts(&preset))
            }) {
                result.push((self.topic(&format!("{capability}/preset")), preset));
            }
        }
        if matches!(state.as_str(), "manual_control" | "moving") {
            state = "cleaning".into();
        }
        let needs_fan = self.has("FanSpeedControlCapability");
        let needs_segments = self.has("MapSegmentationCapability");
        if !state.is_empty()
            && (!needs_fan || !fan.is_empty())
            && (!needs_segments || !segments.is_null())
        {
            let mut vacuum = json!({"state":state});
            if needs_fan {
                vacuum["fan_speed"] = fan.into();
            }
            if needs_segments {
                vacuum["segments"] = segments.clone();
            }
            result.push((self.hass("vacuum/state"), vacuum.to_string()));
        }
        if !refresh_capabilities {
            return (result, None);
        }
        let (extra, consumables) = self.capability_readings(robot, |_| true);
        result.extend(extra);
        (result, consumables)
    }

    pub fn capability_readings(
        &self,
        robot: &mut DynRobot,
        include: impl Fn(&str) -> bool,
    ) -> (Messages, Option<Value>) {
        let mut result = Messages::new();
        let mut consumables = None;
        for node in &self.nodes {
            let cap = node.name.as_str();
            if node.kind != "Capability"
                || !include(cap)
                || node
                    .properties
                    .iter()
                    .all(|p| p.command || p.name == "preset")
            {
                continue;
            }
            let path = format!("/api/v2/robot/capabilities/{cap}");
            let Some((200, value)) = robot.request("GET", &path, &Value::Null) else {
                continue;
            };
            let mut add = |key: &str, reading: String| {
                if node
                    .properties
                    .iter()
                    .any(|p| p.name == key && p.accepts(&reading))
                {
                    result.push((self.topic(&format!("{cap}/{key}")), reading));
                }
            };
            match cap {
                "WifiConfigurationCapability" => {
                    let wifi = &value["details"];
                    let ssid = field(wifi, "ssid");
                    let ips = wifi["ips"].as_array().map_or(&[][..], Vec::as_slice);
                    let frequency = field(wifi, "frequency");
                    let signal = wifi
                        .get("signal")
                        .filter(|v| !v.is_null())
                        .cloned()
                        .unwrap_or(json!(0));
                    let numeric = signal
                        .as_f64()
                        .or_else(|| signal.as_str()?.trim().parse::<f64>().ok());
                    add("ssid", ssid.clone());
                    add(
                        "ips",
                        ips.iter()
                            .map(|ip| ip.as_str().unwrap_or_default())
                            .collect::<Vec<_>>()
                            .join(","),
                    );
                    add("frequency", frequency.clone());
                    add(
                        "signal",
                        numeric.map(integer).unwrap_or_else(|| "NaN".into()),
                    );
                    let state = json!({
                        "state":signal,
                        "attributes":{"ssid":ssid,"ips":ips,"frequency":frequency,"signal":signal}
                    });
                    result.push((
                        self.hass("sensor_WifiConfigurationCapability"),
                        state.to_string(),
                    ));
                }
                "CurrentStatisticsCapability" | "TotalStatisticsCapability" => {
                    for point in value.as_array().into_iter().flatten() {
                        if let Some(v) = point["value"].as_f64() {
                            add(&field(point, "type"), integer(v));
                        }
                    }
                }
                "ConsumableMonitoringCapability" => {
                    for item in value.as_array().into_iter().flatten() {
                        let key = consumable_key(item);
                        let Some(prop) = node.properties.iter().find(|p| p.name == key) else {
                            continue;
                        };
                        let Some(remaining) = item["remaining"]["value"].as_f64() else {
                            continue;
                        };
                        let seconds = if prop.unit.as_deref() == Some("%") {
                            remaining
                        } else {
                            remaining * 60.0
                        };
                        result.push((self.topic(&format!("{cap}/{key}")), integer(seconds)));
                        result.push((
                            self.hass(&format!("sensor_{cap}_{}", key.replace('-', "_"))),
                            remaining.to_string(),
                        ));
                    }
                    consumables = Some(value);
                }
                "SpeakerVolumeControlCapability" => {
                    if let Some(volume) = value["volume"].as_f64() {
                        add("value", integer(volume));
                    }
                }
                "CarpetSensorModeControlCapability" => add("mode", field(&value, "mode")),
                _ if value["enabled"].is_boolean() => add(
                    "enabled",
                    if value["enabled"] == true {
                        "ON"
                    } else {
                        "OFF"
                    }
                    .into(),
                ),
                _ => {}
            }
        }
        (result, consumables)
    }
}

fn no_error() -> String {
    json!({"severity":{"kind":"none","level":"none"},"subsystem":"none","message":""}).to_string()
}

pub(crate) fn segments(map: &Value) -> Value {
    if map.is_null() {
        return Value::Null;
    }
    let mut result = json!({});
    for layer in map["layers"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|l| l["type"] == "segment")
    {
        let meta = &layer["metaData"];
        let Some(id) = segment_id(&meta["segmentId"]) else {
            continue;
        };
        result[&id] = json!(meta["name"].as_str().unwrap_or(&id));
    }
    result
}

// Tokio waits for blocking jobs on exit. A dropped session can no longer
// publish its map, so stop at the next batch instead of finishing the image.
struct MapWriter<F> {
    encoder: ZlibEncoder<Vec<u8>>,
    cancelled: F,
}

impl<F: FnMut() -> bool> Write for MapWriter<F> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if (self.cancelled)() {
            return Err(io::ErrorKind::BrokenPipe.into());
        }
        self.encoder.write(bytes)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.encoder.flush()
    }
}

pub(crate) fn maps(map: &Value, cancelled: impl FnMut() -> bool) -> io::Result<(Vec<u8>, Vec<u8>)> {
    // Buffer the individual numbers and commas in the pixel arrays.
    let mut buffered = BufWriter::new(MapWriter {
        encoder: ZlibEncoder::new(Vec::new(), Compression::default()),
        cancelled,
    });
    serde_json::to_writer(&mut buffered, map)?;
    let data = buffered.into_inner()?.encoder.finish()?;
    const IMAGE: &[u8] =
        include_bytes!("../../../backend/lib/res/valetudo_home_assistant_mqtt_wrapper.png");
    const HEADER: &[u8] = b"ValetudoMap\0\0";
    let (image, end) = IMAGE.split_at(IMAGE.len() - 12);
    let mut png = Vec::with_capacity(IMAGE.len() + HEADER.len() + data.len() + 12);
    png.extend_from_slice(image);
    png.extend_from_slice(&((data.len() + HEADER.len()) as u32).to_be_bytes());
    let start = png.len();
    png.extend_from_slice(b"zTXt");
    png.extend_from_slice(HEADER);
    png.extend_from_slice(&data);
    png.extend_from_slice(&crc32fast::hash(&png[start..]).to_be_bytes());
    png.extend_from_slice(end);
    Ok((data, png))
}

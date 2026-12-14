//! Home Assistant discovery built from the exposed Homie properties.
use crate::topics::{Messages, Topics};
use serde_json::{Value, json};
use valetudo_robot::DynRobot;

impl Topics {
    pub fn discovery(&self, robot: &DynRobot) -> Messages {
        let identity = robot.0.identity();
        let device = json!({
            "manufacturer":"Valetudo",
            "model":format!("{} {}",identity["manufacturer"].as_str().unwrap_or_default(),identity["modelName"].as_str().unwrap_or_default()),
            "name":self.name,"identifiers":[self.id],"sw_version":env!("CARGO_PKG_VERSION"),
            "configuration_url":format!("http://{}",self.hostname)
        });
        let mut messages = Messages::new();
        let mut add = |kind: &str, name: &str, label: &str, mut data: Value| {
            // A failed property subscription stops its attached component
            // from configuring, but unrelated handles still configure.
            if data["command_topic"]
                .as_str()
                .is_some_and(|topic| self.denied.contains(topic))
            {
                return;
            }
            let unique = if kind == "vacuum" {
                format!("{}_vacuum", self.id)
            } else {
                format!("{}_{kind}_{name}", self.id)
            };
            let mut entity_id = format!("{kind}.valetudo_{}", self.id.to_lowercase());
            if kind != "vacuum" {
                entity_id.push('_');
                entity_id.push_str(&label.to_lowercase().replace(' ', "_"));
            }
            data["name"] = label.into();
            data["default_entity_id"] = entity_id.into();
            data["unique_id"] = unique.clone().into();
            data["availability_topic"] = self.topic("$state").into();
            data["payload_available"] = "ready".into();
            data["payload_not_available"] = "lost".into();
            data["device"] = device.clone();
            messages.push((
                format!("homeassistant/{kind}/{}/{unique}/config", self.id),
                data.to_string(),
            ));
        };
        for (name, label, icon, relative) in [
            (
                "MapSegments",
                "Map segments",
                "mdi:vector-selection",
                "MapData/segments",
            ),
            (
                "ValetudoEvents",
                "Events",
                "mdi:bell",
                "ValetudoEvents/valetudo_events",
            ),
        ] {
            add(
                "sensor",
                name,
                label,
                json!({"state_topic":self.hass(&format!("sensor_{name}")),"icon":icon,"json_attributes_topic":self.topic(relative),"json_attributes_template":"{{ value }}"}),
            );
        }
        add(
            "camera",
            "MapData",
            "Map data",
            json!({"topic":self.topic("MapData/map-data-hass")}),
        );
        let mut fan = Vec::new();
        for node in &self.nodes {
            let name = node.name.as_str();
            for prop in &node.properties {
                let key = prop.name.as_str();
                let topic = self.topic(&format!("{name}/{key}"));
                let command = format!("{topic}/set");
                let label = &prop.label;
                match (name, key) {
                    (_, "preset" | "mode" | "enabled") => {
                        let icon = match name {
                            "CarpetModeControlCapability" => "mdi:access-point",
                            "KeyLockCapability" => "mdi:lock",
                            "ObstacleAvoidanceControlCapability" => "mdi:cable-data",
                            "PetObstacleAvoidanceControlCapability" => "mdi:paw",
                            "FanSpeedControlCapability" => "mdi:fan",
                            "WaterUsageControlCapability" => "mdi:water-pump",
                            "OperationModeControlCapability" => "mdi:developer-board",
                            "CarpetSensorModeControlCapability" => "mdi:waves",
                            _ => continue,
                        };
                        let mut data = json!({"state_topic":topic,"value_template":"{{ value }}","command_topic":command,"icon":icon,"entity_category":"config"});
                        if key == "enabled" {
                            add("switch", name, label, data);
                        } else {
                            let values: Vec<_> = prop
                                .format
                                .as_deref()
                                .unwrap_or_default()
                                .split(',')
                                .filter(|s| !s.is_empty())
                                .collect();
                            if name == "FanSpeedControlCapability" {
                                fan = values.clone();
                            }
                            data["options"] = json!(values);
                            add("select", name, label, data);
                        }
                    }
                    ("ConsumableMonitoringCapability", _) if !prop.command => {
                        let suffix = format!("{name}_{}", key.replace('-', "_"));
                        let mut data = json!({"state_topic":self.hass(&format!("sensor_{suffix}")),"icon":"mdi:progress-wrench","entity_category":"diagnostic","state_class":"measurement"});
                        if prop.unit.as_deref() == Some("%") {
                            data["unit_of_measurement"] = "%".into();
                        } else {
                            data["unit_of_measurement"] = "min".into();
                            data["device_class"] = "duration".into();
                        }
                        add("sensor", &suffix, label, data);
                        add(
                            "button",
                            &format!("{suffix}_reset"),
                            &format!("Reset {label} Consumable"),
                            json!({"command_topic":format!("{topic}/reset/set"),"payload_press":"PERFORM","icon":"mdi:restore","entity_category":"diagnostic"}),
                        );
                    }
                    ("SpeakerVolumeControlCapability", _) => add(
                        "number",
                        name,
                        label,
                        json!({"state_topic":topic,"command_topic":command,"icon":"mdi:volume-source","entity_category":"config"}),
                    ),
                    ("LocateCapability", _) => add(
                        "button",
                        name,
                        "Play locate sound",
                        json!({"command_topic":command,"payload_press":"PERFORM","icon":"mdi:map-marker-question","enabled_by_default":false,"entity_category":"diagnostic"}),
                    ),
                    ("AutoEmptyDockManualTriggerCapability", _) => add(
                        "button",
                        name,
                        "Trigger Auto Empty Dock",
                        json!({"command_topic":command,"payload_press":"PERFORM","icon":"mdi:delete-restore"}),
                    ),
                    ("WifiConfigurationCapability", "signal") => {
                        let anchor = self.hass(&format!("sensor_{name}"));
                        add(
                            "sensor",
                            name,
                            &node.label,
                            json!({"state_topic":anchor,"value_template":"{{ value_json.state }}","unit_of_measurement":"dBm","icon":"mdi:wifi","json_attributes_topic":anchor,"json_attributes_template":"{{ value_json.attributes | to_json }}","entity_category":"diagnostic","device_class":"signal_strength","state_class":"measurement"}),
                        );
                    }
                    ("CurrentStatisticsCapability" | "TotalStatisticsCapability", _) => {
                        let mut data = json!({"state_topic":topic,"icon":"mdi:equalizer","entity_category":"diagnostic","state_class":if name.starts_with("Total"){"total_increasing"}else{"measurement"}});
                        if key != "count" {
                            data["unit_of_measurement"] = json!(prop.unit);
                            data["device_class"] =
                                if key == "time" { "duration" } else { "area" }.into();
                        }
                        add("sensor", &format!("{name}_{key}"), label, data);
                    }
                    ("AttachmentStateAttribute", _) => add(
                        "binary_sensor",
                        &format!("{key}_attachment"),
                        &format!("{label} Attachment"),
                        json!({"state_topic":topic,"payload_off":"false","payload_on":"true","entity_category":"diagnostic"}),
                    ),
                    ("DockComponentStateAttribute", _) => {
                        let icon = match key {
                            "water_tank_clean" => "mdi:water",
                            "water_tank_dirty" => "mdi:water-off",
                            "detergent" => "mdi:bottle-tonic",
                            _ => "mdi:delete",
                        };
                        add(
                            "sensor",
                            &format!("{key}_dock_component"),
                            &format!("{label} Dock Component"),
                            json!({"state_topic":topic,"icon":icon,"entity_category":"diagnostic"}),
                        );
                    }
                    ("StatusStateAttribute", "flag") => add(
                        "sensor",
                        "status_flag",
                        "Status Flag",
                        json!({"state_topic":topic,"icon":"mdi:flag","entity_category":"diagnostic"}),
                    ),
                    ("StatusStateAttribute", "error_description") => add(
                        "sensor",
                        "error",
                        "Error",
                        json!({"state_topic":topic,"icon":"mdi:alert","entity_category":"diagnostic","json_attributes_topic":self.topic("StatusStateAttribute/error")}),
                    ),
                    ("BatteryStateAttribute", "level") => add(
                        "sensor",
                        "battery_level",
                        label,
                        json!({"state_topic":topic,"icon":"mdi:battery","entity_category":"diagnostic","unit_of_measurement":"%","device_class":"battery","state_class":"measurement"}),
                    ),
                    ("DockStatusStateAttribute", _) => add(
                        "sensor",
                        "dock_status",
                        "Dock Status",
                        json!({"state_topic":topic,"icon":"mdi:home","entity_category":"diagnostic"}),
                    ),
                    _ => {}
                }
            }
        }
        let mut features = vec!["status", "start", "stop", "pause", "return_home"];
        let mut vacuum = json!({
            "state_topic":self.hass("vacuum/state"),"command_topic":self.hass("vacuum/command"),
            "payload_start":"START","payload_pause":"PAUSE","payload_return_to_base":"HOME","payload_stop":"STOP","payload_locate":"LOCATE"
        });
        if self.has("LocateCapability") {
            features.push("locate");
        }
        if self.has("FanSpeedControlCapability") {
            features.push("fan_speed");
            vacuum["fan_speed_list"] = json!(fan);
            vacuum["set_fan_speed_topic"] =
                self.topic("FanSpeedControlCapability/preset/set").into();
        }
        if self.has("MapSegmentationCapability") {
            vacuum["clean_segments_command_topic"] =
                self.topic("MapSegmentationCapability/clean/set").into();
            vacuum["clean_segments_command_template"] =
                r#"{"segment_ids": {{value | to_json}}, "customOrder": true}"#.into();
        }
        vacuum["supported_features"] = json!(features);
        add("vacuum", "", "Robot", vacuum);
        messages
    }
}

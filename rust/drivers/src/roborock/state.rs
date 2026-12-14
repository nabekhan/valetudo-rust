use super::*;

fn status(code: i64) -> Option<(&'static str, &'static str)> {
    Some(match code {
        1..=3 | 9 | 13 | 14 => ("idle", "none"),
        4 | 7 => ("manual_control", "none"),
        5 => ("cleaning", "none"),
        6 | 25 | 26 => ("returning", "none"),
        8 | 15 | 23 | 100 => ("docked", "none"),
        10 => ("paused", "none"),
        11 => ("cleaning", "spot"),
        12 | 101 => ("error", "none"),
        16 => ("moving", "target"),
        17 => ("cleaning", "zone"),
        18 => ("cleaning", "segment"),
        29 => ("moving", "mapping"),
        _ => return None,
    })
}
fn resumable(s: &str) -> bool {
    matches!(s, "paused" | "returning" | "docked")
}
impl Roborock {
    fn upsert(&mut self, attribute: Value) {
        if let Some(existing) = self
            .attributes
            .iter_mut()
            .find(|a| a["__class"] == attribute["__class"] && a["type"] == attribute["type"])
        {
            *existing = attribute;
        } else {
            self.attributes.push(attribute)
        }
    }
    fn attribute(&self, class: &str) -> &Value {
        self.attributes
            .iter()
            .find(|a| a["__class"] == class)
            .unwrap_or(&Value::Null)
    }
    pub fn status(&self) -> &Value {
        self.attribute("StatusStateAttribute")
    }
    fn update_status(&mut self, value: &str, flag: &str, data: &Value) {
        let old = self.status();
        let mut attr =
            json!({"__class":"StatusStateAttribute","metaData":{},"value":value,"flag":flag});
        if resumable(value) && numeric_code(&data["in_cleaning"]) != Some(0) {
            attr["flag"] = json!("resumable");
            match data.get("in_cleaning") {
                None if old["value"].as_str().is_some_and(resumable) => {
                    attr["flag"] = old["flag"].clone();
                    attr["metaData"] = old["metaData"].clone();
                }
                Some(n) if numeric_code(n) == Some(2) => attr["metaData"]["zoned"] = json!(true),
                Some(n) if numeric_code(n) == Some(3) => {
                    attr["metaData"]["segment_cleaning"] = json!(true)
                }
                _ => {}
            }
        } else if value == "error" {
            attr["error"] = robot_error(data.get("error_code"));
            if old["value"] != "error" {
                self.updates
                    .push(Update::ErrorState(js_string(attr["error"].get("message"))));
            }
        }
        self.upsert(attr);
        if self.active() {
            self.schedule_map();
        }
    }
    fn preset(&mut self, cap: &str, kind: &str, n: &Value) -> Result<()> {
        let value = numeric_code(n).map(Value::from);
        let n = value.as_ref().unwrap_or(n);
        let name = self
            .capability(cap)
            .and_then(|c| c.preset_name(n))
            .unwrap_or("custom");
        let mut a = json!({"__class":"PresetSelectionStateAttribute","metaData":{},"type":kind,"value":name});
        if name == "custom" {
            if !miio::truthy(n) {
                return Err(Error::Invalid("Missing custom value for CUSTOM preset"));
            }
            a["customValue"] = n.clone();
        }
        self.upsert(a);
        Ok(())
    }
    pub fn active(&self) -> bool {
        matches!(
            self.status()["value"].as_str(),
            Some("cleaning" | "returning" | "manual_control" | "moving")
        )
    }
    pub async fn poll_state(&mut self) -> Result<()> {
        let result = self.call("get_status", json!({})).await?;
        if !miio::truthy(&result) {
            return Ok(());
        }
        self.apply(first(&result)?)
    }
    /// Apply a partial props/event.status object or an already decoded Gen4 delta.
    pub fn apply(&mut self, data: &Value) -> Result<()> {
        if !data.is_object() {
            return Err(Error::Invalid("Expected status object"));
        }
        let code = data.get("state").and_then(|v| {
            numeric_code(v).or_else(|| {
                let key = v.as_str()?;
                let n = key.parse::<i64>().ok()?;
                (n.to_string() == key).then_some(n)
            })
        });
        if self.ultra && data.get("state").is_some() {
            let value = if matches!(numeric_code(&data["state"]), Some(23 | 25 | 26)) {
                "cleaning"
            } else {
                "idle"
            };
            self.upsert(json!({"__class":"DockStatusStateAttribute","metaData":{},"value":value}));
        }
        let new_status = code.and_then(status);
        if let Some((value, flag)) = new_status {
            self.update_status(value, flag, data);
        }
        if let Some(level) = data.get("battery") {
            let level = if level.is_null() {
                json!(0)
            } else {
                level.clone()
            };
            let flag = match new_status {
                Some(("docked", _)) if numeric_code(&level) == Some(100) => "charged",
                Some(("docked", _)) => "charging",
                Some(_) => "discharging",
                None => self.attribute("BatteryStateAttribute")["flag"]
                    .as_str()
                    .unwrap_or("none"),
            };
            self.upsert(
                json!({"__class":"BatteryStateAttribute","metaData":{},"level":level,"flag":flag}),
            );
        }
        if let Some(v) = data.get("clean_area") {
            self.current_area = Some(json!(
                integer(v).map(|n| (n.saturating_add(50)).div_euclid(100))
            ))
        }
        if let Some(v) = data.get("clean_time") {
            self.current_time = Some(json!(integer(v)))
        }
        if let Some(n) = data.get("lab_status")
            && self.capability("PersistentMapControlCapability").is_some()
        {
            let n = integer(n).unwrap_or_default();
            self.lab_status = Some(LabStatus {
                persistent: n & 1 != 0,
                multi: n & 2 != 0,
            });
        }
        for (key, kind) in [
            ("water_box_status", "watertank"),
            ("water_box_carriage_status", "mop"),
        ] {
            if let Some(n) = data.get(key)
                && let Some(attr) = self
                    .attributes
                    .iter_mut()
                    .find(|a| a["__class"] == "AttachmentStateAttribute" && a["type"] == kind)
            {
                attr["attached"] = json!(numeric_code(n) == Some(1))
            }
        }
        if let Some(n) = data.get("fan_power") {
            self.preset("FanSpeedControlCapability", "fan_speed", n)?
        }
        if let Some(n) = data.get("water_box_mode") {
            self.preset("WaterUsageControlCapability", "water_grade", n)?
        }
        if let Some(n) = data.get("map_status") {
            let n = integer(n).unwrap_or_default() as i32;
            self.map_status = Some(MapStatus {
                present: n & 1 != 0,
                segments: n & 2 != 0,
                slot: n >> 2,
            });
        }
        self.updates.push(Update::Attributes);
        Ok(())
    }
}

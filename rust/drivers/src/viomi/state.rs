use super::*;

// The firmware really does spell battery this way.
const PROPERTIES: [&str; 14] = [
    "run_state",
    "mode",
    "err_state",
    "battary_life",
    "box_type",
    "mop_type",
    "s_time",
    "s_area",
    "suction_grade",
    "water_grade",
    "remember_map",
    "has_map",
    "is_mop",
    "has_newmap",
];

fn code(v: &Value) -> Option<i64> {
    v.as_i64().or_else(|| {
        let key = v.as_str()?;
        let n = key.parse::<i64>().ok()?;
        (n.to_string() == key).then_some(n)
    })
}
fn run_state(v: &Value) -> Option<&'static str> {
    Some(match code(v)? {
        0 | 1 => "idle",
        2 => "paused",
        3 | 6 | 7 => "cleaning",
        4 => "returning",
        5 => "docked",
        _ => return None,
    })
}
fn error_message(code: i64) -> Option<&'static str> {
    Some(match code {
        500 => "Lidar sensor timeout - ensure laser is not blocked",
        501 => "Wheels suspended - place the vacuum on a flat surface",
        502 => "Low battery",
        503 | 528 => "Dust bin or 2-in-1 dust bin is not installed",
        507 => "Unable to find current robot location",
        508 => "Uneven ground - place the vacuum on a flat surface or perform sensor calibration",
        509 => "Cliff sensor error - wipe sensors clean with a cloth",
        510 => "Collision sensor error - remove foreign objects from sensors",
        511 | 512 => "Could not return to dock",
        513 => "Could not navigate to location - remove any obstacles",
        514 => "Vacuum is stuck - remove any obstacles",
        515 => "Charging error - clean the charging contacts on the back",
        516 => "Vacuum temperature error - wait for the vacuum to cool down",
        521 => "Water tank is not installed",
        522 => "Mop is not installed",
        525 => "Insufficient water in tank",
        529 => "Mop and water tank are not installed",
        530 => "Mop and 2-in-1 dust-bin + water tank are not installed",
        531 => "2-in-1 dust bin + water tank not installed",
        537 => "Not cleaning because of do-not-disturb settings",
        _ => return None,
    })
}

// s_area and s_time use parseInt, including on decimal strings with suffixes.
fn statistic(value: &Value, scale: i64) -> Value {
    json!(miio::integer(value).and_then(|v| v.checked_mul(scale)))
}

impl Viomi {
    pub async fn poll_state(&mut self) -> Result<()> {
        let response = self.send("get_prop", json!(PROPERTIES)).await?;
        if !miio::truthy(&response) {
            return Ok(());
        }
        let values = array(&response)?;
        let data = Value::Object(
            PROPERTIES
                .into_iter()
                .map(str::to_owned)
                .zip(values.iter().cloned())
                .collect(),
        );
        self.apply(&data)
    }
    fn upsert(&mut self, new: Value) {
        if let Some(old) = self
            .attributes
            .iter_mut()
            .find(|a| a["__class"] == new["__class"] && a["type"] == new["type"])
        {
            *old = new;
        } else {
            self.attributes.push(new);
        }
    }
    pub(super) fn status(&self) -> Option<&str> {
        self.attributes
            .iter()
            .find(|a| a["__class"] == "StatusStateAttribute")?["value"]
            .as_str()
    }
    pub(super) fn active(&self) -> bool {
        matches!(
            self.status(),
            Some("returning" | "cleaning" | "manual_control")
        )
    }
    fn update_status(&mut self, data: &Value) -> Option<&'static str> {
        let run = run_state(&data["run_state"]);
        let code = code(&data["err_state"]);
        let message = code.and_then(error_message);
        // These advisory codes enter the status branch without overriding run_state.
        if run.is_none() && message.is_none() && !matches!(code, Some(527 | 2101..=2105)) {
            return None;
        }
        self.outline = data["mode"] == 2;
        let value = if message.is_some() {
            "error"
        } else if data["mode"] == 5
            || (data.get("mode").is_none() && self.status() == Some("manual_control"))
        {
            "manual_control"
        } else {
            run?
        };
        if value == "returning" {
            self.last = None;
        }
        let flag = match (value, &self.last) {
            ("cleaning" | "paused", Some(Operation::Zone)) => "zone",
            ("cleaning" | "paused", Some(Operation::Rooms(ids))) if !ids.is_empty() => "segment",
            _ => "none",
        };
        let mut attr =
            json!({"__class":"StatusStateAttribute","metaData":{},"value":value,"flag":flag});
        if let Some(msg) = message {
            attr["error"] = json!({
                "__class":"ValetudoRobotError","metaData":{},
                "severity":{"kind":"unknown","level":"unknown"},
                "subsystem":"unknown","message":msg,"vendorErrorCode":data["err_state"]
            });
            if self.status() != Some("error") {
                self.updates.push(Update::ErrorState(msg.into()));
            }
        }
        self.upsert(attr);
        if self.active() {
            self.schedule_map();
        }
        Some(value)
    }
    fn preset(&mut self, key: &str, kind: &str, value: &Value) -> Result<()> {
        let mut attr = json!({"__class":"PresetSelectionStateAttribute","metaData":{},"type":kind});
        let name = match self.presets.table(key) {
            Some(table) => table
                .iter()
                .find_map(|(name, wire)| (wire == value).then_some(name.as_str())),
            None => self.capability(key).and_then(|cap| cap.preset_name(value)),
        };
        if let Some(name) = name {
            attr["value"] = json!(name);
            if name == "custom" {
                if !miio::truthy(value) {
                    return Err(Error::Invalid("Missing custom value for CUSTOM preset"));
                }
                attr["customValue"] = value.clone();
            }
        }
        self.upsert(attr);
        Ok(())
    }
    fn attachment(&mut self, kind: &str, attached: bool) {
        self.upsert(json!({"__class":"AttachmentStateAttribute","metaData":{},"type":kind,"attached":attached}));
    }
    /// Merge either a named partial property push or a complete poll.
    pub fn apply(&mut self, data: &Value) -> Result<()> {
        if !data.is_object() {
            return Err(Error::Invalid("Expected Viomi properties"));
        }
        let status = self.update_status(data);
        if let Some(raw) = data.get("battary_life") {
            let level = if raw.is_null() { json!(0) } else { raw.clone() };
            let flag = match status {
                Some("docked") if level == 100 => "charged",
                Some("docked") => "charging",
                Some(_) => "discharging",
                None => self
                    .attributes
                    .iter()
                    .find(|a| a["__class"] == "BatteryStateAttribute")
                    .and_then(|a| a["flag"].as_str())
                    .unwrap_or("none"),
            };
            self.upsert(
                json!({"__class":"BatteryStateAttribute","metaData":{},"flag":flag,"level":level}),
            );
        }
        if let Some(v) = data.get("suction_grade") {
            self.preset("FanSpeedControlCapability", "fan_speed", v)?;
        }
        if let Some(v) = data.get("water_grade") {
            self.preset("WaterUsageControlCapability", "water_grade", v)?;
        }
        if let Some(v) = data.get("s_time") {
            self.statistics[0] = Some(statistic(v, 60));
        }
        if let Some(v) = data.get("s_area") {
            self.statistics[1] = Some(statistic(v, 10000));
        }
        if let Some(n @ 0..=3) = data["box_type"].as_u64() {
            self.attachment("dustbin", n & 1 != 0);
            self.attachment("watertank", n & 2 != 0);
        }
        if let Some(v) = data.get("is_mop") {
            self.preset("OperationModeControlCapability", "operation_mode", v)?;
        }
        if let Some(v) = data.get("mop_type") {
            self.attachment("mop", miio::truthy(v));
        }
        if let Some(v) = data.get("remember_map") {
            self.persistent = Some(v == 1);
        }
        self.updates.push(Update::Attributes);
        Ok(())
    }
}

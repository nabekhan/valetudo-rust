use super::*;
use std::sync::LazyLock;

// Status maps are JS objects indexed by property name. A firmware
// string "5" addresses the same property as 5, while "05" does not.
fn status_key(value: &Value) -> Option<u64> {
    if let Some(s) = value.as_str() {
        let n = s.parse::<u64>().ok()?;
        return (n.to_string() == s).then_some(n);
    }
    value.as_u64()
}

fn status(legacy: bool, id: u64) -> Option<(&'static str, &'static str)> {
    Some(match (legacy, id) {
        (true, 1 | 17 | 22) | (false, 1 | 14) => ("returning", "none"),
        (true, 2) | (false, 5) => ("cleaning", "none"),
        (true, 3 | 5 | 9 | 112) | (false, 7 | 10 | 23) => ("idle", "none"),
        (true, 4 | 6 | 7 | 12 | 13 | 15 | 16 | 18) | (false, 2..=4 | 8 | 13 | 16 | 18) => {
            ("docked", "none")
        }
        (true, 8 | 10) => ("paused", "none"),
        (true, 24) | (false, 6 | 15 | 20 | 21) => ("paused", "resumable"),
        (true, 11) | (false, 9) => ("error", "none"),
        (true, 14) | (false, 11 | 19 | 22) => ("moving", "none"),
        (true, 23) | (false, 12) => ("moving", "mapping"),
        (false, 17) => ("manual_control", "none"),
        _ => return None,
    })
}
fn dock(id: u64) -> &'static str {
    match id {
        0 | 1 | 7 | 8 | 12 | 80..=89 => "idle",
        2 | 3 | 9 | 11 | 13 => "cleaning",
        4 | 5 => "drying",
        10 => "emptying",
        48..=53 => "pause",
        _ => "error",
    }
}
impl Midea {
    fn upsert(&mut self, attr: Value) {
        if let Some(a) = self
            .attributes
            .iter_mut()
            .find(|a| a["__class"] == attr["__class"] && a["type"] == attr["type"])
        {
            *a = attr
        } else {
            self.attributes.push(attr)
        }
    }
    fn preset(&mut self, cap: &str, kind: &str, raw: &Value) {
        if let Some(name) = self.capability(cap).and_then(|c| c.preset_name(raw)) {
            self.upsert(json!({"__class":"PresetSelectionStateAttribute","metaData":{"rawValue":raw},"type":kind,"value":name}));
        }
    }
    pub(super) fn raw(&self, kind: &str, default: u8) -> u8 {
        self.attributes
            .iter()
            .find(|a| a["type"] == kind)
            .and_then(|a| byte(&a["metaData"]["rawValue"]).ok())
            .unwrap_or(default)
    }
    pub fn status(&self) -> Option<&str> {
        self.attributes
            .iter()
            .find(|a| a["__class"] == "StatusStateAttribute")?["value"]
            .as_str()
    }
    pub(super) fn active(&self) -> bool {
        matches!(
            self.status(),
            Some("returning" | "moving" | "manual_control" | "cleaning")
        )
    }
    fn error(&self, t: Option<&Value>, d: Option<&Value>) -> Value {
        static ERRORS: LazyLock<Value> = LazyLock::new(|| {
            serde_json::from_str(include_str!("errors.json")).expect("bundled Midea errors")
        });
        let part = |v: Option<&Value>| match v {
            None => "undefined".to_owned(),
            Some(Value::Null) => "null".to_owned(),
            Some(v) => text(v),
        };
        let code = format!("{}-{}", part(t), part(d));
        let family = if self.legacy { "legacy" } else { "modern" };
        // Error lookup uses strict numeric comparisons in the JS switch.
        if t.is_some_and(Value::is_number)
            && d.is_some_and(Value::is_number)
            && let Some(error) = ERRORS[family].get(&code)
        {
            return error.clone();
        }
        json!({
            "__class": "ValetudoRobotError", "metaData": {},
            "severity": {"kind": "unknown", "level": "unknown"},
            "subsystem": "unknown",
            "message": format!("Unknown error {code}"),
            "vendorErrorCode": code
        })
    }

    fn update_status(&mut self) {
        let e = &self.ephemeral;
        let Some((mut value, mut flag)) =
            status_key(&e["work_status"]).and_then(|id| status(self.legacy, id))
        else {
            return;
        };
        let error = if value == "error" {
            Some(self.error(e.get("error_type"), e.get("error_desc")))
        } else if e["station_error_code"].as_u64().unwrap_or(0) > 0 {
            value = "error";
            Some(self.error(Some(&json!(3)), e.get("station_error_code")))
        } else {
            None
        };
        if flag == "none"
            && e["job_state"].as_u64().unwrap_or(0) > 0
            && matches!(value, "idle" | "docked" | "paused" | "error")
        {
            flag = "resumable"
        }
        let mut attr =
            json!({"__class":"StatusStateAttribute","metaData":{},"value":value,"flag":flag});
        if let Some(error) = error {
            if self.status() != Some("error") {
                self.updates
                    .push(Update::ErrorState(text(&error["message"])))
            }
            attr["error"] = error;
        }
        self.upsert(attr);
        self.parser.docked = value == "docked";
        if self.active() {
            self.schedule_map()
        }
    }
    fn dock_status(&mut self, value: &str) {
        self.upsert(json!({"__class":"DockStatusStateAttribute","metaData":{},"value":value}));
    }
    /// Merge partial status DTOs. A separate error event is informational only.
    pub fn apply(&mut self, data: &Value) {
        if self.legacy {
            if let Some(raw) = data.get("elevator_switch") {
                let mut attr = json!({"__class":"PresetSelectionStateAttribute","metaData":{"rawValue":raw},"type":"operation_mode"});
                if let Some(name) = self
                    .capability("OperationModeControlCapability")
                    .and_then(|c| c.preset_name(raw))
                {
                    attr["value"] = json!(name);
                }
                self.upsert(attr);
            }
            if let Some(id) = data.get("work_status") {
                self.dock_status(if *id == 16 { "emptying" } else { "idle" })
            }
        }
        if let Some(level) = data.get("battery_percent") {
            self.upsert(json!({"__class":"BatteryStateAttribute","metaData":{},"level":level,"flag":"none"}));
        }
        let mut dirty = false;
        for k in [
            "work_status",
            "error_type",
            "error_desc",
            "job_state",
            "station_error_code",
        ] {
            if let Some(v) = data.get(k) {
                dirty = true;
                self.ephemeral[k] = v.clone()
            }
        }
        if self.legacy && data["work_status"] == 12 && data["battery_percent"] != 100 {
            self.ephemeral["work_status"] = json!(112)
        }
        if !self.legacy
            && let Some(raw) = data.get("station_error_code")
        {
            let code = raw.as_u64().unwrap_or(0);
            for (kind, value) in [
                (
                    "water_tank_clean",
                    match code {
                        106 => "empty",
                        105 => "missing",
                        _ => "ok",
                    },
                ),
                ("water_tank_dirty", if code == 152 { "full" } else { "ok" }),
                (
                    "dustbag",
                    match code {
                        129 | 128 | 12 | 11 => "missing",
                        121 | 13 => "full",
                        _ => "ok",
                    },
                ),
            ] {
                self.upsert(json!({"__class":"DockComponentStateAttribute","metaData":{},"type":kind,"value":value}))
            }
        }
        self.preset("FanSpeedControlCapability", "fan_speed", &data["fan_level"]);
        if !self.legacy {
            self.preset(
                "OperationModeControlCapability",
                "operation_mode",
                &data["mopMode"],
            )
        }
        self.preset(
            "WaterUsageControlCapability",
            "water_grade",
            &data["water_level"],
        );
        if !self.legacy
            && let Ok(raw) = byte(&data["water_level"])
            && raw > 100
            && let Some(cap) = self.capability("WaterUsageControlCapability")
            && let Some(nearest) = cap
                .presets
                .iter()
                .filter_map(|p| byte(cap.preset_value(p)?).ok())
                .min_by_key(|v| v.abs_diff(raw))
            && nearest != raw
        {
            let _ = self
                .client
                .background(&Packet::vacuum(2, &payload(0x51, &[nearest])));
        }
        for (i, (key, scale)) in [("work_time", 60), ("work_area", 10000)]
            .into_iter()
            .enumerate()
        {
            if let Some(v) = data[key].as_u64() {
                self.statistics[i] = v.checked_mul(scale)
            }
        }
        if !self.legacy
            && let Some(id) = data.get("station_work_status")
        {
            self.dock_status(status_key(id).map_or("error", dock))
        }
        if let Some(attached) = data.get("has_mop") {
            self.upsert(json!({"__class":"AttachmentStateAttribute","metaData":{},"type":"mop","attached":attached}))
        }
        if dirty {
            self.update_status()
        }
        self.updates.push(Update::Attributes)
    }
}

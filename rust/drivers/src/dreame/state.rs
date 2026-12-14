use super::*;

#[derive(Default)]
pub(super) struct Transient {
    mode: i64,
    task: Option<i64>,
    charging: bool,
    error: String,
    mop: i64,
    emptying: bool,
}

enum Preset {
    Fan,
    Water,
    PackedWater,
    Operation,
}

/// Resolve the firmware's string error code into a ValetudoRobotError.
pub fn robot_error(code: &str) -> Value {
    static ERRORS: LazyLock<HashMap<String, [String; 4]>> = LazyLock::new(|| {
        serde_json::from_str(include_str!("errors.json")).expect("Dreame error table")
    });
    let (kind, level, subsystem, message) =
        if let Some([kind, level, subsystem, message]) = ERRORS.get(code) {
            (
                kind.as_str(),
                level.as_str(),
                subsystem.as_str(),
                message.clone(),
            )
        } else {
            (
                "unknown",
                "unknown",
                "unknown",
                format!("Unknown error {code}"),
            )
        };
    json!({
        "__class":"ValetudoRobotError",
        "metaData":{},
        "vendorErrorCode":code,
        "severity":{"kind":kind,"level":level},
        "subsystem":subsystem,
        "message":message
    })
}
impl Dreame {
    pub fn status(&self) -> &Value {
        self.attributes
            .iter()
            .find(|v| v["__class"] == "StatusStateAttribute")
            .unwrap_or(&Value::Null)
    }
    pub fn active(&self) -> bool {
        matches!(
            self.status()["value"].as_str(),
            Some("cleaning" | "returning" | "manual_control" | "moving")
        )
    }
    pub(super) fn attr(&self, kind: &str) -> &Value {
        self.attributes
            .iter()
            .find(|v| v["type"] == kind)
            .unwrap_or(&Value::Null)
    }
    fn upsert(&mut self, a: Value) {
        if let Some(old) = self
            .attributes
            .iter_mut()
            .find(|o| o["__class"] == a["__class"] && o["type"] == a["type"])
        {
            if a["type"] == "mop" && a["attached"] == false {
                self.updates
                    .push(Update::Processed("mop_attachment_reminder".into()))
            }
            *old = a;
        } else {
            self.attributes.push(a)
        }
    }
    fn preset(&mut self, preset: Preset, raw: &Value) {
        let (kind, name) = match preset {
            Preset::Fan => (
                "fan_speed",
                self.capability("FanSpeedControlCapability")
                    .and_then(|c| c.preset_name(raw)),
            ),
            Preset::Operation => (
                "operation_mode",
                self.device.modes.get(&(num(raw) & 255)).map(String::as_str),
            ),
            Preset::Water => (
                "water_grade",
                raw.as_i64()
                    .and_then(|n| self.device.water.get(&n))
                    .map(String::as_str),
            ),
            Preset::PackedWater => (
                "water_grade",
                self.device
                    .water
                    .get(&((num(raw) >> 16) & 255))
                    .map(String::as_str),
            ),
        };
        let mut attr = json!({"__class":"PresetSelectionStateAttribute","type":kind,"metaData":{}});
        if !matches!(preset, Preset::Operation) {
            attr["metaData"]["rawValue"] = raw.clone()
        }
        if let Some(name) = name {
            attr["value"] = json!(name)
        }
        self.upsert(attr)
    }
    pub(super) fn packed_water(&self) -> bool {
        self.capability("WaterUsageControlCapability")
            .is_some_and(|c| c.driver == "DreameMopDockWaterUsageControlCapability")
    }
    fn update_status(&mut self) {
        let (mut value, mut flag) = match self.state.mode {
            1 => ("paused", "none"),
            2 | 5 => ("cleaning", "none"),
            3 => ("returning", "none"),
            4 | 18 => ("cleaning", "segment"),
            6 => ("docked", "none"),
            13 => ("manual_control", "none"),
            19 => ("cleaning", "zone"),
            20 => ("cleaning", "spot"),
            21 => ("moving", "mapping"),
            23 => ("moving", "target"),
            _ => ("idle", "none"),
        };
        if !self.first && self.state.error.contains(',') {
            self.state.error = self
                .state
                .error
                .split(',')
                .find(|s| !matches!(*s, "68" | "114" | "122"))
                .unwrap_or_default()
                .into();
        }
        let mut attr = json!({"__class":"StatusStateAttribute","metaData":{}});
        match self.state.error.as_str() {
            "" | "0" => {
                if self.state.charging && (self.first || value == "idle") {
                    value = "docked";
                    flag = "none"
                }
                let task = self.state.task.unwrap_or_default();
                if (self.first && value == "docked" && self.state.task == Some(0))
                    || (!self.first
                        && task != 0
                        && matches!(value, "docked" | "returning" | "paused" | "idle"))
                {
                    flag = "resumable"
                }
            }
            "68" | "114" | "122" if !self.first => {
                if self.state.error == "68"
                    && self
                        .capability("MopDockDryManualTriggerCapability")
                        .is_none()
                {
                    self.updates.push(Update::MopAttachmentReminder)
                }
                value = "docked";
                flag = "none"
            }
            code => {
                value = "error";
                flag = "none";
                let error = robot_error(code);
                if self.status()["value"] != "error" {
                    self.updates
                        .push(Update::ErrorState(text(&error["message"])))
                }
                attr["error"] = error;
            }
        }
        attr["value"] = json!(value);
        attr["flag"] = json!(flag);
        self.upsert(attr);
        if self.active() {
            self.schedule_map()
        }
    }
    fn attachments(&mut self, n: i64) {
        for (kind, bit) in [("watertank", 1), ("mop", 2)] {
            if self.attr(kind).is_null() {
                continue;
            }
            let attached = if self.first {
                n == 1
            } else if self.device.detail {
                n & bit != 0
            } else {
                n != 0
            };
            self.upsert(json!({"__class":"AttachmentStateAttribute","metaData":{},"type":kind,"attached":attached}))
        }
    }
    fn component(&mut self, p: i64, n: i64) {
        let kind = match p {
            1 => "water_tank_clean",
            2 => "water_tank_dirty",
            3 => "dustbag",
            4 => "detergent",
            _ => return,
        };
        if self.attr(kind).is_null() {
            return;
        }
        let value = match (p, n) {
            (_, 0) | (1, 3) => "ok",
            (2, 1) | (3, 2) => "full",
            (_, 1) => "missing",
            (1 | 4, 2) => "empty",
            _ => "unknown",
        };
        self.upsert(json!({"__class":"DockComponentStateAttribute","type":kind,"metaData":{},"value":value}))
    }
    async fn tunables(&mut self, v: &Value) {
        let settings = misc(v);
        for key in ["SmartHost", "FluctuationConfirmResult"] {
            if num(&settings[key]) <= 0 {
                continue;
            }
            if key == "FluctuationConfirmResult" {
                let result = &settings["FluctuationTestResult"];
                let msg = match num(result) {
                    1 => "Tank replacements not installed",
                    2 => "External control box not installed",
                    3 => "Freshwater input abnormal. Check anything affecting water pressure",
                    4 => "Wastewater output abnormal. Check the pump",
                    5 => "Wastewater output abnormal. Check the filter",
                    6 => "",
                    7 => "Pump failure",
                    _ => &format!(
                        "Unknown error {}",
                        settings
                            .get("FluctuationTestResult")
                            .map(text)
                            .unwrap_or_else(|| "undefined".into())
                    ),
                };
                if !msg.is_empty() {
                    self.updates
                        .push(Update::ErrorState(format!("Water Hookup Error. {msg}")))
                }
            }
            // The original treats both corrective writes as best effort.
            self.notify_property(4, 50, json!(json!({"k":key,"v":0}).to_string()))
                .await;
        }
    }
    pub async fn poll_state(&mut self) -> Result<()> {
        let rows = self.read_properties(&self.device.poll).await?;
        self.apply(&Value::Array(rows)).await
    }
    /// Reduce a poll result or a partial properties_changed batch.
    pub async fn apply(&mut self, data: &Value) -> Result<()> {
        let Some(rows) = data.as_array() else {
            return Ok(());
        };
        if self.packed_water() {
            for row in rows.iter().filter(|r| r["siid"] == 4 && r["piid"] == 23) {
                self.preset(Preset::PackedWater, &row["value"])
            }
        }
        let (mut status, mut dock) = (false, false);
        for row in rows {
            let v = &row["value"];
            let n = num(v);
            let pair = (num(&row["siid"]), num(&row["piid"]));
            // Normalize only overlapping 1C services, keeping its charging and attachment semantics.
            let pair = if self.first {
                match pair {
                    (22, _) => (4, 18),
                    (18, 1) => (4, 1),
                    (18, 18) => (4, 7),
                    (18, 6) => (4, 4),
                    (18, 20) => (4, 5),
                    (18, 9) => (4, 6),
                    (2, p) => (3, p),
                    _ => continue,
                }
            } else {
                pair
            };
            match pair {
                (4, 1) => {
                    self.state.mode = n;
                    status = true
                }
                (4, 7) => {
                    self.state.task = Some(n);
                    status = true
                }
                (4, 18) => {
                    self.state.error = if v.is_null() { String::new() } else { text(v) };
                    status = true
                }
                (4, 4) => self.preset(Preset::Fan, v),
                (4, 5) if !self.device.filter_water => self.preset(Preset::Water, v),
                (28, 1) => self.preset(Preset::Water, v),
                (4, 6) => self.attachments(n),
                (4, 23) => self.preset(Preset::Operation, v),
                (4, 25) => {
                    self.state.mop = n;
                    dock = true
                }
                (15, 5) => {
                    self.state.emptying = n == 1;
                    dock = true
                }
                (4, 50) => self.tunables(v).await,
                (3, 1) => {
                    let battery = json!({
                        "__class":"BatteryStateAttribute",
                        "metaData":{},
                        "level":v,
                        "flag":"none"
                    });
                    self.upsert(battery)
                }
                (3, 2) => {
                    self.state.charging = n == 1 || (self.first && n == 4);
                    status = true
                }
                (27, p) => self.component(p, n),
                _ => {}
            }
        }
        if status {
            let manual = self.status()["value"] == "manual_control";
            self.update_status();
            if manual && !self.first && self.status()["value"] != "manual_control" {
                self.manual = false;
                self.keep_alive = None;
                self.client
                    .notify("action", self.action_params(4, 2, json!([])))
                    .await;
            }
        }
        if dock {
            let value = if self.state.emptying {
                "emptying"
            } else {
                match self.state.mop {
                    1 | 3 | 5 | 6 => "cleaning",
                    2 => "drying",
                    4 => "pause",
                    _ => "idle",
                }
            };
            self.upsert(json!({"__class":"DockStatusStateAttribute","metaData":{},"value":value}))
        }
        self.updates.push(Update::Attributes);
        Ok(())
    }
}

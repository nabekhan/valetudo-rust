use crate::{
    ValetudoRobot,
    dispatch::{access_error, action_name, present, wifi_error},
    map::Map,
    registry::{self, DeviceInfo, ModelProfile},
};
use serde_json::{Value, json};
use std::sync::LazyLock;
use std::{
    collections::{BTreeMap, HashMap},
    time::{Duration, Instant},
};

static PROFILE: LazyLock<&ModelProfile> = LazyLock::new(|| {
    registry::resolve("MockValetudoRobot", false, &DeviceInfo::default())
        .expect("bundled registry must include MockValetudoRobot")
});
static CAPABILITIES: LazyLock<Vec<&str>> = LazyLock::new(|| {
    PROFILE
        .capabilities(false)
        .map(|c| c.name.as_str())
        .collect()
});

const CONSUMABLES: [(&str, &str, u8); 5] = [
    ("brush", "main", 60),
    ("brush", "side_right", 30),
    ("filter", "main", 10),
    ("cleaning", "sensor", 5),
    ("mop", "main", 1),
];

#[derive(Debug)]
struct Preset {
    capability: &'static str,
    kind: &'static str,
    selected: &'static str,
}

#[derive(Debug)]
enum Timer {
    Dock,
    Reconnect,
    VoiceProgress,
    Install,
    Installed(Option<Value>),
}

#[derive(Debug)]
pub struct MockValetudoRobot {
    embedded: bool,
    map: Map,
    random: fn() -> f64,
    status: &'static str,
    dock: &'static str,
    battery: u8,
    remaining: [u8; 5],
    start: Instant,
    ticks: u64,
    timers: BTreeMap<Instant, Vec<Timer>>,
    toggles: HashMap<&'static str, bool>,
    presets: [Preset; 3],
    dnd: Value,
    volume: Value,
    interval: Value,
    mode: Value,
    ssid: Option<Value>,
    connected: bool,
    language: Option<Value>,
    operation: &'static str,
    progress: Option<u64>,
}

impl Default for MockValetudoRobot {
    fn default() -> Self {
        Self {
            embedded: false,
            map: Map::default(),
            random: fastrand::f64,
            status: "docked",
            dock: "idle",
            battery: 100,
            remaining: CONSUMABLES.map(|c| c.2),
            start: Instant::now(),
            ticks: 0,
            timers: BTreeMap::new(),
            toggles: HashMap::from([
                ("CarpetModeControlCapability", false),
                ("KeyLockCapability", false),
                ("ObstacleAvoidanceControlCapability", true),
                ("PersistentMapControlCapability", true),
                ("PetObstacleAvoidanceControlCapability", true),
                ("CollisionAvoidantNavigationControlCapability", true),
                ("ManualControlCapability", false),
            ]),
            presets: [
                Preset {
                    capability: "FanSpeedControlCapability",
                    kind: "fan_speed",
                    selected: "medium",
                },
                Preset {
                    capability: "WaterUsageControlCapability",
                    kind: "water_grade",
                    selected: "medium",
                },
                Preset {
                    capability: "OperationModeControlCapability",
                    kind: "operation_mode",
                    selected: "vacuum",
                },
            ],
            dnd: json!({"__class":"ValetudoDNDConfiguration","metaData":{},"enabled":true,"start":{"hour":22,"minute":0},"end":{"hour":8,"minute":0}}),
            volume: json!(80),
            interval: json!("normal"),
            mode: json!("lift"),
            ssid: Some(json!("Valetudo Wi-Fi")),
            connected: true,
            language: Some(json!("EN")),
            operation: "idle",
            progress: None,
        }
    }
}

impl ValetudoRobot for MockValetudoRobot {
    fn capability_profile(&self, name: &str) -> Option<&'static registry::CapabilityProfile> {
        PROFILE.capability(false, name)
    }
    fn identity(&self) -> Value {
        PROFILE.identity()
    }
    fn properties(&self) -> Value {
        PROFILE.properties(false, |_| None)
    }
    fn attributes(&self) -> Value {
        let mut attrs = Vec::new();
        for kind in PROFILE.model_details["supportedAttachments"]
            .as_array()
            .into_iter()
            .flatten()
        {
            attrs.push(json!({"__class":"AttachmentStateAttribute","metaData":{},"type":kind,"attached":false}));
        }
        for kind in PROFILE.model_details["supportedDockComponents"]
            .as_array()
            .into_iter()
            .flatten()
        {
            attrs.push(json!({"__class":"DockComponentStateAttribute","metaData":{},"type":kind,"value":"unknown"}));
        }
        attrs.push(json!({"__class":"StatusStateAttribute","metaData":{},"value":self.status,"flag":"none"}));
        attrs.push(json!({"__class":"BatteryStateAttribute","metaData":{},"level":self.battery,"flag":"none"}));
        for preset in &self.presets {
            attrs.push(json!({"__class":"PresetSelectionStateAttribute","metaData":{},"type":preset.kind,"value":preset.selected}));
        }
        attrs.push(json!({"__class":"DockStatusStateAttribute","metaData":{},"value":self.dock}));
        Value::Array(attrs)
    }
    fn map(&self) -> Value {
        self.map.snapshot(false)
    }
    fn map_revision(&self) -> u64 {
        self.map.revision
    }
    fn poll(&mut self) {
        self.advance(Instant::now());
    }
    fn capabilities(&self) -> &[&'static str] {
        &CAPABILITIES
    }
    fn capability_request(
        &mut self,
        method: &str,
        cap: &str,
        resource: &str,
        body: &Value,
    ) -> Option<(u16, Value)> {
        let profile = PROFILE.capability(false, cap)?;
        match (method, resource) {
            ("GET", "properties") => Some((200, profile.properties.clone())),
            ("GET", "presets") if !profile.presets.is_empty() => {
                Some((200, json!(profile.presets)))
            }
            ("GET", "") if self.embedded && cap == "WifiConfigurationCapability" => {
                Some((500, json!("not implemented")))
            }
            ("GET", "") => self.read(cap).map(|v| (200, v)),
            ("PUT", _) => self.put(cap, resource, body, Instant::now()),
            _ => None,
        }
    }
}

fn statistics(total: bool) -> Value {
    let count = if total { 5 } else { 1 };
    let timestamp = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
    let mut points = vec![("time", 1440 * count), ("area", 630000 * count)];
    if total {
        points.push(("count", count));
    }
    Value::Array(points.into_iter().map(|(kind,value)|json!({"__class":"ValetudoDataPoint","metaData":{},"timestamp":timestamp,"type":kind,"value":value})).collect())
}

fn scan(mut random: impl FnMut() -> f64) -> Value {
    if random() > 0.78 {
        return json!([]);
    }
    let mut signal = || -10 - (random() * 100.).round() as i32;
    let networks = [
        (
            "23:CF:D7:E0:54:5E",
            json!({"ssid":"SingleAP","signal":signal()}),
        ),
        (
            "2A:C4:FB:F5:EF:40",
            json!({"ssid":"MultiAP","signal":signal()}),
        ),
        (
            "AA:A2:21:E8:38:B6",
            json!({"ssid":"MultiAP","signal":signal()}),
        ),
        (
            "72:87:8F:9D:F1:66",
            json!({"ssid":"ThirtyTwo_CharacterSSID_SendHelp","signal":signal()}),
        ),
        ("66:C6:C5:7D:96:88", json!({"ssid":"NoSignal"})),
        ("AE:02:EE:A8:00:7A", json!({"signal":signal()})),
        ("24:77:AF:A3:BF:96", json!({})),
    ];
    json!(networks.map(|(bssid,details)|json!({"__class":"ValetudoWifiNetwork","metaData":{},"bssid":bssid,"details":details})))
}

impl MockValetudoRobot {
    /// Snapshot at the point the latest map update was emitted.
    #[must_use]
    pub fn map_event(&self) -> Value {
        self.map.snapshot(true)
    }

    /// Compact map state for a simulated Phoenix restart.
    #[must_use]
    pub fn map_checkpoint(&self) -> Value {
        self.map.checkpoint()
    }

    /// Recover only the map. Pending operations belong to the old runtime.
    pub fn restore_map(&mut self, data: Value) -> bool {
        if let Some(map) = Map::recover(data) {
            self.map = map;
            true
        } else {
            false
        }
    }

    /// The embedded simulator inherits the unimplemented Wi-Fi status provider.
    pub fn set_embedded(&mut self, embedded: bool) {
        self.embedded = embedded;
    }

    pub(super) fn with_random_source(random: fn() -> f64) -> Self {
        Self {
            random,
            ..Self::default()
        }
    }

    fn schedule(&mut self, now: Instant, seconds: u64, task: Timer) {
        self.timers
            .entry(now + Duration::from_secs(seconds))
            .or_default()
            .push(task);
    }

    // The JS timeouts are independent. A second command does not cancel the first.
    fn advance(&mut self, now: Instant) {
        while let Some((&due, _)) = self.timers.first_key_value()
            && due <= now
        {
            self.update_consumption(due);
            for task in self.timers.remove(&due).unwrap_or_default() {
                match task {
                    Timer::Dock => self.status = "docked",
                    Timer::Reconnect => self.connected = true,
                    Timer::VoiceProgress => *self.progress.get_or_insert(0) += 20,
                    Timer::Install => {
                        self.operation = "installing";
                        self.progress = Some(0);
                    }
                    Timer::Installed(language) => {
                        self.operation = "idle";
                        self.language = language;
                    }
                }
            }
        }
        self.update_consumption(now);
        self.map.advance(now);
    }

    fn update_consumption(&mut self, now: Instant) {
        let ticks = now.duration_since(self.start).as_secs() / 5;
        while self.ticks < ticks {
            self.ticks += 1;
            if self.status == "docked" {
                self.battery = (self.battery + 1).min(100);
            } else {
                self.battery = self.battery.saturating_sub(1);
            }
            if self.ticks.is_multiple_of(12) && matches!(self.status, "cleaning" | "returning") {
                for value in &mut self.remaining {
                    *value = value.saturating_sub(1);
                }
            }
        }
    }

    fn voice(&self) -> Value {
        let mut operation = json!({"__class":"ValetudoVoicePackOperationStatus","metaData":{},"type":self.operation});
        if let Some(progress) = self.progress {
            operation["progress"] = progress.into();
        }
        let mut response = json!({});
        if let Some(language) = &self.language {
            response["currentLanguage"] = json!(language);
        }
        response["operationStatus"] = operation;
        response
    }

    fn read(&self, cap: &str) -> Option<Value> {
        if let Some(enabled) = self.toggles.get(cap) {
            return Some(json!({"enabled":enabled}));
        }
        let response = match cap {
            "ConsumableMonitoringCapability" => {
                // The source advertises mop life as a percentage but reads all counters in minutes.
                let readings =
                    CONSUMABLES
                        .iter()
                        .zip(self.remaining)
                        .map(|((kind, sub, _), remaining)| {
                            json!({
                                "__class":"ValetudoConsumable", "metaData":{},
                                "type":kind,"subType":sub,
                                "remaining":{"value":remaining,"unit":"minutes"}
                            })
                        });
                Value::Array(readings.collect())
            }
            "DoNotDisturbCapability" => self.dnd.clone(),
            "SpeakerVolumeControlCapability" => json!({"volume":self.volume}),
            "WifiConfigurationCapability" if !self.connected => json!({
                "__class":"ValetudoWifiStatus","metaData":{},"state":"not_connected","details":{}
            }),
            "WifiConfigurationCapability" => {
                let mut wifi = json!({
                    "__class":"ValetudoWifiStatus","metaData":{},"state":"connected",
                    "details":{
                        "signal":(-20.0-70.0*(self.random)()).floor() as i32,
                        "upspeed":72.2,"downspeed":54,
                        "ips":["192.168.100.100","fe80::1ff:fe23:4567:890a","fdff:ffff:ffff:ffff:ffff:ffff:ffff:ffff"],
                        "frequency":"2.4ghz"
                    }
                });
                if let Some(ssid) = &self.ssid {
                    wifi["details"]["ssid"] = ssid.clone();
                }
                wifi
            }
            "WifiScanCapability" => scan(self.random),
            "PendingMapChangeHandlingCapability" => json!({"pending":true}),
            "MapSegmentationCapability" => json!([
                {"__class":"ValetudoMapSegment","metaData":{},"id":"foo_id","name":"Foo"},
                {"__class":"ValetudoMapSegment","metaData":{},"id":"bar_id","name":"Bar"},
                {"__class":"ValetudoMapSegment","metaData":{},"id":"b774401e-4227-43bb-8fde-c166cfa7a028"}]),
            "AutoEmptyDockAutoEmptyIntervalControlCapability" => json!({"interval":self.interval}),
            "VoicePackManagementCapability" => self.voice(),
            "CurrentStatisticsCapability" => statistics(false),
            "TotalStatisticsCapability" => statistics(true),
            "CarpetSensorModeControlCapability" => json!({"mode":self.mode}),
            _ => return None,
        };
        Some(response)
    }

    fn put(
        &mut self,
        cap: &str,
        resource: &str,
        body: &Value,
        now: Instant,
    ) -> Option<(u16, Value)> {
        let ok = Some((200, Value::Null));
        let bad = Some((400, Value::Null));
        let error = |message: &str| Some((500, json!(message)));
        let action = action_name(cap, &body["action"]);
        if let Some(preset) = self.presets.iter_mut().find(|p| p.capability == cap) {
            if resource != "preset" {
                return None;
            }
            if !present(&body["name"]) {
                return bad;
            };
            let Some(selected) = PROFILE
                .capability(false, cap)?
                .presets
                .iter()
                .find(|s| body["name"] == s.as_str())
            else {
                return error("Invalid Preset");
            };
            preset.selected = selected;
            return ok;
        }
        if cap == "ConsumableMonitoringCapability" {
            if resource.is_empty() || resource.matches('/').count() > 1 {
                return None;
            }
            if action != "reset" {
                return bad;
            }
            let (kind, sub) = resource.split_once('/').unwrap_or((resource, ""));
            let Some(index) = CONSUMABLES
                .iter()
                .position(|item| item.0 == kind && item.1 == sub)
            else {
                return error("No such consumable");
            };
            self.remaining[index] = CONSUMABLES[index].2;
            return ok;
        }
        if !resource.is_empty() {
            return None;
        }
        if let Some(enabled) = self.toggles.get_mut(cap) {
            match action {
                "enable" => *enabled = true,
                "disable" => *enabled = false,
                "move" if cap == "ManualControlCapability" => {
                    let movement = &body["movementCommand"];
                    if !present(movement) {
                        return bad;
                    }
                    if !*enabled {
                        return error("Manual control mode is not active.");
                    }
                    if let Err(e) = self.map.manual(now, movement.as_str().unwrap_or_default()) {
                        return error(e);
                    }
                }
                _ if cap == "ManualControlCapability" => return bad,
                _ => return error("Invalid action"),
            }
            return ok;
        }
        match cap {
            "BasicControlCapability" => {
                self.status = match action {
                    "start" => "cleaning",
                    "stop" => "idle",
                    "pause" => "paused",
                    "home" => {
                        self.schedule(now, 10, Timer::Dock);
                        "returning"
                    }
                    _ => return bad,
                }
            }
            "DoNotDisturbCapability" => {
                if !present(&body["start"]) || !present(&body["end"]) {
                    return bad;
                }
                let mut dnd =
                    json!({"__class":"ValetudoDNDConfiguration","metaData":{},"start":{},"end":{}});
                if let Some(enabled) = body.get("enabled") {
                    dnd["enabled"] = enabled.clone();
                }
                for endpoint in ["start", "end"] {
                    for key in ["hour", "minute"] {
                        if let Some(value) = body[endpoint].get(key) {
                            dnd[endpoint][key] = value.clone();
                        }
                    }
                }
                self.dnd = dnd;
            }
            "SpeakerVolumeControlCapability"
                if action == "set_volume" && body["value"].is_number() =>
            {
                self.volume = body["value"].clone()
            }
            "SpeakerTestCapability" if action == "play_test_sound" => {
                eprintln!("Playing test sound at {} % volume", self.volume)
            }
            "LocateCapability" if action == "locate" => eprintln!("\x07Locating robot"),
            "WifiConfigurationCapability" => {
                if let Some(message) = wifi_error(body) {
                    return error(&message);
                }
                self.ssid = body.get("ssid").cloned();
                self.connected = false;
                self.schedule(now, 10, Timer::Reconnect);
            }
            "GoToLocationCapability" if action == "goto" && body.get("coordinates").is_some() => {
                if let Some(message) = access_error(body.get("coordinates"), "x") {
                    return error(&message);
                }
                let point = &body["coordinates"];
                let (Some(x), Some(y)) = (point["x"].as_f64(), point["y"].as_f64()) else {
                    return error("Invalid coordinates");
                };
                self.map.goto(now, [x, y]);
            }
            "MapResetCapability" if action == "reset" => self.map.reset(),
            // The JS simulator deliberately keeps pending changes and mapping passes inert.
            "PendingMapChangeHandlingCapability" if matches!(action, "accept" | "reject") => {}
            "PendingMapChangeHandlingCapability" => return error("Invalid action"),
            "MappingPassCapability" if action == "start_mapping" => {}
            "MapSegmentationCapability"
                if action == "start_segment_action" && body["segment_ids"].is_array() =>
            {
                self.status = "cleaning"
            }
            "ZoneCleaningCapability" if action == "clean" => {
                let Some(zones) = body["zones"].as_array() else {
                    return bad;
                };
                for zone in zones {
                    if let Some(message) = access_error(Some(zone), "points") {
                        return error(&message);
                    }
                    if !present(&zone["points"]) {
                        return error("Invalid Zone");
                    }
                    for key in ["pA", "pB", "pC", "pD"] {
                        let point = &zone["points"][key];
                        if !point["x"].is_number() || !point["y"].is_number() {
                            return error("Invalid Zone points data");
                        }
                    }
                }
                // MockZoneCleaningCapability.start has no side effects.
            }
            "AutoEmptyDockManualTriggerCapability" if action == "trigger" => {
                eprintln!("Auto Empty Dock Auto Empty triggered manually")
            }
            "AutoEmptyDockAutoEmptyIntervalControlCapability" if present(&body["interval"]) => {
                self.interval = body["interval"].clone()
            }
            "VoicePackManagementCapability" if action == "download" && present(&body["url"]) => {
                self.operation = "downloading";
                self.progress = Some(0);
                for delay in 0..5 {
                    self.schedule(now, delay, Timer::VoiceProgress);
                    self.schedule(now, 7 + delay, Timer::VoiceProgress);
                }
                self.schedule(now, 6, Timer::Install);
                self.schedule(now, 13, Timer::Installed(body.get("language").cloned()));
            }
            "CarpetSensorModeControlCapability" if present(&body["mode"]) => {
                self.mode = body["mode"].clone()
            }
            "MopDockCleanManualTriggerCapability" | "MopDockDryManualTriggerCapability" => {
                self.dock = match action {
                    "stop" => "idle",
                    "start" if cap == "MopDockCleanManualTriggerCapability" => "cleaning",
                    "start" => "drying",
                    _ => return bad,
                }
            }
            "WifiScanCapability" | "CurrentStatisticsCapability" | "TotalStatisticsCapability" => {
                return None;
            }
            _ => return bad,
        }
        ok
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wifi_scan_variants() {
        assert_eq!(scan(|| 0.79), json!([]));
        let expected: Value = serde_json::from_str(include_str!("../tests/scan.json")).unwrap();
        assert_eq!(scan(|| 0.5), expected);
    }

    #[test]
    fn return_to_dock_and_consumption() {
        let mut robot = MockValetudoRobot::default();
        let now = robot.start;
        robot.put(
            "BasicControlCapability",
            "",
            &json!({"action":"start"}),
            now,
        );
        robot.advance(now + Duration::from_secs(60));
        assert_eq!(robot.battery, 88);
        assert_eq!(robot.remaining, [59, 29, 9, 4, 0]);
        robot.put(
            "ConsumableMonitoringCapability",
            "mop/main",
            &json!({"action":"reset"}),
            now + Duration::from_secs(60),
        );
        assert_eq!(robot.remaining[4], 1);
        robot.put(
            "BasicControlCapability",
            "",
            &json!({"action":"home"}),
            now + Duration::from_secs(61),
        );
        robot.advance(now + Duration::from_secs(70));
        assert_eq!(robot.status, "returning");
        robot.advance(now + Duration::from_secs(71));
        assert_eq!(robot.status, "docked");
        robot.advance(now + Duration::from_secs(120));
        assert_eq!(robot.remaining, [59, 29, 9, 4, 1]);
        assert_eq!(robot.battery, 96);
    }

    #[test]
    fn overlapping_dock_commands_keep_the_original_timers() {
        let mut robot = MockValetudoRobot::default();
        let now = robot.start;
        for seconds in [1, 2] {
            robot.put(
                "BasicControlCapability",
                "",
                &json!({"action":"home"}),
                now + Duration::from_secs(seconds),
            );
        }
        robot.advance(now + Duration::from_secs(11));
        assert_eq!(robot.status, "docked");
        robot.put(
            "BasicControlCapability",
            "",
            &json!({"action":"start"}),
            now + Duration::from_secs(11),
        );
        robot.advance(now + Duration::from_secs(12));
        assert_eq!(robot.status, "docked");
    }

    #[test]
    fn simulator_voice_language_preserves_absence_and_explicit_null() {
        for language in [Some(Value::Null), None, Some(json!("DE"))] {
            let mut robot = MockValetudoRobot::default();
            let mut body = json!({"action":"download","url":"fixture"});
            if let Some(value) = &language {
                body["language"] = value.clone();
            }
            let now = robot.start;
            assert_eq!(
                robot
                    .put("VoicePackManagementCapability", "", &body, now)
                    .unwrap()
                    .0,
                200
            );
            robot.advance(now + Duration::from_secs(14));
            assert_eq!(robot.voice().get("currentLanguage"), language.as_ref());
        }
    }

    #[test]
    fn voice_pack_and_reconnect() {
        let mut robot = MockValetudoRobot::default();
        let now = robot.start;
        robot.put(
            "VoicePackManagementCapability",
            "",
            &json!({"action":"download","url":"https://example.invalid","language":"DE"}),
            now,
        );
        robot.put(
            "WifiConfigurationCapability",
            "",
            &json!({"ssid":"new","credentials":{"type":"open"}}),
            now,
        );
        for (seconds, kind, progress) in [
            (2, "downloading", 60),
            (6, "installing", 0),
            (9, "installing", 60),
            (13, "idle", 100),
        ] {
            let time = now + Duration::from_secs(seconds);
            robot.advance(time);
            let voice = robot.voice();
            assert_eq!(voice["operationStatus"]["type"], kind);
            assert_eq!(voice["operationStatus"]["progress"], progress);
            assert_eq!(
                voice["currentLanguage"],
                if seconds < 13 { "EN" } else { "DE" }
            );
            let wifi = robot.read("WifiConfigurationCapability").unwrap();
            assert_eq!(
                wifi["state"],
                if seconds < 10 {
                    "not_connected"
                } else {
                    "connected"
                }
            );
        }
    }
}

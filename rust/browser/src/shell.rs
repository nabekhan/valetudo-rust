//! Routing and data contracts shared by the DOM host and native tests.
use serde_json::{Value, json};
use std::collections::HashSet;

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn drawer_and_direct_navigation_have_distinct_rules() {
        let mut caps = Capabilities::default();
        assert!(!route("/robot/manual_control").visible(&caps, None));
        assert_eq!(
            resolve("#/robot/manual_control", &caps, None).title,
            "Manual control"
        );
        caps.insert("HighResolutionManualControlCapability".into());
        assert!(route("/robot/manual_control").visible(&caps, None));
        assert_eq!(resolve("#/robot/camera", &caps, Some(true)).path, "/");
        caps.insert("DuststreamingCapability".into());
        assert_eq!(resolve("#/robot/camera", &caps, None).title, "Camera");
        assert!(!route("/robot/camera").visible(&caps, None));
        assert!(route("/robot/camera").visible(&caps, Some(true)));
        assert_eq!(resolve("#/robot/camera", &caps, Some(false)).path, "/");
        assert_eq!(
            resolve("#/options/valetudo/foo", &caps, None).title,
            "Valetudo Options"
        );
    }
    #[test]
    fn only_advertised_device_features_are_listed() {
        for (name, path) in [
            ("MapSnapshot", "/options/map_management"),
            ("ConsumableMonitoring", "/robot/consumables"),
            ("TotalStatistics", "/robot/total_statistics"),
            ("Quirks", "/options/robot/quirks"),
        ] {
            let mut path = decode_path(path).unwrap_or_else(|| path.to_owned());
            if !path.starts_with(['/', '.']) {
                path.insert(0, '/');
            }
            path.make_ascii_lowercase();
            let page = route(&path);
            let mut caps = Capabilities::default();
            assert!(!page.visible(&caps, None));
            caps.insert(format!("{name}Capability"));
            assert!(page.visible(&caps, None));
        }
        let caps = Capabilities::from(["DuststreamingCapability".to_string()]);
        for path in ["/robot/camera", "/options/map_management/spectator"] {
            assert_eq!(resolve(path, &caps, Some(false)).path, "/");
            assert!(route(path).visible(&caps, Some(true)));
        }
    }
    #[test]
    fn nested_routes() {
        let mut caps = Capabilities::default();
        let path = "#/options/map_management/segments/?x";
        assert_eq!(resolve(path, &caps, None).path, "/");
        caps.insert("MapSegmentRenameCapability".into());
        let page = resolve(path, &caps, None);
        assert_eq!(page.parent(), Some("/options/map_management"));
        assert_eq!(
            page.document_title(),
            "Valetudo - Map Options - Segment Management"
        );
        assert!(route(page.parent().unwrap()).visible(&caps, None));
        for page in PAGES {
            if let Some(parent) = page.parent() {
                assert_eq!(route(parent).path, parent);
            }
        }
    }
    #[test]
    fn wifi_gate_latches_connected() {
        let mut gate = WifiGate::default();
        assert!(!gate.provision("unknown"));
        assert!(gate.provision("not_connected"));
        assert!(!gate.provision("connected"));
        assert!(!gate.provision("not_connected"));
    }
    #[test]
    fn scan_preserves_order_on_ties_and_uses_last_duplicate() {
        let data = json!([{"details":{"ssid":"A","signal":-22}},{"details":{"ssid":"B","signal":-66}},{"details":{"ssid":"A","signal":-70}},{"details":{"ssid":"C"}},{"details":{"ssid":""}},{"details":{"ssid":"D","signal":-66}}]);
        assert_eq!(
            networks(&data),
            vec![
                ("B", Some(-66)),
                ("D", Some(-66)),
                ("A", Some(-70)),
                ("C", None)
            ]
        );
        assert_eq!(
            wifi_body("a&b", "x")["credentials"]["typeSpecificSettings"]["password"],
            "x"
        );
    }
    #[test]
    fn friendly_name_matches_transformer() {
        assert_eq!(friendly_name("😀A!!_ -BC\nà"), "A -BC");
        assert_eq!(friendly_name(&"x".repeat(30)).len(), 24);
    }
    #[test]
    fn streams_replace_snapshots_but_append_raw_logs() {
        let old = json!("  log\n");
        assert_eq!(
            Stream::Log.decode(Some(&old), "hello"),
            Some(json!("log\nhello"))
        );
        assert_eq!(Stream::Map.decode(None, "invalid"), None);
        assert_eq!(Stream::Attributes.decode(Some(&old), "[]"), Some(json!([])));
    }
    #[test]
    fn log_rollover_keeps_newest_lines_and_bounds_single_utf8_events() {
        let mut value = json!("a".repeat(LOG_BYTES - 6));
        assert!(!append_log(&mut value, "12345"));
        assert!(append_log(&mut value, "newest"));
        assert_eq!(value, "12345\nnewest");
        assert!(append_log(&mut value, &("🧹".repeat(LOG_BYTES) + "end")));
        let history = value.as_str().unwrap();
        assert!(history.len() <= LOG_BYTES);
        assert!(history.starts_with("🧹") && history.ends_with("end"));
    }

    #[test]
    fn appending_logs_reuses_capacity_and_preserves_cached_readers() {
        use std::rc::Rc;
        let mut value = Rc::new(json!("\u{2002}initial \n"));
        let reader = value.clone();
        append_log(Rc::make_mut(&mut value), "  next  ");
        assert_eq!(*reader, json!("\u{2002}initial \n"));
        assert_eq!(*value, json!("initial\n  next  "));
        let Value::String(history) = Rc::make_mut(&mut value) else {
            unreachable!()
        };
        history.reserve(2048);
        let allocation = history.as_ptr();
        for _ in 0..100 {
            append_log(Rc::make_mut(&mut value), "detail");
        }
        let history = value.as_str().unwrap();
        assert_eq!(history.as_ptr(), allocation);
        assert!(history.starts_with("initial\n  next\ndetail"));
        assert_eq!(history.lines().count(), 102);
    }
}

/// Exact capability identifiers as returned by the robot.
pub type Capabilities = HashSet<String>;

/// One destination in the application menu or its child routes.
#[derive(Debug)]
pub struct Page {
    /// Absolute route after the hash.
    pub path: &'static str,
    /// Toolbar title.
    pub title: &'static str,
    /// Symbol from the bundled SVG sprite.
    pub icon: &'static str,
    /// Drawer group, empty for child routes.
    pub group: &'static str,
    requires: &'static [&'static str],
}
impl Page {
    /// Parent for the toolbar back button.
    pub fn parent(&self) -> Option<&'static str> {
        if self.group.is_empty() {
            self.path.rsplit_once('/').map(|(parent, _)| parent)
        } else {
            None
        }
    }
    /// Breadcrumb shown in the browser tab.
    pub fn document_title(&self) -> String {
        if self.path == "/" {
            "Valetudo".to_owned()
        } else if let Some(parent) = self.parent() {
            format!("Valetudo - {} - {}", route(parent).title, self.title)
        } else {
            format!("Valetudo - {}", self.title)
        }
    }
    fn supported(&self, caps: &Capabilities) -> bool {
        self.requires.is_empty() || self.requires.iter().any(|name| caps.contains(*name))
    }
    /// Whether this entry is shown on the current robot.
    pub fn visible(&self, caps: &Capabilities, camera: Option<bool>) -> bool {
        self.supported(caps)
            && (!self.requires.contains(&"DuststreamingCapability") || camera == Some(true))
    }
}
macro_rules! pages {
    ($(($path:literal,$title:literal,$icon:literal,$group:literal $(,$cap:literal)*)),* $(,)?) => {
        /// Ordered drawer routes followed by nested routes.
        pub const PAGES:&[Page]=&[$(Page{path:$path,title:$title,icon:$icon,group:$group,requires:&[$(concat!($cap,"Capability")),*]}),*];
    }
}
pages![
    ("/", "Home", "Home", "Home"),
    (
        "/robot/consumables",
        "Consumables",
        "PendingActions",
        "Robot",
        "ConsumableMonitoring"
    ),
    (
        "/robot/manual_control",
        "Manual control",
        "SettingsRemote",
        "Robot",
        "ManualControl",
        "HighResolutionManualControl"
    ),
    (
        "/robot/total_statistics",
        "Statistics",
        "Equalizer",
        "Robot",
        "TotalStatistics"
    ),
    (
        "/robot/camera",
        "Camera",
        "Videocam",
        "Robot",
        "Duststreaming"
    ),
    (
        "/options/map_management",
        "Map Options",
        "Map",
        "Options",
        "PersistentMapControl",
        "MapSnapshot",
        "MappingPass",
        "MapReset",
        "MapSegmentEdit",
        "MapSegmentRename",
        "CombinedVirtualRestrictions",
        "MapAnnotations"
    ),
    (
        "/options/connectivity",
        "Connectivity Options",
        "Hub",
        "Options"
    ),
    (
        "/options/robot",
        "Robot Options",
        "RobotMonochrome",
        "Options"
    ),
    (
        "/options/valetudo",
        "Valetudo Options",
        "ValetudoMonochrome",
        "Options"
    ),
    ("/valetudo/timers", "Timers", "AccessTime", "Misc"),
    ("/valetudo/log", "Log", "Article", "Misc"),
    ("/valetudo/updater", "Updater", "SystemUpdateAlt", "Misc"),
    (
        "/valetudo/system_information",
        "System Information",
        "Wysiwyg",
        "Misc"
    ),
    ("/valetudo/ai", "AI Assistant", "SmartToy", "Misc"),
    ("/valetudo/help", "General Help", "Help", "Misc"),
    ("/valetudo/about", "About Valetudo", "Info", "Misc"),
    (
        "/options/map_management/segments",
        "Segment Management",
        "Dashboard",
        "",
        "MapSegmentEdit",
        "MapSegmentRename"
    ),
    (
        "/options/map_management/virtual_restrictions",
        "Virtual Restriction Management",
        "VirtualRestrictions",
        "",
        "CombinedVirtualRestrictions"
    ),
    (
        "/options/map_management/annotations",
        "Map Annotations",
        "EditNote",
        "",
        "MapAnnotations"
    ),
    (
        "/options/map_management/robot_coverage",
        "Robot Coverage Map",
        "Crop",
        ""
    ),
    (
        "/options/map_management/spectator",
        "Spectator Map",
        "Videocam",
        "",
        "Duststreaming"
    ),
    (
        "/options/connectivity/wifi",
        "Wi-Fi Connectivity",
        "Wifi",
        "",
        "WifiConfiguration"
    ),
    (
        "/options/connectivity/mqtt",
        "MQTT Connectivity",
        "MQTT",
        ""
    ),
    (
        "/options/connectivity/ntp",
        "NTP Connectivity",
        "AccessTime",
        ""
    ),
    (
        "/options/connectivity/networkadvertisement",
        "Network Advertisement",
        "AutoFixHigh",
        ""
    ),
    ("/options/connectivity/auth", "Auth Settings", "VpnKey", ""),
    ("/options/robot/system", "System Options", "Settings", ""),
    ("/options/robot/quirks", "Quirks", "Settings", "", "Quirks"),
    ("/options/valetudo/analytics", "Analytics", "Equalizer", ""),
];
/// Look up a route, falling back to Home.
pub fn route(path: &str) -> &'static Page {
    PAGES
        .iter()
        .find(|page| page.path.eq_ignore_ascii_case(path))
        .unwrap_or(&PAGES[0])
}
// Decode percent escapes within a segment. An escaped slash cannot introduce
// a second route component. Malformed escapes leave the original path intact.
fn decode_path(path: &str) -> Option<String> {
    let mut bytes = path.bytes();
    let mut result = Vec::with_capacity(path.len());
    while let Some(byte) = bytes.next() {
        if byte == b'%' {
            let mut hex = || char::from(bytes.next()?).to_digit(16);
            let decoded = (hex()? * 16 + hex()?) as u8;
            if decoded == b'/' {
                result.extend_from_slice(b"%2F");
            } else {
                result.push(decoded);
            }
        } else {
            result.push(byte);
        }
    }
    String::from_utf8(result).ok()
}

/// Resolve a hash with the route-level capability and camera guards.
pub fn resolve(hash: &str, caps: &Capabilities, camera: Option<bool>) -> &'static Page {
    let path = hash
        .strip_prefix('#')
        .unwrap_or(hash)
        .split(['?', '#'])
        .next()
        .unwrap_or_default()
        .trim_end_matches('/');
    let mut path = decode_path(path).unwrap_or_else(|| path.to_owned());
    if !path.starts_with(['/', '.']) {
        path.insert(0, '/');
    }
    path.make_ascii_lowercase();
    let page = route(&path);
    if page.path == "/" && path.starts_with("/options/valetudo/") {
        return route("/options/valetudo");
    }
    match page.path {
        "/robot/camera" | "/options/map_management/spectator"
            if !page.supported(caps) || camera == Some(false) =>
        {
            &PAGES[0]
        }
        "/options/connectivity/wifi"
        | "/options/map_management/segments"
        | "/options/map_management/annotations"
        | "/options/map_management/virtual_restrictions"
            if !page.supported(caps) =>
        {
            &PAGES[0]
        }
        _ => page,
    }
}

/// Tracks the embedded provisioning bypass for this session.
#[derive(Default)]
pub struct WifiGate {
    connected: bool,
}
impl WifiGate {
    /// Decide whether to show the Wi-Fi setup screen after a status update.
    pub fn provision(&mut self, state: &str) -> bool {
        self.connected |= state == "connected";
        !self.connected && state == "not_connected"
    }
}
/// Visible networks by descending signal, last reading per SSID.
pub fn networks(data: &Value) -> Vec<(&str, Option<i64>)> {
    let mut rows = Vec::new();
    let mut positions = std::collections::HashMap::new();
    for item in data.as_array().into_iter().flatten() {
        let info = &item["details"];
        if let Some(ssid) = info["ssid"].as_str().filter(|s| !s.is_empty()) {
            let row = (ssid, info["signal"].as_i64());
            if let Some(&index) = positions.get(ssid) {
                rows[index] = row
            } else {
                positions.insert(ssid, rows.len());
                rows.push(row);
            }
        }
    }
    rows.sort_by_key(|(_, signal)| std::cmp::Reverse(signal.unwrap_or(-999)));
    rows
}
/// WPA2 credentials payload used by setup and reconfiguration.
pub fn wifi_body(ssid: &str, password: &str) -> Value {
    json!({"ssid":ssid,"credentials":{"type":"wpa2_psk","typeSpecificSettings":{"password":password}}})
}
/// Apply the character filter and 24-character limit before saving.
pub fn friendly_name(input: &str) -> String {
    input
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, ' ' | '-'))
        .take(24)
        .collect()
}
/// Named event streams updating the query cache.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Stream {
    /// Map snapshots.
    Map,
    /// Live robot state.
    Attributes,
    /// Raw log lines.
    Log,
}
impl Stream {
    /// HTTP snapshot path relative to the API root.
    pub fn path(self) -> &'static str {
        match self {
            Self::Map => "/robot/state/map",
            Self::Attributes => "/robot/state/attributes",
            Self::Log => "/valetudo/log/content",
        }
    }
    /// Named event type at the SSE endpoint.
    pub fn event(self) -> &'static str {
        match self {
            Self::Map => "MapUpdated",
            Self::Attributes => "StateAttributesUpdated",
            Self::Log => "LogMessage",
        }
    }
    /// Decode a replacement snapshot or append a line to the previous log.
    pub fn decode(self, old: Option<&Value>, data: &str) -> Option<Value> {
        if self == Self::Log {
            let mut value = old.cloned().unwrap_or_default();
            append_log(&mut value, data);
            Some(value)
        } else {
            serde_json::from_str(data).ok()
        }
    }
}

pub(crate) const LOG_BYTES: usize = 256 * 1024;

/// Drop a batch of old records so the next append can reuse the DOM.
/// For a single oversized line keep a UTF-8 suffix, even without a newline.
pub(crate) fn limit_log(history: &mut String) -> bool {
    if history.len() <= LOG_BYTES {
        return false;
    }
    let mut start = history.len() - LOG_BYTES * 3 / 4;
    while !history.is_char_boundary(start) {
        start += 1;
    }
    let tail = &history[start..];
    let suffix = tail
        .split_once('\n')
        .map(|(_, rest)| rest)
        .filter(|rest| !rest.trim().is_empty())
        .unwrap_or(tail);
    *history = suffix.to_owned();
    true
}

// Mirror useSSECacheAppender's trim and newline semantics without copying
// the full history for each message when the cache owns the only reference.
pub(crate) fn append_log(value: &mut Value, data: &str) -> bool {
    if let Value::String(history) = value {
        let leading = history.len() - history.trim_start().len();
        history.drain(..leading);
        history.truncate(history.trim_end().len());
        history.push('\n');
        history.push_str(data);
        limit_log(history)
    } else {
        let mut line = data.to_owned();
        let truncated = limit_log(&mut line);
        *value = Value::String(line);
        truncated
    }
}

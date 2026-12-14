//! Express matches literal components case-insensitively. Parameters retain
//! their original spelling and are decoded only after matching a segment.
use crate::{Backend, Server};
use percent_encoding::percent_decode_str;
use valetudo_robot::ValetudoRobot;

const READ: &str = "GET, HEAD";
const BOTH: &str = "GET, HEAD, PUT";

pub(super) struct Route {
    pub path: String,
    pub methods: &'static str,
}

impl Route {
    pub async fn resolve(server: &Server, raw: &str, method: &str) -> Result<Option<Self>, u16> {
        let raw = raw.strip_suffix('/').unwrap_or(raw);
        let parts: Vec<_> = raw.trim_start_matches('/').split('/').collect();
        if parts.contains(&"") {
            return Ok(None);
        }
        let lower = raw.to_ascii_lowercase();
        let Some(relative) = lower.strip_prefix("/api/v2/") else {
            return Ok(None);
        };
        let mut path = lower.clone();
        let fields: Vec<_> = relative.split('/').collect();
        let methods = match fields.as_slice() {
            ["robot", "capabilities", name, rest @ ..] => {
                let cap = match &server.backend {
                    Backend::Live(robot) => robot
                        .capabilities()
                        .iter()
                        .copied()
                        .find(|c| c.eq_ignore_ascii_case(name)),
                    #[cfg(feature = "simulator")]
                    Backend::Simulator(sim) => sim
                        .lock()
                        .await
                        .robot
                        .0
                        .capabilities()
                        .iter()
                        .copied()
                        .find(|c| c.eq_ignore_ascii_case(name)),
                };
                let Some(cap) = cap else { return Ok(None) };
                let Some(allowed) = capability(cap, rest) else {
                    return Ok(None);
                };
                path = format!("/api/v2/robot/capabilities/{cap}");
                let original: Vec<_> = raw.split('/').skip(6).collect();
                for (index, part) in rest.iter().enumerate() {
                    path.push('/');
                    if cap == "ObstacleImagesCapability" && index == 1 {
                        // The firmware image ID itself may contain encoded slashes.
                        path.push_str(original[index]);
                    } else if cap == "ConsumableMonitoringCapability" && method == "PUT" {
                        path.push_str(&parameter(original[index]).map_err(|_| 500u16)?);
                    } else {
                        path.push_str(part);
                    }
                }
                allowed
            }
            ["events", _] | ["events", _, "interact"] | ["timers", _] | ["timers", _, "action"] => {
                let id = if relative == "timers/properties" && method == "GET" {
                    "properties".into()
                } else {
                    parameter(raw.split('/').nth(4).ok_or(500u16)?).map_err(|_| 500u16)?
                };
                // An encoded slash is part of one ID, never a second route.
                if id.contains('/') && method != "OPTIONS" {
                    return Err(404);
                }
                path = format!("/api/v2/{}/{id}", fields[0]);
                if fields.len() == 3 {
                    path.push('/');
                    path.push_str(fields[2]);
                    "PUT"
                } else if fields[0] == "events" {
                    READ
                } else {
                    "DELETE, GET, HEAD, PUT"
                }
            }
            _ => match relative {
                "robot"
                | "robot/properties"
                | "robot/capabilities"
                | "robot/state"
                | "robot/state/sse"
                | "robot/state/map"
                | "robot/state/map/sse"
                | "robot/state/attributes"
                | "robot/state/attributes/sse"
                | "events"
                | "mqtt/status"
                | "mqtt/properties"
                | "ntpclient/status"
                | "networkadvertisement/properties"
                | "system/host/info"
                | "system/runtime/info"
                | "updater/state"
                | "valetudo"
                | "valetudo/version"
                | "valetudo/log/content"
                | "valetudo/log/content/sse" => READ,
                "timers" => "GET, HEAD, POST",
                "valetudo/action" | "updater" => "PUT",
                "networkadvertisement/config"
                | "ntpclient/config"
                | "updater/config"
                | "valetudo/log/level"
                | "valetudo/config/interfaces/http/auth/basic"
                | "valetudo/config/interfaces/mqtt"
                | "valetudo/config/customizations"
                | "valetudo/config/duststreaming" => BOTH,
                _ => return Ok(None),
            },
        };
        Ok(Some(Self { path, methods }))
    }
}

pub(super) fn parameter(raw: &str) -> Result<String, ()> {
    if raw.as_bytes().iter().enumerate().any(|(i, b)| {
        *b == b'%'
            && !raw
                .as_bytes()
                .get(i + 1..i + 3)
                .is_some_and(|s| s.iter().all(u8::is_ascii_hexdigit))
    }) {
        return Err(());
    }
    percent_decode_str(raw)
        .decode_utf8()
        .map(|v| v.into_owned())
        .map_err(|_| ())
}

fn capability(name: &str, rest: &[&str]) -> Option<&'static str> {
    Some(match (name, rest) {
        ("ConsumableMonitoringCapability", ["properties"]) => BOTH,
        (_, ["properties"]) => READ,
        ("DuststreamingCapability", ["stream"]) | ("ObstacleImagesCapability", ["img", _]) => READ,
        ("ConsumableMonitoringCapability", [_] | [_, _]) => "PUT",
        (
            "FanSpeedControlCapability"
            | "WaterUsageControlCapability"
            | "OperationModeControlCapability",
            ["preset"],
        ) => "PUT",
        (
            "FanSpeedControlCapability"
            | "WaterUsageControlCapability"
            | "OperationModeControlCapability",
            ["presets"],
        ) => READ,
        (
            "DuststreamingCapability"
            | "FanSpeedControlCapability"
            | "WaterUsageControlCapability"
            | "OperationModeControlCapability",
            [],
        ) => return None,
        (
            "TotalStatisticsCapability"
            | "CurrentStatisticsCapability"
            | "WifiScanCapability"
            | "ConsumableMonitoringCapability",
            [],
        ) => READ,
        (
            "BasicControlCapability"
            | "ZoneCleaningCapability"
            | "GoToLocationCapability"
            | "LocateCapability"
            | "SpeakerTestCapability"
            | "MapSegmentEditCapability"
            | "MapResetCapability"
            | "MapSegmentRenameCapability"
            | "MappingPassCapability"
            | "AutoEmptyDockManualTriggerCapability"
            | "MopDockCleanManualTriggerCapability"
            | "MopDockDryManualTriggerCapability"
            | "MapSegmentMaterialControlCapability"
            | "MapAnnotationsCapability",
            [],
        ) => "PUT",
        (_, []) => BOTH,
        _ => return None,
    })
}

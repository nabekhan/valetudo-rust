//! JSON routes of the original capability routers. Registration is checked
//! separately by Robot before a request reaches this layer.
use serde_json::{Value, json};

/// Translate a registered capability route to its positional vendor methods.
/// The callback returns the capability result or the original error message.
/// Media streams belong to the HTTP host and do not have a JSON route here.
pub fn dispatch(
    method: &str,
    capability: &str,
    resource: &str,
    body: &Value,
    mut execute: impl FnMut(&str, Value) -> Result<Value, String>,
) -> Option<(u16, Value)> {
    let result = match method {
        "GET" => read(capability, resource, |op| execute(op, json!([]))),
        "PUT" => write(capability, resource, body).and_then(|(op, args)| {
            execute(op, args)
                .map(|_| Value::Null)
                .map_err(Error::Failed)
        }),
        _ => return None,
    };
    Some(match result {
        Ok(value) => (200, value),
        Err(Error::NoRoute) => return None,
        Err(Error::BadRequest) => (400, Value::Null),
        Err(Error::Unhandled) => (500, Value::Null),
        Err(Error::Failed(message)) => (500, Value::String(message)),
    })
}

enum Error {
    NoRoute,
    BadRequest,
    // Thrown before entering the capability router’s try/catch.
    Unhandled,
    Failed(String),
}

fn failed(message: &str) -> Error {
    Error::Failed(message.to_owned())
}

fn preset(cap: &str) -> bool {
    matches!(
        cap,
        "FanSpeedControlCapability"
            | "WaterUsageControlCapability"
            | "OperationModeControlCapability"
    )
}

fn toggle(cap: &str) -> bool {
    matches!(
        cap,
        "CarpetModeControlCapability"
            | "PersistentMapControlCapability"
            | "KeyLockCapability"
            | "ObstacleAvoidanceControlCapability"
            | "PetObstacleAvoidanceControlCapability"
            | "CollisionAvoidantNavigationControlCapability"
            | "MopExtensionControlCapability"
            | "CameraLightControlCapability"
            | "MopTwistControlCapability"
            | "MopExtensionFurnitureLegHandlingControlCapability"
            | "MopDockMopAutoDryingControlCapability"
            | "FloorMaterialDirectionAwareNavigationControlCapability"
            | "ObstacleImagesCapability"
    )
}

// JSON key, getter and setter for single-field controls.
fn control(cap: &str) -> Option<(&'static str, &'static str, &'static str)> {
    Some(match cap {
        "AutoEmptyDockAutoEmptyDurationControlCapability"
        | "MopDockMopDryingTimeControlCapability" => ("duration", "getDuration", "setDuration"),
        "AutoEmptyDockAutoEmptyIntervalControlCapability" => {
            ("interval", "getInterval", "setInterval")
        }
        "CarpetSensorModeControlCapability" => ("mode", "getMode", "setMode"),
        "CleanRouteControlCapability" => ("route", "getRoute", "setRoute"),
        "MopDockMopWashTemperatureControlCapability" => {
            ("temperature", "getTemperature", "setTemperature")
        }
        _ => return None,
    })
}

fn read(
    cap: &str,
    resource: &str,
    mut execute: impl FnMut(&str) -> Result<Value, String>,
) -> Result<Value, Error> {
    let mut get = |op: &str| execute(op).map_err(Error::Failed);
    match resource {
        "properties" => return get("getProperties").map_err(|_| Error::Unhandled),
        "presets" if preset(cap) => return get("getPresets"),
        "" => {}
        _ => return Err(Error::NoRoute),
    }
    if let Some((field, op, _)) = control(cap) {
        return Ok(json!({(field):get(op)?}));
    }
    match cap {
        "CombinedVirtualRestrictionsCapability" => get("getVirtualRestrictions"),
        "ConsumableMonitoringCapability" => get("getConsumables"),
        "DoNotDisturbCapability" => get("getDndConfiguration"),
        "ManualControlCapability" | "HighResolutionManualControlCapability" => {
            Ok(json!({"enabled":get("manualControlActive")?}))
        }
        "MapSegmentationCapability" => get("getSegments"),
        "MapSnapshotCapability" => get("getSnapshots"),
        "PendingMapChangeHandlingCapability" => Ok(json!({"pending":get("hasPendingChange")?})),
        "QuirksCapability" => get("getQuirks"),
        "SpeakerVolumeControlCapability" => Ok(json!({"volume":get("getVolume")?})),
        "CurrentStatisticsCapability" | "TotalStatisticsCapability" => get("getStatistics"),
        "VoicePackManagementCapability" => {
            let language = get("getCurrentVoiceLanguage")?;
            Ok(
                json!({"currentLanguage":language,"operationStatus":get("getVoicePackOperationStatus")?}),
            )
        }
        "WifiConfigurationCapability" => get("getWifiStatus"),
        "WifiScanCapability" => get("scan"),
        _ if toggle(cap) => Ok(json!({"enabled":get("isEnabled")?})),
        _ => Err(Error::NoRoute),
    }
}

type Call = (&'static str, Value);

/// Whether a JSON value passes a JavaScript truthiness check.
pub fn present(value: &Value) -> bool {
    match value {
        Value::Null | Value::Bool(false) => false,
        Value::Number(n) => n.as_f64() != Some(0.0),
        Value::String(s) => !s.is_empty(),
        _ => true,
    }
}

/// JS capability handlers read nested fields inside their try/catch blocks.
/// A missing parent and an explicitly null parent produce distinct messages.
pub(super) fn access_error(parent: Option<&Value>, field: &str) -> Option<String> {
    let kind = match parent {
        None => "undefined",
        Some(Value::Null) => "null",
        _ => return None,
    };
    Some(format!(
        "Cannot read properties of {kind} (reading '{field}')"
    ))
}

pub(super) fn wifi_error(body: &Value) -> Option<String> {
    let c = body.get("credentials");
    if body["credentials"]["type"] == "wpa2_psk" {
        access_error(body["credentials"].get("typeSpecificSettings"), "password")
    } else {
        access_error(c, "type")
    }
}

// These original routers select a method by object property lookup.
// A single-element JSON array stringifies to its element. Other routers
// use strict comparisons and require an actual string.
pub(super) fn action_name<'a>(cap: &str, mut value: &'a Value) -> &'a str {
    if matches!(
        cap,
        "BasicControlCapability"
            | "MopDockCleanManualTriggerCapability"
            | "MopDockDryManualTriggerCapability"
    ) {
        while let Value::Array(items) = value {
            let [item] = items.as_slice() else {
                return "";
            };
            value = item;
        }
    }
    value.as_str().unwrap_or_default()
}

fn write(cap: &str, resource: &str, b: &Value) -> Result<Call, Error> {
    use Error::{BadRequest, NoRoute};
    let action = action_name(cap, &b["action"]);
    if preset(cap) {
        return match resource {
            "preset" if present(&b["name"]) => Ok(("selectPreset", json!([b["name"]]))),
            "preset" => Err(BadRequest),
            _ => Err(NoRoute),
        };
    }
    if cap == "ConsumableMonitoringCapability" {
        let mut parts = resource.split('/');
        let kind = parts.next().filter(|s| !s.is_empty()).ok_or(NoRoute)?;
        let sub = parts.next();
        if parts.next().is_some() || sub == Some("") {
            return Err(NoRoute);
        }
        return if action == "reset" {
            Ok(("resetConsumable", json!([kind, sub])))
        } else {
            Err(BadRequest)
        };
    }
    if !resource.is_empty() {
        return Err(NoRoute);
    }
    if let Some((field, _, op)) = control(cap) {
        return present(&b[field])
            .then(|| (op, json!([b[field]])))
            .ok_or(BadRequest);
    }
    if toggle(cap) {
        return match action {
            "enable" => Ok(("enable", json!([]))),
            "disable" => Ok(("disable", json!([]))),
            _ => Err(failed("Invalid action")),
        };
    }
    let op = match (cap, action) {
        ("BasicControlCapability", "start") => "start",
        ("BasicControlCapability", "stop") => "stop",
        ("BasicControlCapability", "pause") => "pause",
        ("BasicControlCapability", "home") => "home",
        ("AutoEmptyDockManualTriggerCapability", "trigger") => "triggerAutoEmpty",
        ("LocateCapability", "locate") => "locate",
        ("MappingPassCapability", "start_mapping") => "startMapping",
        ("MapResetCapability", "reset") => "reset",
        ("MopDockCleanManualTriggerCapability", "start") => "startCleaning",
        ("MopDockCleanManualTriggerCapability", "stop") => "stopCleaning",
        ("MopDockDryManualTriggerCapability", "start") => "startDrying",
        ("MopDockDryManualTriggerCapability", "stop") => "stopDrying",
        ("PendingMapChangeHandlingCapability", "accept") => "acceptChange",
        ("PendingMapChangeHandlingCapability", "reject") => "rejectChange",
        ("PendingMapChangeHandlingCapability", _) if present(b) => {
            return Err(failed("Invalid action"));
        }
        ("SpeakerTestCapability", "play_test_sound") => "playTestSound",
        ("ManualControlCapability" | "HighResolutionManualControlCapability", "enable") => {
            "enableManualControl"
        }
        ("ManualControlCapability" | "HighResolutionManualControlCapability", "disable") => {
            "disableManualControl"
        }
        ("ManualControlCapability", "move") if present(&b["movementCommand"]) => {
            return Ok(("manualControl", json!([b["movementCommand"]])));
        }
        ("HighResolutionManualControlCapability", "move") => {
            if b.get("vector") == Some(&Value::Null) {
                return Err(Error::Unhandled);
            }
            let v = &b["vector"];
            let velocity = v["velocity"].as_f64().ok_or(BadRequest)?;
            let angle = v["angle"].as_f64().ok_or(BadRequest)?;
            if velocity.abs() > 1. {
                return Err(failed("Velocity must be between -1 and 1"));
            }
            if angle.abs() > 180. {
                return Err(failed("Angle must be between -180 and 180"));
            }
            return Ok((
                "manualControl",
                json!([{"__class":"ValetudoManualMovementVector","metaData":{},"velocity":v["velocity"],"angle":v["angle"]}]),
            ));
        }
        ("SpeakerVolumeControlCapability", "set_volume") if b["value"].is_number() => {
            return Ok(("setVolume", json!([b["value"]])));
        }
        ("QuirksCapability", _) if present(&b["id"]) && present(&b["value"]) => {
            return Ok(("setQuirkValue", json!([b["id"], b["value"]])));
        }
        ("DoNotDisturbCapability", _) if present(&b["start"]) && present(&b["end"]) => {
            let mut config = json!({"__class":"ValetudoDNDConfiguration","metaData":{}});
            for key in ["start", "end"] {
                config[key] = fields(&b[key], &["hour", "minute"]);
            }
            if let Some(enabled) = b.get("enabled") {
                config["enabled"] = enabled.clone();
            }
            return Ok(("setDndConfiguration", json!([config])));
        }
        ("VoicePackManagementCapability", "download") if present(&b["url"]) => {
            let mut data = json!({"url":b["url"]});
            for field in ["language", "hash"] {
                if let Some(value) = b.get(field) {
                    data[field] = value.clone();
                }
            }
            return Ok(("downloadVoicePack", json!([data])));
        }
        ("WifiConfigurationCapability", _) => {
            if let Some(message) = wifi_error(b) {
                return Err(Error::Failed(message));
            }
            let c = &b["credentials"];
            let settings = if c["type"] == "wpa2_psk" {
                json!({"password":c["typeSpecificSettings"]["password"]})
            } else {
                json!({})
            };
            return Ok((
                "setWifiConfiguration",
                json!([{"__class":"ValetudoWifiConfiguration","metaData":{"force":b["metaData"]["force"]==true},"ssid":b["ssid"],"credentials":{"type":c["type"],"typeSpecificSettings":settings}}]),
            ));
        }
        (
            "CurrentStatisticsCapability"
            | "TotalStatisticsCapability"
            | "WifiScanCapability"
            | "DuststreamingCapability",
            _,
        ) => return Err(NoRoute),
        _ => return map_write(cap, action, b),
    };
    Ok((op, json!([])))
}

// JSON.stringify omits missing properties but preserves explicit nulls.
fn fields(input: &Value, keys: &[&str]) -> Value {
    Value::Object(
        keys.iter()
            .filter_map(|key| {
                input
                    .get(*key)
                    .map(|value| ((*key).to_owned(), value.clone()))
            })
            .collect(),
    )
}

fn projected_point(p: &Value) -> Result<Value, Error> {
    if p.is_null() {
        return Err(Error::Unhandled);
    }
    Ok(fields(p, &["x", "y"]))
}

fn point(p: &Value) -> Result<Value, Error> {
    if !p["x"].is_number() || !p["y"].is_number() {
        return Err(Error::BadRequest);
    }
    Ok(json!({"x":p["x"],"y":p["y"]}))
}
fn corners(zone: &Value) -> Result<Value, Error> {
    let p = &zone["points"];
    Ok(
        json!({"pA":point(&p["pA"])?,"pB":point(&p["pB"])?,"pC":point(&p["pC"])?,"pD":point(&p["pD"])?}),
    )
}
fn segment(id: &Value) -> Value {
    json!({"__class":"ValetudoMapSegment","metaData":{},"id":id})
}
fn map_write(cap: &str, action: &str, b: &Value) -> Result<Call, Error> {
    use Error::BadRequest;
    let id = &b["segment_id"];
    Ok(match (cap, action) {
        ("GoToLocationCapability", "goto") if b.get("coordinates").is_some() => {
            if let Some(message) = access_error(b.get("coordinates"), "x") {
                return Err(Error::Failed(message));
            }
            let coords = point(&b["coordinates"]).map_err(|_| failed("Invalid coordinates"))?;
            (
                "goTo",
                json!([{"__class":"ValetudoGoToLocation","metaData":{},"coordinates":coords}]),
            )
        }
        ("MapSnapshotCapability", "restore") if b.get("id").is_some() => (
            "restoreSnapshot",
            json!([{"__class":"ValetudoMapSnapshot","metaData":{},"id":b["id"]}]),
        ),
        ("MapSegmentRenameCapability", "rename_segment")
            if present(id) && b.get("name").is_some() =>
        {
            ("renameSegment", json!([segment(id), b["name"]]))
        }
        ("MapSegmentMaterialControlCapability", "set_material")
            if present(id) && b.get("material").is_some() =>
        {
            ("setMaterial", json!([segment(id), b["material"]]))
        }
        ("MapSegmentEditCapability", "join_segments")
            if present(&b["segment_a_id"]) && present(&b["segment_b_id"]) =>
        {
            (
                "joinSegments",
                json!([segment(&b["segment_a_id"]), segment(&b["segment_b_id"])]),
            )
        }
        ("MapSegmentEditCapability", "split_segment")
            if present(id) && present(&b["pA"]) && present(&b["pB"]) =>
        {
            (
                "splitSegment",
                json!([
                    segment(id),
                    projected_point(&b["pA"])?,
                    projected_point(&b["pB"])?
                ]),
            )
        }
        ("MapSegmentationCapability", "start_segment_action") => {
            let segments: Vec<_> = b["segment_ids"]
                .as_array()
                .ok_or(BadRequest)?
                .iter()
                .map(segment)
                .collect();
            let mut options = json!({});
            if b["iterations"].is_number() {
                options["iterations"] = b["iterations"].clone();
            }
            if b["customOrder"] == true {
                options["customOrder"] = Value::Bool(true);
            }
            ("executeSegmentAction", json!([segments, options]))
        }
        ("ZoneCleaningCapability", "clean") => {
            let mut zones = Vec::new();
            for zone in b["zones"].as_array().ok_or(BadRequest)? {
                if let Some(message) = access_error(Some(zone), "points") {
                    return Err(Error::Failed(message));
                }
                if !present(&zone["points"]) {
                    return Err(failed("Invalid Zone"));
                }
                let points = corners(zone).map_err(|_| failed("Invalid Zone points data"))?;
                zones.push(json!({"__class":"ValetudoZone","metaData":{},"points":points}));
            }
            let iterations = b
                .get("iterations")
                .filter(|v| !v.is_null())
                .cloned()
                .unwrap_or(json!(1));
            ("start", json!([{"zones":zones,"iterations":iterations}]))
        }
        ("CombinedVirtualRestrictionsCapability", _) => {
            if !b["virtualWalls"].is_array() || !b["restrictedZones"].is_array() {
                return Err(BadRequest);
            }
            let mut walls = Vec::new();
            for wall in b["virtualWalls"].as_array().ok_or(BadRequest)? {
                let p = &wall["points"];
                walls.push(json!({"__class":"ValetudoVirtualWall","metaData":{},"points":{"pA":projected_point(&p["pA"])?,"pB":projected_point(&p["pB"])?}}));
            }
            let mut zones = Vec::new();
            for zone in b["restrictedZones"].as_array().ok_or(BadRequest)? {
                let mut item =
                    json!({"__class":"ValetudoRestrictedZone","metaData":{},"points":{}});
                for key in ["pA", "pB", "pC", "pD"] {
                    item["points"][key] = projected_point(&zone["points"][key])?;
                }
                if let Some(kind) = zone.get("type") {
                    item["type"] = kind.clone();
                }
                zones.push(item);
            }
            (
                "setVirtualRestrictions",
                json!([{"__class":"ValetudoVirtualRestrictions","metaData":{},"virtualWalls":walls,"restrictedZones":zones}]),
            )
        }
        ("MapAnnotationsCapability", _) => {
            let mut annotations = Vec::new();
            for annotation in b.as_array().ok_or(BadRequest)? {
                let points = annotation["points"]
                    .as_array()
                    .ok_or(Error::Unhandled)?
                    .iter()
                    .map(projected_point)
                    .collect::<Result<Vec<_>, _>>()?;
                if points.len() < 2 {
                    return Err(Error::Unhandled);
                }
                let mut item =
                    json!({"__class":"ValetudoMapAnnotation","metaData":{},"points":points});
                if let Some(kind) = annotation.get("type") {
                    item["type"] = kind.clone();
                }
                annotations.push(item);
            }
            ("setMapAnnotations", json!([annotations]))
        }
        _ => return Err(BadRequest),
    })
}

use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use valetudo_robot::Robot;

#[test]
fn matches_original_mock() {
    let mut robot = Robot::default();
    let cases: Value = serde_json::from_str(include_str!("reference.json")).unwrap();
    for (path, expected) in cases.as_object().unwrap() {
        let url = format!("/api/v2/robot{}", path.trim_end_matches('/'));
        let (status, mut actual) = robot.request("GET", &url, &Value::Null).expect(path);
        assert_eq!(status, 200, "{path}");
        if path == "/state/map" {
            assert!(uuid::Uuid::parse_str(actual["metaData"]["nonce"].as_str().unwrap()).is_ok());
            actual["metaData"].as_object_mut().unwrap().remove("nonce");
            for layer in actual["layers"].as_array_mut().unwrap() {
                let digest =
                    Sha256::digest(serde_json::to_vec(&layer["compressedPixels"]).unwrap());
                layer["compressedPixels"] = json!(format!("{digest:x}"));
            }
        } else if path.ends_with("StatisticsCapability") {
            for point in actual.as_array_mut().unwrap() {
                chrono::DateTime::parse_from_rfc3339(point["timestamp"].as_str().unwrap()).unwrap();
                point.as_object_mut().unwrap().remove("timestamp");
            }
        } else if path.ends_with("WifiConfigurationCapability") {
            assert!((-90..=-20).contains(&actual["details"]["signal"].as_i64().unwrap()));
            actual["details"].as_object_mut().unwrap().remove("signal");
        }
        assert_eq!(&actual, expected, "{path}");
    }
}

#[test]
fn error_and_unknown_paths() {
    let mut robot = Robot::default();
    let mut put = |path: &str, body| {
        robot.request("PUT", &format!("/api/v2/robot/capabilities/{path}"), &body)
    };
    assert_eq!(
        put("BasicControlCapability", json!({"action":"jump"})),
        Some((400, Value::Null))
    );
    assert_eq!(
        put(
            "ManualControlCapability",
            json!({"action":"move","movementCommand":"forward"})
        ),
        Some((500, json!("Manual control mode is not active.")))
    );
    assert_eq!(
        put("FanSpeedControlCapability/preset", json!({"name":"loud"})),
        Some((500, json!("Invalid Preset")))
    );
    assert_eq!(
        put(
            "ConsumableMonitoringCapability/brush/bad",
            json!({"action":"reset"})
        ),
        Some((500, json!("No such consumable")))
    );
    assert_eq!(put("UnknownCapability", json!({"action":"enable"})), None);
    assert_eq!(
        put("BasicControlCapability/unknown", json!({"action":"start"})),
        None
    );
}

#[test]
fn matches_original_commands() {
    let mut robot = Robot::default();
    let commands: Value = serde_json::from_str(include_str!("commands.json")).unwrap();
    for command in commands.as_array().unwrap() {
        let url = format!("/api/v2/robot{}", command["url"].as_str().unwrap());
        let (status, body) = robot.request("PUT", &url, &command["body"]).expect(&url);
        assert_eq!(command["status"], status, "{url} {body}");
        if let Some(read) = command.get("read") {
            let cap = url.split('/').nth(5).unwrap();
            let (_, actual) = robot
                .request(
                    "GET",
                    &format!("/api/v2/robot/capabilities/{cap}"),
                    &Value::Null,
                )
                .unwrap();
            assert_eq!(&actual, read, "{url}");
        }
        if let Some(expected) = command.get("attributes") {
            let (_, attributes) = robot
                .request("GET", "/api/v2/robot/state/attributes", &Value::Null)
                .unwrap();
            let values: Vec<_> = attributes
                .as_array()
                .unwrap()
                .iter()
                .skip(7)
                .map(|attr| attr.get("value").unwrap_or(&attr["level"]))
                .collect();
            assert_eq!(&json!(values), expected, "{url}");
        }
    }
}

#[test]
fn deterministic_wifi() {
    let mut robot = Robot::with_random_source(|| 0.5);
    let mut get = |endpoint| {
        robot
            .request(
                "GET",
                &format!("/api/v2/robot/capabilities/{endpoint}"),
                &Value::Null,
            )
            .unwrap()
            .1
    };
    assert_eq!(get("WifiConfigurationCapability")["details"]["signal"], -55);
    assert_eq!(
        get("WifiScanCapability"),
        serde_json::from_str::<Value>(include_str!("scan.json")).unwrap()
    );
}

#[test]
fn runtime_selected_simulator_preserves_command_state() {
    let mut robot: Box<valetudo_robot::DynRobot> = Robot::with_random_source(|| 0.5).boxed();
    assert_eq!(robot.0.identity()["implementation"], "MockValetudoRobot");
    let revision = robot.revision();
    let path = "/api/v2/robot/capabilities/BasicControlCapability";
    assert_eq!(
        robot.request("PUT", path, &json!({"action":"start"})),
        Some((200, Value::Null))
    );
    let (_, attributes) = robot
        .request("GET", "/api/v2/robot/state/attributes", &Value::Null)
        .unwrap();
    assert!(
        attributes
            .as_array()
            .unwrap()
            .iter()
            .any(|a| a["__class"] == "StatusStateAttribute" && a["value"] == "cleaning")
    );
    assert_eq!(robot.revision(), revision);
}

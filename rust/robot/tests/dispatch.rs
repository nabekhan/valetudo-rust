use serde_json::{Value, json};
use valetudo_robot::dispatch;

#[test]
fn express_capability_routes_and_entities() {
    let cases: Vec<Value> = serde_json::from_str(include_str!("dispatch.json")).unwrap();
    for case in cases {
        let mut calls = vec![];
        let result = dispatch(
            case["method"].as_str().unwrap(),
            case["name"].as_str().unwrap(),
            case["resource"].as_str().unwrap(),
            &case["body"],
            |op, args| {
                calls.push(json!([op, args]));
                Ok(json!(op))
            },
        );
        assert_eq!(json!(result), case["result"], "{case}");
        assert_eq!(json!(calls), case["calls"], "{case}");
    }
}

#[test]
fn rejected_requests_do_not_reach_firmware() {
    for (name, resource, body, expected) in [
        (
            "BasicControlCapability",
            "start",
            json!({"action":"start"}),
            None,
        ),
        (
            "ConsumableMonitoringCapability",
            "a/b/c",
            json!({"action":"reset"}),
            None,
        ),
        (
            "KeyLockCapability",
            "",
            json!({"action":"start"}),
            Some((500, json!("Invalid action"))),
        ),
        (
            "GoToLocationCapability",
            "",
            json!({"action":"goto","coordinates":{"x":5}}),
            Some((500, json!("Invalid coordinates"))),
        ),
        (
            "HighResolutionManualControlCapability",
            "",
            json!({"action":"move","vector":{"angle":200,"velocity":0}}),
            Some((500, json!("Angle must be between -180 and 180"))),
        ),
        (
            "ZoneCleaningCapability",
            "",
            json!({"action":"clean","zones":[{}]}),
            Some((500, json!("Invalid Zone"))),
        ),
        (
            "MapSegmentationCapability",
            "",
            json!({"action":"start_segment_action"}),
            Some((400, Value::Null)),
        ),
    ] {
        assert_eq!(
            dispatch("PUT", name, resource, &body, |_, _| panic!(
                "unexpected firmware request for {name}"
            )),
            expected
        );
    }
    assert_eq!(
        dispatch(
            "GET",
            "VoicePackManagementCapability",
            "",
            &Value::Null,
            |op, _| {
                assert_eq!(op, "getCurrentVoiceLanguage");
                Err("offline".to_owned())
            }
        ),
        Some((500, json!("offline")))
    );
}

use serde_json::{Value, json};
use valetudo_robot::dispatch;

#[test]
fn original_capability_rejections_and_unhandled_errors() {
    let cases: Vec<Value> = serde_json::from_str(include_str!("http_errors.json")).unwrap();
    let mut differences = vec![];
    for case in cases {
        let mut calls = vec![];
        let result = dispatch(
            case["method"].as_str().unwrap(),
            case["name"].as_str().unwrap(),
            case["resource"].as_str().unwrap(),
            &case["body"],
            |op, args| {
                calls.push(json!([op, args]));
                Err("offline".into())
            },
        );
        if json!(result) != case["result"] || json!(calls) != case["calls"] {
            differences.push(format!("{case} got {result:?} calls {calls:?}"));
        }
    }
    assert!(differences.is_empty(), "{}", differences.join("\n"));
}

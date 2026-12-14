use super::*;

#[test]
fn template_and_optional_fields() {
    let mut timer = Timer::default();
    assert_eq!(
        json!(timer),
        json!({
            "enabled":true,"id":"","dow":[1,2,3,4,5],"hour":6,"minute":0,
            "action":{"type":"full_cleanup","params":{}}
        })
    );
    assert!(timer.action.valid());
    timer.set_label("1234567890123456789012😀long");
    assert_eq!(timer.label.as_deref(), Some("1234567890123456789012😀"));
    timer.set_label("");
    assert!(json!(timer).get("label").is_none());
}

#[test]
fn local_conversion_rotates_each_selected_day_in_place() {
    let mut timer = Timer {
        hour: 23,
        minute: 55,
        dow: vec![6, 0, 3],
        ..Timer::default()
    };
    let original = timer.clone();
    timer.shift(345);
    assert_eq!(timer.time(), "05:40");
    assert_eq!(timer.dow, [0, 1, 4]);
    timer.shift(-345);
    assert_eq!(timer, original);
    for minutes in 0..1440 {
        timer.hour = (minutes / 60) as u8;
        timer.minute = (minutes % 60) as u8;
        for offset in [-720, -480, -210, 0, 60, 330, 345, 765, 840] {
            let mut local = timer.clone();
            local.shift(offset);
            assert!(local.hour < 24 && local.minute < 60);
            local.shift(-offset);
            assert_eq!(local, timer);
        }
    }
}

#[test]
fn last_day_and_empty_time_depend_on_control() {
    let mut timer = Timer {
        dow: vec![0],
        ..Timer::default()
    };
    timer.weekday(0, false, false);
    assert_eq!(timer.dow, [0]);
    timer.weekday(0, false, true);
    assert!(timer.dow.is_empty());
    timer.weekday(6, true, true);
    timer.weekday(6, true, true);
    timer.weekday(2, true, true);
    assert_eq!(timer.dow, [6, 2]);
    for time in ["", "24:01", "00:60", "oops"] {
        timer.set_time(time);
        assert_eq!(timer.time(), "06:00");
    }
    timer.set_time("00:02");
    assert_eq!(timer.time(), "00:02");
}

#[test]
fn segment_selection_is_ordered_and_defaults_stay_absent() {
    let mut action = Action::new("future");
    assert!(!action.valid());
    action = Action::new("segment_cleanup");
    assert!(!action.valid());
    action.segment("4", true);
    assert!(action.valid());
    assert_eq!(action.params, json!({"segment_ids":["4"]}));
    action.segment("1", true);
    action.segment("1", true);
    action.segment("4", false);
    action.segment("4", true);
    assert_eq!(action.params["segment_ids"], json!(["1", "4"]));
    action.params["iterations"] = json!(0);
    assert!(!action.valid());
    action.params["iterations"] = json!(2);
    assert!(action.valid());
    action.segment("4", false);
    action.segment("1", false);
    assert!(!action.valid());
}

#[test]
fn changing_a_preset_moves_it_last_and_preserves_unrelated_fields() {
    let mut original = json!(Timer::default());
    original["metaData"] = json!({"version":2});
    original["__class"] = json!("ValetudoTimer");
    original["pre_actions"] = json!([{"type":"future","params":{"value":12}}]);
    let mut timer: Timer = serde_json::from_value(original.clone()).unwrap();
    assert_eq!(json!(timer), original);
    timer.preset("fan_speed_control", Some("max"));
    timer.preset("water_usage_control", Some("low"));
    timer.preset("fan_speed_control", Some("high"));
    assert_eq!(
        json!(timer)["pre_actions"],
        json!([
            {"type":"future","params":{"value":12}},
            {"type":"water_usage_control","params":{"value":"low"}},
            {"type":"fan_speed_control","params":{"value":"high"}}
        ])
    );
    timer.preset("fan_speed_control", None);
    timer.preset("water_usage_control", None);
    assert_eq!(json!(timer), original);
}

#[test]
fn uuid_card_order_follows_server() {
    let cards = decode_cards(r#"{"z":{"id":"z"},"a":{"id":"a"}}"#).unwrap();
    assert_eq!(cards, json!([{"id":"z"},{"id":"a"}]));
    assert!(decode_cards("{} trailing").is_err());
}

#[test]
fn relative_event_time_boundaries() {
    for (seconds, expected) in [
        (-1, "In the future"),
        (59, "Just now"),
        (60, "1 minute ago"),
        (3599, "59 minutes ago"),
        (3600, "1 hour ago"),
        (86399, "23 hours ago"),
        (86400, "date"),
    ] {
        assert_eq!(relative(seconds, "date"), expected);
    }
}

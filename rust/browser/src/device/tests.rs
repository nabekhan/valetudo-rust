use super::*;

#[test]
fn options_follow_robot_ordering_rules_and_actual_support() {
    let mode = choice("CarpetSensorModeControl").unwrap();
    let props = json!({"supportedModes":["off","avoid","lift"]});
    assert_eq!(mode.options(&props), ["lift", "avoid", "off"]);
    assert_eq!(mode.label("off"), "None");
    assert_eq!(mode.command(&props, "lift"), Some(json!({"mode":"lift"})));
    assert_eq!(mode.command(&props, "detach"), None);
    assert_eq!(mode.command(&Value::Null, "off"), None);
    let temperature = choice("MopDockMopWashTemperatureControl").unwrap();
    let props = json!({"supportedTemperatures":["boiling","cold","warm"]});
    assert_eq!(temperature.options(&props), ["cold", "warm", "boiling"]);
    assert_eq!(
        temperature.command(&props, "cold"),
        Some(json!({"temperature":"cold"}))
    );
    let route = choice("CleanRouteControl").unwrap();
    let props = json!({"supportedRoutes":["deep","normal","quick"],"oneTime":["quick"],"mopOnly":["normal","deep"]});
    assert_eq!(route.options(&props), ["quick", "normal", "deep"]);
    assert_eq!(
        route.extra(&props),
        r#" "Normal", "Deep" only apply when mopping. "Quick" is one-time only."#
    );
    assert!(
        choice("MopDockMopDryingTimeControl")
            .unwrap()
            .extra(&json!({"supportedDurations":["cold"]}))
            .contains("heater")
    );
    assert!(choice("KeyLock").is_none());
}

#[test]
fn both_duration_endpoints_have_separate_value_sets() {
    let auto = choice("AutoEmptyDockAutoEmptyDurationControl").unwrap();
    let dry = choice("MopDockMopDryingTimeControl").unwrap();
    let a = json!({"supportedDurations":["long","short","auto"]});
    let b = json!({"supportedDurations":["cold","3h","2h","quiet"]});
    assert_eq!(auto.options(&a), ["auto", "short", "long"]);
    assert_eq!(dry.options(&b), ["2h", "3h", "quiet", "cold"]);
    assert_eq!(dry.label("2h"), "2 Hours");
    assert_eq!(dry.command(&b, "auto"), None);
    assert_eq!(dry.command(&b, "quiet"), Some(json!({"duration":"quiet"})));
}

#[test]
fn consumable_identity_matches_type_and_optional_subtype() {
    let left = json!({"type":"brush","subType":"side_left","unit":"minutes","maxValue":3000});
    let readings = json!([
        {"type":"brush","subType":"side_right","remaining":{"value":0,"unit":"minutes"}},
        {"type":"brush","subType":"side_left","remaining":{"value":1501,"unit":"minutes"}}
    ]);
    let part = Supply::new(&left, &readings).unwrap();
    assert_eq!(part.name, "Left Brush");
    assert_eq!(part.path, "brush/side_left");
    assert_eq!(part.label, "Remaining: 1d 01h 01m");
    assert_eq!(part.percent, Some(50));
    assert!(!part.depleted);
    let filter = Supply::new(&json!({"type":"filter"}), &readings).unwrap();
    assert_eq!(filter.path, "filter");
    assert_eq!(filter.label, "");
    assert_eq!(filter.percent, None);
    for bad in [
        json!({"type":".."}),
        json!({"type":"brush","subType":"a/b"}),
        json!({"type":"brush","subType":1}),
    ] {
        assert!(Supply::new(&bad, &readings).is_none());
    }
}
#[test]
fn remaining_uses_reading_units_but_progress_uses_metadata() {
    let meta = json!({"type":"mop","subType":"main","unit":"percent"});
    for (value, percent, label) in [
        (-2, 0, "Depleted"),
        (0, 0, "Depleted"),
        (101, 100, "Remaining: 0d 01h 41m"),
    ] {
        let part = Supply::new(
            &meta,
            &json!([{"type":"mop","subType":"main","remaining":{"unit":"minutes","value":value}}]),
        )
        .unwrap();
        assert_eq!(
            (part.percent, part.label.as_str(), part.depleted),
            (Some(percent), label, value <= 0)
        );
    }
    assert_eq!(supply_name("cleaning", "sensor"), "Sensor Cleaning");
    assert_eq!(supply_name("bin", "dock"), "Dock Bin");
    assert_eq!(supply_name("detergent", "none"), "Detergent");
}

#[test]
fn times_and_volume_reject_invalid_inputs() {
    for invalid in ["24:00", "-1:00", "11:60", "3:00", "11:59:00", "", "aa:00"] {
        assert_eq!(Clock::parse(invalid), None);
    }
    let t = Clock::parse("00:09").unwrap();
    assert_eq!(t.to_string(), "00:09");
    assert_eq!(t.json(), json!({"hour":0,"minute":9}));
    assert_eq!(Clock::read(&t.json()), Some(t));
    assert!(Clock::read(&json!({"hour":25,"minute":12})).is_none());
    for bad in ["", "101", "-1", "3.5", "NaN"] {
        assert_eq!(volume(bad), None)
    }
    assert_eq!(volume("0"), Some(json!({"action":"set_volume","value":0})));
    assert_eq!(
        volume("100"),
        Some(json!({"action":"set_volume","value":100}))
    );
}
#[test]
fn only_advertised_quirk_options_can_be_applied() {
    let all = json!([{"id":"vendor-X","options":["off","1","2"],"value":"2"}]);
    assert_eq!(
        quirk_command(&all, "vendor-X", "1"),
        Some(json!({"id":"vendor-X","value":"1"}))
    );
    assert_eq!(quirk_command(&all, "vendor-X", "3"), None);
    assert_eq!(quirk_command(&all, "vendor-Y", "1"), None);
}
#[test]
fn awards_are_descending_and_thresholds_inclusive() {
    for (kind, n) in [("area", 10), ("count", 9), ("time", 6)] {
        let list = awards(kind);
        assert_eq!(list.len(), n);
        assert!(list.windows(2).all(|pair| pair[0].value > pair[1].value));
        for award in list {
            assert!(!award.description.is_empty());
            assert_eq!(latest(kind, award.value).unwrap().title, award.title);
        }
        assert!(latest(kind, 0.).is_none());
    }
    assert_eq!(latest("area", 700000.).unwrap().title, "Breathe");
    assert_eq!(latest("time", 359999.).unwrap().title, "A day");
    assert_eq!(latest("count", 1023.).unwrap().title, "1k");
    assert_eq!(latest("count", 1024.).unwrap().title, "2^10");
}

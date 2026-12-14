use super::*;
use crate::Map;

fn map() -> PreparedMap {
    serde_json::from_value::<Map>(json!({
        "metaData":{"version":2,"nonce":"snapshot"},
        "pixelSize":5,"size":{"x":500,"y":500},"layers":[],
        "entities":[
            {"type":"virtual_wall","points":[14,25,36,40]},
            {"type":"no_mop_area","points":[10,10,70,10,70,70,10,70]},
            {"type":"curtain","points":[2,25,102,125]}
        ]
    }))
    .unwrap()
    .prepare()
    .unwrap()
}

#[test]
fn modes_follow_capability_order_and_restore_supported_preferences() {
    let modes = Mode::supported(|cap| cap != "MapSegmentation");
    assert_eq!(modes, [Mode::Zones, Mode::GoTo]);
    assert_eq!(Mode::restore(&modes, Some("goto")), Mode::GoTo);
    assert_eq!(Mode::restore(&modes, Some("segments")), Mode::Zones);
    assert_eq!(Mode::restore(&[], None), Mode::Passive);
}

#[test]
fn target_actions_require_available_robot_and_keep_iteration_count_on_clear() {
    let mut state = Editor::new(Mode::Rooms);
    let props = json!({"iterationCount":{"max":2},"customOrderSupport":true});
    let ids = ["B".into(), "A".into()];
    state.cycle(&props);
    for status in ["docked", "idle", "returning", "paused", "error"] {
        assert!(state.mode.allowed(status));
    }
    assert!(!state.mode.allowed("cleaning"));
    assert!(state.command(Action::Run, &map(), &[], &props).is_none());
    let cmd = state.command(Action::Run, &map(), &ids, &props).unwrap();
    assert_eq!(cmd.capability, "MapSegmentation");
    assert_eq!(
        cmd.body,
        json!({"action":"start_segment_action","segment_ids":["B","A"],"iterations":2,"customOrder":true})
    );
    state.clear();
    assert_eq!(state.iterations, 2);
    state.cycle(&props);
    assert_eq!(state.iterations, 1);
}

#[test]
fn zone_limits_drag_and_floor_conversion() {
    let mut state = Editor::new(Mode::Zones);
    let props = json!({"zoneCount":{"max":1}});
    let center = Point::new(20.5, 25.);
    assert!(state.add(Tool::Zone, center, &[], &props));
    assert!(!state.add(Tool::Zone, center, &[], &props));
    let cmd = state.command(Action::Run, &map(), &[], &props).unwrap();
    assert_eq!(
        cmd.body,
        json!({"action":"clean","iterations":1,"zones":[{"points":{
            "pA":{"x":27,"y":50},"pB":{"x":177,"y":50},
            "pC":{"x":177,"y":200},"pD":{"x":27,"y":200}
        }}]})
    );
    let t = Transform::default().scale(10., 10.);
    let from = t.apply(Point::new(35.5, 40.));
    assert!(state.drag(t, Dpi::Unscaled, from, from + Point::new(45., -21.), 5.));
    state.release();
    assert_eq!(
        state
            .command(Action::Run, &map(), &[], &props)
            .unwrap()
            .body["zones"][0]["points"]["pC"],
        json!({"x":200,"y":190})
    );
    assert!(!state.tap(t, Dpi::Unscaled, Point::default()));
    assert!(!state.clients[0].active);
    assert!(state.tap(t, Dpi::Unscaled, t.apply(center)));
    assert!(state.tap(t, Dpi::Unscaled, t.apply(Point::new(6., 10.))));
    assert!(!state.pending());
}

#[test]
fn go_to_replaces_coordinates_and_clear_discards_target() {
    let mut state = Editor::new(Mode::GoTo);
    assert!(!state.pending());
    state.target = Some(Point::new(-0.1, 23.97));
    assert_eq!(
        state
            .command(Action::Run, &map(), &[], &Value::Null)
            .unwrap()
            .body,
        json!({"action":"goto","coordinates":{"x":-1,"y":119}})
    );
    state.clear();
    assert!(
        state
            .command(Action::Run, &map(), &[], &Value::Null)
            .is_none()
    );
}

#[test]
fn cutting_line_blocks_join_and_rename() {
    let mut state = Editor::new(Mode::Segments);
    let ids = ["2".into(), "1".into()];
    let props = json!({"supportedMaterials":["tile"]});
    assert!(!state.mode.allowed("idle"));
    assert_eq!(
        state
            .command(Action::Join, &map(), &ids, &props)
            .unwrap()
            .body,
        json!({"action":"join_segments","segment_a_id":"2","segment_b_id":"1"})
    );
    assert!(!state.add(Tool::Cut, Point::default(), &ids, &props));
    let one = &ids[..1];
    assert_eq!(
        state
            .command(Action::Rename("  Loft  "), &map(), one, &props)
            .unwrap()
            .body,
        json!({"action":"rename_segment","segment_id":"2","name":"Loft"})
    );
    assert!(
        state
            .command(Action::Material("wood"), &map(), one, &props)
            .is_none()
    );
    assert_eq!(
        state
            .command(Action::Material("tile"), &map(), one, &props)
            .unwrap()
            .body,
        json!({"action":"set_material","segment_id":"2","material":"tile"})
    );
    assert!(state.add(Tool::Cut, Point::new(50., 40.), one, &props));
    assert!(
        state
            .command(Action::Rename("Loft"), &map(), one, &props)
            .is_none()
    );
    assert!(state.command(Action::Join, &map(), &ids, &props).is_none());
    assert_eq!(
        state
            .command(Action::Split, &map(), one, &props)
            .unwrap()
            .body,
        json!({"action":"split_segment","segment_id":"2","pA":{"x":175,"y":125},"pB":{"x":325,"y":275}})
    );
}

#[test]
fn restrictions_keep_drafts_until_refresh_and_group_regular_before_mop() {
    let mut state = Editor::new(Mode::Restrictions);
    let props = json!({"supportedRestrictedZoneTypes":["regular"]});
    state.reload(&map());
    assert_eq!(state.clients.len(), 2);
    assert!(!state.add(Tool::NoMop, Point::default(), &[], &props));
    assert!(state.add(Tool::NoGo, Point::new(15., 15.), &[], &props));
    let cmd = state.command(Action::Save, &map(), &[], &props).unwrap();
    assert_eq!(cmd.capability, "CombinedVirtualRestrictions");
    assert_eq!(
        cmd.body,
        json!({"virtualWalls":[{"points":{"pA":{"x":10,"y":25},"pB":{"x":35,"y":40}}}],
            "restrictedZones":[
            {"type":"regular","points":{"pA":{"x":0,"y":0},"pB":{"x":150,"y":0},"pC":{"x":150,"y":150},"pD":{"x":0,"y":150}}},
            {"type":"mop","points":{"pA":{"x":10,"y":10},"pB":{"x":70,"y":10},"pC":{"x":70,"y":70},"pD":{"x":10,"y":70}}}
        ]})
    );
    state.clear();
    assert_eq!(
        state
            .command(Action::Save, &map(), &[], &props)
            .unwrap()
            .body,
        json!({"virtualWalls":[],"restrictedZones":[]})
    );
    state.reload(&map());
    assert_eq!(state.clients.len(), 2);
}

#[test]
fn annotations_use_arrays_grouped_by_type() {
    let mut state = Editor::new(Mode::Annotations);
    state.reload(&map());
    let props = json!({"supportedAnnotationTypes":["ramp","threshold"]});
    for tool in [Tool::Ramp, Tool::Threshold] {
        assert!(state.add(tool, Point::new(20., 20.), &[], &props));
    }
    assert_eq!(
        state
            .command(Action::Save, &map(), &[], &props)
            .unwrap()
            .body,
        json!([
            {"type":"threshold","points":[{"x":50,"y":50},{"x":150,"y":150}]},
            {"type":"curtain","points":[{"x":0,"y":25},{"x":100,"y":125}]},
            {"type":"ramp","points":[{"x":75,"y":75},{"x":125,"y":75},{"x":125,"y":125},{"x":75,"y":125}]}
        ])
    );
}

#[test]
fn export_preserves_extensions_and_only_expands_empty_version_two_layers() {
    let raw = json!({"metaData":{"version":2},"vendor":{"name":"test"},"layers":[
        {"type":"floor","pixels":[],"compressedPixels":[4,3,2,1,7,1],"extra":42},
        {"type":"segment","pixels":[5,3],"compressedPixels":[4,3,2]},
        {"type":"wall","pixels":[],"compressedPixels":[]}
    ]});
    let out = export(&raw).unwrap();
    assert_eq!(
        out["layers"][0],
        json!({"type":"floor","pixels":[4,3,5,3,1,7],"extra":42})
    );
    assert_eq!(out["vendor"], raw["vendor"]);
    assert_eq!(out["layers"][1], raw["layers"][1]);
    assert_eq!(out["layers"][2], raw["layers"][2]);
    let mut legacy = raw.clone();
    legacy["metaData"]["version"] = json!(1);
    assert_eq!(export(&legacy).unwrap(), legacy);
    assert!(export(&json!({"metaData":{"version":2},"layers":[{"pixels":[],"compressedPixels":[1,1,999999999]}]})).is_err());
}

#[test]
fn zone_resize_stays_captured_after_a_rejected_motion_until_release() {
    let mut state = Editor::new(Mode::Zones);
    let props = json!({"zoneCount":{"max":2}});
    assert!(state.add(Tool::Zone, Point::new(50., 40.), &[], &props));
    let t = Transform::default()
        .translate(Point::new(-60., -70.))
        .scale(10., 10.);
    let endpoint = t.apply(Point::new(65., 55.));
    let too_small = t.apply(Point::new(34., 26.));
    assert!(state.drag(t, Dpi::Unscaled, endpoint, too_small, 5.));
    // The pointer is now well outside the original handle. The next motion
    // must still resize the shape instead of moving the viewport.
    assert!(state.drag(
        t,
        Dpi::Unscaled,
        too_small,
        t.apply(Point::new(42., 33.)),
        5.
    ));
    state.release();
    assert_eq!(
        state.clients[0].shape,
        Shape::Zone(Rect::new(Point::new(35., 25.), Point::new(73., 62.)))
    );
    assert!(!state.drag(t, Dpi::Unscaled, Point::default(), Point::new(30., 10.), 5.));
    assert!(!state.clients[0].active);
}

#[test]
fn ordered_hits_stop_before_later_active_clients_and_propagate_misses() {
    let mut state = Editor::new(Mode::Restrictions);
    let props = json!({"supportedRestrictedZoneTypes":["regular"]});
    assert!(state.add(Tool::Wall, Point::new(25., 25.), &[], &props));
    assert!(state.add(Tool::NoGo, Point::new(75., 75.), &[], &props));
    let view = Transform::default().scale(10., 10.);
    assert!(state.tap(view, Dpi::Unscaled, Point::new(250., 250.)));
    assert!(state.clients.iter().all(|c| c.active));
    assert!(state.tap(view, Dpi::Unscaled, Point::new(750., 750.)));
    assert!(!state.clients[0].active);
    assert!(state.clients[1].active);
    assert!(!state.tap(view, Dpi::Unscaled, Point::new(0., 500.)));
    assert!(state.clients.iter().all(|c| !c.active));
}

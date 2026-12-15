use super::*;
use tempfile::{TempDir, tempdir};

fn new_services() -> (TempDir, Services) {
    let dir = tempdir().unwrap();
    let services = Services::new(&dir.path().join("config.json")).unwrap();
    (dir, services)
}
impl Services {
    fn call(&mut self, method: &str, path: &str, body: Value) -> (u16, Value) {
        self.request(method, &format!("/api/v2/{path}"), &body)
            .unwrap()
    }
}
#[test]
fn rehydrate_standard_events_and_ignore_unknown_classes() {
    let mut events = events::EventStore::default();
    let data = json!([
        {"__class":"DustBinFullValetudoEvent","id":"evt_1","processed":true,"timestamp":"2024-01-01T10:00:00.000Z"},
        {"__class":"ValetudoRuntimeErrorValetudoEvent","id":"evt_2","reason":"memory_usage","generation":2,"description":"Test error context","timestamp":"2024-01-02T10:00:00.000Z"},
        {"__class":"ConsumableDepletedValetudoEvent","id":"evt_3","type":"brush","subType":"main","timestamp":"2024-01-03T10:00:00.000Z"},
        {"__class":"Unknown","id":"unknown"}
    ]);
    events.rehydrate(&data);
    let restored = events.all();
    assert_eq!(restored.as_array().unwrap().len(), 3);
    assert_eq!(restored[0]["processed"], true);
    assert_eq!(restored[0]["timestamp"], data[0]["timestamp"]);
    assert_eq!(restored[1]["generation"], 2);
    assert_eq!(restored[1]["description"], data[1]["description"]);
    assert_eq!(restored[2]["id"], "consumable_depleted_brush_main");
    assert_eq!(restored[2]["processed"], false);
}
#[test]
fn events_interact_once() {
    let (_dir, mut svc) = new_services();
    let list = svc.call("GET", "events", Value::Null).1;
    assert_eq!(list.as_array().unwrap().len(), 4);
    let path = "events/mop_attachment_reminder/interact";
    assert_eq!(
        svc.call("PUT", path, json!({"interaction":"ok"})).1["processed"],
        true
    );
    assert_eq!(svc.call("PUT", path, json!({"interaction":"ok"})).0, 500);
    assert_eq!(
        svc.call(
            "PUT",
            "events/pending_map_change/interact",
            json!({"interaction":"no"})
        )
        .0,
        200
    );
    assert_eq!(svc.tick(100)[0].1["action"], "reject");
}
#[test]
fn credentials_round_trip_without_disclosure() {
    let (dir, mut svc) = new_services();
    let path = "valetudo/config/interfaces/mqtt";
    let mut mqtt = svc.call("GET", path, Value::Null).1;
    mqtt["connection"]["authentication"]["credentials"]["password"] = json!("secret");
    mqtt["optionalExposedCapabilities"] = json!(["KeyLockCapability", "KeyLockCapability"]);
    assert_eq!(svc.call("PUT", path, mqtt).0, 200);
    let public = svc.call("GET", path, Value::Null).1;
    assert_eq!(
        public["connection"]["authentication"]["credentials"]["password"],
        "<redacted>"
    );
    assert_eq!(
        public["optionalExposedCapabilities"],
        json!(["KeyLockCapability"])
    );
    assert_eq!(svc.call("PUT", path, public).0, 200);
    let reloaded = Services::new(&dir.path().join("config.json")).unwrap();
    assert_eq!(
        reloaded.config()["mqtt"]["connection"]["authentication"]["credentials"]["password"],
        "secret"
    );
}
#[test]
fn timer_executes_after_preset_and_only_once_per_minute() {
    let (_dir, mut svc) = new_services();
    let t = json!({"enabled":true,"dow":[4,1],"minute":0,"hour":0,"action":{"type":"full_cleanup"},"pre_actions":[{"type":"fan_speed_control","params":{"value":"high"}}]});
    assert_eq!(svc.call("POST", "timers", t).0, 200);
    let list = svc.call("GET", "timers", Value::Null).1;
    let (id, timer) = list.as_object().unwrap().iter().next().unwrap();
    assert_eq!(timer["dow"], json!([1, 4]));
    assert!(svc.tick(0).is_empty());
    assert_eq!(svc.tick(60)[0].1, json!({"name":"high"}));
    assert!(svc.tick(64).is_empty());
    assert_eq!(svc.tick(65)[0].1, json!({"action":"start"}));
    assert!(svc.tick(120).is_empty());
    assert_eq!(
        svc.call("DELETE", &format!("timers/{id}"), Value::Null).0,
        200
    );
    assert_eq!(svc.call("GET", &format!("timers/{id}"), Value::Null).0, 404);
}

#[test]
fn invalid_input_is_backed_up_and_cannot_overwrite_an_existing_backup() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("config.json");
    std::fs::write(&path, b"invalid").unwrap();
    let svc = Services::new(&path).unwrap();
    assert_eq!(svc.config()["mqtt"]["enabled"], false);
    let backup = dir.path().join("config.json.backup");
    assert_eq!(std::fs::read(&backup).unwrap(), b"invalid");
    std::fs::write(&path, b"another invalid file").unwrap();
    assert!(Services::new(&path).is_err());
    assert_eq!(std::fs::read(&path).unwrap(), b"another invalid file");
    assert_eq!(std::fs::read(&backup).unwrap(), b"invalid");
}

#[test]
fn config_migrates_removes_unknowns_and_resets_only_in_embedded_mode() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("config.json");
    let mut data = config::defaults();
    data["robot"]["implementation"] = json!("MockValetudoRobot");
    data["mqtt"]["interfaces"] = json!({});
    data["mqtt"]["customizations"]["provideMapData"] = json!(true);
    data["unknown"] = json!(1);
    data["embedded"] = json!(false);
    std::fs::write(&path, data.to_string()).unwrap();
    let mut svc = Services::new(&path).unwrap();
    assert!(svc.config().get("unknown").is_none());
    assert!(svc.config()["mqtt"].get("interfaces").is_none());
    assert!(
        svc.config()["mqtt"]["customizations"]
            .get("provideMapData")
            .is_none()
    );
    let reset = json!({"action":"restoreDefaultConfiguration"});
    assert_eq!(svc.call("PUT", "valetudo/action", reset.clone()).0, 500);
    svc.config.settings["embedded"] = json!(true);
    assert_eq!(
        svc.call(
            "PUT",
            "valetudo/action",
            json!({"action":"dismissWelcomeDialog"})
        )
        .0,
        200
    );
    assert_eq!(svc.call("PUT", "valetudo/action", reset).0, 200);
    assert_eq!(svc.config()["robot"], data["robot"]);
    assert_eq!(svc.config()["oobe"]["welcomeDialogDismissed"], false);
}

#[test]
fn invalid_settings_are_rejected_without_partial_mutations() {
    let (_dir, mut svc) = new_services();
    let before = svc.config().clone();
    for (path, body) in [
        ("ntpclient/config", json!({"enabled":true})),
        ("networkadvertisement/config", json!({"enabled":0})),
        ("updater/config", json!({"updateProvider":"unsupported"})),
        (
            "valetudo/config/interfaces/http/auth/basic",
            json!({"enabled":true,"username":"abc","password":""}),
        ),
        (
            "valetudo/config/customizations",
            json!({"friendlyName":"invalid!"}),
        ),
        ("valetudo/config/duststreaming", json!({})),
        ("valetudo/config/interfaces/mqtt", json!({"enabled":false})),
        ("valetudo/log/level", json!({"level":"invalid"})),
    ] {
        assert_eq!(svc.call("PUT", path, body).0, 400, "{path}");
    }
    assert_eq!(svc.config(), &before);
    assert_eq!(svc.call("PUT", "updater", json!({"action":"apply"})).0, 400);
}

#[test]
fn router_timer_weekdays_sort_by_number_without_rewriting_values() {
    let (_dir, mut svc) = new_services();
    let timer = json!({"enabled":false,"hour":2,"minute":4,"dow":["5",2,"1"],"action":{"type":"full_cleanup"}});
    assert_eq!(svc.call("POST", "timers", timer.clone()).0, 400);
    assert_eq!(
        svc.request_http("POST", "/api/v2/timers", &timer)
            .unwrap()
            .0,
        200
    );
    let timers = svc.config()["timers"].as_object().unwrap();
    assert_eq!(timers.values().next().unwrap()["dow"], json!(["1", 2, "5"]));
}

#[test]
fn manual_segment_cleanup_preserves_order_and_ignores_enabled_flag() {
    let (_dir, mut svc) = new_services();
    let mut t = json!({"enabled":false,"hour":24,"minute":0,"dow":[3],"action":{"type":"segment_cleanup","params":{"segment_ids":["7","2"],"iterations":2,"custom_order":true}}});
    assert_eq!(svc.call("POST", "timers", t.clone()).0, 400);
    t["hour"] = json!(23);
    assert_eq!(svc.call("POST", "timers", t).0, 200);
    let id = svc.config()["timers"]
        .as_object()
        .unwrap()
        .keys()
        .next()
        .unwrap()
        .clone();
    assert_eq!(
        svc.call(
            "PUT",
            &format!("timers/{id}/action"),
            json!({"action":"execute_now"})
        )
        .0,
        200
    );
    assert_eq!(
        svc.tick(1),
        vec![(
            "/api/v2/robot/capabilities/MapSegmentationCapability".to_owned(),
            json!({"action":"start_segment_action","segment_ids":["7","2"],"iterations":2,"customOrder":true})
        )]
    );
}

#[test]
fn runtime_info_does_not_export_environment_or_arguments() {
    let (_dir, mut svc) = new_services();
    let info = svc.call("GET", "system/runtime/info", Value::Null).1;
    assert_eq!(info["env"], json!({}));
    assert_eq!(info["pid"], std::process::id());
    assert_eq!(info["argv"].as_array().unwrap().len(), 1);
}

#[test]
fn consumable_events_deduplicate_and_retire_on_reset() {
    let (_dir, mut svc) = new_services();
    let readings = json!([{"type":"brush","subType":"main","remaining":{"value":0}},{"type":"filter","remaining":{"value":10}}]);
    svc.observe_consumables(&readings);
    svc.observe_consumables(&readings);
    assert_eq!(svc.events.all().as_array().unwrap().len(), 5);
    assert_eq!(svc.events.all()[0]["id"], "consumable_depleted_brush_main");
    svc.consumable_reset("brush", Some("main"));
    assert_eq!(svc.events.all()[0]["processed"], true);
    svc.observe_consumables(&readings);
    assert_eq!(
        svc.call(
            "PUT",
            "events/consumable_depleted_brush_main/interact",
            json!({"interaction":"reset"})
        )
        .0,
        200
    );
    assert_eq!(
        svc.tick(10)[0].0,
        "/api/v2/robot/capabilities/ConsumableMonitoringCapability/brush/main"
    );
}

#[test]
fn discovery_honours_config_and_escapes_host_input() {
    let (_dir, mut svc) = new_services();
    let search = b"M-SEARCH * HTTP/1.1\r\nST: upnp:rootdevice\r\n\r\n";
    let ip = std::net::Ipv4Addr::LOCALHOST;
    assert_eq!(
        svc.call(
            "PUT",
            "valetudo/config/customizations",
            json!({"friendlyName":"Kitchen"})
        )
        .0,
        200
    );
    let xml = svc.ssdp_description("a<test>");
    assert!(xml.contains("<friendlyName>Kitchen</friendlyName>"));
    assert!(xml.contains("http://a&lt;test&gt;"));
    let reply = svc.ssdp_reply(search, ip).unwrap();
    assert!(reply.ends_with("http://127.0.0.1:80/_ssdp/valetudo.xml\r\n\r\n"));
    assert!(svc.ssdp_reply(b"NOTIFY", ip).is_none());
    let services = svc.bonjour_services();
    assert_eq!(services[0]["type"], "http");
    assert_eq!(services[1]["txt"]["name"], "Kitchen");
    assert_eq!(
        svc.call(
            "PUT",
            "networkadvertisement/config",
            json!({"enabled":false})
        )
        .0,
        200
    );
    assert!(svc.bonjour_services().is_empty());
    assert!(svc.ssdp_reply(search, ip).is_none());
}

#[test]
fn updater_requires_approval_validates_chunks_and_times_out_without_installing() {
    let (_dir, mut svc) = new_services();
    let mut input = updater::CheckInput {
        docked: false,
        architecture: "arm".to_owned(),
        low_memory: true,
        storage: updater::Storage {
            capacity: 200 << 20,
            available: 60 << 20,
            temporary: 10 << 20,
            shared: 30 << 20,
            writable: true,
        },
        overview: json!([{"tag_name":"new","draft":false,"prerelease":false,"published_at":"2025-01-02T00:00:00Z","body":"notes","url":"test"}]),
        assets: json!([{"name":"valetudo-armv7-lowmem.upx","browser_download_url":"test"}]),
        manifest: json!({"version":"new","sha256sums":{"valetudo-armv7-lowmem.upx":"ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"}}),
    };
    assert!(svc.begin_download(None).is_err());
    assert!(svc.check_update(&input, false).is_err());
    assert_eq!(svc.updater.state["type"], "not_docked");
    input.docked = true;
    svc.check_update(&input, false).unwrap();
    assert!(
        svc.updater.state["downloadPath"]
            .as_str()
            .unwrap()
            .starts_with("/dev/shm/")
    );
    assert!(svc.check_update(&input, false).is_err());
    svc.begin_download(None).unwrap();
    svc.download_chunk(b"invalid").unwrap();
    assert!(svc.finish_download(0).is_err());
    assert_eq!(svc.updater.state["type"], "invalid_checksum");
    svc.check_update(&input, false).unwrap();
    svc.begin_download(Some(3)).unwrap();
    svc.download_chunk(b"ab").unwrap();
    assert_eq!(svc.updater.state["metaData"]["progress"], 67);
    svc.download_chunk(b"c").unwrap();
    svc.finish_download(10).unwrap();
    assert_eq!(svc.call("PUT", "updater", json!({"action":"apply"})).0, 501);
    let _ = svc.tick(609);
    assert_eq!(
        svc.updater.state["__class"],
        "ValetudoUpdaterApplyPendingState"
    );
    let _ = svc.tick(610);
    assert_eq!(svc.updater.state["__class"], "ValetudoUpdaterIdleState");
}

#[test]
fn no_update_required_and_nightly_reconfiguration() {
    let (_dir, mut svc) = new_services();
    let input = updater::CheckInput {
        docked: true,
        architecture: "arm64".to_owned(),
        low_memory: false,
        storage: updater::Storage {
            capacity: 200 << 20,
            available: 60 << 20,
            temporary: 50 << 20,
            shared: 0,
            writable: true,
        },
        overview: json!([{"tag_name":svc.version["release"],"draft":false,"prerelease":false,"published_at":"2025-01-02T00:00:00Z","body":"notes","url":"test"}]),
        assets: json!([]),
        manifest: Value::Null,
    };
    svc.check_update(&input, false).unwrap();
    assert_eq!(
        svc.updater.state["__class"],
        "ValetudoUpdaterNoUpdateRequiredState"
    );
    assert_eq!(svc.updater.state["changelog"], "notes");
    assert_eq!(
        svc.call(
            "PUT",
            "updater/config",
            json!({"updateProvider":"github_nightly"})
        )
        .0,
        200
    );
    assert_eq!(svc.updater.state["currentVersion"], svc.version["commit"]);
}

#[test]
fn standalone_jobs_keep_presets_with_their_own_cleanup() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("timers.json");
    let config = json!({"embedded":false,"robot":{"implementation":"RoborockS7ValetudoRobot"}});
    std::fs::write(&path, config.to_string()).unwrap();
    let mut svc = Services::open_standalone(&path).unwrap();
    let timer = json!({"enabled":true,"hour":0,"minute":0,"dow":[4],"action":{"type":"full_cleanup"},"pre_actions":[{"type":"fan_speed_control","params":{"value":"high"}},{"type":"water_usage_control","params":{"value":"low"}}]});
    assert_eq!(svc.call("POST", "timers", timer).0, 200);
    let segments = json!({"enabled":true,"hour":0,"minute":0,"dow":[4],"action":{"type":"segment_cleanup","params":{"segment_ids":["7"]}}});
    assert_eq!(svc.call("POST", "timers", segments).0, 200);
    assert!(svc.due_timers(0).is_empty());
    let jobs = svc.due_timers(60);
    assert_eq!(jobs.len(), 2);
    assert_eq!(
        jobs[0].presets,
        vec![
            capability("FanSpeedControlCapability/preset", json!({"name":"high"})),
            capability("WaterUsageControlCapability/preset", json!({"name":"low"})),
        ]
    );
    assert_eq!(
        jobs[0].cleanup.clone().unwrap(),
        capability("BasicControlCapability", json!({"action":"start"}))
    );
    assert!(jobs[1].presets.is_empty());
    assert_eq!(
        jobs[1].cleanup.as_ref().unwrap().1["segment_ids"],
        json!(["7"])
    );
    assert!(svc.due_timers(65).is_empty());
}

#[test]
fn clock_guard_and_drift_follow_the_original_minute_evaluator() {
    let (_dir, mut svc) = new_services();
    for minute in 0..4 {
        let timer = json!({"enabled":true,"hour":0,"minute":minute,"dow":[4],"action":{"type":"full_cleanup"}});
        assert_eq!(svc.call("POST", "timers", timer).0, 200);
    }
    svc.build_ms = Some(119_000);
    assert!(svc.evaluate_timers(119_000).is_empty());
    svc.ntp.state["__class"] = json!("ValetudoNTPClientSyncedState");
    assert_eq!(svc.evaluate_timers(119_000).len(), 1);
    // 00:01:59 to 00:03:00 traverses two check times.
    assert_eq!(svc.evaluate_timers(180_000).len(), 2);
    assert_eq!(svc.evaluate_timers(60_000).len(), 1);
    assert_eq!(svc.evaluate_timers(7 * 86_400_000 + 60_000).len(), 1);
    svc.config.settings["embedded"] = json!(false);
    assert!(svc.evaluate_timers(60_000).is_empty());
    svc.build_ms = None;
    assert_eq!(svc.evaluate_timers(60_000).len(), 1);
}

#[test]
fn stale_ntp_reply_cannot_set_time_after_disable_or_identical_reconfiguration() {
    let (_dir, mut svc) = new_services();
    let config = svc.config()["ntpClient"].clone();
    let query = svc.ntp_query().unwrap();
    assert_eq!(svc.call("PUT", "ntpclient/config", config.clone()).0, 200);
    assert!(
        svc.complete_ntp(query, Ok((vec![0; 48], 0)), |_| panic!("stale clock write"))
            .is_none()
    );
    let query = svc.ntp_query().unwrap();
    let mut disabled = config;
    disabled["enabled"] = false.into();
    assert_eq!(svc.call("PUT", "ntpclient/config", disabled).0, 200);
    assert!(
        svc.complete_ntp(query, Ok((vec![0; 48], 0)), |_| panic!(
            "disabled clock write"
        ))
        .is_none()
    );
    assert!(svc.ntp_query().is_none());
    assert_eq!(svc.ntp.state["__class"], "ValetudoNTPClientDisabledState");
}

#[test]
fn failed_settings_write_emits_no_update_and_preserves_pending_poll() {
    let (dir, mut svc) = new_services();
    svc.on_change(|_| panic!("failed write emitted a change"));
    let query = svc.ntp_query().unwrap();
    let mut disabled = svc.config()["ntpClient"].clone();
    disabled["enabled"] = false.into();
    dir.close().unwrap();
    assert_eq!(svc.call("PUT", "ntpclient/config", disabled).0, 500);
    assert_eq!(svc.config()["ntpClient"]["enabled"], true);
    assert_eq!(
        svc.complete_ntp(query, Ok((vec![0; 48], 0)), |_| Err(
            "fixture refused".into()
        )),
        Some(std::time::Duration::from_secs(60))
    );
    assert_eq!(svc.ntp.state["type"], "persisting");
}

#[test]
fn original_ssdp_uuid_uses_ordered_unique_synthetic_macs() {
    let (_dir, mut svc) = new_services();
    svc.set_discovery_macs(&[
        "02:00:00:00:00:01".into(),
        "02:00:00:00:00:01".into(),
        "02:00:00:00:00:02".into(),
    ]);
    // Tools.GET_SYSTEM_ID with the two unique addresses in this order.
    let uuid = "3a817e63-6230-5831-aed4-d1a9fca8dcdc";
    let reply = svc
        .ssdp_reply(
            b"M-SEARCH\r\nST: upnp:rootdevice\r\n\xff",
            std::net::Ipv4Addr::LOCALHOST,
        )
        .unwrap();
    assert!(reply.contains(&format!("USN: uuid:{uuid}::upnp:rootdevice")));
    assert!(
        svc.ssdp_description("localhost")
            .contains(&format!("<UDN>uuid:{uuid}</UDN>"))
    );
}

#[test]
fn event_snapshots_preserve_replacement_order_and_notify_on_real_mutations() {
    let (_dir, mut svc) = new_services();
    svc.set_clock(|| 10_500);
    let (tx, rx) = std::sync::mpsc::channel();
    svc.on_change(move |event| tx.send(event).unwrap());
    let events:Vec<_> = (0..52).map(|i|json!({"__class":"ErrorStateValetudoEvent","id":i.to_string(),"message":i.to_string()})).collect();
    svc.rehydrate_events(&Value::Array(events));
    assert_eq!(rx.try_recv().unwrap(), Change::Events);
    svc.rehydrate_events(&json!([{"__class":"ErrorStateValetudoEvent","id":"49","message":"new"}]));
    assert_eq!(rx.try_recv().unwrap(), Change::Events);
    svc.mark_processed("49");
    assert_eq!(rx.try_recv().unwrap(), Change::Events);
    svc.mark_processed("49");
    svc.mark_processed("gone");
    svc.rehydrate_events(&json!([{"__class":"Unknown"}]));
    assert!(rx.try_recv().is_err());
    let snapshot = svc.event_snapshot();
    assert_eq!(snapshot.as_array().unwrap().len(), 50);
    assert_eq!(snapshot[0]["id"], "0");
    assert_eq!(snapshot[49]["id"], "49");
    assert_eq!(snapshot[49]["message"], "new");
    assert_eq!(snapshot[49]["processed"], true);
    assert_eq!(snapshot[49]["timestamp"], "1970-01-01T00:00:10.500Z");
    let (_dir2, mut restarted) = new_services();
    restarted.rehydrate_events(&snapshot);
    assert_eq!(restarted.event_snapshot(), snapshot);
}

#[test]
fn standalone_migration_is_in_memory_until_the_next_successful_save() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("settings.json");
    let mut data = config::defaults();
    data["embedded"] = false.into();
    data["robot"]["implementation"] = "MockValetudoRobot".into();
    data["mqtt"]["customizations"]["provideMapData"] = true.into();
    data["mqtt"]["interfaces"] = json!({"legacy":true});
    std::fs::write(&path, data.to_string()).unwrap();
    let mut svc = Services::open_standalone(&path).unwrap();
    assert_eq!(std::fs::read_to_string(&path).unwrap(), data.to_string());
    assert!(svc.config()["mqtt"].get("interfaces").is_none());
    assert!(
        svc.config()["mqtt"]["customizations"]
            .get("provideMapData")
            .is_none()
    );
    let (tx, rx) = std::sync::mpsc::channel();
    svc.on_change(move |change| tx.send(change).unwrap());
    assert_eq!(
        svc.call(
            "PUT",
            "valetudo/config/customizations",
            json!({"friendlyName":"Kitchen"})
        )
        .0,
        200
    );
    assert_eq!(rx.try_recv().unwrap(), Change::FriendlyName);
    assert_eq!(
        Services::open_standalone(&path).unwrap().config(),
        svc.config()
    );
    assert_eq!(
        svc.call(
            "PUT",
            "networkadvertisement/config",
            json!({"enabled":false})
        )
        .0,
        200
    );
    assert_eq!(rx.try_recv().unwrap(), Change::Discovery);
    assert_eq!(
        svc.call(
            "PUT",
            "networkadvertisement/config",
            json!({"enabled":"invalid"})
        )
        .0,
        400
    );
    assert!(rx.try_recv().is_err());
}

#[test]
fn ntp_backoff_caps_at_eight_hours_and_success_restores_base_delay() {
    use std::time::Duration;
    let (_dir, mut svc) = new_services();
    let transient = || {
        Err(ntp::TimeError {
            code: Some("EAGAIN".into()),
            message: "again".into(),
        })
    };
    for seconds in [
        60, 120, 240, 480, 960, 1920, 3840, 7680, 15360, 28800, 28800,
    ] {
        let query = svc.ntp_query().unwrap();
        assert_eq!(
            svc.complete_ntp(query, transient(), |_| panic!("unexpected clock write")),
            Some(Duration::from_secs(seconds))
        );
        assert_eq!(svc.ntp.state["type"], "transient");
    }
    let query = svc.ntp_query().unwrap();
    let mut packet = vec![0; 56];
    packet[40..44].copy_from_slice(&2_208_988_900u32.to_be_bytes());
    assert_eq!(
        svc.complete_ntp(query, Ok((packet, 100_300)), |time| {
            assert_eq!(time, 100_000);
            Ok(())
        }),
        Some(Duration::from_secs(28800))
    );
    assert_eq!(svc.ntp.state["offset"], -300);
    let query = svc.ntp_query().unwrap();
    assert_eq!(
        svc.complete_ntp(query, Ok((vec![0; 47], 0)), |_| panic!("short reply")),
        Some(Duration::from_secs(60))
    );
    assert_eq!(svc.ntp.state["type"], "unknown");
    assert!(
        svc.ntp.state["message"]
            .as_str()
            .unwrap()
            .ends_with("too short: 47")
    );
}

#[test]
fn update_jobs_reject_duplicates_and_stale_completions() {
    let (_dir, mut svc) = new_services();
    let request = json!({"action":"check","force":true});
    assert_eq!(svc.queue_update(&request).0, 200);
    let job = svc.take_update().unwrap();
    assert!(matches!(
        job.operation,
        updater::Operation::Check { force: true, .. }
    ));
    assert_eq!(svc.updater.state["busy"], true);
    assert_eq!(svc.queue_update(&request).0, 400);
    assert_eq!(
        svc.call(
            "PUT",
            "updater/config",
            json!({"updateProvider":"github_nightly"})
        )
        .0,
        200
    );
    assert!(!svc.update_active(job.id));
    svc.fail_update(job.id, updater::Failure::download());
    assert_eq!(svc.updater.state["__class"], "ValetudoUpdaterIdleState");
    assert_eq!(svc.updater.state["busy"], false);
    assert_eq!(
        svc.queue_update(&json!({"action":"check","force":1})).0,
        400
    );
}

#[test]
fn update_storage_boundaries_are_strict() {
    let mut storage = updater::Storage {
        capacity: 120 << 20,
        available: 41 << 20,
        temporary: 40 << 20,
        shared: 41 << 20,
        writable: true,
    };
    assert_eq!(storage.survey().unwrap(), (false, "/dev/shm"));
    storage.capacity -= 1;
    assert_eq!(storage.survey().unwrap(), (true, "/tmp"));
    storage.available = 20 << 20;
    assert_eq!(storage.survey().unwrap_err().kind(), "not_enough_space");
    storage.writable = false;
    assert_eq!(storage.survey().unwrap_err().kind(), "not_writable");
}

#[test]
fn http_config_set_keeps_the_published_change_when_persistence_fails() {
    let (dir, mut services) = new_services();
    let path = "/api/v2/valetudo/config/customizations";
    dir.close().unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    services.on_change(move |change| tx.send(change).unwrap());
    let result =
        services.request_http("PUT", path, &json!({"friendlyName":"Kitchen","ignored":42}));
    assert_eq!(result, Some((200, Value::Null)));
    assert!(matches!(rx.try_recv(), Ok(Change::FriendlyName)));
    let (_, settings) = services.request_http("GET", path, &Value::Null).unwrap();
    assert_eq!(settings, json!({"friendlyName":"Kitchen"}));
}

#[test]
fn http_ntp_projection_preserves_missing_fields_and_drops_extras_on_disk() {
    let (dir, mut services) = new_services();
    let path = "/api/v2/ntpclient/config";
    let result = services.request_http("PUT", path, &json!({"enabled":false,"unknown":true}));
    assert_eq!(result, Some((200, Value::Null)));
    let saved: Value =
        serde_json::from_slice(&std::fs::read(dir.path().join("config.json")).unwrap()).unwrap();
    assert_eq!(saved["ntpClient"], json!({"enabled":false}));
    assert_eq!(
        services.request_http("GET", path, &Value::Null).unwrap().1,
        saved["ntpClient"]
    );
}

#[test]
fn original_scheduler_clock_and_action_traces() {
    // First sample crosses from Saturday to Sunday. Keep decimal JSON
    // representations to exercise JS Number equality after a config reload.
    let sunday = 3 * 86_400_000_i64;
    let mut timers = json!({});
    for minute in 0..60 {
        let id = format!("room-{minute}");
        timers[&id] = json!({"id":id,"enabled":true,"hour":0,"minute":minute,"dow":[0],
            "action":{"type":"segment_cleanup","params":{"segment_ids":[id]}}});
    }
    timers["previous"] = json!({"id":"previous","enabled":true,"hour":23,"minute":59,"dow":[6],
        "action":{"type":"full_cleanup"}});
    // Old configurations may use integer property names alongside UUIDs.
    for id in ["20", "2", "01", "4294967295"] {
        timers[id] = json!({"id":id,"enabled":true,"hour":23,"minute":59,"dow":[6],
            "action":{"type":"segment_cleanup","params":{"segment_ids":[id]}}});
    }
    timers["decimal"] = json!({"id":"decimal","enabled":true,"hour":0.0,"minute":0.0,"dow":[0.0],
        "action":{"type":"segment_cleanup","params":{"segment_ids":["2","1"],"custom_order":true,"iterations":2.0}},
        "pre_actions":[{"type":"operation_mode_control","params":{"value":"vacuum"}},
            {"type":"fan_speed_control","params":{"value":"high"}},
            {"type":"water_usage_control","params":{"value":"low"}}]});
    for (id, enabled, dow, preset) in [
        ("disabled", json!(false), json!([0]), "fan_speed_control"),
        ("wrong_type", json!(1), json!([0]), "fan_speed_control"),
        ("string_day", json!(true), json!(["0"]), "fan_speed_control"),
        ("unknown", json!(true), json!([0]), "unknown"),
    ] {
        timers[id] = json!({"id":id,"enabled":enabled,"hour":0,"minute":0,"dow":dow,
            "action":{"type":"full_cleanup"},"pre_actions":[{"type":preset,"params":{"value":"low"}}]});
    }
    let samples = [
        (0, true, None, false),
        (0, true, Some(sunday), false),
        (0, true, Some(sunday), true),
        (60_000, false, Some(sunday), false),
        (60_000, false, None, false),
        (119_999, false, None, false),
        (180_001, false, None, false),
        (60_000, false, None, false),
        (3_660_000, false, None, false),
        (60_000, false, None, false),
        (3_660_001, false, None, false),
        (60_000, false, Some(sunday + 60_000), true),
        (60_000, true, None, true),
        (604_860_000, true, Some(sunday), false),
    ];
    let steps = samples.map(|(delta, embedded, build, synced)| {
        json!({"now":sunday+delta,"embedded":embedded,"build":build,"synced":synced})
    });
    let input: Value = serde_json::from_str(include_str!("../tests/scheduler-input.json")).unwrap();
    assert_eq!(input, json!({"timers":timers,"steps":steps}));
    let reference: Vec<Value> =
        serde_json::from_str(include_str!("../tests/scheduler-output.json")).unwrap();
    assert_eq!(reference.len(), steps.len());
    assert_eq!(reference[8].as_array().unwrap().len(), 59);
    let (_dir, mut svc) = new_services();
    svc.config.settings["timers"] = timers;
    let mut trace = Vec::new();
    for (step, expected) in steps.iter().zip(reference) {
        svc.config.settings["embedded"] = step["embedded"].clone();
        svc.build_ms = step["build"].as_i64();
        svc.ntp.state = if step["synced"] == true {
            json!({"__class":"ValetudoNTPClientSyncedState"})
        } else {
            Value::Null
        };
        let actual: Vec<_> = svc
            .evaluate_timers(step["now"].as_i64().unwrap())
            .into_iter()
            .map(|job| {
                let mut trace = job.presets;
                trace.push(job.cleanup.unwrap());
                trace
            })
            .collect();
        assert_eq!(json!(actual), expected, "{step}");
        trace.push(actual);
    }
    if std::env::var_os("VALETUDO_TRACE_OUTPUT").is_some() {
        println!("CLOCK {}", json!(trace));
    }
}

#[test]
fn fallback_mqtt_redacts_private_json_and_restores_absent_fields() {
    let (_dir, mut svc) = new_services();
    let route = "/api/v2/valetudo/config/interfaces/mqtt";
    let mut settings = svc.config()["mqtt"].clone();
    let auth = &mut settings["connection"]["authentication"];
    auth["credentials"] = json!({"enabled":false,"username":["synthetic"]});
    auth["clientCertificate"] =
        json!({"enabled":false,"key":{"private":"synthetic"},"certificate":0});
    assert_eq!(svc.request_http("PUT", route, &settings).unwrap().0, 200);
    let mut public = svc.request_http("GET", route, &Value::Null).unwrap().1;
    assert!(!public.to_string().contains("synthetic"));
    let auth = &mut public["connection"]["authentication"];
    assert_eq!(auth["credentials"]["username"], "<redacted>");
    assert_eq!(auth["clientCertificate"]["key"], "<redacted>");
    assert_eq!(auth["clientCertificate"]["certificate"], 0);
    auth["credentials"]["password"] = json!("<redacted>");
    assert_eq!(svc.request_http("PUT", route, &public).unwrap().0, 200);
    assert_eq!(svc.config()["mqtt"], settings);
}

#[cfg(unix)]
mod updater_jobs;

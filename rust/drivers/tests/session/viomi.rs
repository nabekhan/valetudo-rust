use super::*;
use tokio::time::Instant;
use valetudo_drivers::viomi::{Update, Viomi};

async fn connected(name: &str) -> (Session, Peer, Viomi) {
    let (session, _, cloud, driver) = connected_with_local(name).await;
    (session, cloud, driver)
}
async fn connected_with_local(name: &str) -> (Session, Peer, Peer, Viomi) {
    let (mut session, local, cloud) = setup(name).await;
    local.packet(25, None).await;
    assert_eq!(event(&mut session).await, Event::LocalReady);
    cloud.packet(42, None).await;
    cloud.receive().await;
    assert_eq!(event(&mut session).await, Event::CloudConnected);
    let driver = Viomi::new(session.client.clone(), false).unwrap();
    (session, local, cloud, driver)
}
fn events(driver: &mut Viomi) -> Value {
    driver
        .drain_updates()
        .map(|u| {
            json!(match u {
                Update::Attributes => "attributes".to_owned(),
                Update::Map => "map".to_owned(),
                Update::ErrorState(msg) => msg,
                Update::ConsumableDepleted { kind, sub_type } =>
                    format!("consumable_depleted_{kind}_{sub_type}"),
            })
        })
        .collect()
}

async fn serve(peer: &mut Peer, step: &Value) {
    let mut calls = step["wire"].as_array().unwrap().clone();
    while !calls.is_empty() {
        let req = peer.message().await;
        let idx = if step["method"] == "getQuirks" {
            calls
                .iter()
                .position(|c| c["params"] == req["params"])
                .unwrap()
        } else {
            0
        };
        let call = calls.remove(idx);
        assert_eq!(req["method"], call["method"], "{step}");
        assert_eq!(req["params"], call["params"], "{step}");
        peer.reply(&req, call["result"].clone()).await;
    }
}
fn map_data(file: &str) -> Vec<u8> {
    std::fs::read(format!(
        "../../backend/test/lib/robots/3irobotix/res/map/{file}.bin"
    ))
    .unwrap()
}

async fn replay(driver: &mut Viomi, step: &Value) -> valetudo_drivers::viomi::Result<Value> {
    if let Some(data) = step.get("input") {
        driver.handle(Event::State(data.clone())).await?;
    } else if step["poll"] == true {
        driver.handle(Event::PollState).await?;
    } else if step["mapPoll"] == true {
        driver.handle(Event::PollMap).await?;
    } else if let Some(file) = step["file"].as_str() {
        let before = driver.map().clone();
        let changed = driver.upload(&map_data(file))?;
        assert_eq!(changed, step.get("metadata").is_some());
        if !changed {
            assert_eq!(driver.map(), &before);
        }
    } else {
        return driver
            .execute(
                step["key"].as_str().unwrap(),
                step["method"].as_str().unwrap(),
                &step["args"],
            )
            .await;
    }
    Ok(Value::Null)
}
#[tokio::test]
async fn original_models_state_events_maps_and_capabilities() {
    let fixture: Value = serde_json::from_str(include_str!("../viomi.json")).unwrap();
    let profiles = fixture.as_object().unwrap();
    assert_eq!(profiles.len(), 3);
    for (name, data) in profiles {
        let (session, mut local, mut peer, mut driver) = connected_with_local(name).await;
        let mut embedded = Viomi::new(session.client.clone(), true).unwrap();
        assert_eq!(driver.profile().identity(), data["identity"]);
        assert_eq!(json!(driver.attributes()), data["initial"]);
        for (d, key) in [(&driver, "caps"), (&embedded, "embedded")] {
            assert_eq!(
                d.capabilities().map(|c| json!(c.name)).collect::<Value>(),
                data[key]
            );
        }
        for cap in embedded.capabilities().collect::<Vec<_>>() {
            assert_eq!(
                embedded
                    .execute(&cap.name, "getProperties", &json!([]))
                    .await
                    .unwrap(),
                data["properties"][&cap.name]
            );
        }
        for step in data["steps"].as_array().unwrap() {
            let before = driver.next_map_poll();
            let revision = driver.map_revision();
            let started = Instant::now();
            let (res, ()) = tokio::join!(replay(&mut driver, step), async {
                if step["wire"][0]["options"]["interface"] == "local" {
                    serve(&mut local, step).await;
                } else {
                    serve(&mut peer, step).await;
                }
                if step["method"] == "setRoute" {
                    // Leave UDP live until the peer's reply has been consumed.
                    tokio::time::sleep(Duration::from_millis(25)).await;
                    tokio::time::pause();
                }
            });
            if step["method"] == "setRoute" {
                let elapsed = started.elapsed();
                tokio::time::resume();
                assert!(elapsed >= Duration::from_secs(6) && elapsed < Duration::from_secs(7));
            }
            match res {
                Ok(mut v) => {
                    assert!(step.get("error").is_none(), "{step}");
                    if step["method"] == "getStatistics" {
                        for point in v.as_array_mut().unwrap() {
                            chrono::DateTime::parse_from_rfc3339(
                                point["timestamp"].as_str().unwrap(),
                            )
                            .unwrap();
                            point.as_object_mut().unwrap().remove("timestamp");
                        }
                    }
                    if step["method"] == "getQuirks" {
                        v.as_array_mut()
                            .unwrap()
                            .sort_by_key(|v| v["id"].as_str().unwrap().to_owned());
                    }
                    assert_eq!(v, step["value"], "{name} {step}");
                }
                Err(e) => {
                    assert_eq!(json!(e.to_string()), step["error"], "{name} {step}");
                    assert_eq!(
                        matches!(e, valetudo_drivers::viomi::Error::Firmware(_)),
                        step["errorType"] == "RobotFirmwareError"
                    );
                }
            }
            if let Some(attrs) = step.get("attributes") {
                assert_eq!(json!(driver.attributes()), *attrs, "{name} {step}");
            }
            assert_eq!(events(&mut driver), step["events"], "{name} {step}");
            if step["mapPoll"] != true {
                assert_eq!(
                    before != driver.next_map_poll(),
                    step["polls"] == 1,
                    "{step}"
                );
            }
            if let Some(expected) = step.get("metadata") {
                let mut meta = driver.map()["metaData"].clone();
                let nonce = meta.as_object_mut().unwrap().remove("nonce").unwrap();
                assert_eq!(
                    uuid::Uuid::parse_str(nonce.as_str().unwrap())
                        .unwrap()
                        .get_version_num(),
                    4
                );
                assert_eq!(meta, *expected);
                assert_eq!(driver.map_revision(), revision + 1);
            } else {
                assert_eq!(driver.map_revision(), revision);
            }
        }
        if let Some(custom) = data.get("custom") {
            let options = serde_json::from_value(custom["overrides"].clone()).unwrap();
            let mut d = Viomi::with_presets(session.client.clone(), false, options).unwrap();
            d.apply(&custom["input"]).unwrap();
            assert_eq!(json!(d.attributes()), custom["attributes"]);
            tokio::join!(
                async {
                    for row in custom["presets"].as_array().unwrap() {
                        let key = row["key"].as_str().unwrap();
                        assert_eq!(
                            d.execute(key, "getPresets", &json!([])).await.unwrap(),
                            row["names"]
                        );
                        d.execute(key, "selectPreset", &json!(["custom"]))
                            .await
                            .unwrap();
                    }
                },
                serve(&mut peer, custom)
            );
        }
        session.shutdown().await.unwrap();
    }
}

async fn acknowledge_poll(cloud: &mut Peer) {
    let msg = cloud.message().await;
    assert_eq!(msg["method"], "set_uploadmap");
    assert_eq!(msg["params"], json!([2]));
    cloud.reply(&msg, json!(["ok"])).await;
}

fn assert_delay(driver: &Viomi, seconds: u64) {
    let remaining = driver
        .next_map_poll()
        .unwrap()
        .saturating_duration_since(Instant::now());
    let expected = Duration::from_secs(seconds);
    assert!(
        remaining <= expected && expected - remaining < Duration::from_millis(250),
        "{remaining:?} vs {expected:?}"
    );
}

#[tokio::test]
async fn cloud_properties_poll_queue_and_cooldown() {
    let (mut session, mut cloud, mut d) = connected(VI).await;
    for (id, key, v) in [
        (1, "battary_life", 45),
        (2, "run_state", 3),
        (3, "run_state", 4),
    ] {
        cloud
            .packet(
                42,
                Some(json!({"id":id,"method":format!("prop.{key}"),"params":[v]})),
            )
            .await;
        let msg = event(&mut session).await;
        assert_eq!(msg, Event::State(json!({(key):v})));
        assert_eq!(d.handle(msg).await.unwrap(), None);
    }
    assert_eq!(
        events(&mut d),
        json!(["attributes", "attributes", "attributes"])
    );
    assert_eq!(d.attributes()[3]["flag"], "none");
    assert_eq!(d.attributes()[4]["value"], "returning");
    for delay in [0, 2] {
        let request = d.next_event(&mut session.events).await.unwrap();
        assert_eq!(request, Event::PollMap);
        let (result, ()) = tokio::join!(d.handle(request), acknowledge_poll(&mut cloud));
        result.unwrap();
        assert_delay(&d, delay);
    }
    d.low_memory = true;
    d.apply(&json!({"run_state":5})).unwrap();
    for delay in [4, 4, 4, 60] {
        let (result, ()) = tokio::join!(d.poll_map(), acknowledge_poll(&mut cloud));
        result.unwrap();
        assert_delay(&d, delay);
    }
    assert_eq!(
        d.handle(Event::CloudConnected).await.unwrap(),
        Some(Event::CloudConnected)
    );
    session.shutdown().await.unwrap();
}

#[tokio::test]
async fn map_failures_back_off_and_never_fall_back_to_local() {
    use valetudo_drivers::viomi::Error::Transport;
    let (mut session, local, mut cloud) = setup(VI).await;
    local.packet(25, None).await;
    assert_eq!(event(&mut session).await, Event::LocalReady);
    let mut d = Viomi::new(session.client.clone(), false).unwrap();
    assert!(matches!(
        d.poll_map().await,
        Err(Transport(Error::Disconnected(_)))
    ));
    assert_delay(&d, 30);
    cloud.packet(42, None).await;
    cloud.receive().await;
    assert_eq!(event(&mut session).await, Event::CloudConnected);
    tokio::time::pause();
    let started = Instant::now();
    assert!(matches!(
        d.poll_map().await,
        Err(Transport(Error::Timeout(_)))
    ));
    assert!((2000..=2005).contains(&started.elapsed().as_millis()));
    assert_delay(&d, 30);
    assert_eq!(
        d.next_event(&mut session.events).await,
        Some(Event::CloudDisconnected)
    );
    assert_eq!(
        d.next_event(&mut session.events).await,
        Some(Event::PollMap)
    );
    assert!((5000..=5005).contains(&started.elapsed().as_millis()));
    assert_eq!(
        d.next_event(&mut session.events).await,
        Some(Event::PollMap)
    );
    assert!((32000..=32010).contains(&started.elapsed().as_millis()));
    tokio::time::resume();
    assert_eq!(cloud.message().await["params"], json!([2]));
    session.shutdown().await.unwrap();
}

#[tokio::test]
async fn fds_uploads_and_invalid_maps_preserve_last_publication() {
    use axum::{body::Body, http::Request};
    use tower::ServiceExt;
    let (session, _, mut d) = connected(VI).await;
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let router = upload_router(move |upload| {
        tx.send(upload).unwrap();
        async {}
    });
    let bytes = map_data("viomi_v6_41_virtual_restrictions_and_active_zones");
    let req = Request::put("/api/miio/fds_upload_handler?suffix=urls&index=1")
        .header("content-length", bytes.len())
        .body(Body::from(bytes.clone()))
        .unwrap();
    assert_eq!(router.oneshot(req).await.unwrap().status(), 200);
    let upload = rx.recv().await.unwrap();
    assert_eq!(upload.query["index"], "1");
    assert!(d.upload(&upload.data).unwrap());
    let first = d.map().clone();
    assert_eq!(events(&mut d), json!(["map"]));
    assert_eq!(first["metaData"]["vendorMapId"], 1668175879);
    assert!(d.upload(b"not a zlib stream").is_err());
    assert!(d.upload(&bytes[..bytes.len() - 1]).is_err());
    assert!(d.parse_map(&[3, 0, 0, 0, 1, 2, 3, 4]).is_err());
    assert!(!d.parse_map(&[0; 8]).unwrap());
    assert!(!d.upload(&map_data("converted_3290_no_id")).unwrap());
    assert_eq!(d.map(), &first);
    assert_eq!(d.map_revision(), 1);
    assert_eq!(events(&mut d), json!([]));
    assert!(d.upload(&bytes).unwrap());
    assert_ne!(d.map()["metaData"]["nonce"], first["metaData"]["nonce"]);
    assert_eq!(d.map_revision(), 2);
    session.shutdown().await.unwrap();
}

#[tokio::test]
async fn huge_map_slows_active_polling_even_after_reset() {
    let (session, mut peer, mut d) = connected(VI).await;
    // Temporary map with 250 x 250 floor cells at 5 cm per pixel.
    let mut buf = vec![0u8; 88];
    buf[0] = 3;
    buf[60..64].copy_from_slice(&250u32.to_le_bytes());
    buf[64..68].copy_from_slice(&250u32.to_le_bytes());
    buf[84..88].copy_from_slice(&0.05f32.to_le_bytes());
    buf.resize(88 + 250 * 250, 1);
    assert!(d.parse_map(&buf).unwrap());
    assert_eq!(d.map()["metaData"]["totalLayerArea"], 1_562_500);
    d.clear_map();
    d.low_memory = true;
    d.apply(&json!({"run_state":3})).unwrap();
    let (result, ()) = tokio::join!(d.poll_map(), acknowledge_poll(&mut peer));
    result.unwrap();
    assert_delay(&d, 8);
    session.shutdown().await.unwrap();
}

#[tokio::test]
async fn embedded_snapshots_and_model_boundaries() {
    use valetudo_drivers::{
        viomi::Error as DriverError,
        wifi::{Link, Wifi},
    };
    let (s, _, _) = setup(RR).await;
    assert!(Viomi::new(s.client.clone(), true).is_err());
    s.shutdown().await.unwrap();
    let info = DeviceInfo::from_files(|path| {
        (path == "/etc/miio/device.conf").then(|| "model=viomi.vacuum.v9".into())
    });
    assert!(Model::select("auto", true, &info).is_err());
    let complete = DeviceInfo::from_files(|path| {
        (path == "/etc/miio/device.conf")
            .then(|| "did=-1\nkey=synthetic\nmodel=viomi.vacuum.v9".into())
    });
    let model = Model::select("auto", true, &complete).unwrap();
    assert_eq!(model.profile().implementation, VI);
    for (name, missing) in [
        (VI, "CleanRouteControlCapability"),
        ("ViomiV7ValetudoRobot", "VoicePackManagementCapability"),
    ] {
        let (session, _, _) = setup(name).await;
        let mut d = Viomi::new(session.client.clone(), true).unwrap();
        assert!(matches!(
            d.execute(missing, "getProperties", &json!([])).await,
            Err(DriverError::Unsupported(..))
        ));
        assert_eq!(
            d.device_paths(),
            ("/etc/miio/device.conf", "/etc/miio/device.token")
        );
        assert_eq!(
            d.properties(|path| {
                assert_eq!(path, "/etc/YMsave01/os-release");
                Some("VIOMI_VERSION=1.2_0047\n".into())
            }),
            json!({"firmwareVersion":"0047"})
        );
        let carpet = "CarpetModeControlCapability";
        d.load_carpet_config("m_carpet_turbo=0 \nm_carpet_turbo=1");
        assert!(d.execute(carpet, "isEnabled", &json!([])).await.is_err());
        d.load_carpet_config("key=2\r\nm_carpet_turbo=1 \r\n");
        d.load_carpet_config("m_carpet_turbo=0");
        assert_eq!(
            d.execute(carpet, "isEnabled", &json!([])).await.unwrap(),
            true
        );
        assert!(matches!(
            d.execute("WifiScanCapability", "scan", &json!([])).await,
            Err(DriverError::WifiUnavailable)
        ));
        d.wifi = Some(Wifi::new(
            || Link {
                stdout:
                    "Connected to 12:34:56:aa:bb:cc (on wlan0)\n SSID: Fixture\n signal: -31 dBm"
                        .into(),
                addresses: vec!["192.0.2.1".into()],
            },
            || async { Ok("BSS 12:34:56:aa:bb:cc\n signal: -55.5 dBm\n SSID: Test".into()) },
        ));
        let scan = d
            .execute("WifiScanCapability", "scan", &json!([]))
            .await
            .unwrap();
        assert_eq!(scan[0]["details"]["ssid"], "Test");
        let link = d
            .execute("WifiConfigurationCapability", "getWifiStatus", &json!([]))
            .await
            .unwrap();
        assert_eq!(link["details"]["ips"], json!(["192.0.2.1"]));
        session.shutdown().await.unwrap();
    }
}

async fn reject(peer: &mut Peer, method: &str) {
    let msg = peer.message().await;
    assert_eq!(msg["method"], method);
    peer.packet(
        42,
        Some(json!({"id":msg["id"],"error":{"code":-1,"message":"busy"}})),
    )
    .await;
}
#[tokio::test]
async fn failed_commands_preserve_resume_and_refresh_only_attempted_edits() {
    use valetudo_drivers::viomi::Error::Transport;
    let (session, mut peer, mut d) = connected(VI).await;
    d.upload(&map_data("viomi_v6_41_no_path")).unwrap();
    let basic = "BasicControlCapability";
    let segment = json!([[{"id":"17"}],{"iterations":1}]);
    let (result, ()) = tokio::join!(
        d.execute(
            "MapSegmentationCapability",
            "executeSegmentAction",
            &segment
        ),
        async {
            let m = peer.message().await;
            assert_eq!(m["params"], json!([0, 1, 1, 17]));
            peer.reply(&m, json!(["ok"])).await;
        }
    );
    result.unwrap();
    let none = json!([]);
    for (name, method, expected) in [
        (basic, "home", "set_charge"),
        (basic, "stop", "set_mode"),
        ("MapResetCapability", "reset", "set_resetmap"),
        ("CarpetModeControlCapability", "enable", "set_carpetturbo"),
    ] {
        let (result, ()) =
            tokio::join!(d.execute(name, method, &none), reject(&mut peer, expected));
        assert!(matches!(result, Err(Transport(Error::Firmware { .. }))));
    }
    assert_eq!(
        d.execute("CarpetModeControlCapability", "isEnabled", &none)
            .await
            .unwrap(),
        true
    );
    assert_eq!(d.map_revision(), 1);
    let (result, ()) = tokio::join!(d.execute(basic, "start", &none), async {
        let m = peer.message().await;
        assert_eq!(m["method"], "set_mode_withroom");
        assert_eq!(m["params"], json!([0, 1, 1, 17]));
        peer.reply(&m, json!(["ok"])).await;
    });
    result.unwrap();
    let args = json!([{"id":"17"},"Home"]);
    let (result, ()) = tokio::join!(
        d.execute("MapSegmentRenameCapability", "renameSegment", &args),
        reject(&mut peer, "rename_room")
    );
    assert!(matches!(result, Err(Transport(Error::Firmware { .. }))));
    assert!(d.next_map_poll().is_none());
    let args = json!([{"id":"17"},{"id":"18"}]);
    let (result, ()) = tokio::join!(
        d.execute("MapSegmentEditCapability", "joinSegments", &args),
        reject(&mut peer, "arrange_room")
    );
    assert!(matches!(result, Err(Transport(Error::Firmware { .. }))));
    assert_delay(&d, 0);
    session.shutdown().await.unwrap();
}

#[tokio::test]
async fn room_edit_timeout_and_retry_schedule() {
    use valetudo_drivers::viomi::Error::Transport;
    let (session, mut peer, mut d) = connected(VI).await;
    d.upload(&map_data("converted_3790")).unwrap();
    tokio::time::pause();
    let start = Instant::now();
    let result = d
        .execute(
            "MapSegmentEditCapability",
            "splitSegment",
            &json!([{"id":1},{"x":580,"y":600},{"x":727,"y":735}]),
        )
        .await;
    assert!(matches!(result, Err(Transport(Error::Timeout(_)))));
    assert!((5000..=5005).contains(&start.elapsed().as_millis()));
    assert_delay(&d, 0);
    tokio::time::resume();
    assert_eq!(peer.message().await["method"], "arrange_room");
    session.shutdown().await.unwrap();
}

#[tokio::test]
async fn persistent_map_retries_until_confirmation() {
    let (session, mut peer, mut d) = connected(VI).await;
    let args = json!([]);
    let (result, ()) = tokio::join!(
        d.execute("PersistentMapControlCapability", "enable", &args),
        async {
            let msg = peer.message().await;
            assert_eq!(msg["method"], "set_remember");
            peer.reply(&msg, json!(["ok"])).await;
            let mut previous = None;
            for remembered in [0, 0, 1] {
                let msg = peer.message().await;
                if let Some(start) = previous {
                    assert!(Instant::now() - start >= Duration::from_millis(100));
                }
                assert_eq!(msg["method"], "get_prop");
                previous = Some(Instant::now());
                peer.reply(&msg, json!([1, 0, 0, 81, 1, 0, 0, 0, 1, 11, remembered]))
                    .await;
            }
        }
    );
    assert_eq!(result.unwrap(), Value::Null);
    assert_eq!(
        events(&mut d),
        json!(["attributes", "attributes", "attributes"])
    );
    session.shutdown().await.unwrap();
}

#[tokio::test]
async fn original_telemetry_transitions() {
    for model in [VI, "ViomiV6ValetudoRobot"] {
        let cases = telemetry(model);
        assert_eq!(cases.len(), 124);
        let (session, _peer, mut driver) = connected(model).await;
        for case in cases {
            let input = &case["input"];
            let before = driver.next_map_poll();
            let error = driver.apply(&case["input"]).err().map(|e| e.to_string());
            assert_eq!(json!(error), case["error"], "{model} {input}");
            assert_eq!(
                json!(driver.attributes()),
                case["attributes"],
                "{model} {input}"
            );
            assert_eq!(events(&mut driver), case["events"], "{model} {input}");
            assert_eq!(
                before != driver.next_map_poll(),
                case["polls"] == 1,
                "{model} {input}"
            );
        }
        session.shutdown().await.unwrap();
    }
}

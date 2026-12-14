use super::*;
use std::sync::LazyLock;
use valetudo_drivers::roborock::{self as rr, Roborock, Update};

static FIXTURE: LazyLock<Value> =
    LazyLock::new(|| serde_json::from_str(include_str!("../roborock.json")).unwrap());

#[test]
fn original_error_catalog() {
    for case in FIXTURE["errors"].as_array().unwrap() {
        assert_eq!(rr::robot_error(case.get("code")), case["result"], "{case}");
    }
}
fn events(driver: &mut Roborock) -> Value {
    driver
        .drain_updates()
        .map(|e| {
            json!(match e {
                Update::Map => "map".to_string(),
                Update::Attributes => "attributes".to_string(),
                Update::ErrorState(s) => s,
                Update::ConsumableDepleted { kind, sub_type } =>
                    format!("consumable_depleted_{kind}_{sub_type}"),
                Update::Processed(id) => format!("processed:{id}"),
                other => panic!("unexpected {other:?}"),
            })
        })
        .collect()
}
fn verify_state(d: &mut Roborock, case: &Value) {
    let before = d.next_map_poll();
    let error = d.apply(&case["input"]).err().map(|e| e.to_string());
    assert_eq!(json!(error), case["error"], "{case}");
    assert_eq!(json!(d.attributes()), case["attributes"], "{case}");
    assert_eq!(events(d), case["events"], "{case}");
    assert_eq!(d.next_map_poll() != before, case["polls"] == 1, "{case}");
    let lab = d
        .lab_status
        .map(|s| json!({"persistentMapEnabled":s.persistent,"multiMapEnabled":s.multi}));
    let map = d
        .map_status
        .map(|s| json!({"mapPresent":s.present,"segmentsPresent":s.segments,"mapSlotId":s.slot}));
    assert_eq!(json!(lab), case["lab"]);
    assert_eq!(json!(map), case["map"]);
}
async fn replay(d: &mut Roborock, local: &mut Peer, cloud: &mut Peer, case: &Value) {
    if let Some(input) = case.get("before") {
        d.apply(input).unwrap();
        d.drain_updates().for_each(drop);
    }
    let method = case["method"].as_str().unwrap();
    let cap = case["name"].as_str().unwrap();
    let before = d.next_map_poll();
    let serve = async {
        let mut pending = case["wire"].as_array().unwrap().clone();
        while !pending.is_empty() {
            let peer = if pending[0]["options"]["interface"] == "local" {
                &mut *local
            } else {
                &mut *cloud
            };
            let message = peer.message().await;
            // Quirk getters run concurrently.
            let index = if method == "getQuirks" {
                pending
                    .iter()
                    .position(|v| v["method"] == message["method"])
                    .unwrap()
            } else {
                0
            };
            let call = pending.remove(index);
            assert_eq!(message["method"], call["method"], "{case}");
            assert_eq!(message["params"], call["params"], "{case}");
            peer.reply(&message, call["result"].clone()).await;
        }
    };
    let (result, ()) = tokio::join!(d.execute(cap, method, &case["args"]), serve);
    match result {
        Err(e) => assert_eq!(json!(e.to_string()), case["error"], "{case}"),
        Ok(mut value) => {
            assert!(case.get("error").is_none(), "{case}");
            if method == "getStatistics" {
                for p in value.as_array_mut().unwrap() {
                    let ts = p.as_object_mut().unwrap().remove("timestamp").unwrap();
                    chrono::DateTime::parse_from_rfc3339(ts.as_str().unwrap()).unwrap();
                }
            }
            if method == "getQuirks" {
                value
                    .as_array_mut()
                    .unwrap()
                    .sort_by_key(|q| q["id"].as_str().unwrap().to_owned());
            }
            assert_eq!(value, case["value"], "{case}");
        }
    }
    assert_eq!(events(d), case["events"], "{case}");
    assert_eq!(d.next_map_poll() != before, case["polls"] == 1, "{case}");
}
#[tokio::test]
async fn original_models_state_and_capabilities() {
    let models = FIXTURE["models"].as_object().unwrap();
    assert_eq!(models.len(), 15);
    for (name, fixture) in models {
        let (mut session, mut local, mut cloud) = setup(name).await;
        local.packet(42, None).await;
        assert_eq!(event(&mut session).await, Event::LocalReady);
        cloud.packet(42, None).await;
        cloud.receive().await;
        assert_eq!(event(&mut session).await, Event::CloudConnected);
        let mut driver = Roborock::new(session.client.clone(), false).unwrap();
        assert_eq!(driver.profile().identity(), fixture["identity"]);
        assert_eq!(
            driver.properties(|_| panic!("standalone file access")),
            json!({})
        );
        let mut embedded = Roborock::new(session.client.clone(), true).unwrap();
        assert_eq!(
            embedded.properties(|path| FIXTURE["firmware"][path].as_str().map(str::to_owned)),
            fixture["properties"],
            "{name}"
        );
        assert_eq!(embedded.properties(|_| None), json!({}));
        assert_eq!(
            json!([embedded.device_paths(false), embedded.device_paths(true)]),
            fixture["paths"]
        );
        let names = embedded
            .capabilities()
            .map(|c| c.name.as_str())
            .collect::<Vec<_>>();
        assert_eq!(json!(names), fixture["embedded"], "{name}");
        for cap in names {
            let props = embedded
                .execute(cap, "getProperties", &json!([]))
                .await
                .unwrap();
            assert_eq!(
                props,
                fixture["capProperties"]
                    .get(cap)
                    .cloned()
                    .unwrap_or(json!({})),
                "{name}/{cap}"
            );
        }
        driver.timezone_offset = Some(FIXTURE["offset"].as_i64().unwrap() as i32);
        assert_eq!(
            driver
                .capabilities()
                .map(|c| json!(c.name))
                .collect::<Value>(),
            fixture["capabilities"],
            "{name}"
        );
        assert_eq!(json!(driver.attributes()), fixture["initial"], "{name}");
        for case in fixture["states"].as_array().unwrap() {
            verify_state(&mut driver, case)
        }
        for case in fixture["commands"].as_array().unwrap() {
            replay(&mut driver, &mut local, &mut cloud, case).await;
        }
        session.shutdown().await.unwrap();
    }
}

async fn connected(name: &str) -> (Session, Peer, Roborock) {
    let (mut session, _, cloud) = setup(name).await;
    cloud.packet(42, None).await;
    cloud.receive().await;
    assert_eq!(event(&mut session).await, Event::CloudConnected);
    let driver = Roborock::new(session.client.clone(), false).unwrap();
    (session, cloud, driver)
}

async fn firmware_error(cloud: &mut Peer, method: &str) {
    let m = cloud.message().await;
    assert_eq!(m["method"], method);
    cloud
        .packet(
            42,
            Some(json!({"id":m["id"],"error":{"code":-17,"message":"Busy"}})),
        )
        .await;
}
fn check_delay(d: &Roborock, start: tokio::time::Instant, seconds: u64) {
    let deadline = d.next_map_poll().unwrap();
    let delay = Duration::from_secs(seconds);
    assert!(start + delay <= deadline && deadline <= tokio::time::Instant::now() + delay);
}

#[tokio::test]
async fn original_upload_rename_and_poll_sequence() {
    let (session, mut cloud, mut d) = connected(RR).await;
    let mut previous = d.map()["metaData"]["nonce"].clone();
    for step in FIXTURE["maps"].as_array().unwrap() {
        let serve = async {
            for call in step["wire"].as_array().unwrap() {
                let m = cloud.message().await;
                assert_eq!(m["method"], call["method"]);
                assert_eq!(m["params"], call["params"]);
                cloud.reply(&m, call["result"].clone()).await;
            }
        };
        let run = async {
            if let Some(file) = step["file"].as_str() {
                let data = std::fs::read(format!(
                    "../../backend/test/lib/robots/roborock/res/map/{file}.bin"
                ))
                .unwrap();
                let updated = if data.starts_with(&[31, 139]) {
                    use axum::{body::Body, http::Request};
                    use tower::ServiceExt;
                    let (tx, mut rx) = tokio::sync::mpsc::channel(1);
                    let router = upload_router(move |upload| {
                        let tx = tx.clone();
                        async move {
                            tx.send(upload).await.unwrap();
                        }
                    });
                    let request = Request::put("/api/miio/fds_upload_handler/room_map_2?index=2")
                        .header("content-length", data.len())
                        .body(Body::from(data))
                        .unwrap();
                    assert_eq!(router.oneshot(request).await.unwrap().status(), 200);
                    let upload = rx.recv().await.unwrap();
                    assert_eq!(upload.filename.as_deref(), Some("room_map_2"));
                    d.upload(upload).await.unwrap()
                } else {
                    d.parse_map(&data).await.unwrap()
                };
                assert!(updated);
                let map = d.map();
                let mut meta = map["metaData"].clone();
                let nonce = meta.as_object_mut().unwrap().remove("nonce").unwrap();
                assert_ne!(nonce, previous);
                previous = nonce;
                assert_eq!(meta, step["meta"]);
                let segments = map["layers"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .filter(|l| l["type"] == "segment")
                    .map(|l| l["metaData"].clone())
                    .collect::<Value>();
                assert_eq!(segments, step["segments"]);
                assert_eq!(step["updates"], 1);
                assert_eq!(events(&mut d), json!(["map"]));
            } else if let Some(args) = step.get("args") {
                let before = d.next_map_poll();
                d.execute("MapSegmentRenameCapability", "renameSegment", args)
                    .await
                    .unwrap();
                assert_ne!(d.next_map_poll(), before);
                assert_eq!(step["polls"], 1);
            } else {
                d.apply(&json!({"state":step["state"],"in_cleaning":0}))
                    .unwrap();
                let start = tokio::time::Instant::now();
                assert_eq!(d.poll_map().await.unwrap(), step["result"]);
                check_delay(&d, start, step["interval"].as_u64().unwrap());
                assert_eq!(events(&mut d), json!(["attributes"]));
            }
        };
        tokio::join!(run, serve);
    }
    assert!(!d.parse_map(b"junk").await.unwrap());
    assert!(d.parse_map(b"rr").await.is_err());
    assert!(d.parse_map(&[31, 139, 0]).await.is_err());
    assert_eq!(previous, d.map()["metaData"]["nonce"]);
    assert!(d.drain_updates().next().is_none());
    let start = tokio::time::Instant::now();
    let (result, ()) = tokio::join!(d.poll_map(), firmware_error(&mut cloud, "get_map_v1"));
    assert!(
        matches!(result,Err(rr::Error::Transport(Error::Firmware{response,..})) if response["code"]==-17)
    );
    check_delay(&d, start, 30);
    d.apply(&json!({"map_status":23})).unwrap();
    let args = json!([]);
    let (reset, ()) = tokio::join!(
        d.execute("MapResetCapability", "reset", &args),
        firmware_error(&mut cloud, "del_map")
    );
    assert_eq!(reset.unwrap_err().to_string(), "Busy");
    assert_eq!(previous, d.map()["metaData"]["nonce"]);
    assert_eq!(d.map_revision(), 5);
    let (reset, ()) = tokio::join!(d.execute("MapResetCapability", "reset", &args), async {
        let m = cloud.message().await;
        assert_eq!(m["params"], json!([5]));
        cloud.reply(&m, json!(["ok"])).await;
    });
    reset.unwrap();
    assert_eq!(d.map()["metaData"]["defaultMap"], true);
    assert_eq!(d.map_revision(), 6);
    session.shutdown().await.unwrap();
}

#[tokio::test]
async fn gen4_events_apply_and_trigger_polls() {
    let (mut session, mut cloud, mut d) = connected(RR).await;
    let msg = json!({"id":100,"method":"properties_changed","params":[
        {"siid":2,"piid":1,"value":5},
        {"siid":3,"piid":1,"value":79},
        {"siid":2,"piid":3,"value":102},
        {"siid":8,"piid":3,"value":9}
    ]});
    cloud.packet(43, Some(msg)).await;
    assert_eq!(cloud.message().await, json!({"id":100,"result":"ok"}));
    for _ in 0..4 {
        assert!(d.handle(event(&mut session).await).await.unwrap().is_none());
    }
    assert!(d.next_map_poll().unwrap() <= tokio::time::Instant::now());
    assert_eq!(d.status()["error"], rr::robot_error(Some(&json!(9))));
    assert_eq!(
        events(&mut d),
        json!([
            "attributes",
            "attributes",
            "attributes",
            "Dustbin missing",
            "attributes"
        ])
    );
    for (id, method, expected) in [
        (101, "event.bin_full", Update::DustBinFull),
        (102, "event.remind_to_save_map", Update::PendingMapChange),
    ] {
        cloud
            .packet(43, Some(json!({"id":id,"method":method,"params":[]})))
            .await;
        assert_eq!(cloud.message().await["result"], "ok");
        d.handle(event(&mut session).await).await.unwrap();
        assert_eq!(d.drain_updates().next(), Some(expected));
    }
    cloud
        .packet(
            43,
            Some(json!({"id":103,"method":"event.segment_map_done","params":[]})),
        )
        .await;
    assert_eq!(cloud.message().await["result"], "ok");
    for (cmd, params, reply) in [
        ("get_fresh_map_v1", json!([]), json!(["ok"])),
        (
            "get_status",
            json!({}),
            json!([{"state":8,"battery":100,"in_cleaning":0}]),
        ),
    ] {
        let input = event(&mut session).await;
        let (r, ()) = tokio::join!(d.handle(input), async {
            let m = cloud.message().await;
            assert_eq!(m["method"], cmd);
            assert_eq!(m["params"], params);
            cloud.reply(&m, reply).await;
        });
        assert!(r.unwrap().is_none());
    }
    assert_eq!(d.status()["value"], "docked");
    assert_eq!(d.status()["flag"], "none");
    session.shutdown().await.unwrap();
}

#[tokio::test]
async fn embedded_inputs_and_unsupported_capabilities() {
    use valetudo_drivers::wifi::{Link, Wifi};
    let (session, _, _) = setup("RoborockV1ValetudoRobot").await;
    let mut d = Roborock::new(session.client.clone(), true).unwrap();
    assert!(matches!(
        d.execute("WifiScanCapability", "scan", &json!([])).await,
        Err(rr::Error::Host(_))
    ));
    d.wifi = Some(Wifi::new(
        || Link {
            stdout: "Connected to 12:34:56:aa:bb:cc (on wlan0)\n SSID: Fixture\n signal: -31 dBm"
                .into(),
            addresses: ["::1", "192.0.2.3", "127.0.0.1", "192.0.2.2"]
                .map(String::from)
                .into(),
        },
        || async { Ok("BSS 12:34:56:aa:bb:cc\n signal: -55.5 dBm\n SSID: Test".into()) },
    ));
    let link = d
        .execute("WifiConfigurationCapability", "getWifiStatus", &json!([]))
        .await
        .unwrap();
    assert_eq!(link["details"]["ips"], json!(["192.0.2.2", "192.0.2.3"]));
    let scan = d
        .execute("WifiScanCapability", "scan", &json!([]))
        .await
        .unwrap();
    assert_eq!(scan[0]["details"], json!({"ssid":"Test","signal":-55.5}));
    assert!(matches!(
        d.execute(
            "WaterUsageControlCapability",
            "selectPreset",
            &json!(["off"])
        )
        .await,
        Err(rr::Error::Unsupported(..))
    ));
    assert!(matches!(
        d.execute("LocateCapability", "start", &json!([])).await,
        Err(rr::Error::Unsupported(..))
    ));
    assert!(
        d.parse_map(include_bytes!(
            "../../../../backend/test/lib/robots/roborock/res/map/S5_FW2008_with_segments.bin"
        ))
        .await
        .unwrap()
    );
    assert_eq!(events(&mut d), json!(["map"]));
    session.shutdown().await.unwrap();
    let (other, _, _) = setup(DR).await;
    assert!(Roborock::new(other.client.clone(), true).is_err());
    other.shutdown().await.unwrap();
}

#[tokio::test]
async fn s8_duststream_control_and_fanout() {
    use rr::camera::CameraHost;
    use std::sync::{Arc, Mutex};
    struct Source {
        log: Arc<Mutex<Vec<&'static str>>>,
        present: bool,
    }
    impl CameraHost for Source {
        fn installed(&self) -> bool {
            self.present
        }
        fn start(&mut self, args: &[&str]) -> std::io::Result<()> {
            assert_eq!(
                json!(args),
                FIXTURE["models"]["RoborockS8ValetudoRobot"]["camera"]
            );
            self.log.lock().unwrap().push("start");
            Ok(())
        }
        fn stop(&mut self) {
            self.log.lock().unwrap().push("stop");
        }
        fn uninstall(&mut self) -> std::io::Result<()> {
            self.present = false;
            self.log.lock().unwrap().push("uninstall");
            Ok(())
        }
    }
    let (session, _, _) = setup("RoborockS8ValetudoRobot").await;
    tokio::time::pause();
    let log = Arc::new(Mutex::new(vec![]));
    let mut driver = Roborock::new(session.client.clone(), true).unwrap();
    driver
        .set_camera_host(Source {
            log: log.clone(),
            present: true,
        })
        .unwrap();
    let cap = "DuststreamingCapability";
    assert_eq!(
        driver
            .execute(cap, "getProperties", &json!([]))
            .await
            .unwrap()["duststreamerInstalled"],
        true
    );
    let camera = driver.camera().unwrap();
    let mut viewers = (0..5)
        .map(|_| camera.subscribe().unwrap())
        .collect::<Vec<_>>();
    assert!(viewers[0].is_closed());
    camera.playing();
    camera.datagram("frame".into());
    for viewer in &mut viewers[1..] {
        assert_eq!(viewer.try_recv().unwrap(), "frame");
    }
    tokio::time::advance(Duration::from_secs(6)).await;
    camera.tick();
    assert!(!camera.can_subscribe());
    assert!(viewers.iter().all(|v| v.is_closed()));
    tokio::time::advance(Duration::from_secs(60)).await;
    let mut viewer = camera.subscribe().unwrap();
    camera.playing();
    for _ in 0..386 {
        camera.datagram("queued".into());
    }
    assert!(viewer.is_closed());
    assert_eq!(viewer.try_recv().unwrap(), "queued");
    driver
        .execute(cap, "selfDestruct", &json!([]))
        .await
        .unwrap();
    assert_eq!(
        driver
            .execute(cap, "isDuststreamerInstalled", &json!([]))
            .await
            .unwrap(),
        false
    );
    assert_eq!(
        *log.lock().unwrap(),
        vec!["start", "stop", "start", "stop", "uninstall"]
    );
    session.shutdown().await.unwrap();
}

#[tokio::test]
async fn map_edit_deadlines_match_original_options() {
    for (model, fixture) in FIXTURE["models"].as_object().unwrap() {
        for case in fixture["commands"].as_array().unwrap() {
            let Some(ms) = case["wire"][0]["options"]["timeout"].as_u64() else {
                continue;
            };
            let (session, mut cloud, mut d) = connected(model).await;
            if let Some(input) = case.get("before") {
                d.apply(input).unwrap();
            }
            let rev = d.map_revision();
            tokio::time::pause();
            let start = tokio::time::Instant::now();
            let r = d
                .execute(
                    case["name"].as_str().unwrap(),
                    case["method"].as_str().unwrap(),
                    &case["args"],
                )
                .await;
            assert!(
                matches!(r, Err(rr::Error::Transport(Error::Timeout(_)))),
                "{case}"
            );
            assert!(
                (u128::from(ms)..=u128::from(ms) + 5).contains(&start.elapsed().as_millis()),
                "{case}"
            );
            tokio::time::resume();
            assert_eq!(cloud.message().await["method"], case["wire"][0]["method"]);
            assert_eq!(d.map_revision(), rev);
            assert!(d.next_map_poll().is_none());
            session.shutdown().await.unwrap();
        }
    }
}

#[tokio::test]
async fn active_poll_and_large_map_cooldown() {
    let (mut session, mut cloud, mut d) = connected("RoborockV1ValetudoRobot").await;
    // Unsegmented 300 x 200 pixels at 5 cm/pixel exceeds the 145 m² threshold.
    let mut rr = vec![0; 44];
    rr[..2].copy_from_slice(b"rr");
    rr[20..24].copy_from_slice(&[2, 0, 24, 0]);
    rr[24..28].copy_from_slice(&60000u32.to_le_bytes());
    rr[36..40].copy_from_slice(&200u32.to_le_bytes());
    rr[40..44].copy_from_slice(&300u32.to_le_bytes());
    rr.resize(60044, 2);
    assert!(d.parse_map(&rr).await.unwrap());
    assert_eq!(d.map_revision(), 1);
    assert_eq!(d.map()["metaData"]["totalLayerArea"], 1500000);
    d.low_memory = true;
    d.apply(&json!({"state":5})).unwrap();
    let e = d.next_event(&mut session.events).await.unwrap();
    assert_eq!(e, Event::PollMap);
    let start = tokio::time::Instant::now();
    let (result, ()) = tokio::join!(d.handle(e), async {
        let message = cloud.message().await;
        assert_eq!(message["method"], "get_fresh_map_v1");
        cloud.reply(&message, json!(["ok"])).await;
    });
    assert!(result.unwrap().is_none());
    check_delay(&d, start, 8);
    let (tx, mut rx) = tokio::sync::mpsc::channel(1);
    tokio::time::pause();
    tx.try_send(Event::State(json!({"state":8}))).unwrap();
    let e = d.next_event(&mut rx).await.unwrap();
    assert!(matches!(e, Event::State(_)));
    d.handle(e).await.unwrap();
    let end = d.next_map_poll().unwrap();
    assert_eq!(d.next_event(&mut rx).await, Some(Event::PollMap));
    assert!(tokio::time::Instant::now() >= end);
    drop(tx);
    assert_eq!(d.next_event(&mut rx).await, None);
    tokio::time::resume();
    session.shutdown().await.unwrap();
}

#[tokio::test]
async fn restriction_limit_and_map_guardrails() {
    let (session, mut cloud, mut d) = connected(RR).await;
    assert!(matches!(
        d.execute("MapResetCapability", "reset", &json!([])).await,
        Err(rr::Error::Invalid(_))
    ));
    let wall = json!({"points":{"pA":{"x":0,"y":0},"pB":{"x":4,"y":5}}});
    let save = "CombinedVirtualRestrictionsCapability";
    let oversized = json!([{"virtualWalls":vec![&wall;35],"restrictedZones":[]}]);
    let err = d
        .execute(save, "setVirtualRestrictions", &oversized)
        .await
        .unwrap_err();
    assert_eq!(err.to_string(), "Too many vertices to save");
    let args = json!([{"virtualWalls":vec![wall;34],"restrictedZones":[]}]);
    let (saved, ()) = tokio::join!(d.execute(save, "setVirtualRestrictions", &args), async {
        let m = cloud.message().await;
        assert_eq!(
            m["params"],
            json!(vec![json!([1, 0, 51200, 40, 51150]); 34])
        );
        cloud.reply(&m, json!(["ok"])).await;
    });
    saved.unwrap();
    assert!(d.next_map_poll().is_some());
    session.shutdown().await.unwrap();
}

#[tokio::test]
async fn discrete_controller_matches_unused_export_without_registering_it() {
    let (session, mut cloud, d) = connected(RR).await;
    assert!(d.capability("ManualControlCapability").is_none());
    let mut controller = rr::ManualControl::default();
    for case in FIXTURE["discrete"].as_array().unwrap() {
        let (r, ()) = tokio::join!(
            controller.discrete(&d, case["method"].as_str().unwrap(), &case["args"]),
            async {
                for call in case["wire"].as_array().unwrap() {
                    let msg = cloud.message().await;
                    assert_eq!(msg["method"], call["method"]);
                    assert_eq!(msg["params"], call["params"]);
                    cloud.reply(&msg, json!(["ok"])).await;
                }
            }
        );
        match r {
            Ok(v) => assert_eq!(v, case["value"]),
            Err(e) => assert_eq!(json!(e.to_string()), case["error"]),
        }
    }
    session.shutdown().await.unwrap();
}

#[tokio::test]
async fn original_telemetry_transitions() {
    for model in [RR, "RoborockG10SValetudoRobot"] {
        let cases = telemetry(model);
        assert_eq!(cases.len(), 85);
        let (session, _peer, mut driver) = connected(model).await;
        for case in cases {
            verify_state(&mut driver, &case);
        }
        session.shutdown().await.unwrap();
    }
}

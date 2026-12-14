use super::*;
use std::sync::LazyLock;
use valetudo_drivers::dreame::{Dreame, Update};

static FIXTURE: LazyLock<Value> =
    LazyLock::new(|| serde_json::from_str(include_str!("../dreame.json")).unwrap());

async fn connected(name: &str) -> (Session, Peer, Dreame) {
    let (mut session, _, cloud) = configured(name, Config::new(123, LOCAL, CLOUD)).await;
    cloud.packet(42, None).await;
    cloud.receive().await;
    assert_eq!(event(&mut session).await, Event::CloudConnected);
    let d = Dreame::new(session.client.clone(), false).unwrap();
    (session, cloud, d)
}
fn events(driver: &mut Dreame) -> Value {
    driver
        .drain_updates()
        .map(|u| {
            json!(match u {
                Update::Attributes => "attributes".to_owned(),
                Update::Map => "map".to_owned(),
                Update::PendingMapChange => "pending_map_change".to_owned(),
                Update::MopAttachmentReminder => "mop_attachment_reminder".to_owned(),
                Update::Processed(id) => format!("processed:{id}"),
                Update::ConsumableDepleted { kind, sub_type } =>
                    format!("consumable_depleted_{kind}_{sub_type}"),
                Update::ErrorState(msg) => msg,
            })
        })
        .collect()
}
async fn serve(peer: &mut Peer, case: &Value) {
    let mut pending = case["wire"].as_array().unwrap().clone();
    while !pending.is_empty() {
        let mut request = peer.message().await;
        if request["method"] == "set_properties"
            && request["params"][0]["siid"] == 4
            && request["params"][0]["piid"] == 15
        {
            // Verify the nonce range and normalize only the random field.
            let body = &mut request["params"][0]["value"];
            let mut command: Value = serde_json::from_str(body.as_str().unwrap()).unwrap();
            assert!(command["random"].as_u64().unwrap() < 1000);
            command["random"] = json!(456);
            *body = json!(command.to_string());
        }
        let i = if case["method"] == "getQuirks" {
            pending
                .iter()
                .position(|c| c["params"] == request["params"])
                .unwrap_or_else(|| panic!("unexpected {request}"))
        } else {
            0
        };
        let call = pending.remove(i);
        assert_eq!(request["method"], call["method"], "{case}");
        assert_eq!(request["params"], call["params"], "{case}");
        peer.reply(&request, call["result"].clone()).await;
    }
}
async fn replay(name: &str, data: &Value) {
    let (session, mut peer, mut d) = connected(name).await;
    let mut embedded = Dreame::new(session.client.clone(), true).unwrap();
    assert_eq!(d.profile().identity(), data["identity"], "{name}");
    assert_eq!(json!(d.attributes()), data["initial"], "{name}");
    for (driver, key) in [(&d, "caps"), (&embedded, "embedded")] {
        assert_eq!(
            driver
                .capabilities()
                .map(|c| json!(c.name))
                .collect::<Value>(),
            data[key],
            "{name}"
        );
    }
    for cap in embedded.capabilities().collect::<Vec<_>>() {
        let props = embedded
            .execute(&cap.name, "getProperties", &json!([]))
            .await
            .unwrap();
        assert_eq!(
            props,
            data["properties"]
                .get(&cap.name)
                .cloned()
                .unwrap_or(json!({})),
            "{name}/{}",
            cap.name
        )
    }
    for case in data["states"].as_array().unwrap() {
        let before = d.next_map_poll();
        let apply = async {
            if case["poll"] == true {
                d.poll_state().await
            } else {
                d.apply(&case["input"]).await
            }
        };
        let (result, ()) = tokio::join!(apply, serve(&mut peer, case));
        result.unwrap();
        assert_eq!(
            json!(d.attributes()),
            case["attributes"],
            "{name} {}",
            case["input"]
        );
        assert_eq!(events(&mut d), case["events"], "{name} {}", case["input"]);
        assert_eq!(
            before != d.next_map_poll(),
            case["polls"] == 1,
            "{name} {}",
            case["input"]
        );
    }
    let poll = &data["mapPoll"];
    let (result, ()) = tokio::join!(d.poll_map(), serve(&mut peer, poll));
    result.unwrap();
    let mut meta = d.map()["metaData"].clone();
    meta.as_object_mut().unwrap().remove("nonce");
    assert_eq!(meta, poll["metadata"], "{name}");
    assert_eq!(events(&mut d), poll["events"], "{name}");
    for case in data["commands"].as_array().unwrap() {
        let key = case["key"].as_str().unwrap();
        let method = case["method"].as_str().unwrap();
        let before = d.next_map_poll();
        let (result, ()) = tokio::join!(
            d.execute(key, method, &case["args"]),
            serve(&mut peer, case)
        );
        match result {
            Ok(mut v) => {
                assert!(case.get("error").is_none(), "{name} {case}");
                if method == "getStatistics" {
                    for point in v.as_array_mut().unwrap() {
                        chrono::DateTime::parse_from_rfc3339(point["timestamp"].as_str().unwrap())
                            .unwrap();
                        point.as_object_mut().unwrap().remove("timestamp");
                    }
                }
                if method == "getQuirks" {
                    v.as_array_mut()
                        .unwrap()
                        .sort_by_key(|q| q["id"].as_str().unwrap().to_owned());
                }
                assert_eq!(v, case["value"], "{name} {key} {method}")
            }
            Err(e) => assert_eq!(json!(e.to_string()), case["error"], "{name} {case}"),
        }
        assert_eq!(events(&mut d), case["events"], "{name} {case}");
        assert_eq!(
            before != d.next_map_poll(),
            case["polls"] == 1,
            "{name} {case}"
        );
    }
    session.shutdown().await.unwrap()
}
#[tokio::test]
async fn original_models_state_and_capabilities() {
    let models = FIXTURE.as_object().unwrap();
    assert_eq!(models.len(), 31);
    let mut tasks = tokio::task::JoinSet::new();
    // Each model owns multiple UDP sockets and runs on the same Tokio
    // thread. Bound simultaneous handshakes without extending deadlines.
    for (name, data) in models {
        if tasks.len() >= 4 {
            tasks.join_next().await.unwrap().unwrap();
        }
        tasks.spawn(replay(name, data));
    }
    while let Some(result) = tasks.join_next().await {
        result.unwrap()
    }
}

const X40: &str = "DreameX40UltraValetudoRobot";
static FRAMES: LazyLock<Value> =
    LazyLock::new(|| serde_json::from_str(include_str!("../dreame-frames.json")).unwrap());

#[tokio::test]
async fn fds_and_cloud_frames_share_the_pending_change_edge() {
    use axum::{body::Body, http::Request};
    use tower::ServiceExt;
    let (mut session, mut cloud, mut d) = connected(X40).await;
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let router = upload_router(move |upload| {
        tx.send(upload).unwrap();
        async {}
    });
    let frame = FRAMES["iframe"].as_str().unwrap();
    let req = Request::put("/api/miio/fds_upload_handler/map.bin?robot=1")
        .header("content-length", frame.len())
        .body(Body::from(frame))
        .unwrap();
    assert_eq!(router.oneshot(req).await.unwrap().status(), 200);
    let upload = rx.recv().await.unwrap();
    assert_eq!(upload.filename.as_deref(), Some("map.bin"));
    assert!(d.upload(&upload.data).unwrap());
    assert_eq!(events(&mut d), json!(["pending_map_change", "map"]));
    assert_eq!(d.map()["metaData"]["vendorMapId"], 42);
    let old = d.map().clone();
    for bytes in [
        b"BZh9backup".as_slice(),
        b"[]",
        b"{}",
        FRAMES["pframe"].as_str().unwrap().as_bytes(),
        include_bytes!("../../../../backend/test/lib/robots/dreame/res/map/d9_1093_multi_map.bin"),
    ] {
        assert!(!d.upload(bytes).unwrap())
    }
    assert!(d.upload(b"e-invalid-zlib").is_err());
    assert_eq!(d.map(), &old);
    assert_eq!(d.map_revision(), 1);
    cloud.packet(42,Some(json!({"id":541,"method":"properties_changed","params":[
 {"siid":6,"piid":1,"value":frame},{"siid":4,"piid":1,"value":19},{"siid":3,"piid":1,"value":37}
 ]}))).await;
    let response = cloud.message().await;
    assert_eq!(response["id"], 541);
    assert_eq!(response["result"], "ok");
    for _ in 0..3 {
        assert_eq!(d.handle(event(&mut session).await).await.unwrap(), None)
    }
    assert_eq!(d.map_revision(), 2);
    assert_eq!(d.status()["flag"], "zone");
    assert_eq!(events(&mut d), json!(["map", "attributes", "attributes"]));
    assert!(
        d.upload(include_bytes!(
            "../../../../backend/test/lib/robots/dreame/res/map/1c_1096_areacleanup.bin"
        ))
        .unwrap()
    );
    assert_eq!(d.map()["metaData"]["dreamePendingMapChange"], Value::Null);
    assert!(d.upload(frame.as_bytes()).unwrap());
    assert_eq!(events(&mut d), json!(["map", "pending_map_change", "map"]));
    session.shutdown().await.unwrap();
}
#[tokio::test]
async fn rejection_and_partial_batch_semantics() {
    let (session, mut cloud, mut d) = connected(DR).await;
    let server = async {
        for reply in [
            json!([]),
            json!([{"code":-704042011}]),
            json!([{"code":0},{"code":-3},{"code":-4}]),
            json!({"code":-11}),
            json!([{"code":1},{"code":0,"value":4}]),
            json!([{"code":0},{"code":-1},{"code":0}]),
            json!({"code":0,"siid":6,"aiid":2,"out":[{"piid":3,"value":0}]}),
        ] {
            let req = cloud.message().await;
            cloud.reply(&req, reply).await;
        }
    };
    let client = async {
        assert_eq!(
            d.read_property(3, 1).await.unwrap_err().to_string(),
            "Received invalid response"
        );
        assert_eq!(
            d.read_property(3, 1).await.unwrap_err().to_string(),
            "Error code -704042011"
        );
        assert_eq!(
            d.write_properties(&[
                (5, 1, json!(true)),
                (5, 2, json!("08:45")),
                (5, 3, json!("23:12"))
            ])
            .await
            .unwrap_err()
            .to_string(),
            "Error code -3"
        );
        assert_eq!(
            d.execute("BasicControlCapability", "start", &json!([]))
                .await
                .unwrap_err()
                .to_string(),
            "Error code -11"
        );
        assert_eq!(
            d.read_properties(&[(4, 1), (4, 7)]).await.unwrap()[1]["value"],
            4
        );
        assert_eq!(
            d.execute("DoNotDisturbCapability", "getDndConfiguration", &json!([]))
                .await
                .unwrap_err()
                .to_string(),
            "Error fetching DND settings"
        );
        // Original ignores unexpected edit envelopes, leaving the current map intact.
        d.execute("MapResetCapability", "reset", &json!([]))
            .await
            .unwrap();
        assert_eq!(d.map_revision(), 0);
        assert_eq!(d.next_map_poll(), None);
        assert!(
            d.execute(
                "MopDockCleanManualTriggerCapability",
                "startCleaning",
                &json!([])
            )
            .await
            .is_err()
        );
    };
    tokio::join!(client, server);
    session.shutdown().await.unwrap();
}
#[tokio::test]
async fn map_poll_interval_cooldown_and_gen4_startup() {
    use tokio::time::{Instant, advance, pause, resume};
    let (session, _, _) = setup(X40).await;
    pause();
    let mut d = Dreame::new(session.client.clone(), false).unwrap();
    d.poll_map().await.unwrap();
    assert_eq!(
        d.next_map_poll(),
        Some(Instant::now() + Duration::from_secs(5))
    );
    advance(Duration::from_secs(90)).await;
    d.poll_map().await.unwrap();
    assert_eq!(
        d.next_map_poll(),
        Some(Instant::now() + Duration::from_secs(60))
    );
    d.apply(&json!([{"siid":4,"piid":1,"value":2}]))
        .await
        .unwrap();
    let (tx, mut rx) = tokio::sync::mpsc::channel(1);
    assert_eq!(d.next_event(&mut rx).await, Some(Event::PollMap));
    d.low_memory = true;
    d.handle(Event::PollMap).await.unwrap();
    assert_eq!(
        d.next_map_poll(),
        Some(Instant::now() + Duration::from_secs(4))
    );
    d.apply(&json!([{"siid":4,"piid":1,"value":0}]))
        .await
        .unwrap();
    for seconds in [4, 4, 4, 60] {
        d.poll_map().await.unwrap();
        assert_eq!(
            d.next_map_poll(),
            Some(Instant::now() + Duration::from_secs(seconds))
        );
    }
    drop(tx);
    assert_eq!(d.next_event(&mut rx).await, None);
    resume();
    session.shutdown().await.unwrap();
}
#[tokio::test]
async fn cloud_map_ack_timeout_and_multiple_frames() {
    let (session, mut cloud, mut d) = connected(DR).await;
    let client = async {
        d.poll_map().await.unwrap();
        assert_eq!(d.map_revision(), 0);
        d.poll_map().await.unwrap();
        assert_eq!(d.map_revision(), 1);
        assert_eq!(events(&mut d), json!(["pending_map_change", "map"]));
    };
    let server = async {
        let req = cloud.message().await;
        cloud
            .packet(
                42,
                Some(json!({"id":req["id"],"error":{"message":"user ack timeout","code":-1}})),
            )
            .await;
        let req = cloud.message().await;
        cloud
            .reply(
                &req,
                json!({"code":0,"out":[
                {"piid":2,"value":FRAMES["iframe"]},{"piid":1,"value":"too short"},
                {"piid":1,"value":FRAMES["pframe"]},{"piid":1,"value":FRAMES["iframe"]}
                ]}),
            )
            .await;
    };
    tokio::join!(client, server);
    session.shutdown().await.unwrap()
}
#[tokio::test]
async fn camera_arguments_and_image_paths_use_only_the_host() {
    use valetudo_drivers::dreame::CameraHost;
    struct Host(&'static str);
    impl CameraHost for Host {
        fn installed(&self) -> bool {
            true
        }
        fn start(&mut self, args: &[&str]) -> std::io::Result<()> {
            assert_eq!(
                args,
                &[
                    "--platform",
                    self.0,
                    "--device",
                    "/dev/video0",
                    "--width",
                    "640",
                    "--height",
                    "480",
                    "--framerate",
                    "30",
                    "--bitrate",
                    "1000000",
                    "--host",
                    "127.127.127.127",
                    "--port-ts",
                    "12727"
                ]
            );
            Ok(())
        }
        fn stop(&mut self) {}
        fn uninstall(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    for (model, platform) in [
        ("DreameL10SUltraValetudoRobot", "dreame_mr813"),
        ("DreameMovaV50UltraValetudoRobot", "dreame_mr536"),
    ] {
        let (session, _, mut d) = connected(model).await;
        d.set_camera_host(Host(platform)).unwrap();
        let camera = d.camera().unwrap();
        let mut viewer = camera.subscribe().unwrap();
        camera.playing();
        camera.datagram("test".into());
        assert_eq!(viewer.try_recv().unwrap(), "test");
        for path in ["/data/record/ai_image/09_71.jpg", "/data/record/7.jpg"] {
            assert_eq!(
                d.obstacle_image(path, |p| Ok(p.to_owned()))
                    .unwrap()
                    .as_deref(),
                Some(path)
            );
        }
        for path in [
            "/data/record/../7.jpg",
            "/data/record/ai_image/1_2_3.jpg",
            "/data/record/.jpg",
            "/data/record/1xjpg",
        ] {
            assert!(
                d.obstacle_image::<()>(path, |_| panic!("unexpected host call"))
                    .unwrap()
                    .is_none()
            );
        }
        session.shutdown().await.unwrap();
    }
}

#[tokio::test]
async fn manual_keepalive_and_firmware_exit_are_nonblocking() {
    let (session, mut peer, mut d) = connected(X40).await;
    let cap = "HighResolutionManualControlCapability";
    // No ACK is sent until after enable returns.
    timeout(
        Duration::from_secs(1),
        d.execute(cap, "enableManualControl", &json!([])),
    )
    .await
    .unwrap()
    .unwrap();
    let enable = peer.message().await;
    let payload = |m: &Value| {
        serde_json::from_str::<Value>(m["params"][0]["value"].as_str().unwrap()).unwrap()
    };
    assert_eq!(payload(&enable)["audio"], "true");
    peer.reply(&enable, json!([{"code":0}])).await;
    let (tx, mut rx) = tokio::sync::mpsc::channel(1);
    let tick = async {
        let keepalive = peer.message().await;
        assert_eq!(keepalive["params"][0]["piid"], 15);
        let value = payload(&keepalive);
        assert_eq!(value["audio"], "false");
        assert_eq!(value["spdv"], 0);
        assert_eq!(value["spdw"], 0);
        peer.reply(&keepalive, json!([{"code":0}])).await;
        tx.try_send(Event::State(json!([{"siid":4,"piid":1,"value":13}])))
            .unwrap();
    };
    let (event, ()) = tokio::join!(d.next_event(&mut rx), tick);
    d.handle(event.unwrap()).await.unwrap();
    assert_eq!(d.status()["value"], "manual_control");
    d.apply(&json!([{"siid":4,"piid":1,"value":0}]))
        .await
        .unwrap();
    let stop = peer.message().await;
    assert_eq!(stop["params"], json!({"did":123,"siid":4,"aiid":2,"in":[]}));
    assert_eq!(
        d.execute(cap, "manualControlActive", &json!([]))
            .await
            .unwrap(),
        false
    );
    peer.reply(&stop, json!({"code":0})).await;
    session.shutdown().await.unwrap()
}

#[tokio::test]
async fn gen4_and_mova_write_delays_and_dock_pause_workaround() {
    for (model, delay) in [(X40, 100), ("DreameMovaZ60UltraRollerValetudoRobot", 300)] {
        let (session, mut peer, mut d) = connected(model).await;
        let server = async {
            let write = peer.message().await;
            assert_eq!(
                write["params"],
                json!([{"did":123,"siid":4,"piid":4,"value":1}])
            );
            peer.reply(&write, json!([{"code":0}])).await;
            let stop = peer.message().await;
            assert_eq!(stop["params"]["aiid"], 2);
            peer.reply(&stop, json!({"code":0})).await;
            let start = peer.message().await;
            assert_eq!(
                start["params"],
                json!({"did":123,"siid":4,"aiid":4,"in":[{"piid":10,"value":"3,1"}]})
            );
            peer.reply(&start, json!({"code":0})).await;
        };
        let client = async {
            let start = tokio::time::Instant::now();
            d.execute(
                "FanSpeedControlCapability",
                "selectPreset",
                &json!(["medium"]),
            )
            .await
            .unwrap();
            assert!(start.elapsed() >= Duration::from_millis(delay));
            d.apply(&json!([{"siid":4,"piid":1,"value":6},{"siid":4,"piid":25,"value":4}]))
                .await
                .unwrap();
            d.execute(
                "MopDockDryManualTriggerCapability",
                "startDrying",
                &json!([]),
            )
            .await
            .unwrap();
        };
        tokio::join!(server, client);
        session.shutdown().await.unwrap();
    }
}

#[tokio::test]
async fn gen2_discrete_export_does_not_change_capability_registration() {
    let (session, mut cloud, mut driver) = connected(DR).await;
    assert!(driver.capability("ManualControlCapability").is_none());
    assert!(
        driver
            .execute(
                "ManualControlCapability",
                "manualControl",
                &json!(["forward"])
            )
            .await
            .is_err()
    );
    for (movement, speed, angle) in [
        ("forward", 250, 0),
        ("backward", -250, 0),
        ("rotate_clockwise", 0, -45),
        ("rotate_counterclockwise", 0, 45),
    ] {
        driver
            .discrete_manual("manualControl", &json!([movement]))
            .await
            .unwrap();
        let req = cloud.message().await;
        assert_eq!(req["params"][0]["piid"], 15);
        let body: Value =
            serde_json::from_str(req["params"][0]["value"].as_str().unwrap()).unwrap();
        assert_eq!(body["spdv"], speed);
        assert_eq!(body["spdw"], angle);
        assert_eq!(body["audio"], "false");
        cloud.reply(&req, json!([{"code":0}])).await;
    }
    assert!(
        driver
            .discrete_manual("manualControl", &json!(["unknown"]))
            .await
            .is_err()
    );
    session.shutdown().await.unwrap();
}

#[tokio::test]
async fn original_poll_and_edit_deadlines() {
    use tokio::time::{Instant, pause, resume};
    let fixture = &FIXTURE[DR];
    for case in std::iter::once(&fixture["mapPoll"]).chain(fixture["commands"].as_array().unwrap())
    {
        let Some(ms) = case["wire"][0]["options"]["timeout"].as_u64() else {
            continue;
        };
        let (session, mut cloud, mut d) = connected(DR).await;
        pause();
        let start = Instant::now();
        let result = if let Some(method) = case["method"].as_str() {
            d.execute(case["key"].as_str().unwrap(), method, &case["args"])
                .await
                .map(drop)
        } else {
            d.poll_map().await
        };
        assert!(
            matches!(
                result,
                Err(valetudo_drivers::dreame::Error::Transport(Error::Timeout(
                    _
                )))
            ),
            "{case}"
        );
        assert!(
            (u128::from(ms)..=u128::from(ms) + 5).contains(&start.elapsed().as_millis()),
            "{case}"
        );
        resume();
        assert_eq!(cloud.message().await["params"], case["wire"][0]["params"]);
        assert_eq!(d.map_revision(), 0);
        assert_eq!(d.next_map_poll().is_some(), case.get("method").is_none());
        session.shutdown().await.unwrap();
    }
}

#[tokio::test]
async fn missing_arguments_never_clear_existing_map_settings() {
    let (session, _, mut d) = connected(X40).await;
    for (name, method, args) in [
        (
            "CombinedVirtualRestrictionsCapability",
            "setVirtualRestrictions",
            json!([{}]),
        ),
        ("MapAnnotationsCapability", "setMapAnnotations", json!([])),
        ("ZoneCleaningCapability", "start", json!([{}])),
        (
            "MapSegmentationCapability",
            "executeSegmentAction",
            json!([{}]),
        ),
        (
            "DoNotDisturbCapability",
            "setDndConfiguration",
            json!([{"enabled":true}]),
        ),
    ] {
        assert!(
            matches!(
                d.execute(name, method, &args).await,
                Err(valetudo_drivers::dreame::Error::Invalid(_))
            ),
            "{name}"
        );
    }
    session.shutdown().await.unwrap()
}

#[tokio::test]
async fn original_telemetry_transitions() {
    for model in [DR, "DreameX40UltraValetudoRobot"] {
        let cases = telemetry(model);
        assert_eq!(cases.len(), 57);
        let (session, _peer, mut driver) = connected(model).await;
        for case in cases {
            let input = &case["input"];
            let before = driver.next_map_poll();
            let error = driver
                .apply(&case["input"])
                .await
                .err()
                .map(|e| e.to_string());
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

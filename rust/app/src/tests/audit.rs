use super::*;
use async_compression::tokio::bufread::GzipEncoder;

const ROOMS: &str = "/api/v2/robot/capabilities/MapSegmentationCapability";
const RESTRICTIONS: &str = "/api/v2/robot/capabilities/CombinedVirtualRestrictionsCapability";
const FDS: &str = "/api/miio/fds_upload_handler/map.bin";

async fn room_map() -> Vec<u8> {
    let data = include_bytes!(
        "../../../../backend/test/lib/robots/roborock/res/map/S6_FW2652_with_active_segment_and_no_mop_zone.bin"
    );
    let mut compressed = Vec::new();
    GzipEncoder::new(&data[..])
        .read_to_end(&mut compressed)
        .await
        .unwrap();
    compressed
}

pub(super) async fn install_rooms(app: &Running, peer: &mut Peer) {
    let compressed = room_map().await;
    let (_, params) = tokio::join!(
        request(app.uploads.unwrap(), "PUT", FDS, &compressed, 200),
        peer.reply("get_room_mapping", json!([[16, "Hall"], [17, "Study"]]))
    );
    assert_eq!(params, json!([]));
}

#[tokio::test]
async fn roborock_inherited_map_reads_and_ordered_room_timer() {
    let (app, mut peer, _cloud) = connect(RR).await;
    let mut maps_sse = open(app.addr, "GET", "/api/v2/robot/state/map/sse", &[], 200).await;
    install_rooms(&app, &mut peer).await;
    let published = event(&mut maps_sse, "MapUpdated").await;
    assert_eq!(published, app.get("/api/v2/robot/state/map").await);

    let rooms = app.get(ROOMS).await;
    assert_eq!(
        rooms[0],
        json!({"__class":"ValetudoMapSegment","metaData":{},"id":"16","name":"Hall"})
    );
    assert_eq!(
        rooms[2],
        json!({"__class":"ValetudoMapSegment","metaData":{},"id":"18"})
    );
    let restrictions = app.get(RESTRICTIONS).await;
    assert_eq!(restrictions["restrictedZones"][0]["type"], "regular");
    assert_eq!(restrictions["restrictedZones"][1]["type"], "mop");
    assert_eq!(
        restrictions["restrictedZones"][1]["points"]["pD"],
        json!({"x":2975,"y":2525})
    );
    let timer = json!({"enabled":false,"dow":[3,1],"hour":6,"minute":15,"action":{"type":"segment_cleanup","params":{"segment_ids":["17","16"],"iterations":2,"custom_order":true}}});
    request(
        app.addr,
        "POST",
        "/api/v2/timers",
        timer.to_string().as_bytes(),
        200,
    )
    .await;
    let timers = app.get("/api/v2/timers").await;
    let id = timers.as_object().unwrap().keys().next().unwrap();
    let path = format!("/api/v2/timers/{id}/action");
    let (_, params) = tokio::join!(
        request(app.addr, "PUT", &path, br#"{"action":"execute_now"}"#, 200),
        peer.reply("app_segment_clean", json!(["ok"]))
    );
    assert_eq!(
        params,
        json!([{"segments":[17,16],"repeat":2,"clean_order_mode":1}])
    );
    app.close().await;
}

#[tokio::test]
async fn dreame_inherited_map_reads_from_fds() {
    let (app, _peer, _cloud) = connect(DR).await;
    let data = include_bytes!(
        "../../../../backend/test/lib/robots/dreame/res/map/z10_1056_virtual_restrictions.bin"
    );
    let mut maps_sse = open(app.addr, "GET", "/api/v2/robot/state/map/sse", &[], 200).await;
    request(app.uploads.unwrap(), "PUT", FDS, data, 200).await;
    let published = event(&mut maps_sse, "MapUpdated").await;
    assert_eq!(published, app.get("/api/v2/robot/state/map").await);

    let rooms = app.get(ROOMS).await;
    assert_eq!(rooms.as_array().unwrap().len(), 6);
    assert_eq!(rooms[0]["id"], "1");
    let restrictions = app.get(RESTRICTIONS).await;
    assert_eq!(
        restrictions["virtualWalls"],
        json!([{"__class":"ValetudoVirtualWall","metaData":{},"points":{"pA":{"x":3135,"y":3305},"pB":{"x":3425,"y":3305}}}])
    );
    assert_eq!(restrictions["restrictedZones"][1]["type"], "mop");
    app.close().await;
}

const WIFI: &str = "/api/v2/robot/capabilities/WifiConfigurationCapability";
const SCAN: &str = "/api/v2/robot/capabilities/WifiScanCapability";
const CREDENTIALS: &[u8] = br#"{"ssid":"Lab","credentials":{"type":"wpa2_psk","typeSpecificSettings":{"password":"synthetic"}}}"#;

async fn embedded(specific: Value, device: Value) -> (tempfile::TempDir, Application) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("settings.json");
    let mut settings = settings("auto", specific);
    settings["embedded"] = true.into();
    settings["networkAdvertisement"] = json!({"enabled":false});
    fs::write(&path, settings.to_string()).unwrap();
    let fixture = host::Fixture {
        phoenix: true,
        ..Default::default()
    };
    let app = Application::bind_embedded(
        &path,
        Some(0),
        fixture,
        Some(device::Device::parse(device).unwrap()),
    )
    .await
    .unwrap();
    assert_eq!(fs::read_to_string(&path).unwrap(), settings.to_string());
    (dir, app)
}

#[tokio::test]
async fn auto_dreame_wifi_and_obstacle_read_use_only_supplied_data() {
    use base64::{Engine, engine::general_purpose::STANDARD};
    let socket = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let binary = b"\xff\xd8\x00\x80\xff\xd9";
    let (dir,app)=embedded(miio(socket.local_addr().unwrap().port()),json!({
        "files":{"/data/config/miio/device.conf":"model=dreame.vacuum.r2240\ndid=9\nkey=test", "/etc/os-release":r#"{"fw_arm_ver":"1_1122"}"#},
        "images":{"/data/record/1.jpg":STANDARD.encode(binary)},
        "link":"Connected to 02:00:00:00:00:01 (on wlan0)\n SSID: Lab\n signal: -70 dBm",
        "addresses":["192.0.2.5","127.0.0.1"],
        "scan":"BSS 02:00:00:00:00:01(on wlan0)\n SSID: Lab\n signal: -70 dBm"
    })).await;
    let app = Running::from_app(dir, app);
    let (mut local, _cloud) = handshake(&app, socket).await;
    assert_eq!(
        app.get(ROBOT).await["implementation"],
        "DreameD10SPlusValetudoRobot"
    );
    assert_eq!(
        app.get("/api/v2/robot/properties").await,
        json!({"firmwareVersion":"1122"})
    );
    assert_eq!(app.get(SCAN).await[0]["details"]["ssid"], "Lab");
    assert_eq!(app.get(WIFI).await["details"]["ips"], json!(["192.0.2.5"]));
    let (_, params) = tokio::join!(
        request(app.addr, "PUT", WIFI, CREDENTIALS, 200),
        local.reply("miIO.config_router", json!(["ok"]))
    );
    assert_eq!(
        params,
        json!({"ssid":"Lab","passwd":"synthetic","uid":1337,"cc":"de","country_domain":"de","config_type":"app"})
    );
    let data = include_bytes!(
        "../../../../backend/test/lib/robots/dreame/res/map/x10plus_1104_with_obstacle.bin"
    );
    request(app.uploads.unwrap(), "PUT", FDS, data, 200).await;
    let path = "/api/v2/robot/capabilities/ObstacleImagesCapability/img/33911310-ff43-529c-862b-4765035ecd34";
    for (bit, status) in [(0, 404), (4, 200)] {
        let (mut reader, params) = tokio::join!(
            open(app.addr, "GET", path, &[], status),
            local.reply("get_properties", json!([{"code":0,"value":bit}]))
        );
        assert_eq!(params, json!([{"did":9,"siid":4,"piid":22}]));
        if status == 200 {
            let mut bytes = vec![];
            reader.read_to_end(&mut bytes).await.unwrap();
            assert_eq!(bytes, binary);
        }
    }
    app.close().await;
}

#[tokio::test]
async fn auto_viomi_recovers_geometry_and_events_across_generations() {
    use valetudo_services::phoenix::Rebirth;
    let socket = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let (dir, app) = embedded(
        miio(socket.local_addr().unwrap().port()),
        json!({
            "files":{"/etc/miio/device.conf":"model=viomi.vacuum.v8\ndid=9\nkey=test",
                "/mnt/UDISK/config/new_user_perference.txt":"m_carpet_turbo=1"}
        }),
    )
    .await;
    let root = app.sandbox.clone();
    let fixture = app.fixture;
    let server = app.server.clone();
    let app = Running::from_app(dir, app);
    assert_eq!(app.get(ROBOT).await["implementation"], VI);
    assert_eq!(
        app.get("/api/v2/robot/capabilities/CarpetModeControlCapability")
            .await["enabled"],
        true
    );
    let data =
        include_bytes!("../../../../backend/test/lib/robots/3irobotix/res/map/converted_3790.bin");
    request(app.uploads.unwrap(), "PUT", FDS, data, 200).await;
    let rooms = app.get(ROOMS).await;
    let mut map = app.get("/api/v2/robot/state/map").await;
    server.services.lock().await.rehydrate_events(
        &json!([{"__class":"ErrorStateValetudoEvent","id":"saved","message":"sample"}]),
    );
    let cycle = server
        .checkpoint(
            &root,
            &Cycle::default(),
            Rebirth::Memory {
                description: "fixture".into(),
            },
        )
        .await
        .unwrap();
    // Keep the settings directory alive for the next generation.
    let dir = app.dir;
    app.stop.send(()).unwrap();
    timeout(WAIT, app.task).await.unwrap().unwrap().unwrap();
    let next = Application::bind_services(root.services().unwrap(), Some(0), fixture, root, cycle)
        .await
        .unwrap();
    assert!(next.warnings.is_empty());
    let app = Running::from_app(dir, next);
    assert_eq!(app.get(ROOMS).await, rooms);
    let restored = app.get("/api/v2/robot/state/map").await;
    assert_ne!(map["metaData"]["nonce"], restored["metaData"]["nonce"]);
    map["metaData"]["nonce"] = restored["metaData"]["nonce"].clone();
    assert_eq!(map, restored);
    let events = app.get(EVENTS).await;
    assert_eq!(events[0]["reason"], "memory_usage");
    assert_eq!(events[1]["id"], "saved");
    app.close().await;
}

fn msmart_settings() -> Value {
    let mut params = rcgen::CertificateParams::default();
    params.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
    let key = rcgen::KeyPair::generate().unwrap();
    let ca = params.self_signed(&key).unwrap();
    json!({"caPem":ca.pem(),"keyPem":key.serialize_pem(),"mqttPort":0,"httpsPort":0})
}

#[tokio::test]
async fn auto_midea_uses_loopback_provisioning_peer() {
    use valetudo_protocols::msmart::{ALL_INFO, Provisioning, RESPONSE, UUID_INFO};
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let (dir, app) = embedded(
        msmart_settings(),
        json!({
            "files":{"/oem/midea/device.sn8":"750Y000D","/etc/version.conf":"robot_1234"},
            "provisioningPeer":listener.local_addr().unwrap(),
            "link":"Not connected."
        }),
    )
    .await;
    let app = Running::from_app(dir, app);
    assert_eq!(app.get(ROBOT).await["implementation"], J12);
    assert_eq!(app.get(WIFI).await["state"], "not_connected");
    request(app.addr, "GET", SCAN, &[], 404).await;
    let firmware = async {
        let (mut peer, _) = listener.accept().await.unwrap();
        for (id, payload) in [(UUID_INFO, b"synthetic".as_slice()), (ALL_INFO, &[0][..])] {
            let mut buf = vec![0; 6];
            peer.read_exact(&mut buf).await.unwrap();
            buf.resize(7 + usize::from(u16::from_be_bytes([buf[4], buf[5]])), 0);
            peer.read_exact(&mut buf[6..]).await.unwrap();
            let msg = Provisioning::decode(&buf).unwrap();
            assert_eq!(msg.command_id, id);
            if id == ALL_INFO {
                assert!(msg.payload.starts_with(b"Lab\nsynthetic\n"));
            }
            let reply = Provisioning {
                command_id: id | RESPONSE,
                payload,
            }
            .encode()
            .unwrap();
            peer.write_all(&reply).await.unwrap();
        }
    };
    let (body, ()) = tokio::join!(request(app.addr, "PUT", WIFI, CREDENTIALS, 200), firmware);
    assert_eq!(body, "OK");
    app.close().await;
}

#[tokio::test]
async fn udp_camera_filters_sender_and_releases_receiver_on_kill() {
    let socket = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let sender = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let dst = UdpSocket::bind("127.0.0.1:0")
        .await
        .unwrap()
        .local_addr()
        .unwrap();
    let (dir, app) = embedded(
        miio(socket.local_addr().unwrap().port()),
        json!({
            "files":{"/data/config/miio/device.conf":"model=dreame.vacuum.r2240\ndid=9\nkey=test"},
            "camera":{"port":dst.port(),"peer":sender.local_addr().unwrap()}
        }),
    )
    .await;
    let app = Running::from_app(dir, app);
    let props = "/api/v2/robot/capabilities/DuststreamingCapability/properties";
    let stream = "/api/v2/robot/capabilities/DuststreamingCapability/stream";
    request(app.addr, "GET", stream, &[], 403).await;
    assert_eq!(app.get(props).await["duststreamerInstalled"], true);
    let unbound = UdpSocket::bind(dst).await.unwrap();
    drop(unbound);
    request(
        app.addr,
        "PUT",
        "/api/v2/valetudo/config/duststreaming",
        br#"{"enabled":true}"#,
        200,
    )
    .await;
    let mut first = open(app.addr, "GET", stream, &[], 200).await;
    let mut second = open(app.addr, "GET", stream, &[], 200).await;
    let packet = [0x47; 188];
    socket.send_to(&[0x12; 188], dst).await.unwrap();
    sender.send_to(&packet, dst).await.unwrap();
    for client in [&mut first, &mut second] {
        let mut bytes = [0; 188];
        timeout(WAIT, client.read_exact(&mut bytes))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(bytes, packet);
    }
    request(app.addr, "GET", "/_killswitch/camera", &[], 200).await;
    assert_eq!(app.get(props).await["duststreamerInstalled"], false);
    let _released = UdpSocket::bind(dst).await.unwrap();
    for client in [&mut first, &mut second] {
        assert_eq!(
            timeout(WAIT, client.read(&mut [0])).await.unwrap().unwrap(),
            0
        );
    }
    request(app.addr, "GET", stream, &[], 503).await;
    app.close().await;
}

#[tokio::test]
async fn roborock_http_control_geometry_dock_drive_and_statistics() {
    let (app, mut local, _cloud) = connect(RR).await;
    let points = json!({"pA":{"x":501.87,"y":100.25},"pB":{"x":300,"y":100.25},"pC":{"x":300,"y":400},"pD":{"x":501.87,"y":400}});
    let drive = "HighResolutionManualControlCapability";
    for (cap, body, method, expected) in [
        (
            "BasicControlCapability",
            json!({"action":"pause"}),
            "app_pause",
            json!([]),
        ),
        (
            "BasicControlCapability",
            json!({"action":"stop"}),
            "app_stop",
            json!([]),
        ),
        (
            "BasicControlCapability",
            json!({"action":"home"}),
            "app_charge",
            json!([]),
        ),
        (
            "FanSpeedControlCapability/preset",
            json!({"name":"high"}),
            "set_custom_mode",
            json!([103]),
        ),
        (
            "GoToLocationCapability",
            json!({"action":"goto","coordinates":points["pA"]}),
            "app_goto_target",
            json!([5018, 50197]),
        ),
        (
            "ZoneCleaningCapability",
            json!({"action":"clean","zones":[{"points":points}],"iterations":2}),
            "app_zoned_clean",
            json!([[3000, 47200, 5018, 50197, 2]]),
        ),
        (
            "AutoEmptyDockManualTriggerCapability",
            json!({"action":"trigger"}),
            "app_start_collect_dust",
            json!([]),
        ),
        (drive, json!({"action":"enable"}), "app_rc_start", json!([])),
        (
            drive,
            json!({"action":"move","vector":{"angle":60,"velocity":-1}}),
            "app_rc_move",
            json!([{"omega":-1.0471975511965976,"velocity":-0.4,"seqnum":1}]),
        ),
        (drive, json!({"action":"disable"}), "app_rc_end", json!([])),
        (
            "CombinedVirtualRestrictionsCapability",
            json!({"virtualWalls":[{"points":points}],"restrictedZones":[{"type":"mop","points":points}]}),
            "save_map",
            json!([
                [1, 5018, 50197, 3000, 50197],
                [2, 5018, 50197, 3000, 50197, 3000, 47200, 5018, 47200]
            ]),
        ),
    ] {
        let path = format!("/api/v2/robot/capabilities/{cap}");
        let bytes = body.to_string();
        let (result, params) = tokio::join!(
            request(app.addr, "PUT", &path, bytes.as_bytes(), 200),
            local.reply(method, json!(["ok"]))
        );
        assert_eq!(result, "OK");
        assert_eq!(params, expected, "{cap}");
        if cap == drive {
            assert_eq!(app.get(&path).await["enabled"], body["action"] != "disable");
        }
    }
    local.reply("get_fresh_map_v1", json!(["ok"])).await;
    let (stats, _) = tokio::join!(
        app.get("/api/v2/robot/capabilities/TotalStatisticsCapability"),
        local.reply("get_clean_summary", json!([8, 4567, 3, []]))
    );
    for (i, (kind, value)) in [("time", 8), ("area", 46), ("count", 3)]
        .into_iter()
        .enumerate()
    {
        assert_eq!(stats[i]["type"], kind);
        assert_eq!(stats[i]["value"], value);
        assert!(stats[i]["timestamp"].is_string());
    }
    app.close().await;
}

#[tokio::test]
async fn roborock_rename_refreshes_labels_and_reset_replaces_published_rooms() {
    let (app, mut local, _cloud) = connect(RR).await;
    install_rooms(&app, &mut local).await;
    let path = "/api/v2/robot/capabilities/MapSegmentRenameCapability";
    let (_, ()) = tokio::join!(
        request(
            app.addr,
            "PUT",
            path,
            br#"{"action":"rename_segment","segment_id":"17","name":"Den"}"#,
            200
        ),
        async {
            assert_eq!(
                local.reply("name_segment", json!(["ok"])).await,
                json!([
                    {"miRoomId":"Den","robotRoomId":17},{"miRoomId":"Hall","robotRoomId":16}
                ])
            );
            local
                .reply("get_room_mapping", json!([[16, "Hall"], [17, "Den"]]))
                .await;
        }
    );
    local.reply("get_fresh_map_v1", json!(["ok"])).await;
    let compressed = room_map().await;
    request(app.uploads.unwrap(), "PUT", FDS, &compressed, 200).await;
    assert_eq!(app.get(ROOMS).await[1]["name"], "Den");
    let _ = tokio::join!(
        app.get(ATTRS),
        local.reply("get_status", json!([{"map_status":23}]))
    );
    let reset = "/api/v2/robot/capabilities/MapResetCapability";
    let mut stream = open(app.addr, "GET", "/api/v2/robot/state/map/sse", &[], 200).await;
    for (reply, status) in [("fail", 500), ("ok", 200)] {
        let (_, params) = tokio::join!(
            request(app.addr, "PUT", reset, br#"{"action":"reset"}"#, status),
            local.reply("del_map", json!([reply]))
        );
        assert_eq!(params, json!([5]));
        if status == 500 {
            assert_eq!(app.get(ROOMS).await[1]["name"], "Den");
        }
    }
    let map = event(&mut stream, "MapUpdated").await;
    assert_eq!(map["metaData"]["defaultMap"], true);
    assert_eq!(app.get(ROOMS).await, json!([]));
    assert_eq!(app.get(RESTRICTIONS).await["restrictedZones"], json!([]));
    app.close().await;
}

#[test]
fn fixture_refuses_nonlocal_or_unusable_provider_targets() {
    for invalid in [
        json!({"files":{},"provisioningPeer":"192.0.2.1:9999"}),
        json!({"files":{},"provisioningPeer":"127.0.0.1:0"}),
        json!({"files":{},"camera":{"port":1234,"peer":"192.0.2.1:5678"}}),
        json!({"files":{},"camera":{"port":0,"peer":"127.0.0.1:5678"}}),
        json!({"files":{},"camera":{"port":1234,"supervise":true,"peer":"127.0.0.1:5678"}}),
        json!({"files":{},"camera":{"port":1234,"supervise":true,"path":"other"}}),
        json!({"files":{},"camera":{"port":0,"supervise":true}}),
        json!({"files":{},"camera":{"port":1234}}),
        json!({"files":{},"images":{"img":"invalid base64"}}),
    ] {
        assert!(device::Device::parse(invalid).is_err());
    }
}

#[tokio::test]
async fn auto_roborock_presets_gate_cleanup_and_wait_for_firmware() {
    let socket = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let (dir, app) = embedded(
        miio(socket.local_addr().unwrap().port()),
        json!({"files":{
            "/mnt/default/device.conf":"model=roborock.vacuum.a14\ndid=9\nkey=test",
            "/etc/os-release":"ROBOROCK_VERSION=01.02_0304\n"
        }}),
    )
    .await;
    let server = app.server.clone();
    let app = Running::from_app(dir, app);
    let (mut local, _cloud) = handshake(&app, socket).await;
    assert_eq!(app.get(ROBOT).await["implementation"], RR);
    assert_eq!(
        app.get("/api/v2/robot/properties").await["firmwareVersion"],
        "0304"
    );
    let timer = json!({
        "enabled":false,"dow":[4],"hour":12,"minute":0,
        "action":{"type":"full_cleanup"},
        "pre_actions":[
            {"type":"fan_speed_control","params":{"value":"high"}},
            {"type":"water_usage_control","params":{"value":"medium"}}
        ]
    });
    request(
        app.addr,
        "POST",
        "/api/v2/timers",
        timer.to_string().as_bytes(),
        200,
    )
    .await;
    let timers = app.get("/api/v2/timers").await;
    let id = timers.as_object().unwrap().keys().next().unwrap();
    let path = format!("/api/v2/timers/{id}/action");
    let body = json!({"action":"execute_now"});
    for (reply, expected) in [("fail", 500), ("ok", 200)] {
        let (response, ()) = tokio::join!(
            timeout(Duration::from_secs(12), server.request("PUT", &path, &body)),
            async {
                assert_eq!(
                    local.reply("set_custom_mode", json!(["ok"])).await,
                    json!([103])
                );
                let water = local.receive().await;
                assert_eq!(water["method"], "set_water_box_custom_mode");
                assert_eq!(water["params"], json!([202]));
                // This setter ignores the result payload. A MiIO error rejects the call.
                if reply == "fail" {
                    local
                        .send(json!({"id":water["id"],"error":{"code":-2,"message":"busy"}}))
                        .await;
                } else {
                    let start = tokio::time::Instant::now();
                    local.send(json!({"id":water["id"],"result":["ok"]})).await;
                    tokio::time::sleep(Duration::from_secs(1)).await;
                    assert_eq!(local.reply("app_start", json!(["ok"])).await, json!([]));
                    assert!(start.elapsed() >= Duration::from_secs(5));
                }
            }
        );
        assert_eq!(response.expect("timer reply").unwrap().0, expected);
    }
    app.close().await;
}

#[tokio::test]
async fn j15_missing_resource_survives_startup_with_unreadable_room_data() {
    let (dir, app) = embedded(
        msmart_settings(),
        json!({"files":{
            "/oem/midea/device.sn8":"750Y000V",
            "/oem/slam/room_cfg02.settings":"{"
        }}),
    )
    .await;
    let app = Running::from_app(dir, app);
    assert_eq!(
        app.get(ROBOT).await["implementation"],
        "MideaJ15UltraValetudoRobot"
    );
    let events = timeout(WAIT, async {
        loop {
            let events = app.get(EVENTS).await;
            if events[0].is_object() {
                break events;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    assert_eq!(events[0]["__class"], "MissingResourceValetudoEvent");
    assert_eq!(events[0]["id"], "midea_ai_model");
    assert_eq!(
        events[0]["message"],
        "The large obstacle detection AI model is missing."
    );
    let error = request(app.addr, "PUT", WIFI, CREDENTIALS, 500).await;
    assert!(error.contains("provisioning peer"), "{error}");
    app.close().await;
}

#[tokio::test]
async fn video_and_kill_do_not_wait_for_a_firmware_reply() {
    let firmware = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let producer = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let address = UdpSocket::bind("127.0.0.1:0")
        .await
        .unwrap()
        .local_addr()
        .unwrap();
    let (dir, application) = embedded(
        miio(firmware.local_addr().unwrap().port()),
        json!({
            "files":{"/mnt/default/device.conf":"model=roborock.vacuum.a51\ndid=9\nkey=test"},
            "camera":{"port":address.port(),"peer":producer.local_addr().unwrap()}
        }),
    )
    .await;
    let app = Running::from_app(dir, application);
    let (mut peer, _cloud) = handshake(&app, firmware).await;
    let stream = "/api/v2/robot/capabilities/DuststreamingCapability/stream";
    request(
        app.addr,
        "PUT",
        "/api/v2/valetudo/config/duststreaming",
        br#"{"enabled":true}"#,
        200,
    )
    .await;
    let mut first = open(app.addr, "GET", stream, &[], 200).await;
    let pending = tokio::spawn(request(
        app.addr,
        "PUT",
        START,
        br#"{"action":"start"}"#,
        200,
    ));
    let command = peer.receive().await;
    assert_eq!(command["method"], "app_start");
    // Hold the firmware response throughout the video request and kill.
    timeout(Duration::from_millis(400), async {
        let mut second = open(app.addr, "GET", stream, &[], 200).await;
        producer.send_to(&[0x47; 188], address).await.unwrap();
        for client in [&mut first, &mut second] {
            let mut packet = [0; 188];
            client.read_exact(&mut packet).await.unwrap();
            assert_eq!(packet, [0x47; 188]);
        }
        request(app.addr, "GET", "/_killswitch/camera", &[], 200).await;
        assert_eq!(first.read(&mut [0]).await.unwrap(), 0);
        assert_eq!(second.read(&mut [0]).await.unwrap(), 0);
        request(app.addr, "GET", stream, &[], 503).await;
        let _released = UdpSocket::bind(address).await.unwrap();
    })
    .await
    .expect("camera blocked behind firmware");
    assert!(!pending.is_finished());
    peer.send(json!({"id":command["id"],"result":["ok"]})).await;
    pending.await.unwrap();
    app.close().await;
}

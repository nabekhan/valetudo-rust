use super::*;
use valetudo_drivers::live::{self, Endpoints, Transport, Update};
use valetudo_robot::ValetudoRobot;

const CAPS: &str = "/api/v2/robot/capabilities";
const ATTRS: &str = "/api/v2/robot/state/attributes";

async fn connect(name: &str) -> (live::Session, Peer, Peer) {
    let local = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let cloud = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let mut cfg = Config::new(9, LOCAL, CLOUD);
    cfg.local_peer = local.local_addr().unwrap();
    cfg.cloud_bind = "127.0.0.1:0".parse().unwrap();
    let selection = live::Config::select(name, false, &DeviceInfo::default()).unwrap();
    let mut session = live::Session::bind(selection, Transport::Miio(cfg))
        .await
        .unwrap();
    let Endpoints::Miio {
        local: la,
        cloud: ca,
    } = session.endpoints
    else {
        panic!("expected MiIO")
    };
    let local = Peer {
        socket: local,
        addr: la,
        codec: Codec::new(LOCAL),
    };
    let cloud = Peer {
        socket: cloud,
        addr: ca,
        codec: Codec::new(CLOUD),
    };
    assert_eq!(local.receive().await, hello());
    local.packet(42, None).await;
    assert!(matches!(update(&mut session).await,Update::Miio(e) if *e==Event::LocalReady));
    (session, local, cloud)
}
async fn update(s: &mut live::Session) -> Update {
    timeout(Duration::from_secs(3), s.updates.recv())
        .await
        .unwrap()
        .unwrap()
}
fn level(a: &Value) -> &Value {
    &a.as_array()
        .unwrap()
        .iter()
        .find(|v| v["__class"] == "BatteryStateAttribute")
        .unwrap()["level"]
}
#[tokio::test]
async fn vendor_pushes_and_basic_commands_through_trait() {
    for (name, push, cmd, params, result) in [
        (
            RR,
            json!({"id":101,"method":"props","params":{"battery":77}}),
            "app_start",
            json!([]),
            json!(["ok"]),
        ),
        (
            DR,
            json!({"id":101,"method":"properties_changed","params":[{"siid":3,"piid":1,"value":77}]}),
            "action",
            json!({"did":9,"siid":2,"aiid":1,"in":[]}),
            json!({"code":0}),
        ),
        (
            VI,
            json!({"id":101,"method":"prop.battary_life","params":[77]}),
            "set_mode_withroom",
            json!([0, 1, 0]),
            json!(["ok"]),
        ),
    ] {
        let (mut s, _local, mut peer) = connect(name).await;
        assert_eq!(s.robot.0.identity()["implementation"], name);
        assert_eq!(s.robot.revision(), 0);
        assert!(
            s.robot
                .request("PUT", &format!("{CAPS}/OtherCapability"), &json!({}))
                .is_none()
        );
        assert_eq!(
            s.robot.request(
                "PUT",
                &format!("{CAPS}/BasicControlCapability"),
                &json!({"action":"invalid"})
            ),
            Some((400, Value::Null))
        );
        peer.packet(42, Some(push)).await;
        if name != VI {
            assert_eq!(peer.message().await["result"], "ok");
        }
        assert!(matches!(update(&mut s).await, Update::Attributes));
        assert_eq!(*level(&s.robot.0.attributes()), 77);
        assert!(matches!(update(&mut s).await,Update::Miio(e) if *e==Event::CloudConnected));
        let mut robot = s.robot.clone().boxed();
        let command = tokio::task::spawn_blocking(move || {
            robot.request(
                "PUT",
                &format!("{CAPS}/basiccontrolcapability/"),
                &json!({"action":"start"}),
            )
        });
        let message = peer.message().await;
        assert_eq!(message["method"], cmd);
        assert_eq!(message["params"], params);
        peer.reply(&message, result).await;
        assert_eq!(command.await.unwrap(), Some((200, Value::Null)));
        s.shutdown().await.unwrap();
    }
}

#[tokio::test]
async fn state_polls_errors_events_and_shutdown() {
    let (mut s, mut local, mut cloud) = connect(RR).await;
    let robot = s.robot.0.clone();
    assert_eq!(
        robot
            .request_async("GET", "/api/v2/robot/state/map", &Value::Null)
            .await
            .unwrap()
            .1,
        robot.map()
    );
    for path in [ATTRS, "/api/v2/robot/state"] {
        let (response, ()) = tokio::join!(robot.request_async("GET", path, &Value::Null), async {
            let q = local.message().await;
            assert_eq!(q["method"], "get_status");
            local.reply(&q, json!([{"state":3,"battery":52}])).await;
        });
        assert_eq!(
            response,
            Some((
                200,
                if path == ATTRS {
                    robot.attributes()
                } else {
                    robot.state()
                }
            ))
        );
        assert_eq!(*level(&robot.attributes()), 52);
        assert!(matches!(update(&mut s).await, Update::Attributes));
    }
    for (path, verb, data, err) in [
        (
            ATTRS.to_string(),
            "GET",
            Value::Null,
            "MiioErrorResponseRobotFirmwareError: busy",
        ),
        (
            format!("{CAPS}/BasicControlCapability"),
            "PUT",
            json!({"action":"pause"}),
            "busy",
        ),
    ] {
        let (response, ()) = tokio::join!(robot.request_async(verb, &path, &data), async {
            let q = local.message().await;
            local
                .packet(
                    43,
                    Some(json!({"id":q["id"],"error":{"code":-2,"message":"busy"}})),
                )
                .await;
        });
        assert_eq!(response, Some((500, json!(err))));
    }
    cloud
        .packet(
            44,
            Some(json!({"id":41,"method":"event.bin_full","params":[]})),
        )
        .await;
    assert_eq!(cloud.message().await["id"], 41);
    let Update::Raise(event) = update(&mut s).await else {
        panic!("missing event")
    };
    assert_eq!(event["__class"], "DustBinFullValetudoEvent");
    assert!(uuid::Uuid::parse_str(event["id"].as_str().unwrap()).is_ok());
    assert_eq!(event["processed"], false);
    assert!(matches!(update(&mut s).await, Update::Miio(_)));
    let other = robot.clone();
    let pending =
        tokio::spawn(async move { other.request_async("GET", ATTRS, &Value::Null).await });
    assert_eq!(cloud.message().await["method"], "get_status");
    timeout(Duration::from_secs(1), s.shutdown())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(pending.await.unwrap().unwrap().0, 500);
    assert_eq!(
        robot
            .request_async("GET", ATTRS, &Value::Null)
            .await
            .unwrap()
            .0,
        500
    );
    let _rebound = UdpSocket::bind(cloud.addr).await.unwrap();
}

#[tokio::test]
async fn viomi_fds_publishes_without_state_poll() {
    use axum::{body::Body, http::Request};
    use tower::ServiceExt;
    let (mut s, _local, _cloud) = connect(VI).await;
    let data =
        include_bytes!("../../../../backend/test/lib/robots/3irobotix/res/map/converted_3790.bin");
    let request = Request::put("/api/miio/fds_upload_handler/map")
        .header("content-length", data.len())
        .body(Body::from(&data[..]))
        .unwrap();
    assert_eq!(
        s.uploads
            .clone()
            .unwrap()
            .oneshot(request)
            .await
            .unwrap()
            .status(),
        200
    );
    assert!(matches!(update(&mut s).await, Update::Map));
    assert_eq!(s.robot.revision(), 1);
    let expected: Value = serde_json::from_str(include_str!(
        "../../../../backend/test/lib/robots/3irobotix/res/map/converted_3790.json"
    ))
    .unwrap();
    assert_eq!(
        s.robot.0.map()["metaData"]["vendorMapId"],
        expected["metaData"]["vendorMapId"]
    );
    let segments = s
        .robot
        .request(
            "GET",
            &format!("{CAPS}/MapSegmentationCapability"),
            &Value::Null,
        )
        .unwrap();
    assert_eq!(segments.0, 200);
    assert!(!segments.1.as_array().unwrap().is_empty());
    s.shutdown().await.unwrap();
}

#[tokio::test]
async fn all_miio_profiles_are_routable_in_both_modes() {
    let info = DeviceInfo::default();
    let local = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let mut count = 0;
    for profile in valetudo_robot::registry::profiles() {
        let name = &profile.implementation;
        if name.starts_with("Mock") || name.starts_with("Midea") {
            continue;
        }
        for embedded in [false, true] {
            let mut cfg = Config::new(9, LOCAL, CLOUD);
            cfg.local_peer = local.local_addr().unwrap();
            cfg.cloud_bind = "127.0.0.1:0".parse().unwrap();
            let selected = live::Config::select(name, embedded, &info).unwrap();
            let mut s = live::Session::bind(selected, Transport::Miio(cfg))
                .await
                .unwrap();
            assert_eq!(s.robot.0.identity(), profile.identity());
            let caps: Vec<_> = profile
                .capabilities(embedded)
                .map(|c| c.name.as_str())
                .collect();
            assert_eq!(
                s.robot.request("GET", CAPS, &Value::Null),
                Some((200, json!(caps)))
            );
            for c in profile.capabilities(embedded) {
                let path = format!("{CAPS}/{}", c.name);
                assert_eq!(
                    s.robot
                        .request("GET", &format!("{path}/properties"), &Value::Null),
                    Some((200, c.properties.clone())),
                    "{name} {path}"
                );
                if !c.presets.is_empty() {
                    assert_eq!(
                        s.robot
                            .request("GET", &format!("{path}/presets"), &Value::Null),
                        Some((200, json!(c.presets))),
                        "{name} {path}"
                    );
                }
            }
            count += 1;
            s.shutdown().await.unwrap();
        }
    }
    assert_eq!(count, 98);
}

#[tokio::test]
async fn selection_and_bind_failures_are_explicit() {
    let info = DeviceInfo::default();
    assert!(live::Config::select("MockValetudoRobot", false, &info).is_err());
    assert!(live::Config::select("auto", false, &info).is_err());
    assert!(live::Config::select("UnknownValetudoRobot", true, &info).is_err());
    let selection = live::Config::select("MideaJ12UltraValetudoRobot", false, &info).unwrap();
    assert!(matches!(
        live::Session::bind(selection, Transport::Miio(Config::new(9, LOCAL, CLOUD))).await,
        Err(live::Error::Transport(_))
    ));
    let occupied = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let mut cfg = Config::new(9, LOCAL, CLOUD);
    cfg.local_bind = occupied.local_addr().unwrap();
    let selection = live::Config::select(VI, false, &info).unwrap();
    assert!(
        matches!(live::Session::bind(selection,Transport::Miio(cfg)).await,Err(live::Error::Io(e)) if e.kind()==std::io::ErrorKind::AddrInUse)
    );
}

#[tokio::test]
async fn auto_select_embedded_wifi_and_firmware() {
    use valetudo_drivers::wifi::Wifi;
    let info = DeviceInfo::from_files(|path| {
        (path == "/etc/miio/device.conf")
            .then(|| "did=9\nkey=test\nmodel=viomi.vacuum.v6".to_owned())
    });
    let mut selected = live::Config::select("auto", true, &info).unwrap();
    selected.low_memory = true;
    selected.firmware(|path| {
        (path == "/etc/YMsave01/os-release").then(|| "VIOMI_VERSION=01.02_0304\n".into())
    });
    let local = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let mut cfg = Config::new(9, LOCAL, CLOUD);
    cfg.local_peer = local.local_addr().unwrap();
    cfg.cloud_bind = "127.0.0.1:0".parse().unwrap();
    let mut s = live::Session::bind_with(selected, Transport::Miio(cfg), |driver| {
        let live::Driver::Viomi(d) = driver else {
            panic!("wrong adapter")
        };
        assert!(d.low_memory);
        d.wifi = Some(Wifi::new(valetudo_drivers::wifi::Link::default, || async {
            Ok(String::new())
        }));
        Ok(())
    })
    .await
    .unwrap();
    assert_eq!(
        s.robot.0.identity()["implementation"],
        "ViomiV6ValetudoRobot"
    );
    assert_eq!(s.robot.0.properties(), json!({"firmwareVersion":"0304"}));
    let path = format!("{CAPS}/WifiScanCapability");
    assert_eq!(
        s.robot.request("GET", &path, &Value::Null),
        Some((200, json!([])))
    );
    s.shutdown().await.unwrap();
}

#[tokio::test]
async fn failures_publish_prior_reads_and_keep_serving_commands() {
    let (mut s, mut local, _cloud) = connect(RR).await;
    let robot = &s.robot.0;
    let path = format!("{CAPS}/PersistentMapControlCapability");
    let enable = json!({"action":"enable"});
    let (result, ()) = tokio::join!(robot.request_async("PUT", &path, &enable), async {
        let read = local.message().await;
        assert_eq!(read["method"], "get_status");
        local
            .reply(
                &read,
                json!([{"state":3,"battery":61,"lab_status":3,"map_status":11}]),
            )
            .await;
        let write = local.message().await;
        assert_eq!(write["method"], "set_lab_status");
        assert_eq!(write["params"], json!([{"lab_status":1,"reserve_map":2}]));
        local
            .packet(
                43,
                Some(json!({"id":write["id"],"error":{"code":-1,"message":"denied"}})),
            )
            .await;
    });
    assert_eq!(result, Some((500, json!("denied"))));
    assert_eq!(*level(&s.robot.0.attributes()), 61);
    assert!(matches!(update(&mut s).await, Update::Attributes));
    let path = format!("{CAPS}/FanSpeedControlCapability/preset");
    let preset = json!({"name":"high"});
    let (result, ()) = tokio::join!(s.robot.0.request_async("PUT", &path, &preset), async {
        let write = local.message().await;
        assert_eq!(write["method"], "set_custom_mode");
        assert_eq!(write["params"], json!([103]));
        local.reply(&write, json!(["ok"])).await;
    });
    assert_eq!(result, Some((200, Value::Null)));
    s.shutdown().await.unwrap();
}

#[tokio::test]
async fn consumable_events_and_processed_ids_are_paired() {
    let (mut s, mut local, _cloud) = connect(RR).await;
    let path = format!("{CAPS}/ConsumableMonitoringCapability");
    let (result, ()) = tokio::join!(s.robot.0.request_async("GET", &path, &Value::Null), async {
        let q = local.message().await;
        assert_eq!(q["method"], "get_consumable");
        local
            .reply(&q, json!([{"main_brush_work_time":1080000}]))
            .await;
    });
    assert_eq!(result.unwrap().1[0]["remaining"]["value"], 0);
    let Update::Raise(event) = update(&mut s).await else {
        panic!("missing depletion")
    };
    assert_eq!(event["__class"], "ConsumableDepletedValetudoEvent");
    assert_eq!(event["id"], "consumable_depleted_brush_main");
    assert_eq!(event["type"], "brush");
    assert_eq!(event["subType"], "main");
    let reset = format!("{path}/brush/main");
    let body = json!({"action":"reset"});
    let (result, ()) = tokio::join!(s.robot.0.request_async("PUT", &reset, &body), async {
        let q = local.message().await;
        assert_eq!(q["method"], "reset_consumable");
        assert_eq!(q["params"], json!(["main_brush_work_time"]));
        local.reply(&q, json!(["ok"])).await;
    });
    assert_eq!(result, Some((200, Value::Null)));
    assert!(matches!(update(&mut s).await,Update::Processed(id) if event["id"]==id));
    s.shutdown().await.unwrap();
}

#[tokio::test]
async fn observer_snapshots_cloud_extensions_and_map_recovery() {
    use std::sync::Arc;
    let (mut s, _local, mut cloud) = connect(DR).await;
    let mut listener = s.robot.0.clone();
    let initial = listener.snapshot();
    cloud
        .packet(
            42,
            Some(json!({"id":17,"method":"vendor_extension","params":[]})),
        )
        .await;
    let Update::Miio(event) = update(&mut s).await else {
        panic!("missing extension event")
    };
    let Event::Unknown(request) = event.as_ref() else {
        panic!("missing request")
    };
    assert_eq!(request["method"], "vendor_extension");
    listener
        .reply(request["id"].clone(), Ok(json!({"supported":false})))
        .await
        .unwrap();
    let reply = cloud.message().await;
    assert_eq!(reply["id"], 17);
    assert_eq!(reply["result"], json!({"supported":false}));
    assert!(matches!(update(&mut s).await,Update::Miio(e) if *e==Event::CloudConnected));
    let frames: Value = serde_json::from_str(include_str!("../dreame-frames.json")).unwrap();
    for (id, data) in [
        (18, json!("e-invalid-zlib")),
        (19, frames["iframe"].clone()),
    ] {
        cloud.packet(43,Some(json!({"id":id,"method":"properties_changed","params":[{"siid":6,"piid":1,"value":data}]}))).await;
        assert_eq!(cloud.message().await["id"], id);
        if id == 18 {
            assert!(matches!(update(&mut s).await, Update::Fault(_)));
            assert_eq!(listener.snapshot().revision, 0);
        }
    }
    assert!(matches!(update(&mut s).await,Update::Raise(e) if e["id"]=="pending_map_change"));
    assert!(matches!(update(&mut s).await, Update::Map));
    let map = timeout(Duration::from_secs(1), listener.changed())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(map.revision, 1);
    assert_eq!(map.map["metaData"]["vendorMapId"], 42);
    assert!(!Arc::ptr_eq(&map.map, &initial.map));
    cloud.packet(44,Some(json!({"id":20,"method":"properties_changed","params":[{"siid":3,"piid":1,"value":81}]}))).await;
    assert_eq!(cloud.message().await["result"], "ok");
    let next = timeout(Duration::from_secs(1), listener.changed())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(next.revision, 1);
    assert_eq!(*level(&next.attributes), 81);
    assert!(Arc::ptr_eq(&next.map, &map.map));
    assert_eq!(next.state(), s.robot.0.state());
    s.shutdown().await.unwrap();
    assert!(matches!(listener.changed().await, Err(live::Error::Closed)));
}

#[tokio::test]
async fn http_upload_and_miio_room_lookup_publish_one_map() {
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::{TcpListener, TcpStream},
        sync::oneshot,
    };
    let (mut s, mut local, _cloud) = connect(RR).await;
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let (stop, shutdown) = oneshot::channel();
    let routes = s.uploads.clone().unwrap();
    let server = tokio::spawn(async move {
        axum::serve(listener, routes)
            .with_graceful_shutdown(async move {
                let _ = shutdown.await;
            })
            .await
            .unwrap();
    });
    let cases: Value = serde_json::from_str(include_str!("../roborock.json")).unwrap();
    let step = cases["maps"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["file"] == "S8_FW1286_with_obstacles")
        .unwrap();
    let upload = async {
        let bytes = include_bytes!(
            "../../../../backend/test/lib/robots/roborock/res/map/S8_FW1286_with_obstacles.bin"
        );
        let mut stream = TcpStream::connect(addr).await.unwrap();
        let header = format!(
            "PUT /api/miio/fds_upload_handler/room_map_2?index=2 HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\nContent-Length: {}\r\n\r\n",
            bytes.len()
        );
        stream.write_all(header.as_bytes()).await.unwrap();
        stream.write_all(bytes).await.unwrap();
        let mut response = String::new();
        stream.read_to_string(&mut response).await.unwrap();
        assert!(response.starts_with("HTTP/1.1 200 OK"));
        assert!(response.ends_with("\r\n\r\nOK"));
    };
    let firmware = async {
        let q = local.message().await;
        let wire = &step["wire"][0];
        assert_eq!(q["method"], wire["method"]);
        assert_eq!(q["params"], wire["params"]);
        local.reply(&q, wire["result"].clone()).await;
    };
    timeout(Duration::from_secs(4), async {
        tokio::join!(upload, firmware)
    })
    .await
    .unwrap();
    assert!(matches!(update(&mut s).await, Update::Map));
    assert_eq!(s.robot.revision(), step["updates"]);
    let map = s.robot.0.map();
    for (field, expected) in step["meta"].as_object().unwrap() {
        assert_eq!(&map["metaData"][field], expected);
    }
    let segments: Vec<_> = map["layers"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|l| l["type"] == "segment")
        .map(|l| &l["metaData"])
        .collect();
    assert_eq!(json!(segments), step["segments"]);
    stop.send(()).unwrap();
    server.await.unwrap();
    s.shutdown().await.unwrap();
}

#[tokio::test]
async fn active_state_triggers_map_poll_and_reducer_does_not_stop_on_failure() {
    let (mut s, _local, mut cloud) = connect(VI).await;
    cloud
        .packet(
            42,
            Some(json!({"id":74,"method":"prop.run_state","params":[3]})),
        )
        .await;
    assert!(matches!(update(&mut s).await, Update::Attributes));
    assert!(matches!(update(&mut s).await,Update::Miio(e) if *e==Event::CloudConnected));
    let q = cloud.message().await;
    assert_eq!(q["method"], "set_uploadmap");
    assert_eq!(q["params"], json!([2]));
    cloud
        .packet(
            43,
            Some(json!({"id":q["id"],"error":{"code":-3,"message":"map busy"}})),
        )
        .await;
    assert!(matches!(update(&mut s).await,Update::Fault(message) if message=="map busy"));
    cloud
        .packet(
            44,
            Some(json!({"id":75,"method":"prop.err_state","params":[502]})),
        )
        .await;
    assert!(
        matches!(update(&mut s).await,Update::Raise(e) if e["__class"]=="ErrorStateValetudoEvent"&&e["message"]=="Low battery")
    );
    assert!(matches!(update(&mut s).await, Update::Attributes));
    cloud
        .packet(
            45,
            Some(json!({"id":76,"method":"prop.err_state","params":[502]})),
        )
        .await;
    assert!(matches!(update(&mut s).await, Update::Attributes));
    s.shutdown().await.unwrap();
}

#[tokio::test]
async fn partial_reducer_failure_keeps_battery_without_emitting_attributes() {
    // Roborock updates the battery before constructing a custom fan preset.
    // A zero custom value throws before emitStateAttributesUpdated().
    let (mut session, _local, mut cloud) = connect(RR).await;
    cloud
        .packet(
            42,
            Some(json!({"id":91,"method":"props","params":{"battery":27,"fan_power":0}})),
        )
        .await;
    assert_eq!(cloud.message().await["id"], 91);
    assert!(
        matches!(update(&mut session).await,Update::Fault(m) if m=="Missing custom value for CUSTOM preset")
    );
    assert!(matches!(update(&mut session).await,Update::Miio(e) if *e==Event::CloudConnected));
    assert_eq!(*level(&session.robot.0.attributes()), 27);
    let direct = session
        .robot
        .0
        .with_driver(|driver| match driver {
            live::Driver::Roborock(d) => d.state(),
            _ => panic!("wrong vendor"),
        })
        .await
        .unwrap();
    assert_eq!(direct, session.robot.0.state());
    session.shutdown().await.unwrap();
}

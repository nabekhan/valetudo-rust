use super::*;
use rumqttc::{Publish, QoS, SubAck, SubscribeReasonCode};

const CLEAN: &str = "valetudo/fixture/MapSegmentationCapability/clean";
const SELECT: &str = r#"{"segment_ids":[17,"16"],"iterations":2,"customOrder":true}"#;
const COMMAND: &str = "valetudo/fixture/BasicControlCapability/operation/set";
const CONFIG: &str = "/api/v2/valetudo/config/interfaces/mqtt";

async fn broker(listener: TcpListener, started: oneshot::Sender<()>) {
    let mut started = Some(started);
    let (socket, _) = listener.accept().await.unwrap();
    socket.set_nodelay(true).unwrap();
    let mut client = MqttStream::new(socket);
    assert!(matches!(client.read().await, Packet::Connect(_)));
    client.socket.write_all(&[0x20, 2, 0, 0]).await.unwrap();
    let mut subscribed = false;
    let mut discovered = false;
    let mut preset = false;
    let mut disconnected = false;
    let mut requested_reset = false;
    let mut reset_confirmed = false;
    let mut rooms_seen = false;
    loop {
        match client.read().await {
            Packet::Subscribe(s) => {
                assert!(s.filters.iter().any(|f| f.path == COMMAND));
                assert!(
                    !s.filters
                        .iter()
                        .any(|f| f.path.contains("OperationModeControlCapability"))
                );
                assert!(
                    s.filters
                        .iter()
                        .any(|f| f.path.ends_with("/bin-dock/reset/set"))
                );
                assert!(
                    !s.filters
                        .iter()
                        .any(|f| f.path.ends_with("/mop-main/reset/set"))
                );
                let ack = SubAck::new(
                    s.pkid,
                    vec![SubscribeReasonCode::Success(QoS::AtLeastOnce); s.filters.len()],
                );
                client.write(Packet::SubAck(ack)).await;
                subscribed = true;
            }
            Packet::Publish(p) => {
                if p.qos == QoS::AtLeastOnce {
                    let [hi, lo] = p.pkid.to_be_bytes();
                    client.socket.write_all(&[0x40, 2, hi, lo]).await.unwrap();
                }
                match p.topic.as_str() {
                    "valetudo/fixture/FanSpeedControlCapability/preset/$format" => {
                        assert_eq!(p.payload.as_ref(), b"low,medium,high,max,off");
                        preset = true;
                    }
                    "homeassistant/vacuum/fixture/fixture_vacuum/config" => {
                        let info: Value = serde_json::from_slice(&p.payload).unwrap();
                        assert_eq!(info["device"]["model"], "Roborock S7");
                        discovered = true;
                    }
                    "valetudo/fixture/$state" if p.payload.as_ref() == b"ready" => {
                        assert!(subscribed && discovered && preset);
                        if !requested_reset {
                            requested_reset = true;
                            client.write(Packet::Publish(Publish::new(
                                "valetudo/fixture/ConsumableMonitoringCapability/brush-main/reset/set",
                                QoS::AtMostOnce,"PERFORM",
                            ))).await;
                        }
                    }
                    "valetudo/fixture/ConsumableMonitoringCapability/brush-main/reset" => {
                        assert!(!p.retain);
                        assert_eq!(p.payload.as_ref(), b"PERFORM");
                        reset_confirmed = true;
                        // The synthetic driver rejects STOP and accepts START.
                        // Only the accepted operation may produce an echo.
                        client
                            .write(Packet::Publish(Publish::new(
                                COMMAND,
                                QoS::AtMostOnce,
                                "STOP",
                            )))
                            .await;
                        client
                            .write(Packet::Publish(Publish::new(
                                COMMAND,
                                QoS::AtMostOnce,
                                "START",
                            )))
                            .await;
                    }
                    "valetudo/fixture/MapData/segments" => {
                        let rooms: Value = serde_json::from_slice(&p.payload).unwrap();
                        assert_eq!(rooms["16"], "Hall");
                        assert_eq!(rooms["17"], "Study");
                        rooms_seen = true;
                    }
                    "valetudo/fixture/BasicControlCapability/operation" => {
                        assert_eq!(p.payload.as_ref(), b"START");
                        assert!(!p.retain);
                        assert!(rooms_seen);
                        // Unknown rooms must neither reach firmware nor produce an echo.
                        for payload in [r#"{"segment_ids":[999]}"#, SELECT] {
                            client
                                .write(Packet::Publish(Publish::new(
                                    format!("{CLEAN}/set"),
                                    QoS::AtMostOnce,
                                    payload,
                                )))
                                .await;
                        }
                    }
                    CLEAN => {
                        assert_eq!(p.payload.as_ref(), SELECT.as_bytes());
                        assert!(!p.retain);
                        started.take().unwrap().send(()).unwrap();
                    }
                    "valetudo/fixture/$state" if p.payload.as_ref() == b"disconnected" => {
                        disconnected = true
                    }
                    _ => {}
                }
            }
            Packet::Unsubscribe(u) => {
                let [hi, lo] = u.pkid.to_be_bytes();
                client.socket.write_all(&[0xb0, 2, hi, lo]).await.unwrap();
            }
            Packet::Disconnect => {
                assert!(disconnected && reset_confirmed);
                break;
            }
            other => panic!("unexpected packet {other:?}"),
        }
    }
}

#[tokio::test]
async fn mqtt_discovery_and_command_reach_the_selected_driver() {
    let (app, mut local, _cloud) = connect(RR).await;
    super::audit::install_rooms(&app, &mut local).await;
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut config = app.get(CONFIG).await;
    config["enabled"] = json!(true);
    config["optionalExposedCapabilities"] = json!(["ConsumableMonitoringCapability"]);
    config["identity"]["identifier"] = json!("fixture");
    config["connection"]["port"] = json!(listener.local_addr().unwrap().port());
    request(app.addr, "PUT", CONFIG, config.to_string().as_bytes(), 400).await;
    assert_eq!(app.get(CONFIG).await["enabled"], false);
    config["connection"]["host"] = json!("127.0.0.1");
    let (started, rx) = oneshot::channel();
    let task = tokio::spawn(broker(listener, started));
    request(app.addr, "PUT", CONFIG, config.to_string().as_bytes(), 200).await;
    assert_eq!(
        local
            .reply(
                "get_status",
                json!([{"state":3,"battery":71,"fan_power":102}])
            )
            .await,
        json!({})
    );
    local
        .reply("get_consumable", json!([{"main_brush_work_time":60}]))
        .await;
    local
        .reply(
            "get_network_info",
            json!({"bssid":"synthetic","ssid":"test","ip":"127.0.0.1","rssi":"-73"}),
        )
        .await;
    assert_eq!(
        local.reply("reset_consumable", json!(["ok"])).await,
        json!(["main_brush_work_time"])
    );
    local
        .reply("get_consumable", json!([{"main_brush_work_time":60}]))
        .await;
    let stop = local.receive().await;
    assert_eq!(stop["method"], "app_stop");
    local
        .send(json!({"id":stop["id"],"error":{"code":-2,"message":"busy"}}))
        .await;
    assert_eq!(local.reply("app_start", json!(["ok"])).await, json!([]));
    assert_eq!(
        local.reply("app_segment_clean", json!(["ok"])).await,
        json!([{"segments":[17,16],"repeat":2,"clean_order_mode":1}])
    );
    timeout(WAIT, rx).await.unwrap().unwrap();
    assert_eq!(app.get("/api/v2/mqtt/status").await["state"], "ready");
    app.close().await;
    timeout(WAIT, task).await.unwrap().unwrap();
}

#[tokio::test]
async fn event_changes_reach_broker_and_successful_interaction_clears_retained_state() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("settings.json");
    mock_config(&path, 0).unwrap();
    let app = Application::bind(&path, Some(0)).await.unwrap();
    let addr = app.listener.local_addr().unwrap();
    let server = app.server.clone();
    let (stop, rx) = oneshot::channel();
    let task = tokio::spawn(app.serve(dir.path().join("assets"), async move {
        rx.await.unwrap();
    }));
    let mut config: Value =
        serde_json::from_str(&request(addr, "GET", CONFIG, &[], 200).await).unwrap();
    config["enabled"] = true.into();
    config["identity"]["identifier"] = "events".into();
    config["connection"]["host"] = "127.0.0.1".into();
    config["connection"]["port"] = listener.local_addr().unwrap().port().into();
    request(addr, "PUT", CONFIG, config.to_string().as_bytes(), 200).await;
    let (socket, _) = timeout(WAIT, listener.accept()).await.unwrap().unwrap();
    socket.set_nodelay(true).unwrap();
    let mut client = MqttStream::new(socket);
    assert!(matches!(client.read().await, Packet::Connect(_)));
    client.socket.write_all(&[0x20, 2, 0, 0]).await.unwrap();
    let mut snapshots = 0;
    let mut stop = Some(stop);
    loop {
        match client.read().await {
            Packet::Subscribe(sub) => {
                let ack = SubAck::new(
                    sub.pkid,
                    vec![SubscribeReasonCode::Success(QoS::AtLeastOnce); sub.filters.len()],
                );
                client.write(Packet::SubAck(ack)).await;
            }
            Packet::Publish(p) => {
                if p.qos == QoS::AtLeastOnce {
                    let [hi, lo] = p.pkid.to_be_bytes();
                    client.socket.write_all(&[0x40, 2, hi, lo]).await.unwrap();
                }
                if p.topic != "valetudo/events/ValetudoEvents/valetudo_events" {
                    continue;
                }
                assert!(p.retain);
                let events: Value = serde_json::from_slice(&p.payload).unwrap();
                match snapshots {
                    0 => {
                        assert_eq!(events.as_object().unwrap().len(), 4);
                        server.services.lock().await.rehydrate_events(&json!([{"__class":"MissingResourceValetudoEvent","id":"fixture","message":"test"}]));
                    }
                    1 => {
                        assert_eq!(events["fixture"]["message"], "test");
                        client
                            .write(Packet::Publish(Publish::new(
                                "valetudo/events/ValetudoEvents/valetudo_events/interact/set",
                                QoS::AtMostOnce,
                                r#"{"id":"fixture","interaction":"ok"}"#,
                            )))
                            .await;
                    }
                    2 => {
                        assert!(events.get("fixture").is_none());
                        let event: Value = serde_json::from_str(
                            &request(addr, "GET", "/api/v2/events/fixture", &[], 200).await,
                        )
                        .unwrap();
                        assert_eq!(event["processed"], true);
                        stop.take().unwrap().send(()).unwrap();
                    }
                    _ => panic!("unexpected extra event publication"),
                }
                snapshots += 1;
            }
            Packet::Unsubscribe(u) => {
                let [hi, lo] = u.pkid.to_be_bytes();
                client.socket.write_all(&[0xb0, 2, hi, lo]).await.unwrap();
            }
            Packet::Disconnect => break,
            other => panic!("unexpected packet {other:?}"),
        }
    }
    assert_eq!(snapshots, 3);
    timeout(WAIT, task).await.unwrap().unwrap().unwrap();
}

#[tokio::test]
async fn retained_brush_alert_round_trips_through_mqtt_and_miio() {
    const ID: &str = "consumable_depleted_brush_main";
    const ALERTS: &str = "valetudo/fixture/ValetudoEvents/valetudo_events";
    let (app, mut local, _cloud) = connect(RR).await;
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut config = app.get(CONFIG).await;
    config["enabled"] = true.into();
    config["identity"]["identifier"] = "fixture".into();
    config["connection"]["host"] = "127.0.0.1".into();
    config["connection"]["port"] = listener.local_addr().unwrap().port().into();
    let (done, rx) = oneshot::channel();
    let broker = tokio::spawn(async move {
        let mut done = Some(done);
        let (socket, _) = listener.accept().await.unwrap();
        socket.set_nodelay(true).unwrap();
        let mut client = MqttStream::new(socket);
        assert!(matches!(client.read().await, Packet::Connect(_)));
        client.socket.write_all(&[0x20, 2, 0, 0]).await.unwrap();
        let mut sent = false;
        let topic = format!("{ALERTS}/interact/set");
        loop {
            match client.read().await {
                Packet::Subscribe(sub) => {
                    assert!(sub.filters.iter().any(|f| f.path == topic));
                    client
                        .write(Packet::SubAck(SubAck::new(
                            sub.pkid,
                            vec![SubscribeReasonCode::Success(QoS::AtLeastOnce); sub.filters.len()],
                        )))
                        .await;
                }
                Packet::Publish(p) => {
                    if p.qos == QoS::AtLeastOnce {
                        let [hi, lo] = p.pkid.to_be_bytes();
                        client.socket.write_all(&[0x40, 2, hi, lo]).await.unwrap();
                    }
                    if p.topic != ALERTS {
                        continue;
                    }
                    assert!(p.retain);
                    let alerts: Value = serde_json::from_slice(&p.payload).unwrap();
                    if !sent && alerts.get(ID).is_some() {
                        assert_eq!(alerts[ID]["processed"], false);
                        assert_eq!(alerts[ID]["type"], "brush");
                        assert_eq!(alerts[ID]["subType"], "main");
                        let payload = json!({"id":ID,"interaction":"reset"});
                        client
                            .write(Packet::Publish(Publish::new(
                                topic.clone(),
                                QoS::AtMostOnce,
                                payload.to_string(),
                            )))
                            .await;
                        sent = true;
                    } else if sent
                        && alerts.get(ID).is_none()
                        && let Some(tx) = done.take()
                    {
                        tx.send(()).unwrap();
                    }
                }
                Packet::Unsubscribe(u) => {
                    let [hi, lo] = u.pkid.to_be_bytes();
                    client.socket.write_all(&[0xb0, 2, hi, lo]).await.unwrap();
                }
                Packet::Disconnect => break,
                other => panic!("unexpected broker packet {other:?}"),
            }
        }
    });
    request(app.addr, "PUT", CONFIG, config.to_string().as_bytes(), 200).await;
    local
        .reply("get_status", json!([{"state":3,"battery":71}]))
        .await;
    local
        .reply(
            "get_network_info",
            json!({"ssid":"test","ip":"127.0.0.1","rssi":"-73"}),
        )
        .await;
    let supplies = "/api/v2/robot/capabilities/ConsumableMonitoringCapability";
    let (items, _) = tokio::join!(
        app.get(supplies),
        local.reply("get_consumable", json!([{"main_brush_work_time":1080000}]))
    );
    assert_eq!(items[0]["remaining"]["value"], 0);
    let reset = local.receive().await;
    assert_eq!(reset["method"], "reset_consumable");
    assert_eq!(reset["params"], json!(["main_brush_work_time"]));
    let path = format!("{EVENTS}/{ID}");
    assert_eq!(app.get(&path).await["processed"], false);
    local.send(json!({"id":reset["id"],"result":["ok"]})).await;
    timeout(WAIT, rx).await.unwrap().unwrap();
    assert_eq!(app.get(&path).await["processed"], true);
    app.close().await;
    timeout(WAIT, broker).await.unwrap().unwrap();
}

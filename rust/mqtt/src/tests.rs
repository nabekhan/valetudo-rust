use super::*;
use std::io::Read;
use valetudo_robot::{Robot, ValetudoRobot};

fn fixture() -> (Robot, Topics) {
    let robot = Robot::with_random_source(|| 0.5);
    let config = json!({"identity":{"identifier":"FixtureID"},"customizations":{"topicPrefix":"sample"},"optionalExposedCapabilities":robot.0.capabilities()});
    let mut topics = Topics::new(&config, "test", "Fixture Vacuum", "valetudo-fixture.local");
    topics.select(&robot);
    (robot, topics)
}

#[test]
fn original_topics_and_discovery() {
    let (mut robot, topics) = fixture();
    let reference: Value = serde_json::from_str(include_str!("../tests/reference.json")).unwrap();
    assert_eq!(json!(topics.subscriptions()), reference["subscriptions"]);
    let events = json!([{"id":"a"},{"id":"b"},{"id":"c"},{"id":"d"},{"id":"e","processed":true}]);
    let (readings, consumables) = topics.readings(&mut robot, &events, &json!({}), true);
    assert_eq!(consumables.unwrap().as_array().unwrap().len(), 5);
    let mut actual: HashMap<_, _> = topics
        .metadata()
        .into_iter()
        .chain(topics.discovery(&robot))
        .chain(readings)
        .collect();
    let active = actual
        .remove(&topics.topic("ValetudoEvents/valetudo_events"))
        .unwrap();
    let active: Value = serde_json::from_str(&active).unwrap();
    assert_eq!(active.as_object().unwrap().len(), 4);
    assert!(active.get("e").is_none());
    actual.insert(topics.topic("$state"), "ready".into());
    for (key, expected) in reference["publications"].as_object().unwrap() {
        let got = actual
            .remove(key)
            .unwrap_or_else(|| panic!("missing publication {key}"));
        let expected = expected.as_str().unwrap();
        if expected.starts_with('{') {
            assert_eq!(
                serde_json::from_str::<Value>(&got).unwrap(),
                serde_json::from_str::<Value>(expected).unwrap(),
                "{key}"
            );
        } else {
            assert_eq!(got, expected, "{key}");
        }
    }
    assert!(actual.is_empty(), "extra publications {actual:?}");
}

#[test]
fn commands_are_scoped_and_validated() {
    let (mut robot, topics) = fixture();
    let standard = Topics::new(&json!({}), "test", "Test", "test.local");
    let key = "KeyLockCapability/enabled/set";
    assert!(
        standard
            .command(&standard.topic(key), "ON", &mut robot)
            .is_none()
    );
    assert!(
        topics
            .command(&standard.topic(key), "ON", &mut robot)
            .is_none()
    );
    assert!(
        topics
            .command(&topics.topic(key), "INVALID", &mut robot)
            .is_none()
    );
    let mut command = |relative: &str, payload: &str| {
        topics
            .command(&topics.topic(relative), payload, &mut robot)
            .map(|c| (c.path, c.body))
    };
    assert_eq!(command(key, "ON").unwrap().1, json!({"action":"enable"}));
    assert_eq!(
        command("FanSpeedControlCapability/preset/set", "low")
            .unwrap()
            .1,
        json!({"name":"low"})
    );
    assert!(command("FanSpeedControlCapability/preset/set", "INCREASE").is_none());
    assert!(command("SpeakerVolumeControlCapability/value/set", "101").is_none());
    assert!(
        command(
            "MapSegmentationCapability/clean/set",
            r#"{"segment_ids":["bogus"]}"#
        )
        .is_none()
    );
    assert_eq!(
        command(
            "MapSegmentationCapability/clean/set",
            r#"{"segment_ids":["foo_id"],"customOrder":true}"#
        )
        .unwrap()
        .1,
        json!({"action":"start_segment_action","segment_ids":["foo_id"],"customOrder":true})
    );
    assert_eq!(
        command(
            "ConsumableMonitoringCapability/brush-main/reset/set",
            "PERFORM"
        )
        .unwrap()
        .0,
        "/api/v2/robot/capabilities/ConsumableMonitoringCapability/brush/main"
    );
    assert_eq!(
        command(
            "ValetudoEvents/valetudo_events/interact/set",
            r#"{"id":"event-1","interaction":"ok"}"#
        )
        .unwrap()
        .0,
        "/api/v2/events/event-1/interact"
    );
}

#[test]
fn discarded_map_stops_compressing_before_completion() {
    let map = json!({"layers":[{"pixels":vec![42; 100_000]}]});
    let mut batches = 0;
    let error = state::maps(&map, || {
        batches += 1;
        batches >= 2
    })
    .unwrap_err();
    assert_eq!(error.kind(), std::io::ErrorKind::BrokenPipe);
}

#[test]
fn png_and_zlib_contain_the_same_map() {
    let map = json!({"layers":[{"type":"segment","metaData":{"segmentId":123,"name":"Hall"}}]});
    assert_eq!(state::segments(&map), json!({"123":"Hall"}));
    let (raw, png) = state::maps(&map, || false).unwrap();
    let mut decoded = String::new();
    flate2::read::ZlibDecoder::new(&raw[..])
        .read_to_string(&mut decoded)
        .unwrap();
    assert_eq!(serde_json::from_str::<Value>(&decoded).unwrap(), map);
    let end = png.len() - 16;
    let start = end - raw.len() - 17;
    assert_eq!(&png[start..start + 17], b"zTXtValetudoMap\0\0");
    assert_eq!(&png[start + 17..end], raw);
    assert_eq!(
        &png[end..end + 4],
        crc32fast::hash(&png[start..end]).to_be_bytes()
    );
}

const HA_COMMAND: &str = "valetudo/local/hass/local_vacuum/command";
const CONTROL_COMMAND: &str = "valetudo/local/BasicControlCapability/operation/set";

// A single-client loopback MQTT 3.1.1 broker. Exercise the network client,
// retained commands, discovery, status updates, and orderly disconnect.
async fn broker(
    mut socket: impl tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
    done: tokio::sync::oneshot::Sender<()>,
    authenticated: bool,
    command_topic: &str,
) -> (usize, usize) {
    use bytes::BytesMut;
    use rumqttc::{Packet, Publish, SubAck, SubscribeReasonCode};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let mut input = BytesMut::new();
    let mut done = Some(done);
    let mut discovery = false;
    let mut command = false;
    let mut disconnected = false;
    let mut state_changed = false;
    let mut ha_cleaning = false;
    let mut states = Vec::new();
    let mut subscribed = HashSet::new();
    let mut removed = HashSet::new();
    let mut echoes = Vec::new();
    let mut count = 0;
    let mut bytes = 0;
    let mut raw_map = None;
    let mut png_map = false;
    loop {
        let packet = match Packet::read(&mut input, 8 * 1024 * 1024) {
            Ok(packet) => packet,
            Err(rumqttc::Error::InsufficientBytes(_)) => {
                assert!(socket.read_buf(&mut input).await.unwrap() > 0);
                continue;
            }
            Err(e) => panic!("{e:?}"),
        };
        let mut output = BytesMut::new();
        match packet {
            Packet::Connect(c) => {
                assert_eq!(c.client_id, "valetudo_local");
                assert!(!c.clean_session);
                if authenticated {
                    let login = c.login.unwrap();
                    assert_eq!(login.username, "local-user");
                    assert_eq!(login.password, "synthetic-pass");
                } else {
                    assert!(c.login.is_none());
                }
                let will = c.last_will.unwrap();
                assert_eq!(will.qos, QoS::AtLeastOnce);
                assert_eq!(will.topic, "valetudo/local/$state");
                assert_eq!(will.message.as_ref(), b"lost");
                assert!(will.retain);
                output.extend_from_slice(&[0x20, 2, 0, 0]);
            }
            Packet::Subscribe(s) => {
                assert!(
                    s.filters
                        .iter()
                        .any(|f| f.path == "valetudo/local/BasicControlCapability/operation/set")
                );
                for filter in &s.filters {
                    assert_eq!(filter.qos, QoS::AtLeastOnce);
                    assert!(subscribed.insert(filter.path.clone()));
                }
                let ack = SubAck::new(
                    s.pkid,
                    vec![SubscribeReasonCode::Success(QoS::AtLeastOnce); s.filters.len()],
                );
                ack.write(&mut output).unwrap();
            }
            Packet::Publish(p) => {
                count += 1;
                bytes += if matches!(
                    p.topic.as_str(),
                    "valetudo/local/MapData/map-data" | "valetudo/local/MapData/map-data-hass"
                ) {
                    p.payload.len()
                } else {
                    std::str::from_utf8(&p.payload)
                        .unwrap()
                        .encode_utf16()
                        .count()
                };
                if p.topic.ends_with("/$state") {
                    assert_eq!(p.qos, QoS::AtMostOnce);
                    assert!(p.retain);
                    states.push(String::from_utf8(p.payload.to_vec()).unwrap());
                } else {
                    assert_eq!(p.qos, QoS::AtLeastOnce);
                }
                if p.topic == "valetudo/local/BasicControlCapability/operation" {
                    assert!(!p.retain);
                    echoes.push(p.payload.clone());
                }
                if p.qos == QoS::AtLeastOnce {
                    output.extend_from_slice(&[0x40, 2]);
                    output.extend_from_slice(&p.pkid.to_be_bytes());
                }
                match p.topic.as_str() {
                    "homeassistant/vacuum/local/local_vacuum/config" => {
                        let data: Value = serde_json::from_slice(&p.payload).unwrap();
                        assert_eq!(data["command_topic"], HA_COMMAND);
                        assert_eq!(
                            data["state_topic"],
                            "valetudo/local/hass/local_vacuum/state"
                        );
                        assert_eq!(data["availability_topic"], "valetudo/local/$state");
                        assert_eq!(data["payload_start"], "START");
                        assert_eq!(data["payload_available"], "ready");
                        assert!(p.retain);
                        discovery = true;
                    }
                    "valetudo/local/$state" if p.payload.as_ref() == b"ready" => {
                        assert!(discovery);
                        assert!(subscribed.contains(command_topic));
                        for (value, retain) in [("STOP", true), ("START", false)] {
                            let mut msg = Publish::new(command_topic, QoS::AtMostOnce, value);
                            msg.retain = retain;
                            msg.write(&mut output).unwrap();
                        }
                        command = true;
                    }
                    "valetudo/local/$state" if p.payload.as_ref() == b"disconnected" => {
                        disconnected = true
                    }
                    "valetudo/local/StatusStateAttribute/status"
                        if p.payload.as_ref() == b"cleaning" =>
                    {
                        state_changed = true
                    }
                    "valetudo/local/hass/local_vacuum/state" => {
                        let vacuum: Value = serde_json::from_slice(&p.payload).unwrap();
                        ha_cleaning = vacuum["state"] == "cleaning";
                    }
                    "valetudo/local/MapData/map-data" => {
                        assert!(p.retain && p.payload.starts_with(&[0x78]));
                        let map: Value = serde_json::from_reader(flate2::read::ZlibDecoder::new(
                            p.payload.as_ref(),
                        ))
                        .unwrap();
                        assert_eq!(map["__class"], "ValetudoMap");
                        assert_eq!(map["layers"][0]["type"], "floor");
                        assert!(raw_map.replace(p.payload).is_none());
                    }
                    "valetudo/local/MapData/map-data-hass" => {
                        assert!(p.retain && p.payload.starts_with(b"\x89PNG"));
                        let raw = raw_map.as_ref().unwrap();
                        let end = p.payload.len() - 16;
                        assert_eq!(&p.payload[end - raw.len()..end], raw.as_ref());
                        assert!(!png_map);
                        png_map = true;
                    }
                    _ => {}
                }
                if state_changed
                    && ha_cleaning
                    && command
                    && raw_map.is_some()
                    && png_map
                    && let Some(tx) = done.take()
                {
                    tx.send(()).unwrap();
                }
            }
            Packet::Unsubscribe(u) => {
                for topic in u.topics {
                    assert!(removed.insert(topic));
                }
                output.extend_from_slice(&[0xb0, 2]);
                output.extend_from_slice(&u.pkid.to_be_bytes());
            }
            Packet::Disconnect => {
                assert!(disconnected);
                assert_eq!(
                    states,
                    [
                        "init",
                        "ready",
                        "init",
                        "disconnected",
                        "lost",
                        "disconnected"
                    ]
                );
                if command_topic == HA_COMMAND {
                    assert!(echoes.is_empty());
                } else {
                    assert_eq!(echoes, vec![bytes::Bytes::from_static(b"START")]);
                }
                assert_eq!(subscribed, removed);
                return (count, bytes);
            }
            _ => panic!("unexpected MQTT packet"),
        }
        socket.write_all(&output).await.unwrap();
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn loopback_round_trip() {
    round_trip(false, false).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn dns_tls_home_assistant_round_trip() {
    round_trip(true, false).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn mutual_tls_and_login() {
    round_trip(true, true).await;
}

async fn round_trip(tls: bool, mutual: bool) {
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
        .await
        .unwrap();
    let dns = tls && !mutual;
    let host = if dns { "localhost" } else { "127.0.0.1" };
    let command_topic = if dns { HA_COMMAND } else { CONTROL_COMMAND };
    let mut config = json!({"enabled":true,"connection":{"host":host,"port":listener.local_addr().unwrap().port()}});
    let acceptor = if tls {
        let keys = rcgen::generate_simple_self_signed(vec![host.into()]).unwrap();
        let cert = keys.cert.der().clone();
        config["connection"]["tls"] = json!({"enabled":true,"ca":keys.cert.pem()});
        let key = rustls::pki_types::PrivatePkcs8KeyDer::from(keys.key_pair.serialize_der());
        let crypto = std::sync::Arc::new(rustls::crypto::aws_lc_rs::default_provider());
        let builder = rustls::ServerConfig::builder_with_provider(crypto.clone())
            .with_safe_default_protocol_versions()
            .unwrap();
        let builder = if mutual {
            let client = rcgen::generate_simple_self_signed(vec!["test.local".into()]).unwrap();
            let mut trust = rustls::RootCertStore::empty();
            trust.add(client.cert.der().clone()).unwrap();
            config["connection"]["authentication"] = json!({
                "clientCertificate":{"enabled":true,"certificate":client.cert.pem(),"key":client.key_pair.serialize_pem()},
                "credentials":{"enabled":true,"username":"local-user","password":"synthetic-pass"}
            });
            let verifier =
                rustls::server::WebPkiClientVerifier::builder_with_provider(trust.into(), crypto)
                    .build()
                    .unwrap();
            builder.with_client_cert_verifier(verifier)
        } else {
            builder.with_no_client_auth()
        };
        let server = builder.with_single_cert(vec![cert], key.into()).unwrap();
        Some(tokio_rustls::TlsAcceptor::from(std::sync::Arc::new(server)))
    } else {
        None
    };
    assert!(broker_allowed(&config, dns));
    let (tx, mut rx) = tokio::sync::oneshot::channel();
    let broker = tokio::spawn(async move {
        let (socket, peer) = listener.accept().await.unwrap();
        assert!(peer.ip().is_loopback());
        if let Some(acceptor) = acceptor {
            let stream = acceptor.accept(socket).await.unwrap();
            if dns {
                assert_eq!(stream.get_ref().1.server_name(), Some("localhost"));
            }
            broker(stream, tx, mutual, command_topic).await
        } else {
            broker(socket, tx, mutual, command_topic).await
        }
    });
    let mut controller = Controller::default();
    let mut robot = Robot::default();
    let mut received = Vec::new();
    tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            let actions = controller.sync(
                &config,
                "local",
                "Loopback 🧹",
                "test.local",
                &mut robot,
                &json!([]),
            );
            for command in actions {
                assert_eq!(
                    robot
                        .request("PUT", &command.path, &command.body)
                        .unwrap()
                        .0,
                    200
                );
                received.push(command.body.clone());
                controller.complete(command, true);
            }
            tokio::select! {
                result=&mut rx=>{result.unwrap();break;}
                ()=tokio::time::sleep(Duration::from_millis(10))=>{}
            }
        }
        assert_eq!(received, vec![json!({"action":"start"})]);
        let status = controller.status();
        assert_eq!(status["state"], "ready");
        assert_eq!(status["stats"]["messages"]["count"]["received"], 2);
        if tls {
            config["enabled"] = false.into();
            controller.sync(
                &config,
                "local",
                "Loopback 🧹",
                "test.local",
                &mut robot,
                &json!([]),
            );
            assert!(controller.session.is_none());
        }
        controller.shutdown().await;
        assert_eq!(controller.status()["state"], "disconnected");
        let (count, bytes) = broker.await.unwrap();
        let stats = &controller.status()["stats"];
        assert_eq!(stats["messages"]["count"]["sent"], count);
        assert_eq!(stats["messages"]["bytes"]["sent"], bytes);
        assert_eq!(
            stats["messages"]["bytes"]["received"],
            2 * (2 + command_topic.len()) + 9
        );
        assert_eq!(
            stats["connection"],
            json!({"connects":1,"disconnects":1,"reconnects":0,"errors":0})
        );
    })
    .await
    .expect("loopback exchange timed out");
}

#[test]
fn disabled_and_invalid_configs_do_not_open_transport() {
    let mut controller = Controller::default();
    let mut robot = Robot::default();
    for (config, expected) in [
        (json!({"enabled":false}), "disconnected"),
        (
            json!({"enabled":true,"connection":{"host":"127.0.0.1","port":0}}),
            "alert",
        ),
        (
            json!({"enabled":true,"connection":{"host":"127.0.0.1","port":8883,"tls":{"enabled":true,"ca":"invalid"}}}),
            "alert",
        ),
    ] {
        assert!(
            controller
                .sync(
                    &config,
                    "test",
                    "test",
                    "test.local",
                    &mut robot,
                    &Value::Null
                )
                .is_empty()
        );
        assert_eq!(controller.status()["state"], expected);
        assert!(controller.session.is_none());
    }
}

#[test]
fn every_subscription_routes_to_a_mock_operation() {
    let (mut robot, topics) = fixture();
    for topic in topics.subscriptions() {
        let payload = if topic.ends_with("/command") {
            "LOCATE"
        } else if topic.ends_with("/interact/set") {
            r#"{"id":"pending","interaction":"yes"}"#
        } else if topic.ends_with("/operation/set") {
            "START"
        } else if topic.ends_with("/enabled/set") {
            "ON"
        } else if topic.ends_with("/mode/set") {
            "avoid"
        } else if topic.ends_with("/value/set") {
            "75"
        } else if topic.ends_with("/go/set") {
            r#"{"coordinates":{"x":1,"y":2}}"#
        } else if topic.ends_with("/clean/set") {
            r#"{"segment_ids":["foo_id"]}"#
        } else if topic.ends_with("/start/set") {
            r#"{"zones":[]}"#
        } else if topic.ends_with("OperationModeControlCapability/preset/set") {
            "mop"
        } else if topic.ends_with("/preset/set") {
            "low"
        } else {
            "PERFORM"
        };
        let command = topics.command(&topic, payload, &mut robot).expect(&topic);
        if topic.ends_with("/interact/set") {
            assert_eq!(command.path, "/api/v2/events/pending/interact");
        } else {
            let status = robot
                .request("PUT", &command.path, &command.body)
                .expect(&topic)
                .0;
            assert_eq!(status, 200, "{topic}");
        }
    }
}

#[tokio::test]
async fn broker_loss_during_shutdown_does_not_wait_for_reconnect() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::time::timeout;
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
        .await
        .unwrap();
    let config = json!({"enabled":true,"connection":{"host":"127.0.0.1","port":listener.local_addr().unwrap().port()}});
    let topics = Topics::new(&config, "loss", "Local", "test.local");
    let mut connection = Connection::open(&config, "loss", &topics).unwrap();
    let (mut peer, _) = timeout(Duration::from_secs(3), listener.accept())
        .await
        .unwrap()
        .unwrap();
    let mut buf = bytes::BytesMut::new();
    timeout(Duration::from_secs(3), async {
        loop {
            assert!(peer.read_buf(&mut buf).await.unwrap() > 0);
            match rumqttc::Packet::read(&mut buf, 1024) {
                Ok(rumqttc::Packet::Connect(_)) => break,
                Err(rumqttc::Error::InsufficientBytes(_)) => continue,
                packet => panic!("expected MQTT CONNECT, received {packet:?}"),
            }
        }
    })
    .await
    .unwrap();
    peer.write_all(&[0x20, 2, 0, 0]).await.unwrap();
    assert!(matches!(
        timeout(Duration::from_secs(3), connection.rx.recv())
            .await
            .unwrap(),
        Some(Notice::Connected)
    ));
    let task = connection.close(&topics, Phase::Subscribing);
    // The broker goes away as soon as it sees an UNSUBSCRIBE.
    assert_eq!(
        timeout(Duration::from_secs(3), peer.read_u8())
            .await
            .unwrap()
            .unwrap(),
        0xa2
    );
    drop(peer);
    timeout(Duration::from_secs(1), task)
        .await
        .expect("reconnect loop outlived lost transport")
        .unwrap();
}

#[test]
fn vacuum_features_and_state_follow_available_handles() {
    let (mut robot, mut topics) = fixture();
    topics.nodes.retain(|n| {
        !matches!(
            n.name.as_str(),
            "LocateCapability" | "FanSpeedControlCapability" | "MapSegmentationCapability"
        )
    });
    let config = topics
        .discovery(&robot)
        .into_iter()
        .find(|(topic, _)| topic.starts_with("homeassistant/vacuum/"))
        .unwrap()
        .1;
    let config: Value = serde_json::from_str(&config).unwrap();
    assert_eq!(
        config["supported_features"],
        json!(["status", "start", "stop", "pause", "return_home"])
    );
    for key in [
        "fan_speed_list",
        "set_fan_speed_topic",
        "clean_segments_command_topic",
        "clean_segments_command_template",
    ] {
        assert!(config.get(key).is_none(), "{key}");
    }
    let command = topics.hass("vacuum/command");
    assert!(topics.command(&command, "LOCATE", &mut robot).is_none());
    for action in ["START", "STOP", "PAUSE", "HOME"] {
        let parsed = topics.command(&command, action, &mut robot).unwrap();
        assert_eq!(parsed.body, json!({"action":action.to_lowercase()}));
        assert!(parsed.echo.is_none());
    }
    let (messages, _) = topics.readings(&mut robot, &json!([]), &json!({}), true);
    assert!(
        !messages
            .iter()
            .any(|(key, _)| key.contains("FanSpeedControlCapability"))
    );
    let state = messages
        .into_iter()
        .find(|(t, _)| t == &topics.hass("vacuum/state"))
        .unwrap()
        .1;
    let state: Value = serde_json::from_str(&state).unwrap();
    assert_eq!(state.as_object().unwrap().len(), 1);
    assert!(state["state"].is_string());
}

#[test]
fn missing_map_is_not_an_empty_map_anchor() {
    let (mut robot, topics) = fixture();
    let (messages, _) = topics.readings(&mut robot, &json!([]), &Value::Null, true);
    assert!(messages.contains(&(topics.topic("MapData/segments"), "{}".into())));
    assert!(
        !messages
            .iter()
            .any(|(key, _)| key == &topics.hass("sensor_MapSegments")
                || key == &topics.hass("vacuum/state"))
    );
}

mod lifecycle;

#[test]
fn registry_order_presets_modes_and_optional_handles_follow_each_model() {
    let mut robot = Robot::default();
    let mut seen_detach = false;
    let mut seen_without_rooms = false;
    for model in valetudo_robot::registry::profiles() {
        for embedded in [false, true] {
            let names: Vec<_> = model
                .capabilities(embedded)
                .map(|c| c.name.as_str())
                .collect();
            let config = json!({"optionalExposedCapabilities":names});
            let mut topics = Topics::new(&config, "unit", "Lab", "lab.local");
            topics.select_capabilities(&names, |name| model.capability(embedded, name));
            let declared: Vec<_> = topics
                .nodes
                .iter()
                .filter(|n| n.kind == "Capability")
                .map(|n| n.name.as_str())
                .collect();
            let expected: Vec<_> = names
                .iter()
                .copied()
                .filter(|name| topics.has(name))
                .collect();
            assert_eq!(declared, expected, "{}", model.implementation);
            assert!(topics.nodes.iter().all(|n| n.kind != "Status"));
            let discovery: HashMap<_, _> = topics
                .discovery(&robot)
                .into_iter()
                .map(|(topic, value)| (topic, serde_json::from_str::<Value>(&value).unwrap()))
                .collect();
            let vacuum = &discovery["homeassistant/vacuum/unit/unit_vacuum/config"];
            if !names.contains(&"MapSegmentationCapability") {
                seen_without_rooms = true;
                assert!(vacuum.get("clean_segments_command_topic").is_none());
            }
            let filters = topics.subscriptions();
            let unique: HashSet<_> = filters.iter().collect();
            assert_eq!(unique.len(), filters.len(), "{}", model.implementation);
            for entity in discovery.values() {
                for key in [
                    "command_topic",
                    "set_fan_speed_topic",
                    "clean_segments_command_topic",
                ] {
                    if let Some(topic) = entity[key].as_str() {
                        assert!(
                            filters.iter().any(|f| f == topic),
                            "{} {topic}",
                            model.implementation
                        );
                    }
                }
            }
            for cap in model.capabilities(embedded) {
                let name = &cap.name;
                if name == "CarpetSensorModeControlCapability" {
                    let options = &cap.properties["supportedModes"];
                    let key = format!("homeassistant/select/unit/unit_select_{name}/config");
                    assert_eq!(discovery[&key]["options"], *options);
                    let permits = options.as_array().unwrap().iter().any(|v| v == "detach");
                    seen_detach |= permits;
                    let topic = topics.topic(&format!("{name}/mode/set"));
                    assert_eq!(
                        topics.command(&topic, "detach", &mut robot).is_some(),
                        permits
                    );
                } else if name == "FanSpeedControlCapability" {
                    assert_eq!(vacuum["fan_speed_list"], json!(cap.presets));
                } else if name == "ConsumableMonitoringCapability" {
                    for item in cap.properties["availableConsumables"].as_array().unwrap() {
                        let kind = item["type"].as_str().unwrap();
                        let sub = item["subType"].as_str().unwrap();
                        let key = if sub == "none" {
                            kind.to_owned()
                        } else {
                            format!("{kind}-{sub}")
                        };
                        let topic = topics.topic(&format!("{name}/{key}/reset/set"));
                        let reset = topics.command(&topic, "PERFORM", &mut robot).unwrap();
                        assert_eq!(
                            reset.path,
                            format!("/api/v2/robot/capabilities/{name}/{kind}/{sub}")
                        );
                    }
                }
            }
        }
    }
    assert_eq!(seen_detach, cfg!(feature = "dreame"));
    assert_eq!(seen_without_rooms, cfg!(feature = "roborock"));
}

#[test]
fn first_attribute_registers_one_status_node_and_repeated_observation_is_stable() {
    let (mut robot, mut topics) = fixture();
    topics.nodes.retain(|n| n.kind != "Status");
    let attrs =
        json!([{"__class":"DockComponentStateAttribute","type":"water_tank_dirty","value":"ok"}]);
    let model = json!({"supportedDockComponents":["dustbag","water_tank_dirty"]});
    assert!(topics.observe_status(&model, &attrs));
    assert!(!topics.observe_status(&model, &attrs));
    assert!(!topics.observe_status(&model, &json!([])));
    let metadata: HashMap<_, _> = topics.metadata().into_iter().collect();
    assert_eq!(
        metadata[&topics.topic("DockComponentStateAttribute/$properties")],
        "dustbag,water_tank_dirty"
    );
    assert!(!metadata.contains_key(&topics.topic("DockStatusStateAttribute/$properties")));
    let (messages, items) = topics.readings(&mut robot, &json!([]), &Value::Null, false);
    assert!(items.is_none());
    assert!(messages.contains(&(
        topics.topic("DockComponentStateAttribute/dustbag"),
        "unknown".into()
    )));
    assert!(
        !messages
            .iter()
            .any(|(key, _)| key.contains("water_tank_clean")
                || key.contains("WifiConfigurationCapability"))
    );
}

#[tokio::test]
async fn tls_exception_is_explicit_and_limited_to_loopback() {
    use tokio::net::TcpListener;
    let keys = rcgen::generate_simple_self_signed(vec!["different.invalid".into()]).unwrap();
    let other = rcgen::generate_simple_self_signed(vec!["127.0.0.1".into()]).unwrap();
    let server = rustls::ServerConfig::builder_with_provider(
        rustls::crypto::aws_lc_rs::default_provider().into(),
    )
    .with_safe_default_protocol_versions()
    .unwrap()
    .with_no_client_auth()
    .with_single_cert(
        vec![keys.cert.der().clone()],
        rustls::pki_types::PrivatePkcs8KeyDer::from(keys.key_pair.serialize_der()).into(),
    )
    .unwrap();
    let acceptor = tokio_rustls::TlsAcceptor::from(std::sync::Arc::new(server));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut config = json!({"enabled":true,"connection":{"host":"127.0.0.1","port":listener.local_addr().unwrap().port(),
        "tls":{"enabled":true,"ca":other.cert.pem()}}});
    let topics = Topics::new(&config, "local", "Lab", "test.local");
    tokio::time::timeout(Duration::from_secs(5), async {
        let mut connection = Connection::open(&config, "local", &topics).unwrap();
        assert!(
            acceptor
                .accept(listener.accept().await.unwrap().0)
                .await
                .is_err()
        );
        assert!(matches!(connection.rx.recv().await, Some(Notice::Lost)));
        drop(connection);
        config["connection"]["tls"] = json!({"enabled":true,"ignoreCertificateErrors":true});
        let _connection = Connection::open(&config, "local", &topics).unwrap();
        acceptor
            .accept(listener.accept().await.unwrap().0)
            .await
            .unwrap();
        config["connection"]["host"] = "example.invalid".into();
        assert!(Connection::open(&config, "local", &topics).is_none());
    })
    .await
    .unwrap();
}

#[test]
fn numeric_homie_and_segment_ids_match_javascript_conversions() {
    let (mut robot, topics) = fixture();
    let volume = topics.topic("SpeakerVolumeControlCapability/value/set");
    for (raw, expected) in [(" +75%", 75), ("00100.8", 100), ("-0", 0), ("0x20", 0)] {
        let command = topics.command(&volume, raw, &mut robot).unwrap();
        assert_eq!(command.body["value"], expected);
        assert!(command.echo.is_none());
    }
    for invalid in ["+", "abc", "-12", "101", "e5"] {
        assert!(topics.command(&volume, invalid, &mut robot).is_none());
    }
    let map = json!({"layers":[
        {"type":"segment","metaData":{"segmentId":12.0}},
        {"type":"segment","metaData":{"segmentId":"01","name":"Desk"}},
        {"type":"wall","metaData":{"segmentId":"other"}}
    ]});
    assert_eq!(state::segments(&map), json!({"12":"12","01":"Desk"}));
    let goto = topics
        .command(
            &topics.topic("GoToLocationCapability/go/set"),
            r#"{"coordinates":{"x":1,"y":2,"extra":true}}"#,
            &mut robot,
        )
        .unwrap();
    assert_eq!(
        goto.body,
        json!({"action":"goto","coordinates":{"x":1,"y":2}})
    );
}

#[test]
fn broker_policy_checks_permissions_before_resolution() {
    let mut config = json!({"enabled":true,"connection":{"port":1883}});
    for host in [
        "localhost",
        "broker.example.org",
        "192.0.2.1",
        "2001:db8::1",
    ] {
        config["connection"]["host"] = json!(host);
        config["connection"]["tls"] = Value::Null;
        assert!(!broker_allowed(&config, false));
        assert!(broker_allowed(&config, true));
        config["connection"]["tls"] = json!({"enabled":true});
        assert!(broker_allowed(&config, true));
        config["connection"]["tls"]["ignoreCertificateErrors"] = json!(true);
        assert!(!broker_allowed(&config, true));
    }
    for host in ["127.0.0.1", "::1"] {
        config["connection"]["host"] = json!(host);
        assert!(broker_allowed(&config, false));
        config["connection"]["tls"] = json!({"enabled":true});
        assert!(!broker_allowed(&config, false));
        assert!(broker_allowed(&config, true));
        config["connection"]["tls"]["ca"] = json!("explicit");
        assert!(broker_allowed(&config, false));
    }
    for host in [
        "",
        " ",
        "broker:1883",
        "mqtt://broker",
        "user@host",
        "a..b",
        "broker/path",
    ] {
        config["connection"]["host"] = json!(host);
        assert!(!broker_allowed(&config, true));
    }
    config["connection"]["host"] = json!("localhost");
    for port in [0, 65536] {
        config["connection"]["port"] = json!(port);
        assert!(!broker_allowed(&config, true));
    }
    config["enabled"] = json!(false);
    assert!(broker_allowed(&config, false));
}

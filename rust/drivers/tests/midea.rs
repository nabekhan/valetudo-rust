use bytes::BytesMut;
use rumqttc::{Connect, Packet as Mqtt, Publish, QoS, Subscribe};
use serde_json::{Value, json};
use std::{net::SocketAddr, sync::Arc, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    time::timeout,
};
use tokio_rustls::{TlsConnector, client::TlsStream};
use valetudo_drivers::msmart::{
    rustls::{ClientConfig, RootCertStore, ServerConfig, pki_types::PrivatePkcs8KeyDer},
    *,
};
use valetudo_protocols::msmart::{ALL_INFO, Packet, Provisioning, RESPONSE, UUID_INFO};

async fn session() -> (Session, TlsConnector) {
    let (cfg, tls) = tls_config();
    (Session::bind(cfg).await.unwrap(), tls)
}
fn tls_config() -> (Config, TlsConnector) {
    let rcgen::CertifiedKey { cert, key_pair } =
        rcgen::generate_simple_self_signed(vec!["localhost".into()]).unwrap();
    let mut roots = RootCertStore::empty();
    roots.add(cert.der().clone()).unwrap();
    let server = ServerConfig::builder_with_provider(Arc::new(
        rustls::crypto::aws_lc_rs::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .unwrap()
    .with_no_client_auth()
    .with_single_cert(
        vec![cert.der().clone()],
        PrivatePkcs8KeyDer::from(key_pair.serialize_der()).into(),
    )
    .unwrap();
    let client = ClientConfig::builder_with_provider(Arc::new(
        rustls::crypto::aws_lc_rs::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .unwrap()
    .with_root_certificates(roots)
    .with_no_client_auth();
    let mut config = Config::local(
        Arc::new(server),
        Registration {
            certificate_pem: cert.pem(),
            private_key: key_pair.serialize_pem(),
        },
    );
    config.mqtt = ([127, 0, 0, 1], 0).into();
    config.https = config.mqtt;
    (config, TlsConnector::from(Arc::new(client)))
}
async fn connect(addr: SocketAddr, tls: &TlsConnector) -> TlsStream<TcpStream> {
    let stream = TcpStream::connect(addr).await.unwrap();
    stream.set_nodelay(true).unwrap();
    tls.connect("localhost".try_into().unwrap(), stream)
        .await
        .unwrap()
}
struct Peer {
    stream: TlsStream<TcpStream>,
    buf: BytesMut,
}
impl Peer {
    async fn open(s: &Session, tls: &TlsConnector) -> Self {
        Self::at(s.mqtt, tls).await
    }
    async fn at(addr: SocketAddr, tls: &TlsConnector) -> Self {
        let mut peer = Self {
            stream: connect(addr, tls).await,
            buf: BytesMut::new(),
        };
        peer.send(Mqtt::Connect(Connect::new("fixture"))).await;
        assert!(matches!(peer.read().await, Mqtt::ConnAck(_)));
        let mut sub = Subscribe::new("device/test/down", QoS::AtMostOnce);
        sub.add("map/test/down".into(), QoS::AtMostOnce)
            .add("ai/test/down".into(), QoS::AtMostOnce);
        sub.pkid = 42;
        peer.send(Mqtt::Subscribe(sub)).await;
        assert!(
            matches!(peer.read().await,Mqtt::SubAck(ack) if ack.pkid==42&&ack.return_codes.len()==3)
        );
        peer
    }
    async fn send(&mut self, p: Mqtt) {
        let mut b = BytesMut::new();
        p.write(&mut b, 1 << 20).unwrap();
        self.stream.write_all(&b).await.unwrap()
    }
    async fn read(&mut self) -> Mqtt {
        loop {
            match Mqtt::read(&mut self.buf, 1 << 20) {
                Ok(p) => return p,
                Err(rumqttc::mqttbytes::Error::InsufficientBytes(_)) => assert!(
                    timeout(Duration::from_secs(3), self.stream.read_buf(&mut self.buf))
                        .await
                        .unwrap()
                        .unwrap()
                        > 0
                ),
                Err(e) => panic!("{e}"),
            }
        }
    }
    async fn command(&mut self, topic: &str) -> Value {
        let Mqtt::Publish(p) = self.read().await else {
            panic!("expected PUBLISH")
        };
        assert_eq!(p.topic, format!("{topic}/test/down"));
        assert_eq!(p.qos, QoS::AtMostOnce);
        let v: Value = serde_json::from_slice(&p.payload).unwrap();
        assert_eq!(v["productId"], "valetudo");
        assert_eq!(v["version"], 1);
        assert!(v["timestamp"].is_number());
        assert!(uuid::Uuid::parse_str(v["nonce"].as_str().unwrap()).is_ok());
        v
    }
    async fn publish(&mut self, msg: Value) {
        self.send(Mqtt::Publish(Publish::new(
            "device/test/up",
            QoS::AtMostOnce,
            msg.to_string(),
        )))
        .await
    }
    async fn reply(&mut self, nonce: &Value, kind: u8, data: &[u8]) {
        self.publish(
            json!({"nonce":nonce,"data":hex::encode(Packet::vacuum(kind,data).encode().unwrap())}),
        )
        .await
    }
}
#[tokio::test]
async fn session_correlates_rejects_and_recovers() {
    let (mut s, tls) = session().await;
    let mut peer = Peer::open(&s, &tls).await;
    assert!(matches!(s.events.recv().await, Some(Event::Connected(_))));
    peer.send(Mqtt::PingReq).await;
    assert_eq!(peer.read().await, Mqtt::PingResp);
    let pkt = Packet::vacuum(3, &[0xaa, 1, 1]);
    let firmware = async {
        let a = peer.command("device").await;
        assert_eq!(a["data"], hex::encode(pkt.encode().unwrap()));
        peer.reply(&json!("unmatched"), 4, &[0xaa, 1, 0x22, 0])
            .await;
        assert!(
            timeout(Duration::from_millis(20), peer.read())
                .await
                .is_err()
        );
        peer.publish(json!({"nonce":a["nonce"],"data":"aa"})).await;
        let b = peer.command("device").await;
        assert_ne!(a["nonce"], b["nonce"]);
        peer.reply(&b["nonce"], 3, &[0xaa, 1, 0x27, 0]).await;
    };
    let (a, b, _) =
        tokio::join!(biased;s.client.request(&pkt,None),s.client.request(&pkt,None),firmware);
    assert!(matches!(a, Err(Error::Packet(_))));
    assert_eq!(
        Packet::decode(&b.unwrap()).unwrap().parse().unwrap(),
        json!({"zones":[]})
    );
    assert!(matches!(s.events.recv().await, Some(Event::Packet(_))));
    let (r, late) = tokio::join!(
        s.client.request(&pkt, Some(Duration::from_millis(60))),
        peer.command("device")
    );
    assert!(
        matches!(r, Err(Error::Timeout{nonce, command}) if late["nonce"]==nonce && late["data"]==command)
    );
    peer.reply(&late["nonce"], 3, &[0xaa, 1, 0x27, 0]).await;
    assert!(matches!(s.events.recv().await, Some(Event::Packet(_))));
    peer.send(Mqtt::Disconnect).await;
    assert!(matches!(
        s.events.recv().await,
        Some(Event::Disconnected(_))
    ));
    let mut peer = Peer::open(&s, &tls).await;
    s.client
        .send(
            json!({"test":true}),
            Options {
                target: Target::Ai,
                fire_and_forget: true,
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(peer.command("ai").await["data"]["test"], true);
    let client = s.client.clone();
    let (r, _) = tokio::join!(client.request(&pkt, None), async {
        peer.command("device").await;
        s.shutdown().await
    });
    assert!(matches!(r, Err(Error::Closed)));
    assert!(matches!(
        client.request(&pkt, None).await,
        Err(Error::Closed)
    ));
}
async fn http(s: &Session, tls: &TlsConnector, path: &str, data: Value) -> String {
    let mut stream = connect(s.https, tls).await;
    let body = data.to_string();
    let request = format!(
        "POST {path} HTTP/1.1\r\nHost: localhost:443\r\nContent-Type: application/json\r\n\
         Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    stream.write_all(request.as_bytes()).await.unwrap();
    let mut response = String::new();
    stream.read_to_string(&mut response).await.unwrap();
    assert!(response.starts_with("HTTP/1.1 200"));
    response.split_once("\r\n\r\n").unwrap().1.to_string()
}
#[tokio::test]
async fn https_registration_and_map_upload() {
    let (mut s, tls) = session().await;
    let reg: Value =
        serde_json::from_str(&http(&s, &tls, "/acl/device/register", json!({"uuid":"fake"})).await)
            .unwrap();
    assert_eq!(reg["data"]["mqttInfo"]["clientId"], "fake");
    assert_eq!(reg["data"]["extra"]["mapHost"], "http://localhost");
    assert_eq!(
        http(
            &s,
            &tls,
            "/v1/dev2pro/m7/map/list/mop/forbidden",
            json!({"data":"test"})
        )
        .await,
        ""
    );
    assert!(
        matches!(s.events.recv().await,Some(Event::Upload(k,v)) if k=="mop_forbidden"&&v=="test")
    );
    s.shutdown().await;
}
#[tokio::test]
async fn provisioning_resynchronizes_and_waits_for_uuid() {
    for result in [0, 5] {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let firmware = async {
            let (mut peer, _) = listener.accept().await.unwrap();
            let mut request = [0; 8];
            peer.read_exact(&mut request).await.unwrap();
            assert_eq!(
                Provisioning::decode(&request).unwrap().command_id,
                UUID_INFO
            );
            let frame = |id, data: &[u8]| {
                Provisioning {
                    command_id: id | RESPONSE,
                    payload: data,
                }
                .encode()
                .unwrap()
            };
            peer.write_all(
                &[vec![7, 8, 9], frame(UUID_INFO, &[0]), frame(ALL_INFO, &[1])].concat(),
            )
            .await
            .unwrap();
            for b in frame(UUID_INFO, b"synthetic") {
                peer.write_u8(b).await.unwrap()
            }
            let mut buf = vec![0; 6];
            peer.read_exact(&mut buf).await.unwrap();
            buf.resize(7 + u16::from_be_bytes([buf[4], buf[5]]) as usize, 0);
            peer.read_exact(&mut buf[6..]).await.unwrap();
            let p = Provisioning::decode(&buf).unwrap();
            assert_eq!(p.command_id, ALL_INFO);
            let fields: Vec<_> = std::str::from_utf8(p.payload)
                .unwrap()
                .split('\n')
                .collect();
            assert_eq!(
                &fields[..4],
                &[
                    "test",
                    "synthetic",
                    "https://euprod.mzrobo.com/",
                    "GMT+00:00"
                ]
            );
            assert!(fields[4].parse::<u64>().is_ok());
            assert_eq!(&fields[5..], &["1,13", "DE"]);
            peer.write_all(&frame(ALL_INFO, &[result])).await.unwrap();
        };
        let (r, _) = tokio::join!(
            provision(listener.local_addr().unwrap(), "test", "synthetic"),
            firmware
        );
        if result == 0 {
            r.unwrap()
        } else {
            assert!(matches!(r, Err(Error::Provision(5))))
        }
    }
}
use valetudo_drivers::midea::{Midea, Update};
fn robot(s: &Session, name: &str) -> Midea {
    Midea::new(s.client.clone(), name, false, &Default::default()).unwrap()
}
const MAX: &str = "MideaJ15MaxUltraValetudoRobot";
const E20: &str = "MideaE20PlusValetudoRobot";
const J12: &str = "MideaJ12UltraValetudoRobot";

#[tokio::test]
async fn original_states() {
    let (s, _) = session().await;
    let samples: Value = serde_json::from_str(include_str!("midea.json")).unwrap();
    for (name, case) in samples.as_object().unwrap() {
        let mut r = robot(&s, name);
        assert_eq!(json!(r.attributes()), case["initial"]);
        assert_eq!(
            json!(r.capabilities().map(|c| &c.name).collect::<Vec<_>>()),
            case["caps"]
        );
        for step in case["steps"].as_array().unwrap() {
            r.apply(&step["data"]);
            assert_eq!(
                json!(r.attributes()),
                step["attributes"],
                "{name} {:?}",
                step["data"]
            );
            let mut events = vec![];
            for u in r.drain_updates() {
                match u {
                    Update::Attributes => events.push(json!("attributes")),
                    Update::ErrorState(e) => events.push(json!(e)),
                    _ => panic!(),
                }
            }
            assert_eq!(
                events,
                step["events"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .filter(|&e| e != "poll")
                    .cloned()
                    .collect::<Vec<_>>()
            );
            if step["events"].as_array().unwrap().contains(&json!("poll")) {
                assert!(r.next_map_poll().is_some())
            }
        }
    }
    s.shutdown().await
}
#[tokio::test(start_paused = true)]
async fn incremental_maps() {
    let (mut s, _) = session().await;
    let mut r = robot(&s, MAX);
    let cases: Value =
        serde_json::from_str(include_str!("../../protocols/tests/midea.json")).unwrap();
    r.set_rooms(cases["rooms"].clone());
    for (i, update) in cases["updates"].as_array().unwrap().iter().enumerate() {
        r.upload(update[0].as_str().unwrap(), &update[1]).unwrap();
        let before = tokio::time::Instant::now();
        let evt = r.next_event(&mut s.events).await.unwrap();
        assert!(before.elapsed() >= Duration::from_millis(200));
        r.handle(evt).await.unwrap();
        if i == 0 {
            assert_eq!(r.map_revision(), 0);
            continue;
        }
        let mut actual = r.map().clone();
        actual["metaData"].as_object_mut().unwrap().remove("nonce");
        assert_eq!(actual, cases["snapshots"][i]);
    }
    r.apply(&json!({"work_status":2}));
    r.upload("points", &json!([])).unwrap();
    let evt = r.next_event(&mut s.events).await.unwrap();
    r.handle(evt).await.unwrap();
    let mut actual = r.map().clone();
    actual["metaData"].as_object_mut().unwrap().remove("nonce");
    assert_eq!(actual, cases["docked"]);
    r.clear_map();
    assert_eq!(r.map()["metaData"]["defaultMap"], true);
    s.shutdown().await
}
#[tokio::test(start_paused = true)]
async fn failed_poll_retries_after_thirty_seconds() {
    let (mut s, _) = session().await;
    let mut r = robot(&s, J12);
    r.handle(Event::Connected("test".into())).await.unwrap();
    let before = tokio::time::Instant::now();
    let evt = r.next_event(&mut s.events).await.unwrap();
    assert_eq!(before.elapsed(), Duration::from_millis(3500));
    assert!(matches!(
        r.handle(evt).await,
        Err(valetudo_drivers::midea::Error::Transport(
            Error::Timeout { .. }
        ))
    ));
    assert_eq!(before.elapsed(), Duration::from_millis(8500));
    assert_eq!(
        r.next_map_poll().unwrap() - tokio::time::Instant::now(),
        Duration::from_secs(30)
    );
    s.shutdown().await;
}

async fn replay(name: &str) {
    let (mut s, tls) = session().await;
    let mut peer = Peer::open(&s, &tls).await;
    let mut r = robot(&s, name);
    let cases: Value =
        serde_json::from_str(include_str!("../../protocols/tests/midea.json")).unwrap();
    r.set_rooms(cases["rooms"].clone());
    for update in cases["updates"].as_array().unwrap() {
        r.upload(update[0].as_str().unwrap(), &update[1]).unwrap();
    }
    assert!(matches!(s.events.recv().await, Some(Event::Connected(_))));
    let event = r.next_event(&mut s.events).await.unwrap();
    r.handle(event).await.unwrap();
    let traces: Value = serde_json::from_str(include_str!("midea-wire.json")).unwrap();
    for (i, step) in traces[name].as_array().unwrap().iter().enumerate() {
        let key = step["key"].as_str().unwrap();
        let method = step["method"].as_str().unwrap();
        let label = format!("{name} {i} {key}.{method}");
        let driver = async {
            if key.is_empty() {
                r.poll_map().await.map(|_| Value::Null)
            } else {
                r.execute(&format!("{key}Capability"), method, &step["args"])
                    .await
            }
        };
        let firmware = async {
            for item in step["wire"].as_array().unwrap() {
                let cmd = peer
                    .command(item["target"].as_str().unwrap_or("device"))
                    .await;
                assert_eq!(cmd["data"], item["command"], "{label}");
                if item.get("reply").is_some() {
                    peer.publish(json!({"nonce":cmd["nonce"],"data":item["reply"]}))
                        .await
                }
            }
        };
        let (result, _) = tokio::join!(driver, firmware);
        match result {
            Ok(mut v) => {
                assert!(
                    step.get("error").is_none(),
                    "{label} expected {}",
                    step["error"]
                );
                if method == "getStatistics" {
                    for p in v.as_array_mut().unwrap() {
                        p.as_object_mut().unwrap().remove("timestamp");
                    }
                }
                if method == "getQuirks" {
                    v.as_array_mut()
                        .unwrap()
                        .sort_by_key(|q| q["id"].as_str().unwrap().to_owned());
                }
                assert_eq!(v, step["value"], "{label}");
            }
            Err(e) => assert_eq!(json!(e.to_string()), step["error"], "{label}"),
        }
        if step.get("attributes").is_some() {
            assert_eq!(json!(r.attributes()), step["attributes"], "{label}")
        }
        if step["polls"] != 0 {
            assert!(
                r.next_map_poll().unwrap() <= tokio::time::Instant::now(),
                "{label}"
            )
        }
    }
    s.shutdown().await
}
#[tokio::test]
async fn e20_wire() {
    replay(E20).await
}
#[tokio::test]
async fn j12_wire() {
    replay(J12).await
}
#[tokio::test]
async fn max_wire() {
    replay(MAX).await
}

#[tokio::test]
async fn local_ca_signs_and_caches_by_sni() {
    let mut params = rcgen::CertificateParams::default();
    params.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
    params.key_usages = vec![rcgen::KeyUsagePurpose::KeyCertSign];
    let key = rcgen::KeyPair::generate_for(&rcgen::PKCS_RSA_SHA256).unwrap();
    let ca = params.self_signed(&key).unwrap();
    let server = local_tls(&ca.pem(), &key.serialize_pem()).unwrap();
    let mut roots = RootCertStore::empty();
    roots.add(ca.der().clone()).unwrap();
    let client = ClientConfig::builder_with_provider(Arc::new(
        rustls::crypto::aws_lc_rs::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .unwrap()
    .with_root_certificates(roots)
    .with_no_client_auth();
    let tls = TlsConnector::from(Arc::new(client));
    let dummy = Registration::generate().unwrap();
    assert!(local_tls(&ca.pem(), &dummy.private_key).is_err());
    let mut config = Config::local(server, dummy);
    config.mqtt = ([127, 0, 0, 1], 0).into();
    config.https = config.mqtt;
    let s = Session::bind(config).await.unwrap();
    let mut certs = vec![];
    for (host, addr) in [
        ("local.test", s.mqtt),
        ("local.test", s.https),
        ("maps.test", s.https),
    ] {
        let conn = tls
            .connect(
                host.try_into().unwrap(),
                TcpStream::connect(addr).await.unwrap(),
            )
            .await
            .unwrap();
        certs.push(conn.get_ref().1.peer_certificates().unwrap()[0].clone());
    }
    assert_eq!(certs[0], certs[1]);
    assert_ne!(certs[0], certs[2]);
    s.shutdown().await;
}

#[tokio::test]
async fn b8_fixture_pushes_and_j12_mqtt_uploads() {
    let (mut s, tls) = session().await;
    let mut peer = Peer::open(&s, &tls).await;
    assert!(matches!(s.events.recv().await, Some(Event::Connected(_))));
    let cases: Vec<(String, Value)> =
        serde_json::from_str(include_str!("../../protocols/tests/b8.json")).unwrap();
    let mut j12 = robot(&s, J12);
    let mut e20 = robot(&s, E20);
    let mut max = robot(&s, MAX);
    for (wire, expected) in &cases {
        peer.publish(json!({"data":wire})).await;
        let event = timeout(Duration::from_secs(2), s.events.recv())
            .await
            .unwrap()
            .unwrap();
        let Event::Packet(ref bytes) = event else {
            panic!()
        };
        let packet = Packet::decode(bytes).unwrap();
        assert_eq!(packet.parse().unwrap(), *expected);
        let r = match packet.payload.first() {
            Some(0x42 | 0x32 | 0x35) => &mut e20,
            _ if expected["water_level"] == 115 => &mut max,
            _ => &mut j12,
        };
        let handled = r.handle(event).await.unwrap().is_none();
        if expected.get("work_status").is_some() {
            assert!(handled);
            assert_eq!(
                r.attributes()
                    .iter()
                    .find(|a| a["__class"] == "BatteryStateAttribute")
                    .unwrap()["level"],
                expected["battery_percent"]
            );
            assert!(r.drain_updates().any(|u| u == Update::Attributes));
        } else if expected.get("zones").is_some()
            || expected.get("error_type").is_some()
            || expected == "SKIP"
            || expected.get("dust_collection_count").is_some()
        {
            assert!(handled)
        }
    }
    let fixture: Value =
        serde_json::from_str(include_str!("../../protocols/tests/midea.json")).unwrap();
    for (protocol, key, i) in [("map", "fullMap", 3), ("track", "fullTrack", 6)] {
        peer.publish(json!({"protocol":protocol,"data":{(key):fixture["updates"][i][1]}}))
            .await;
        let event = s.events.recv().await.unwrap();
        assert!(matches!(&event,Event::Upload(kind,_) if kind==protocol));
        j12.handle(event).await.unwrap();
    }
    let evt = j12.next_event(&mut s.events).await.unwrap();
    assert!(matches!(evt, Event::PublishMap));
    j12.handle(evt).await.unwrap();
    assert_eq!(j12.map_revision(), 1);
    assert_eq!(j12.map()["size"], fixture["snapshots"][3]["size"]);
    s.shutdown().await;
}
#[tokio::test]
async fn cancellation_and_bad_checksum_do_not_poison_future_requests() {
    let (s, tls) = session().await;
    let mut peer = Peer::open(&s, &tls).await;
    let client = s.client.clone();
    let task = tokio::spawn(async move {
        client
            .request(&Packet::vacuum(3, &[0xaa, 1, 1]), None)
            .await
    });
    let cancelled = peer.command("device").await;
    task.abort();
    assert!(task.await.unwrap_err().is_cancelled());
    let pkt = Packet::vacuum(3, &[0xaa, 1, 1]);
    let firmware = async {
        let next = peer.command("device").await;
        peer.reply(&cancelled["nonce"], 3, &[0xaa, 1, 0x27, 0])
            .await;
        let mut bytes = pkt.encode().unwrap();
        *bytes.last_mut().unwrap() ^= 1;
        peer.publish(json!({"nonce":next["nonce"],"data":hex::encode(bytes)}))
            .await;
    };
    let (r, _) = tokio::join!(s.client.request(&pkt, None), firmware);
    assert!(matches!(
        r,
        Err(Error::Packet(valetudo_protocols::Error::Checksum))
    ));
    let mut robot = robot(&s, MAX);
    robot.apply(&json!({"water_level":113}));
    let correction = peer.command("device").await;
    let data = hex::decode(correction["data"].as_str().unwrap()).unwrap();
    assert_eq!(
        Packet::decode(&data).unwrap().payload,
        &[0xaa, 1, 0x51, 115]
    );
    assert!(
        !robot
            .attributes()
            .iter()
            .any(|a| a["type"] == "water_grade")
    );
    peer.reply(&correction["nonce"], 2, &[0xaa, 1, 0x51, 0])
        .await;
    s.shutdown().await;
}

#[tokio::test]
async fn embedded_room_reload_and_device_hooks() {
    use std::sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
    };
    use valetudo_drivers::midea::{CameraHost, RoomStore};
    use valetudo_robot::registry::DeviceInfo;
    struct Rooms(Arc<Mutex<Value>>);
    impl RoomStore for Rooms {
        fn load(&self) -> std::io::Result<Option<Value>> {
            Ok(Some(self.0.lock().unwrap().clone()))
        }
        fn replace(&self, doc: &Value) -> std::io::Result<()> {
            *self.0.lock().unwrap() = doc.clone();
            Ok(())
        }
    }
    struct CameraProbe(Arc<AtomicBool>);
    impl CameraHost for CameraProbe {
        fn installed(&self) -> bool {
            true
        }
        fn start(&mut self, args: &[&str]) -> std::io::Result<()> {
            assert_eq!(
                &args[..8],
                &[
                    "--platform",
                    "midea_rk3566",
                    "--device",
                    "/dev/video5",
                    "--width",
                    "640",
                    "--height",
                    "400"
                ]
            );
            self.0.store(true, Ordering::SeqCst);
            Ok(())
        }
        fn stop(&mut self) {
            self.0.store(false, Ordering::SeqCst)
        }
        fn uninstall(&mut self) -> std::io::Result<()> {
            panic!("unexpected uninstall")
        }
    }
    let (s, tls) = session().await;
    let mut peer = Peer::open(&s, &tls).await;
    let info =
        DeviceInfo::from_files(|p| (p == "/oem/midea/device.sn8").then(|| "750Y0014\n".into()));
    let mut r = Midea::new(s.client.clone(), "auto", true, &info).unwrap();
    assert_eq!(r.profile().implementation, MAX);
    assert_eq!(
        r.properties(|_| Some("BUILD_558".into()))["firmwareVersion"],
        "558"
    );
    r.check_resources(|_| false);
    assert!(matches!(
        r.drain_updates().next(),
        Some(Update::MissingResource {
            id: "midea_ai_model",
            ..
        })
    ));
    assert!(r.capability("WifiScanCapability").is_some());
    assert!(
        r.execute(
            "WifiConfigurationCapability",
            "setWifiConfiguration",
            &json!([{"ssid":"test"}])
        )
        .await
        .is_err()
    );
    assert_eq!(
        r.obstacle_image("/userdata/aiimgs/local.jpg", |_| Ok(1))
            .unwrap(),
        Some(1)
    );
    assert_eq!(
        r.obstacle_image::<()>("/userdata/aiimgs/../other.jpg", |_| panic!())
            .unwrap(),
        None
    );
    let played = Arc::new(AtomicBool::new(false));
    let called = played.clone();
    r.set_speaker(move || {
        called.store(true, Ordering::SeqCst);
        Ok(())
    });
    r.execute("SpeakerTestCapability", "playTestSound", &json!([]))
        .await
        .unwrap();
    assert!(played.load(Ordering::SeqCst));
    let running = Arc::new(AtomicBool::new(false));
    r.set_camera_host(CameraProbe(running.clone())).unwrap();
    let _subscriber = r.camera().unwrap().subscribe().unwrap();
    assert!(running.load(Ordering::SeqCst));
    r.execute("DuststreamingCapability", "shutdown", &json!([]))
        .await
        .unwrap();
    assert!(!running.load(Ordering::SeqCst));
    let doc = Arc::new(Mutex::new(
        json!({"extra":42,"rooms":[{"id":1,"name":"Before","groundMaterialType":2}]}),
    ));
    r.set_room_store(Rooms(doc.clone()));
    let firmware = async {
        let msg = peer.command("device").await;
        assert_eq!(
            msg["data"],
            hex::encode(Packet::vacuum(3, &[170, 1, 32]).encode().unwrap())
        );
        peer.reply(&msg["nonce"], 3, &[170, 1, 32, 0, 2, 0, 0, 2, 0])
            .await;
        let msg = peer.command("device").await;
        assert_eq!(
            msg["data"],
            hex::encode(Packet::vacuum(2, &[170, 1, 36, 1, 2]).encode().unwrap())
        );
        assert_eq!(
            *doc.lock().unwrap(),
            json!({"extra":42,"rooms":[{"id":1,"name":"After","groundMaterialType":2}]})
        );
        peer.reply(&msg["nonce"], 2, &[170, 1, 36, 0]).await;
    };
    let args = json!([{"id":"1"},"After"]);
    let (res, _) = tokio::join!(
        r.execute("MapSegmentRenameCapability", "renameSegment", &args),
        firmware
    );
    res.unwrap();
    assert!(r.next_map_poll().is_some());
    let fixture: Value =
        serde_json::from_str(include_str!("../../protocols/tests/midea.json")).unwrap();
    r.upload("map", &fixture["updates"][3][1]).unwrap();
    r.handle(Event::PublishMap).await.unwrap();
    let segments = r
        .execute("MapSegmentationCapability", "getSegments", &json!([]))
        .await
        .unwrap();
    assert!(
        segments
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v["name"] == "After" && v["material"] == "wood")
    );
    s.shutdown().await;
}

#[tokio::test]
async fn map_poll_cooldown_and_malformed_reply() {
    let (s, tls) = session().await;
    let mut peer = Peer::open(&s, &tls).await;
    let mut r = robot(&s, MAX);
    r.low_memory = true;
    r.apply(&json!({"work_status":5}));
    for (i, delay) in [4, 4, 4, 4, 60, 30].into_iter().enumerate() {
        if i == 1 {
            r.apply(&json!({"work_status":2}))
        }
        let firmware = async {
            for (id, body) in [
                (0x22, vec![]),
                (0x24, vec![1, 10, 0, 11, 0, 90, 0]),
                (0x27, vec![0]),
                (0x30, vec![1, 2]),
            ] {
                let msg = peer.command("device").await;
                let data = hex::decode(msg["data"].as_str().unwrap()).unwrap();
                assert_eq!(Packet::decode(&data).unwrap().payload, &[170, 1, id]);
                if i == 5 && id == 0x24 {
                    peer.reply(&msg["nonce"], 3, &[170, 1, 0x24, 1]).await;
                    break;
                }
                peer.reply(&msg["nonce"], 3, &[vec![170, 1, id], body].concat())
                    .await;
            }
        };
        let (res, _) = tokio::join!(r.poll_map(), firmware);
        assert_eq!(res.is_err(), i == 5);
        let wait = r.next_map_poll().unwrap() - tokio::time::Instant::now();
        assert!(wait.abs_diff(Duration::from_secs(delay)) < Duration::from_secs(1));
    }
    s.shutdown().await;
}

#[tokio::test]
async fn detached_volume_preserves_order_and_bad_inputs_do_not_publish() {
    let (s, tls) = session().await;
    let mut peer = Peer::open(&s, &tls).await;
    let mut r = robot(&s, J12);
    for (cap, method, args) in [
        (
            "ZoneCleaningCapability",
            "start",
            json!([{"zones":vec![json!({});6]}]),
        ),
        (
            "MapSegmentationCapability",
            "executeSegmentAction",
            json!([vec![json!({}); 11]]),
        ),
        (
            "AutoEmptyDockAutoEmptyIntervalControlCapability",
            "setInterval",
            json!(["frequent"]),
        ),
        (
            "FanSpeedControlCapability",
            "selectPreset",
            json!(["invalid"]),
        ),
        ("BasicControlCapability", "unknown", json!([])),
        (
            "MapSegmentEditCapability",
            "splitSegment",
            json!([{"id":1},{"x":-99,"y":0},{"x":1,"y":2}]),
        ),
    ] {
        assert!(r.execute(cap, method, &args).await.is_err())
    }
    r.execute("SpeakerVolumeControlCapability", "setVolume", &json!([46]))
        .await
        .unwrap();
    let firmware = async {
        let first = peer.command("device").await;
        assert_eq!(
            first["data"],
            hex::encode(Packet::vacuum(2, &[170, 1, 0x93, 46]).encode().unwrap())
        );
        assert!(
            timeout(Duration::from_millis(25), peer.read())
                .await
                .is_err()
        );
        peer.reply(&first["nonce"], 2, &[170, 1, 0x93, 0]).await;
        let next = peer.command("device").await;
        assert_eq!(
            next["data"],
            hex::encode(Packet::vacuum(3, &[170, 1, 0x57]).encode().unwrap())
        );
        peer.reply(&next["nonce"], 3, &[170, 1, 0x57, 0]).await;
    };
    let args = json!([]);
    let (result, _) = tokio::join!(r.execute("LocateCapability", "locate", &args), firmware);
    result.unwrap();
    s.shutdown().await;
}

#[tokio::test]
async fn provisioning_rejects_bad_frames_and_early_close() {
    for corrupt in [false, true] {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let firmware = async {
            let (mut peer, _) = listener.accept().await.unwrap();
            let mut request = [0; 8];
            peer.read_exact(&mut request).await.unwrap();
            if corrupt {
                let mut ack = Provisioning {
                    command_id: UUID_INFO | RESPONSE,
                    payload: b"fake",
                }
                .encode()
                .unwrap();
                *ack.last_mut().unwrap() ^= 1;
                peer.write_all(&ack).await.unwrap();
            }
        };
        let (result, _) = tokio::join!(
            provision(listener.local_addr().unwrap(), "test", "synthetic"),
            firmware
        );
        if corrupt {
            assert!(matches!(
                result,
                Err(Error::Packet(valetudo_protocols::Error::Checksum))
            ))
        } else {
            assert!(
                matches!(result,Err(Error::Io(e)) if e.kind()==std::io::ErrorKind::UnexpectedEof)
            )
        }
    }
}

#[cfg(unix)]
#[test]
fn room_file_replacement_preserves_permissions() {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    use valetudo_drivers::midea::RoomStore;
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("target")
        .join(format!("rooms-{}.json", uuid::Uuid::new_v4()));
    assert!(path.load().unwrap().is_none());
    std::fs::write(&path, b"invalid").unwrap();
    assert!(path.load().is_err());
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o640)).unwrap();
    let before = path.metadata().unwrap();
    let doc = json!({"rooms":[{"id":3,"name":"Office"}]});
    path.replace(&doc).unwrap();
    let after = path.metadata().unwrap();
    assert_ne!(before.ino(), after.ino());
    assert_eq!(before.mode(), after.mode());
    assert_eq!(before.uid(), after.uid());
    assert_eq!(before.gid(), after.gid());
    assert_eq!(path.load().unwrap(), Some(doc));
    std::fs::remove_file(path).unwrap();
}

#[tokio::test]
async fn mqtt_qos_unsubscribe_and_shutdown_release_both_ports() {
    let (mut s, tls) = session().await;
    let mut peer = Peer::open(&s, &tls).await;
    assert!(matches!(s.events.recv().await, Some(Event::Connected(_))));
    for qos in [QoS::AtLeastOnce, QoS::ExactlyOnce] {
        let mut p = Publish::new(
            "map/test/up",
            qos,
            json!({"protocol":"track","data":{"fullTrack":"track"}}).to_string(),
        );
        p.pkid = 1;
        peer.send(Mqtt::Publish(p.clone())).await;
        if qos == QoS::AtLeastOnce {
            assert!(matches!(peer.read().await,Mqtt::PubAck(a) if a.pkid==1))
        } else {
            assert!(matches!(peer.read().await,Mqtt::PubRec(a) if a.pkid==1));
            p.dup = true;
            peer.send(Mqtt::Publish(p)).await;
            assert!(matches!(peer.read().await,Mqtt::PubRec(a) if a.pkid==1));
            peer.send(Mqtt::PubRel(rumqttc::PubRel::new(1))).await;
            assert!(matches!(peer.read().await,Mqtt::PubComp(a) if a.pkid==1));
        }
        assert!(matches!(s.events.recv().await,Some(Event::Upload(k,v)) if k=="track"&&v=="track"));
        assert!(s.events.try_recv().is_err());
    }
    let mut u = rumqttc::Unsubscribe::new("device/test/down");
    u.pkid = 7;
    peer.send(Mqtt::Unsubscribe(u)).await;
    assert!(matches!(peer.read().await,Mqtt::UnsubAck(ack) if ack.pkid==7));
    assert!(matches!(
        s.client
            .request(
                &Packet::vacuum(3, &[170, 1, 1]),
                Some(Duration::from_millis(25))
            )
            .await,
        Err(Error::Timeout { .. })
    ));
    peer.send(Mqtt::PingReq).await;
    assert_eq!(peer.read().await, Mqtt::PingResp);
    let addresses = [s.mqtt, s.https];
    s.shutdown().await;
    for addr in addresses {
        TcpListener::bind(addr).await.unwrap();
    }
}

#[tokio::test]
async fn cloud_boot_responses_and_telemetry() {
    let (mut s, tls) = session().await;
    for route in ["persistent", "rtc"] {
        let data: Value = serde_json::from_str(
            &http(&s, &tls, &format!("/v3/dev2pro/enc/{route}/key"), json!({})).await,
        )
        .unwrap();
        assert_eq!(data["requestId"], "00000000000000000000000000000000");
        // Node crypto output for the original dummy cloud's fixed 32-byte plaintext.
        assert_eq!(
            data["data"],
            "bdEiySS/DuNs7FZXXNQwQu5iV3r/xcyOWcHivLL6N2By/Ra5Vd0saBQg98NnsSnL"
        );
    }
    let data: Value = serde_json::from_str(
        &http(
            &s,
            &tls,
            "/v1/dev2pro/m7/map/part/get",
            json!({"mapPart":"semantic_node_config"}),
        )
        .await,
    )
    .unwrap();
    assert_eq!(
        data["data"]["uploadDataPeriodInSeconds"],
        json!({"highFrequency":2,"lowFrequency":60})
    );
    let data: Value = serde_json::from_str(
        &http(&s, &tls, "/v1/ota/version/check", json!({"isModule":"2"})).await,
    )
    .unwrap();
    assert_eq!(data["data"]["isModule"], "2");
    assert_eq!(data["data"]["hasNew"], "0");
    http(
        &s,
        &tls,
        "/logService/v1/dev/event-tracking",
        json!({"type":"11","value":21}),
    )
    .await;
    assert!(matches!(s.events.recv().await,Some(Event::Tracking(k,v)) if k=="11"&&v==21));
    let fixture: Value =
        serde_json::from_str(include_str!("../../protocols/tests/midea.json")).unwrap();
    http(
        &s,
        &tls,
        "/v1/dev2pro/m7/map/part/upload",
        json!({"mapPart":"map","data":fixture["updates"][3][1]}),
    )
    .await;
    let mut robot = robot(&s, MAX);
    for _ in 0..2 {
        let event = robot.next_event(&mut s.events).await.unwrap();
        robot.handle(event).await.unwrap();
    }
    assert_eq!(robot.map_revision(), 1);
    assert_eq!(robot.map()["size"], fixture["snapshots"][3]["size"]);
    s.shutdown().await;
}

#[tokio::test]
async fn provisioning_timeout_covers_the_whole_handshake() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let task = tokio::spawn(provision(addr, "test", "synthetic"));
    let (mut peer, _) = listener.accept().await.unwrap();
    let mut request = [0; 8];
    peer.read_exact(&mut request).await.unwrap();
    tokio::time::pause();
    tokio::time::advance(Duration::from_secs(16)).await;
    assert!(matches!(
        task.await.unwrap(),
        Err(Error::ProvisionTimeout("getting_uuid"))
    ));
}

#[tokio::test]
async fn live_j12_routes_b8_replies_pushes_and_timed_maps() {
    use valetudo_drivers::live::{self, Endpoints, Transport};
    use valetudo_robot::{ValetudoRobot, registry::DeviceInfo};
    let (cfg, tls) = tls_config();
    let selection = live::Config::select(J12, false, &DeviceInfo::default()).unwrap();
    let mut session = live::Session::bind(selection, Transport::MSmart(cfg))
        .await
        .unwrap();
    let Endpoints::MSmart { mqtt, https } = session.endpoints else {
        panic!("expected MSmart")
    };
    let mut peer = Peer::at(mqtt, &tls).await;
    let fixture: Value = serde_json::from_str(include_str!("midea-wire.json")).unwrap();
    let start = &fixture[J12][1];
    assert_eq!(start["key"], "BasicControl");
    assert_eq!(start["method"], "start");
    let body = json!({"action":"start"});
    let (response, ()) = tokio::join!(
        session.robot.0.request_async(
            "PUT",
            "/api/v2/robot/capabilities/BasicControlCapability",
            &body
        ),
        async {
            for message in start["wire"].as_array().unwrap() {
                let request = peer.command("device").await;
                assert_eq!(request["data"], message["command"]);
                peer.publish(json!({"nonce":request["nonce"],"data":message["reply"]}))
                    .await;
            }
        }
    );
    assert_eq!(response, Some((200, Value::Null)));
    assert_eq!(session.robot.0.attributes(), start["attributes"]);
    assert!(matches!(
        session.updates.recv().await.unwrap(),
        live::Update::Attributes
    ));
    let cases: Vec<(String, Value)> =
        serde_json::from_str(include_str!("../../protocols/tests/b8.json")).unwrap();
    let (wire, dto) = cases
        .iter()
        .find(|(_, dto)| dto["work_status"].is_number() && dto["water_level"] != 115)
        .unwrap();
    peer.publish(json!({"data":wire})).await;
    assert!(matches!(
        timeout(Duration::from_secs(1), session.updates.recv())
            .await
            .unwrap()
            .unwrap(),
        live::Update::Attributes
    ));
    let attrs = session.robot.0.attributes();
    let battery = attrs
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["__class"] == "BatteryStateAttribute")
        .unwrap();
    assert_eq!(battery["level"], dto["battery_percent"]);
    let maps: Value =
        serde_json::from_str(include_str!("../../protocols/tests/midea.json")).unwrap();
    peer.publish(json!({"protocol":"map","data":{"fullMap":maps["updates"][3][1]}}))
        .await;
    assert!(matches!(
        timeout(Duration::from_secs(2), session.updates.recv())
            .await
            .unwrap()
            .unwrap(),
        live::Update::Map
    ));
    assert_eq!(session.robot.revision(), 1);
    assert_eq!(session.robot.0.map()["size"], maps["snapshots"][3]["size"]);
    session.shutdown().await.unwrap();
    let _mqtt = TcpListener::bind(mqtt).await.unwrap();
    let _https = TcpListener::bind(https).await.unwrap();
}

#[tokio::test]
async fn live_midea_registry_embedded_providers_and_updates() {
    use valetudo_drivers::live::{self, Driver, Transport};
    use valetudo_robot::{
        ValetudoRobot,
        registry::{self, DeviceInfo},
    };
    let mut count = 0;
    for profile in registry::profiles()
        .iter()
        .filter(|p| p.implementation.starts_with("Midea"))
    {
        let info = DeviceInfo::from_files(|path| {
            (path == "/oem/midea/device.sn8").then(|| profile.ids()[0].clone())
        });
        for embedded in [false, true] {
            let name = if embedded {
                "auto"
            } else {
                &profile.implementation
            };
            let mut selected = live::Config::select(name, embedded, &info).unwrap();
            selected.firmware(|path| {
                (path == "/etc/version.conf").then(|| "EUREKA_0012\n".to_string())
            });
            let (cfg, _tls) = tls_config();
            let mut session =
                live::Session::bind_with(selected, Transport::MSmart(cfg), |driver| {
                    let Driver::Midea(d) = driver else {
                        panic!("wrong vendor")
                    };
                    d.check_resources(|_| false);
                    Ok(())
                })
                .await
                .unwrap();
            assert_eq!(session.robot.0.identity(), profile.identity());
            assert_eq!(
                session.robot.0.properties(),
                if embedded {
                    json!({"firmwareVersion":"0012"})
                } else {
                    json!({})
                }
            );
            assert!(session.uploads.is_none());
            let caps: Vec<_> = profile
                .capabilities(embedded)
                .map(|c| c.name.as_str())
                .collect();
            assert_eq!(session.robot.0.capabilities(), caps);
            for c in profile.capabilities(embedded) {
                let path = format!("/api/v2/robot/capabilities/{}", c.name);
                assert_eq!(
                    session
                        .robot
                        .request("GET", &format!("{path}/properties"), &Value::Null),
                    Some((200, c.properties.clone())),
                    "{name} {path}"
                );
                if !c.presets.is_empty() {
                    assert_eq!(
                        session
                            .robot
                            .request("GET", &format!("{path}/presets"), &Value::Null),
                        Some((200, json!(c.presets))),
                        "{name} {path}"
                    );
                }
            }
            if embedded && profile.implementation.starts_with("MideaJ15") {
                let live::Update::Raise(event) = session.updates.try_recv().unwrap() else {
                    panic!("expected resource notification")
                };
                assert_eq!(event["__class"], "MissingResourceValetudoEvent");
                assert_eq!(event["id"], "midea_ai_model");
            }
            assert!(session.updates.try_recv().is_err());
            session.shutdown().await.unwrap();
            count += 1;
        }
    }
    assert_eq!(count, 12);
}

#[tokio::test(start_paused = true)]
async fn original_telemetry_and_error_transitions() {
    let result = std::process::Command::new("node")
        .arg("tests/midea_telemetry.cjs")
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let (s, _) = session().await;
    let mut robots = std::collections::BTreeMap::new();
    let mut failures = vec![];
    let mut count = 0;
    for line in result
        .stdout
        .split(|&b| b == b'\n')
        .filter(|s| !s.is_empty())
    {
        let case: Value = serde_json::from_slice(line).unwrap();
        let model = case["model"].as_str().unwrap();
        let r = robots
            .entry(model.to_owned())
            .or_insert_with(|| robot(&s, model));
        let previous_poll = r.next_map_poll();
        tokio::time::advance(Duration::from_millis(1)).await;
        r.apply(&case["data"]);
        let mut events: Vec<_> = r
            .drain_updates()
            .map(|u| match u {
                Update::Attributes => json!("attributes"),
                Update::ErrorState(e) => json!(e),
                _ => panic!("Unexpected update {u:?}"),
            })
            .collect();
        if r.next_map_poll() != previous_poll {
            events.insert(events.len() - 1, json!("poll"));
        }
        let expected = case["events"].as_array().unwrap().clone();
        if r.attributes() != case["attributes"].as_array().unwrap() || events != expected {
            let pair = r
                .attributes()
                .iter()
                .zip(case["attributes"].as_array().unwrap())
                .find(|(a, b)| a != b);
            failures.push(format!(
                "{model} {} {pair:?} {events:?} vs {expected:?}",
                case["data"]
            ));
        }
        count += 1;
    }
    s.shutdown().await;
    assert_eq!(robots.len(), 6);
    assert_eq!(count, 660);
    assert!(
        failures.is_empty(),
        "{} differences\n{}",
        failures.len(),
        failures.join("\n")
    );
}

// Broker fault injection. No network endpoints other than this listener.
use super::*;
use bytes::BytesMut;
use rumqttc::{Packet, Publish};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    time::{sleep, timeout},
};

struct Peer {
    stream: TcpStream,
    bytes: BytesMut,
}

impl Peer {
    async fn accept(listener: &TcpListener, code: u8, resumed: bool) -> Self {
        let (stream, addr) = listener.accept().await.unwrap();
        assert!(addr.ip().is_loopback());
        stream.set_nodelay(true).unwrap();
        let mut peer = Self {
            stream,
            bytes: BytesMut::new(),
        };
        let Packet::Connect(connect) = peer.next().await else {
            panic!("missing CONNECT")
        };
        assert!(!connect.clean_session);
        assert_eq!(connect.client_id, "valetudo_system");
        assert_eq!(connect.last_will.unwrap().topic, "lab/unit/$state");
        peer.send(&[0x20, 2, u8::from(resumed), code]).await;
        peer
    }

    async fn send(&mut self, data: &[u8]) {
        self.stream.write_all(data).await.unwrap();
    }

    async fn next(&mut self) -> Packet {
        loop {
            match Packet::read(&mut self.bytes, 8 * 1024 * 1024) {
                Ok(packet) => return packet,
                Err(rumqttc::Error::InsufficientBytes(_)) => {
                    assert!(self.stream.read_buf(&mut self.bytes).await.unwrap() > 0)
                }
                Err(error) => panic!("{error:?}"),
            }
        }
    }

    async fn expect_state(&mut self, expected: &str) {
        let Packet::Publish(p) = self.next().await else {
            panic!("missing state {expected}")
        };
        assert_eq!(p.topic, "lab/unit/$state");
        assert!(p.retain);
        assert_eq!(p.qos, QoS::AtMostOnce);
        assert_eq!(p.payload.as_ref(), expected.as_bytes());
    }

    async fn subscribe(&mut self, grant: u8) -> Vec<String> {
        self.expect_state("init").await;
        let Packet::Subscribe(sub) = self.next().await else {
            panic!("missing SUBSCRIBE")
        };
        let [hi, lo] = sub.pkid.to_be_bytes();
        let mut response = vec![0x90, 2 + sub.filters.len() as u8, hi, lo];
        response.resize(4 + sub.filters.len(), 1);
        response[4] = grant;
        assert!(sub.filters.iter().all(|f| f.qos == QoS::AtLeastOnce));
        self.send(&response).await;
        sub.filters.into_iter().map(|f| f.path).collect()
    }

    async fn ack(&mut self, p: &Publish) {
        if p.qos == QoS::AtLeastOnce {
            let [hi, lo] = p.pkid.to_be_bytes();
            self.send(&[0x40, 2, hi, lo]).await;
        }
    }
}

async fn run_broker<F, Fut>(scenario: F) -> (Controller, Vec<Value>)
where
    F: FnOnce(TcpListener) -> Fut,
    Fut: std::future::Future<Output = ()> + Send + 'static,
{
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let config = json!({"enabled":true,"connection":{"host":"127.0.0.1","port":listener.local_addr().unwrap().port()},
        "identity":{"identifier":"unit"},"customizations":{"topicPrefix":"lab"}});
    let task = tokio::spawn(scenario(listener));
    let mut controller = Controller::default();
    let mut robot = Robot::default();
    let mut actions = Vec::new();
    timeout(Duration::from_secs(16), async {
        while !task.is_finished() {
            for command in controller.sync(
                &config,
                "system",
                "Robot 🧹",
                "test.local",
                &mut robot,
                &json!([]),
            ) {
                assert_eq!(
                    robot
                        .request("PUT", &command.path, &command.body)
                        .unwrap()
                        .0,
                    200
                );
                actions.push(command.body.clone());
                controller.complete(command, true);
            }
            sleep(Duration::from_millis(5)).await;
        }
        task.await.unwrap();
    })
    .await
    .expect("broker scenario timed out");
    (controller, actions)
}

#[tokio::test]
async fn incomplete_suback_never_advertises_ready() {
    let (mut controller, actions) = run_broker(|listener| async move {
        let mut peer = Peer::accept(&listener, 0, false).await;
        peer.expect_state("init").await;
        let Packet::Subscribe(sub) = peer.next().await else {
            panic!("missing SUBSCRIBE")
        };
        assert!(sub.filters.len() > 1);
        let [hi, lo] = sub.pkid.to_be_bytes();
        peer.send(&[0x90, 3, hi, lo, 1]).await;
        peer.expect_state("alert").await;
        let mut command = BytesMut::new();
        Publish::new(
            "lab/unit/hass/unit_vacuum/command",
            QoS::AtMostOnce,
            "START",
        )
        .write(&mut command)
        .unwrap();
        peer.send(&command).await;
        assert!(
            timeout(Duration::from_millis(120), peer.next())
                .await
                .is_err()
        );
    })
    .await;
    assert!(actions.is_empty());
    let status = controller.status();
    assert_eq!(status["state"], "alert");
    assert_eq!(status["stats"]["connection"]["errors"], 1);
    assert_eq!(status["stats"]["messages"]["count"]["received"], 1);
    controller.shutdown().await;
}

#[tokio::test]
async fn failed_connack_and_interrupted_setup_recover_a_persistent_session() {
    let (mut controller, actions) = run_broker(|listener| async move {
        drop(Peer::accept(&listener, 5, false).await);
        let mut first = Peer::accept(&listener, 0, false).await;
        let subscribed = first.subscribe(1).await;
        let Packet::Publish(p) = first.next().await else {
            panic!("missing metadata")
        };
        assert_eq!(p.topic, "lab/unit/$homie");
        // Leave the metadata unacknowledged and all subsequent messages queued.
        drop(first);
        let mut peer = Peer::accept(&listener, 0, true).await;
        let mut command = Publish::new(
            "lab/unit/hass/unit_vacuum/command",
            QoS::AtLeastOnce,
            "START",
        );
        command.pkid = 42;
        let mut bytes = BytesMut::new();
        command.write(&mut bytes).unwrap();
        peer.send(&bytes).await;
        let mut acked = false;
        let mut init = false;
        let mut granted = false;
        let mut discovered = false;
        let mut homie = false;
        let mut ready = false;
        loop {
            match peer.next().await {
                Packet::PubAck(ack) => {
                    assert_eq!(ack.pkid, 42);
                    acked = true;
                }
                Packet::Subscribe(sub) => {
                    assert!(init);
                    assert_eq!(
                        sub.filters
                            .iter()
                            .map(|f| f.path.clone())
                            .collect::<Vec<_>>(),
                        subscribed
                    );
                    let [hi, lo] = sub.pkid.to_be_bytes();
                    let mut ack = vec![0x90, 2 + subscribed.len() as u8, hi, lo];
                    ack.resize(4 + subscribed.len(), 1);
                    peer.send(&ack).await;
                    granted = true;
                }
                Packet::Publish(p) => {
                    match p.topic.as_str() {
                        "lab/unit/$state" if p.payload.as_ref() == b"init" => {
                            assert!(!init);
                            init = true;
                        }
                        "lab/unit/$state" if p.payload.as_ref() == b"ready" => {
                            assert!(granted && discovered && homie && !ready);
                            ready = true;
                        }
                        "lab/unit/$homie" => {
                            assert!(init && !homie);
                            homie = true;
                        }
                        "homeassistant/vacuum/unit/unit_vacuum/config" => {
                            assert!(init && !discovered);
                            discovered = true;
                            // Ready must follow the final discovery PUBACK.
                            assert!(
                                timeout(Duration::from_millis(75), peer.next())
                                    .await
                                    .is_err()
                            );
                        }
                        "lab/unit/StatusStateAttribute/status"
                            if p.payload.as_ref() == b"cleaning" =>
                        {
                            assert!(acked && ready);
                            peer.ack(&p).await;
                            break;
                        }
                        _ => assert!(init),
                    }
                    peer.ack(&p).await;
                }
                other => panic!("unexpected {other:?}"),
            }
        }
    })
    .await;
    assert_eq!(actions, vec![json!({"action":"start"})]);
    let stats = &controller.status()["stats"];
    assert_eq!(stats["connection"]["connects"], 2);
    assert_eq!(stats["connection"]["reconnects"], 2);
    assert!(stats["connection"]["errors"].as_u64().unwrap() >= 1);
    assert_eq!(
        stats["messages"]["bytes"]["received"],
        4 + "lab/unit/hass/unit_vacuum/command".len() + 5
    );
    controller.shutdown().await;
}

// Compare with tests/wire.cjs. Rejection is isolated to the failed handle.
#[tokio::test]
async fn partial_suback_preserves_granted_handles() {
    let (mut controller, actions) = run_broker(|listener| async move {
        let mut peer = Peer::accept(&listener, 0, false).await;
        peer.expect_state("init").await;
        let Packet::Subscribe(sub) = peer.next().await else {
            panic!("missing SUBSCRIBE")
        };
        assert_eq!(sub.filters.len(), 11);
        let [hi, lo] = sub.pkid.to_be_bytes();
        let denied = "lab/unit/BasicControlCapability/operation/set";
        let mut grants = vec![0x90, 13, hi, lo];
        grants.extend(
            sub.filters
                .iter()
                .map(|f| if f.path == denied { 0x80 } else { 1 }),
        );
        peer.send(&grants).await;
        loop {
            let Packet::Publish(p) = peer.next().await else {
                panic!("missing publication")
            };
            peer.ack(&p).await;
            if p.topic == "lab/unit/$state" && p.payload.as_ref() == b"ready" {
                let mut data = BytesMut::new();
                for (topic, action) in [
                    (denied, "STOP"),
                    ("lab/unit/hass/unit_vacuum/command", "START"),
                ] {
                    Publish::new(topic, QoS::AtMostOnce, action)
                        .write(&mut data)
                        .unwrap();
                }
                peer.send(&data).await;
            }
            if p.topic == "lab/unit/StatusStateAttribute/status"
                && p.payload.as_ref() == b"cleaning"
            {
                break;
            }
        }
    })
    .await;
    assert_eq!(actions, vec![json!({"action":"start"})]);
    assert_eq!(controller.status()["stats"]["connection"]["errors"], 0);
    assert_eq!(
        controller
            .session
            .as_ref()
            .unwrap()
            .topics
            .active_subscriptions()
            .len(),
        10
    );
    controller.shutdown().await;
}

#[tokio::test]
async fn map_backpressure_waits_for_puback_then_sends_the_same_png_once() {
    // Use an incompressible synthetic layer large enough to exceed the
    // controller's buffered-byte budget in one publication.
    let mut seed = 0x1234_5678u32;
    let pixels: String = (0..2_100_000)
        .map(|_| {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            char::from_digit(seed & 15, 16).unwrap()
        })
        .collect();
    let (raw, png) = state::maps(
        &json!({"__class":"ValetudoMap","metaData":{"test":pixels},"layers":[]}),
        || false,
    )
    .unwrap();
    assert!(raw.len() > 1024 * 1024);
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let config = json!({"enabled":true,"identity":{"identifier":"unit"},"customizations":{"topicPrefix":"lab"},
        "connection":{"host":"127.0.0.1","port":listener.local_addr().unwrap().port()}});
    let mut controller = Controller::default();
    let mut robot = Robot::default();
    controller.configure(&config, "system", "Lab", "test.local", &robot);
    let session = controller.session.as_mut().unwrap();
    let stats = &mut controller.stats;
    timeout(Duration::from_secs(5), async {
        let mut peer = Peer::accept(&listener, 0, false).await;
        assert!(matches!(
            session.connection.rx.recv().await,
            Some(Notice::Connected)
        ));
        session.revision = Some(robot.revision());
        for pass in 0..2 {
            session
                .prepared
                .extend([("map-data", raw.clone()), ("map-data-hass", png.clone())]);
            session.refresh_map(&mut robot, stats);
            if pass == 0 {
                let Packet::Publish(first) = peer.next().await else {
                    panic!("missing raw map")
                };
                assert_eq!(first.topic, "lab/unit/MapData/map-data");
                assert!(first.retain && first.payload.as_ref() == raw);
                session.refresh_map(&mut robot, stats);
                assert_eq!(session.prepared.len(), 1);
                assert!(session.maps.is_none());
                assert!(
                    timeout(Duration::from_millis(60), peer.next())
                        .await
                        .is_err()
                );
                peer.ack(&first).await;
                while !session.connection.drained() {
                    session.connection.wake.notified().await;
                }
                session.refresh_map(&mut robot, stats);
                let Packet::Publish(second) = peer.next().await else {
                    panic!("missing PNG")
                };
                assert_eq!(second.topic, "lab/unit/MapData/map-data-hass");
                assert!(second.retain && second.payload.as_ref() == png);
                peer.ack(&second).await;
                while !session.connection.drained() {
                    session.connection.wake.notified().await;
                }
            }
            assert!(session.prepared.is_empty());
            assert_eq!(stats.sent, 2);
            assert_eq!(stats.bytes_sent, (raw.len() + png.len()) as u64);
        }
        assert!(
            timeout(Duration::from_millis(60), peer.next())
                .await
                .is_err()
        );
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn unrelated_traffic_does_not_mask_a_stalled_subscription() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let config = json!({"enabled":true,"identity":{"identifier":"unit"},"customizations":{"topicPrefix":"lab"},
        "connection":{"host":"127.0.0.1","port":listener.local_addr().unwrap().port()}});
    let topics = Topics::new(&config, "system", "Lab", "test.local");
    let mut conn =
        Connection::with_ack_timeout(&config, "system", &topics, Duration::from_millis(250))
            .unwrap();
    timeout(Duration::from_secs(3), async {
        let mut peer = Peer::accept(&listener, 0, false).await;
        assert!(matches!(conn.rx.recv().await, Some(Notice::Connected)));
        assert!(conn.subscribe(&topics));
        let Packet::Subscribe(sub) = peer.next().await else {
            panic!("no subscribe")
        };
        let [hi, lo] = (sub.pkid + 1).to_be_bytes();
        let mut stray = vec![0x90, 2 + sub.filters.len() as u8, hi, lo];
        stray.resize(4 + sub.filters.len(), 1);
        peer.send(&stray).await;
        let mut data = BytesMut::new();
        Publish::new("unrelated", QoS::AtMostOnce, "ignored")
            .write(&mut data)
            .unwrap();
        let mut incoming = 0;
        for _ in 0..25 {
            tokio::select! {
                message=conn.rx.recv()=>match message {
                    Some(Notice::Lost)=>{assert!(incoming>0);return;}
                    Some(Notice::Message(_))=>incoming+=1,
                    _=>panic!("unexpected subscription outcome")
                },
                ()=sleep(Duration::from_millis(40))=> {
                    if peer.stream.write_all(&data).await.is_err() {break;}
                }
            }
        }
        panic!("missing acknowledgement timeout");
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn shutdown_ignores_stray_unsuback_and_bounds_an_unresponsive_broker() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let config = json!({"enabled":true,"identity":{"identifier":"unit"},"customizations":{"topicPrefix":"lab"},
        "connection":{"host":"127.0.0.1","port":listener.local_addr().unwrap().port()}});
    let topics = Topics::new(&config, "system", "Lab", "test.local");
    let mut conn = Connection::open(&config, "system", &topics).unwrap();
    timeout(Duration::from_secs(4), async {
        let mut peer = Peer::accept(&listener, 0, false).await;
        assert!(matches!(conn.rx.recv().await, Some(Notice::Connected)));
        let close = conn.close(&topics, Phase::Subscribing);
        let mut ids = HashSet::new();
        for _ in topics.subscriptions() {
            let Packet::Unsubscribe(packet) = peer.next().await else {
                panic!("expected removal")
            };
            assert!(ids.insert(packet.pkid));
        }
        let mut replies = Vec::new();
        for id in ids.iter().skip(1).copied().chain([u16::MAX]) {
            replies.extend([0xb0, 2]);
            replies.extend(id.to_be_bytes());
        }
        peer.send(&replies).await;
        // No false clean state or graceful DISCONNECT if the broker cannot
        // confirm removal of the old command filters.
        let counts = close.await.unwrap();
        assert_eq!(counts, (0, 0));
        assert!(peer.bytes.is_empty());
        assert_eq!(
            peer.stream.read_u8().await.unwrap_err().kind(),
            std::io::ErrorKind::UnexpectedEof
        );
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn malformed_suback_recovers_on_the_same_connection() {
    let (mut controller, actions) = run_broker(|listener| async move {
        let mut peer = Peer::accept(&listener, 0, false).await;
        peer.expect_state("init").await;
        let Packet::Subscribe(sub) = peer.next().await else {
            panic!("missing subscribe")
        };
        let [hi, lo] = sub.pkid.to_be_bytes();
        peer.send(&[0x90, 3, hi, lo, 1]).await;
        peer.expect_state("alert").await;
        let filters = peer.subscribe(1).await;
        assert_eq!(filters.len(), sub.filters.len());
        loop {
            let Packet::Publish(p) = peer.next().await else {
                panic!("missing announcement")
            };
            peer.ack(&p).await;
            if p.topic == "lab/unit/$state" {
                assert_eq!(p.payload.as_ref(), b"ready");
                break;
            }
        }
    })
    .await;
    assert!(actions.is_empty());
    let stats = &controller.status()["stats"]["connection"];
    assert_eq!(stats["connects"], 1);
    assert_eq!(stats["errors"], 1);
    assert_eq!(stats["reconnects"], 0);
    controller.shutdown().await;
}

#[tokio::test]
async fn shutdown_announces_init_while_large_map_awaits_ack() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let config = json!({"enabled":true,"identity":{"identifier":"unit"},"customizations":{"topicPrefix":"lab"},
        "connection":{"host":"127.0.0.1","port":listener.local_addr().unwrap().port()}});
    let mut controller = Controller::default();
    controller.configure(&config, "system", "Lab", "test.local", &Robot::default());
    timeout(Duration::from_secs(4), async {
        let mut peer = Peer::accept(&listener, 0, false).await;
        let session = controller.session.as_mut().unwrap();
        assert!(matches!(
            session.connection.rx.recv().await,
            Some(Notice::Connected)
        ));
        assert!(session.announce("ready", &mut controller.stats));
        controller.state = Phase::Ready;
        peer.expect_state("ready").await;
        assert!(session.connection.publish(
            "lab/unit/MapData/map-data",
            QoS::AtLeastOnce,
            true,
            vec![0; 1024 * 1024]
        ));
        let Packet::Publish(map) = peer.next().await else {
            panic!("missing map")
        };
        assert!(!session.connection.writable());
        let close = controller.stop().unwrap();
        peer.expect_state("init").await;
        peer.ack(&map).await;
        drop(peer);
        close.await.unwrap();
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn final_publish_before_eof_is_dispatched_once_under_the_old_grants() {
    let (mut controller, actions) = run_broker(|listener| async move {
        let mut peer = Peer::accept(&listener, 0, false).await;
        let topics = peer.subscribe(0x80).await;
        loop {
            let Packet::Publish(p) = peer.next().await else {
                panic!("expected announcement");
            };
            peer.ack(&p).await;
            if p.topic == "lab/unit/$state" && p.payload.as_ref() == b"ready" {
                break;
            }
        }
        let basic = "lab/unit/BasicControlCapability/operation/set";
        let hass = "lab/unit/hass/unit_vacuum/command";
        let allowed = if topics[0] == basic { hass } else { basic };
        let mut bytes = BytesMut::new();
        for (topic, action, retain) in [
            (topics[0].as_str(), "STOP", false),
            (allowed, "STOP", true),
            (allowed, "START", false),
        ] {
            let mut msg = Publish::new(topic, QoS::AtMostOnce, action);
            msg.retain = retain;
            msg.write(&mut bytes).unwrap();
        }
        peer.send(&bytes).await;
        peer.stream.shutdown().await.unwrap();
        // The controller must process this batch before any reconnection.
        let mut buf = Vec::new();
        peer.stream.read_to_end(&mut buf).await.unwrap();
        sleep(Duration::from_millis(75)).await;
    })
    .await;
    assert_eq!(controller.status()["state"], "lost");
    assert_eq!(
        controller.status()["stats"]["messages"]["count"]["received"],
        3
    );
    assert_eq!(actions, vec![json!({"action":"start"})]);
    controller.shutdown().await;
}

#[tokio::test]
async fn publication_window_trace() {
    let mut results = vec![];
    for bytes in [1024 * 1024, 1024 * 1024 + 1] {
        let trace = timeout(Duration::from_secs(10),async {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let config = json!({"enabled":true,"identity":{"identifier":"unit"},"customizations":{"topicPrefix":"lab"},
                "connection":{"host":"127.0.0.1","port":listener.local_addr().unwrap().port()}});
            let mut controller = Controller::default();
            controller.configure(&config,"system","Lab","test.local",&Robot::default());
            let mut peer = Peer::accept(&listener,0,false).await;
            let session = controller.session.as_mut().unwrap();
            assert!(matches!(session.connection.rx.recv().await,Some(Notice::Connected)));
            let fill = "lab/unit/fill";
            let payload = vec![0;bytes-fill.len()-4];
            assert!(session.connection.publish(fill,QoS::AtLeastOnce,true,payload));
            let Packet::Publish(held)=peer.next().await else {panic!("missing load")};
            assert_eq!(held.topic,fill);
            let mut steps=vec![];
            let mut writes=vec![];
            let mut stats=Stats::default();
            for (index,value) in ["🧹","🧹","🧹","next","offline"].into_iter().enumerate() {
                if index==1 {
                    peer.ack(&held).await;
                    while !session.connection.drained() {
                        session.connection.wake.notified().await;
                    }
                }
                if index==4 {
                    peer.stream.shutdown().await.unwrap();
                    assert!(matches!(session.connection.rx.recv().await,Some(Notice::Closed|Notice::Lost)));
                }
                let previous=stats.sent;
                let accepted=session.send("lab/unit/sample".into(),value.into(),true,&mut stats);
                assert_eq!(accepted,index!=4 && (index!=0 || bytes==1024*1024));
                steps.push([stats.sent,stats.bytes_sent]);
                if stats.sent!=previous {
                    let Packet::Publish(p)=peer.next().await else {panic!("missing sample")};
                    assert!(p.retain);
                    assert_eq!(p.qos,QoS::AtLeastOnce);
                    writes.push(json!([p.topic,std::str::from_utf8(&p.payload).unwrap()]));
                    peer.ack(&p).await;
                }
            }
            assert_eq!(steps[4],[2,6]);
            json!({"steps":steps,"writes":writes})
        }).await.unwrap();
        results.push(trace);
    }
    if std::env::var_os("VALETUDO_TRACE_OUTPUT").is_some() {
        println!("WINDOW {}", json!(results));
    }
}

#[tokio::test]
async fn delayed_announcement_keeps_a_burst_across_sync_calls() {
    let (mut controller, actions) = run_broker(|listener| async move {
        let mut peer = Peer::accept(&listener, 0, false).await;
        let topics = peer.subscribe(1).await;
        let Packet::Publish(first) = peer.next().await else {
            panic!("missing metadata")
        };
        assert_eq!(first.topic, "lab/unit/$homie");
        let topic = "lab/unit/hass/unit_vacuum/command";
        assert!(topics.iter().any(|name| name == topic));
        let mut bytes = BytesMut::new();
        for i in 0..65 {
            let mut msg = Publish::new(
                topic,
                QoS::AtLeastOnce,
                if i == 64 { "STOP" } else { "START" },
            );
            msg.pkid = i + 1;
            msg.write(&mut bytes).unwrap();
        }
        peer.send(&bytes).await;
        // Wait for the wire acknowledgements before releasing discovery.
        let mut acks = 0;
        while acks < 65 {
            match peer.next().await {
                Packet::PubAck(ack) => {
                    acks += 1;
                    assert_eq!(ack.pkid, acks);
                }
                Packet::Publish(p) => {
                    assert_ne!(p.topic, "lab/unit/$state");
                    peer.ack(&p).await;
                }
                other => panic!("unexpected packet {other:?}"),
            }
        }
        peer.ack(&first).await;
        loop {
            let Packet::Publish(p) = peer.next().await else {
                panic!("expected announcement")
            };
            peer.ack(&p).await;
            if p.topic == "lab/unit/$state" && p.payload.as_ref() == b"ready" {
                break;
            }
        }
        sleep(Duration::from_millis(100)).await;
    })
    .await;
    assert_eq!(
        controller.status()["stats"]["messages"]["count"]["received"],
        65
    );
    assert_eq!(actions.len(), 65);
    assert!(
        actions[..64]
            .iter()
            .all(|v| *v == json!({"action":"start"}))
    );
    assert_eq!(actions[64], json!({"action":"stop"}));
    controller.shutdown().await;
}

#[tokio::test]
async fn pending_limits_are_reported_without_displacing_accepted_commands() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let config = json!({"enabled":true,"identity":{"identifier":"unit"},"customizations":{"topicPrefix":"lab"},
        "connection":{"host":"127.0.0.1","port":listener.local_addr().unwrap().port()}});
    let mut controller = Controller::default();
    controller.configure(&config, "system", "Lab", "test.local", &Robot::default());
    let session = controller.session.as_mut().unwrap();
    let stats = &mut controller.stats;
    let topic = "lab/unit/hass/unit_vacuum/command";
    let small = Publish::new(topic, QoS::AtMostOnce, "START");
    for _ in 0..1024 {
        session.queue(small.clone(), stats);
    }
    assert_eq!(stats.errors, 0);
    session.queue(Publish::new(topic, QoS::AtMostOnce, "STOP"), stats);
    assert_eq!(stats.errors, 1);
    assert_eq!(session.pending.len(), 1024);
    assert_eq!(session.pending.back().unwrap().payload.as_ref(), b"START");
    let commands = session.commands(&mut Robot::default(), &json!([]), stats);
    assert_eq!(commands.len(), 1024);
    assert_eq!(session.pending_bytes, 0);
    let large = Publish::new(topic, QoS::AtMostOnce, vec![0; 256 * 1024 - 128]);
    for _ in 0..64 {
        session.queue(large.clone(), stats);
    }
    assert_eq!(stats.errors, 1);
    session.queue(large, stats);
    assert_eq!(stats.errors, 2);
    assert_eq!(session.pending.len(), 64);
    session.alert(stats);
    assert!(session.pending.is_empty());
    assert_eq!(session.pending_bytes, 0);
}

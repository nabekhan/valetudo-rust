use serde_json::{Value, json};
use std::{net::SocketAddr, time::Duration};
use tokio::{net::UdpSocket, time::timeout};
use valetudo_drivers::miio::*;
use valetudo_protocols::miio::{Codec, hello};
use valetudo_robot::registry::DeviceInfo;

const LOCAL: [u8; 16] = [41; 16];
const CLOUD: [u8; 16] = [42; 16];
const RR: &str = "RoborockS7ValetudoRobot";
const DR: &str = "DreameD9ValetudoRobot";
const VI: &str = "ViomiV8ValetudoRobot";

struct Peer {
    socket: UdpSocket,
    addr: SocketAddr,
    codec: Codec,
}
impl Peer {
    async fn receive(&self) -> Vec<u8> {
        let mut buf = [0; 4096];
        let (n, src) = timeout(Duration::from_secs(2), self.socket.recv_from(&mut buf))
            .await
            .expect("missing datagram")
            .unwrap();
        assert_eq!(src, self.addr);
        buf[..n].to_vec()
    }
    async fn message(&mut self) -> Value {
        let data = self.receive().await;
        self.codec.decode(&data).unwrap().message.unwrap()
    }
    async fn send(&self, data: &[u8]) {
        self.socket.send_to(data, self.addr).await.unwrap();
    }
    async fn packet(&self, stamp: u32, msg: Option<Value>) {
        self.send(&self.codec.encode(msg.as_ref(), 77, stamp).unwrap())
            .await;
    }
    async fn reply(&self, msg: &Value, result: Value) {
        self.packet(42, Some(json!({"id":msg["id"],"result":result})))
            .await;
    }
}
fn model(name: &str) -> Model {
    Model::select(name, false, &DeviceInfo::default()).unwrap()
}
async fn setup(name: &str) -> (Session, Peer, Peer) {
    configured(name, Config::new(9, LOCAL, CLOUD)).await
}
async fn configured(name: &str, mut cfg: Config) -> (Session, Peer, Peer) {
    let local = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let cloud = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    cfg.local_peer = local.local_addr().unwrap();
    cfg.cloud_bind = "127.0.0.1:0".parse().unwrap();
    let session = Session::bind(model(name), cfg).await.unwrap();
    let local = Peer {
        socket: local,
        addr: session.local_addr(),
        codec: Codec::new(LOCAL),
    };
    let cloud = Peer {
        socket: cloud,
        addr: session.cloud_addr(),
        codec: Codec::new(CLOUD),
    };
    assert_eq!(local.receive().await, hello());
    (session, local, cloud)
}
async fn event(session: &mut Session) -> Event {
    timeout(Duration::from_secs(2), session.events.recv())
        .await
        .unwrap()
        .unwrap()
}

#[test]
fn select_models() {
    let mut counts = [0; 3];
    for p in valetudo_robot::registry::profiles() {
        match Model::select(&p.implementation, false, &DeviceInfo::default()) {
            Ok(m) => counts[m.vendor() as usize] += 1,
            Err(_) => assert!(
                p.implementation.starts_with("Midea") || p.implementation.starts_with("Mock")
            ),
        }
    }
    assert_eq!(counts, [15, 31, 3]);
    for (file, id, vendor) in [
        (
            "/mnt/default/device.conf",
            "roborock.vacuum.a46",
            Vendor::Roborock,
        ),
        ("/etc/miio/device.conf", "viomi.vacuum.v6", Vendor::Viomi),
        (
            "/data/config/miio/device.conf",
            "dreame.vacuum.ma1808",
            Vendor::Dreame,
        ),
    ] {
        let info = DeviceInfo::from_files(|path| {
            (path == file).then(|| format!("did=-1\nkey=test\nmodel={id}"))
        });
        assert_eq!(Model::select("auto", true, &info).unwrap().vendor(), vendor);
        assert!(Model::select("auto", false, &info).is_err());
    }
    assert!(Model::select("DreameUnknown", false, &DeviceInfo::default()).is_err());
}

#[tokio::test]
async fn local_handshake_retry_firmware_and_shutdown() {
    let (mut s, mut local, _) = setup(RR).await;
    assert_eq!(local.receive().await, hello());
    local.packet(42, None).await;
    assert_eq!(event(&mut s).await, Event::LocalReady);
    let client = s.client.clone();
    let request = tokio::spawn(async move {
        client
            .command(
                "get_status",
                json!({}),
                Options {
                    timeout: Some(Duration::from_millis(65)),
                    ..Options::default()
                },
            )
            .await
    });
    let first = local.message().await;
    assert_eq!(first["method"], "get_status");
    let next = local.message().await;
    assert_ne!(first["id"], next["id"]);
    local.reply(&first, json!(0)).await;
    let err = json!({"message":"user ack timeout","code":-1});
    local
        .packet(43, Some(json!({"id":next["id"],"error":err})))
        .await;
    assert!(matches!(request.await.unwrap(),Err(Error::Firmware{response,..}) if response==err));
    let client = s.client.clone();
    let pending = tokio::spawn(async move {
        client
            .command("pending", json!([]), Options::default())
            .await
    });
    local.message().await;
    s.shutdown().await.unwrap();
    assert!(matches!(pending.await.unwrap(), Err(Error::Closed)));
}

#[tokio::test]
async fn cloud_multiplex_timeout_fallback_reconnect() {
    let (mut s, mut local, mut cloud) = setup(DR).await;
    let forced = Options {
        interface: Interface::Cloud,
        ..Options::default()
    };
    assert!(matches!(
        s.client.command("map", json!([]), forced).await,
        Err(Error::Disconnected(_))
    ));
    local.packet(51, None).await;
    assert_eq!(event(&mut s).await, Event::LocalReady);
    cloud.packet(0, None).await;
    let time = cloud.receive().await;
    assert_eq!(&time[..12], &hello()[..12]);
    assert_eq!(&time[16..], &hello()[16..]);
    assert_ne!(&time[12..16], &hello()[12..16]);
    assert_eq!(event(&mut s).await, Event::CloudConnected);
    let echo = cloud.codec.encode(None, 77, 90).unwrap();
    cloud.send(&echo).await;
    assert_eq!(cloud.receive().await, echo);
    cloud.send(&echo).await;
    cloud.packet(89, None).await;
    let peer = async {
        let a = cloud.message().await;
        let b = cloud.message().await;
        assert_eq!((a["id"].as_u64(), b["id"].as_u64()), (Some(1), Some(2)));
        cloud.reply(&b, b["method"].clone()).await;
        cloud.reply(&a, a["method"].clone()).await;
    };
    let (a, b, ()) = tokio::join!(
        s.client.command("a", json!([]), Options::default()),
        s.client.command("b", json!([]), forced),
        peer
    );
    assert_eq!(a.unwrap(), "a");
    assert_eq!(b.unwrap(), "b");
    let lost = s
        .client
        .command(
            "lost",
            json!([]),
            Options {
                timeout: Some(Duration::from_millis(25)),
                ..forced
            },
        )
        .await;
    assert!(matches!(lost, Err(Error::Timeout(_))));
    assert_eq!(event(&mut s).await, Event::CloudDisconnected);
    let (response, ()) = tokio::join!(
        s.client.command("fallback", json!([]), Options::default()),
        async {
            let m = local.message().await;
            local.reply(&m, Value::Null).await;
        }
    );
    assert_eq!(response.unwrap(), Value::Null);
    let late = cloud.message().await;
    cloud.reply(&late, json!("ignored")).await;
    assert_eq!(event(&mut s).await, Event::CloudConnected);
    s.shutdown().await.unwrap();
}

#[tokio::test]
async fn upstream_event_vectors_over_udp() {
    let cases: Vec<Value> = serde_json::from_str(include_str!("events.json")).unwrap();
    for case in cases {
        let (mut session, _, mut cloud) = setup(case["model"].as_str().unwrap()).await;
        cloud.packet(30, Some(case["msg"].clone())).await;
        for expected in case["events"].as_array().unwrap() {
            let actual = event(&mut session).await;
            let encoded = match actual {
                Event::State(v) => json!(["state", v]),
                Event::MapData(v) => json!(["map", v]),
                Event::PollMap => json!(["pollMap"]),
                Event::PollState => json!(["pollState"]),
                Event::DustBinFull => json!(["DustBinFullValetudoEvent"]),
                Event::PendingMapChange => json!(["PendingMapChangeValetudoEvent"]),
                Event::Unknown(v) => json!(["unknown", v]),
                other => panic!("unexpected {other:?} in {case}"),
            };
            assert_eq!(&encoded, expected, "{case}");
        }
        assert_eq!(event(&mut session).await, Event::CloudConnected, "{case}");
        if !case["reply"].is_null() {
            assert_eq!(cloud.message().await, case["reply"], "{case}");
        }
        // A subsequent known ACK also guards against unrequested replies.
        cloud
            .packet(31, Some(json!({"id":800,"method":"_async.stat"})))
            .await;
        assert_eq!(
            cloud.message().await,
            json!({"id":800,"result":"ok"}),
            "{case}"
        );
        session.shutdown().await.unwrap();
    }
}

#[tokio::test]
async fn extension_replies_and_commands_for_each_vendor() {
    for name in [RR, DR, VI] {
        let (mut s, _, mut cloud) = setup(name).await;
        let ext = json!({"id":"vendor-request","method":"vendor.extension","params":[57]});
        cloud.packet(38, Some(ext.clone())).await;
        assert_eq!(event(&mut s).await, Event::Unknown(ext.clone()));
        assert_eq!(event(&mut s).await, Event::CloudConnected);
        assert_eq!(s.client.model().profile().implementation, name);
        s.client
            .reply(ext["id"].clone(), Ok(json!(false)))
            .await
            .unwrap();
        assert_eq!(
            cloud.message().await,
            json!({"id":"vendor-request","result":false})
        );
        s.client
            .reply(json!(70), Err(json!({"code":-6})))
            .await
            .unwrap();
        assert_eq!(cloud.message().await, json!({"id":70,"error":{"code":-6}}));
        let (result, ()) = tokio::join!(
            s.client
                .command("vendor.command", json!([1, 2]), Options::default()),
            async {
                let m = cloud.message().await;
                assert_eq!(m, json!({"method":"vendor.command","params":[1,2],"id":1}));
                cloud.packet(39, Some(json!({"id":"1","result":0}))).await;
            }
        );
        assert_eq!(result.unwrap(), 0);
        s.shutdown().await.unwrap();
    }
}

#[tokio::test]
async fn unready_surrender_and_token_refresh() {
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };
    let calls = Arc::new(AtomicUsize::new(0));
    let mut cfg = Config::new(9, LOCAL, CLOUD);
    let count = calls.clone();
    cfg.token_provider = Some(Box::new(move || {
        let n = count.fetch_add(1, Ordering::SeqCst);
        if n < 10 { LOCAL } else { [5; 16] }
    }));
    let (mut s, mut local, _) = configured(DR, cfg).await;
    let result = s
        .client
        .command("startup", json!([]), Options::default())
        .await;
    assert!(matches!(result,Err(Error::Surrender(msg)) if msg.get("id").is_none()));
    assert_eq!(calls.load(Ordering::SeqCst), 10);
    local.packet(25, None).await;
    assert_eq!(event(&mut s).await, Event::LocalReady);
    let opts = Options {
        retries: Some(9),
        timeout: Some(Duration::from_millis(100)),
        ..Options::default()
    };
    let (result, ()) = tokio::join!(s.client.command("refresh", json!([]), opts), async {
        let m = local.message().await;
        assert_eq!(local.receive().await, hello());
        assert_eq!(calls.load(Ordering::SeqCst), 11);
        local.codec = Codec::new([5; 16]);
        local.packet(30, None).await;
        let retried = local.message().await;
        assert_eq!(retried["method"], "refresh");
        assert_ne!(retried["id"], m["id"]);
        local.reply(&retried, json!(true)).await;
    });
    assert_eq!(result.unwrap(), true);
    assert_eq!(event(&mut s).await, Event::LocalReady);
    let result = s
        .client
        .command(
            "last",
            json!([]),
            Options {
                retries: Some(101),
                ..opts
            },
        )
        .await;
    assert!(matches!(result,Err(Error::Surrender(m)) if m==local.message().await));
    s.shutdown().await.unwrap()
}

#[tokio::test]
async fn forced_local_serializes_and_uses_rotated_handshake_token() {
    let (mut s, mut local, cloud) = setup(RR).await;
    cloud.packet(1, None).await;
    cloud.receive().await;
    assert_eq!(event(&mut s).await, Event::CloudConnected);
    let mut header = hello();
    header[12..16].copy_from_slice(&55u32.to_be_bytes());
    header[16..].fill(17);
    local.send(&header).await;
    local.codec = Codec::new([17; 16]);
    assert_eq!(event(&mut s).await, Event::LocalReady);
    let opts = Options {
        interface: Interface::Local,
        ..Options::default()
    };
    let (a, b, ()) = tokio::join!(biased;
    s.client.command("one",json!([]),opts),
    s.client.command("two",json!([]),opts),
    async{
        let wire=local.receive().await;
        let first=local.codec.decode(&wire).unwrap();
        assert_eq!(first.device_id,9);
        assert_eq!(first.stamp,55);
        let m=first.message.unwrap();
        assert_eq!(m["method"],"one");
        // Neither a matching cloud response nor a local request releases the semaphore.
        cloud.reply(&m,json!("wrong socket")).await;
        local.packet(56,Some(json!({"id":m["id"],"method":"props"}))).await;
        assert!(timeout(Duration::from_millis(25),local.receive()).await.is_err());
        local.reply(&m,json!(1)).await;
        let second=local.message().await;
        assert_eq!(second["method"],"two");
        local.reply(&second,json!(2)).await;
    });
    assert_eq!(a.unwrap(), 1);
    assert_eq!(b.unwrap(), 2);
    s.shutdown().await.unwrap();
}

#[tokio::test]
async fn bad_datagrams_do_not_establish_a_peer_and_valid_packets_retarget_it() {
    let (mut session, _, mut cloud) = setup(VI).await;
    cloud.send(&[3; 10]).await;
    assert_eq!(
        event(&mut session).await,
        Event::InvalidPacket(Interface::Cloud, valetudo_protocols::Error::Length)
    );
    let mut bad = cloud
        .codec
        .encode(Some(&json!({"method":"_async.stat"})), 11, 33)
        .unwrap();
    bad[33] ^= 42;
    cloud.send(&bad).await;
    assert_eq!(
        event(&mut session).await,
        Event::InvalidPacket(Interface::Cloud, valetudo_protocols::Error::Checksum)
    );
    cloud.packet(39, None).await;
    cloud.receive().await;
    assert_eq!(event(&mut session).await, Event::CloudConnected);
    cloud.socket = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    cloud
        .send(
            &cloud
                .codec
                .encode(Some(&json!({"id":333,"method":"_otc.ncstat"})), 88, 45)
                .unwrap(),
        )
        .await;
    let bytes = cloud.receive().await;
    let reply = cloud.codec.decode(&bytes).unwrap();
    assert_eq!(reply.device_id, 88);
    assert_eq!(reply.stamp, 45);
    assert_eq!(reply.message.unwrap(), json!({"id":333,"result":"ok"}));
    session.shutdown().await.unwrap();
}

#[tokio::test]
async fn cloud_defaults_and_delayed_map_poll() {
    for (name, millis) in [(RR, 2000), (DR, 2000), (VI, 3000)] {
        let (mut session, local, mut cloud) = setup(name).await;
        local.packet(25, None).await;
        assert_eq!(event(&mut session).await, Event::LocalReady);
        // The driver schedules its poll when it receives the first cloud
        // packet. Freeze time before sending it, and keep a runnable task
        // during UDP I/O so Tokio cannot jump to the next timer.
        tokio::time::pause();
        let started = tokio::time::Instant::now();
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        tokio::select! {
            ()=async {
                cloud.packet(43,None).await;
                cloud.receive().await;
                assert_eq!(event(&mut session).await,Event::CloudConnected);
            }=>{},
            ()=async {
                while std::time::Instant::now()<deadline {tokio::task::yield_now().await;}
            }=>panic!("missing cloud connection"),
        }
        let response = session
            .client
            .command("lost", json!([]), Options::default())
            .await;
        assert!(matches!(response, Err(Error::Timeout(_))));
        assert!((millis..=millis + 5).contains(&started.elapsed().as_millis()));
        assert_eq!(event(&mut session).await, Event::CloudDisconnected);
        assert_eq!(session.events.recv().await, Some(Event::PollMap));
        assert!((5000..=5005).contains(&started.elapsed().as_millis()));
        tokio::time::resume();
        assert_eq!(cloud.message().await["method"], "lost");
        session.shutdown().await.unwrap();
    }
}

#[tokio::test]
async fn map_upload_url_variants() {
    for name in [RR, DR, VI] {
        let mut cfg = Config::new(9, LOCAL, CLOUD);
        cfg.map_upload_url_prefix = Some("http://127.0.0.1:9876".into());
        let (s, _, mut cloud) = configured(name, cfg).await;
        let prefix = "http://127.0.0.1:9876/api/miio/fds_upload_handler";
        for method in [
            "_sync.gen_presigned_url",
            "_sync.gen_tmp_presigned_url",
            "_sync.batch_gen_room_up_url",
        ] {
            cloud.packet(99,Some(json!({"id":7,"method":method,"params":{"indexes":[3,9],"suffix":"picture"}}))).await;
            let response = cloud.message().await;
            assert_eq!(response["id"], 7);
            let result = &response["result"];
            let batch = method == "_sync.batch_gen_room_up_url";
            if name == RR {
                let filename = if batch { "room_map" } else { "map" };
                assert_eq!(result.as_array().unwrap().len(), 2);
                for (i, idx) in [3, 9].iter().enumerate() {
                    let url = result[i].as_str().unwrap();
                    let nonce = url
                        .strip_prefix(&format!("{prefix}/{filename}_{idx}?"))
                        .unwrap();
                    assert!(nonce.parse::<u128>().is_ok());
                }
            } else if batch {
                assert_eq!(result.as_array().unwrap().len(), 2);
                assert!(
                    result[1]
                        .as_str()
                        .unwrap()
                        .ends_with("&index=9&method=_sync.batch_gen_room_up_url")
                );
            } else {
                assert_eq!(result["ok"], true);
                let entry = if method == "_sync.gen_presigned_url" {
                    assert_eq!(result["picture"]["pwd"], "helloworld");
                    &result["picture"]
                } else {
                    assert_eq!(result["picture"].as_array().unwrap().len(), 2);
                    assert!(
                        result["picture"][0]["obj_name"]
                            .as_str()
                            .unwrap()
                            .ends_with("/3")
                    );
                    &result["picture"][0]
                };
                let url = entry["url"].as_str().unwrap();
                assert_eq!(entry["method"], "PUT");
                assert!(url.starts_with(&format!("{prefix}?ts=")));
                assert!(url.contains(&format!(
                    "&suffix=picture&Expires={}",
                    entry["expires_time"]
                )));
                assert!(url.ends_with(&format!("&method={method}")));
            }
        }
        s.shutdown().await.unwrap();
    }
}

#[tokio::test]
async fn standalone_wifi_status_and_local_only_configuration() {
    for name in [VI, DR, RR] {
        let (mut s, mut local, mut cloud) = setup(name).await;
        local.packet(25, None).await;
        assert_eq!(event(&mut s).await, Event::LocalReady);
        cloud.packet(42, None).await;
        cloud.receive().await;
        assert_eq!(event(&mut s).await, Event::CloudConnected);
        let (status, ()) = tokio::join!(s.client.standalone_wifi_status(), async {
            let m = cloud.message().await;
            assert_eq!(m["params"], json!([]));
            let info = if name == RR {
                assert_eq!(m["method"], "get_network_info");
                json!({"bssid":"synthetic","ssid":"test","ip":"127.0.0.1","rssi":"-73"})
            } else {
                assert_eq!(m["method"], "miIO.info");
                json!({"ap":{"bssid":"synthetic","ssid":"test","rssi":-73},"netif":{"localIp":"127.0.0.1"}})
            };
            cloud.reply(&m, info).await;
        });
        assert_eq!(
            status.unwrap(),
            json!({"__class":"ValetudoWifiStatus","metaData":{},"state":"connected","details":{"ips":["127.0.0.1"],"signal":-73,"ssid":"test","frequency":"2.4ghz"}})
        );
        let mut cfg = json!({"ssid":"test#","credentials":{"type":"wpa2_psk","typeSpecificSettings":{"password":"fixture"}}});
        assert!(matches!(
            s.client.set_wifi_configuration(&cfg).await,
            Err(Error::WifiParameter("SSID"))
        ));
        cfg["metaData"] = json!({"force":true});
        let (sent, ()) = tokio::join!(s.client.set_wifi_configuration(&cfg), async {
            let m = local.message().await;
            assert_eq!(m["method"], "miIO.config_router");
            assert_eq!(
                m["params"],
                json!({"ssid":"test#","passwd":"fixture","uid":1337,"cc":"de","country_domain":"de","config_type":"app"})
            );
            local.reply(&m, json!(["ok"])).await;
        });
        sent.unwrap();
        s.shutdown().await.unwrap();
    }
}

#[test]
fn supplied_device_settings() {
    assert_eq!(device_id("-1"), u32::MAX);
    assert_eq!(device_id(" -2147483648"), 2147483648);
    assert_eq!(device_id("4294967297"), 1);
    assert_eq!(device_id("123tail"), 123);
    assert_eq!(device_id(""), 0);
    assert_eq!(secret(b"0123456789ABCDEF\n"), Some(*b"0123456789ABCDEF"));
    assert_eq!(
        secret(b"000102030405060708090a0b0C0D0e0F\n"),
        Some(std::array::from_fn(|i| i as u8))
    );
    assert_eq!(secret(b"too short"), None);
    assert_eq!(secret(&[b'x'; 32]), None);
}

#[tokio::test]
async fn local_defaults_and_viomi_override() {
    for (name, custom, expected) in [
        (RR, None, 500),
        (DR, None, 500),
        (VI, None, 3000),
        (VI, Some(13), 13),
    ] {
        let (mut session, mut local, _) = setup(name).await;
        local.packet(11, None).await;
        assert_eq!(event(&mut session).await, Event::LocalReady);
        tokio::time::pause();
        let started = tokio::time::Instant::now();
        let opts = Options {
            retries: Some(101),
            timeout: custom.map(Duration::from_millis),
            ..Options::default()
        };
        let result = session.client.command("lost", json!([]), opts).await;
        assert!((expected..=expected + 5).contains(&started.elapsed().as_millis()));
        tokio::time::resume();
        let sent = local.message().await;
        assert!(matches!(result,Err(Error::Surrender(msg)) if msg==sent));
        session.shutdown().await.unwrap();
    }
}

#[tokio::test]
async fn handshake_requires_positive_empty_packet_and_shutdown_frees_both_ports() {
    let (mut session, local, cloud) = setup(VI).await;
    local.packet(0, None).await;
    local.packet(3, Some(json!({"id":2,"result":"ok"}))).await;
    assert_eq!(local.receive().await, hello());
    assert!(session.events.try_recv().is_err());
    local.packet(9, None).await;
    assert_eq!(event(&mut session).await, Event::LocalReady);
    let client = session.client.clone();
    session.shutdown().await.unwrap();
    assert!(matches!(
        client
            .command("closed", json!([]), Options::default())
            .await,
        Err(Error::Closed)
    ));
    let _local = UdpSocket::bind(local.addr).await.unwrap();
    let _cloud = UdpSocket::bind(cloud.addr).await.unwrap();
}

#[tokio::test]
async fn cloud_timeout_does_not_flush_other_pending_requests() {
    let (mut session, _, mut cloud) = setup(DR).await;
    cloud.packet(20, None).await;
    cloud.receive().await;
    assert_eq!(event(&mut session).await, Event::CloudConnected);
    let quick = Options {
        timeout: Some(Duration::from_millis(30)),
        ..Options::default()
    };
    let c = session.client.clone();
    let (lost, other, ()) = tokio::join!(biased;
    c.command("lost",json!([]),quick),
    c.command("other",json!([]),Options::default()),
    async{
        let a=cloud.message().await;
        let b=cloud.message().await;
        assert_eq!(a["method"],"lost");
        assert_eq!(b["method"],"other");
        assert_eq!(event(&mut session).await,Event::CloudDisconnected);
        cloud.packet(21,Some(json!({"id":"02","result":"wrong id"}))).await;
        cloud.packet(21,Some(json!({"id":b["id"],"error":{"code":-2,"message":"bad arguments"},"result":true}))).await;
    });
    assert!(matches!(lost, Err(Error::Timeout(_))));
    assert!(
        matches!(other,Err(Error::Firmware{message,response}) if message=="bad arguments" && response["code"]==-2)
    );
    assert_eq!(event(&mut session).await, Event::CloudConnected);
    session.shutdown().await.unwrap();
}

#[tokio::test]
async fn upstream_encrypted_datagrams_match_byte_for_byte() {
    // backend/lib/miio/Codec, MiioSocket and Dummycloud, 0x2a repeated
    // sixteen times, did 77 and stamp 123456. No Rust encoder on the peer.
    let (session, _, cloud) = setup(RR).await;
    let request = hex::decode(concat!(
        "21310050000000000000004d0001e24050c33b226263085537c980dcede794fc",
        "bbb1ea0c3ce55bad18c063a903123c1576c2e93872830200162b75198b528874",
        "7447edba329b33a93b2e874c5b814869"
    ))
    .unwrap();
    cloud.send(&request).await;
    assert_eq!(
        hex::encode(cloud.receive().await),
        concat!(
            "21310040000000000000004d0001e2402d763a1280fec97f6e52d05c0ffc8881",
            "3c36c6fda10165e45307cd4d6ea4f0fdfa0bbd4c9abbd45dd6649b745e650693"
        )
    );
    let (result, ()) = tokio::join!(
        session
            .client
            .command("test", json!([]), Options::default()),
        async {
            assert_eq!(
                hex::encode(cloud.receive().await),
                concat!(
                    "21310050000000000000004d0001e240c2bdbd483c91edaf1a64ff50c3e525ed",
                    "dc3a85c44bafeb6330ecc20665b6c717e89a291dd2aa8b65ae51cadbfba45e1e",
                    "24148e1d8142aefe9b2abd9264a44972"
                )
            );
            cloud.reply(&json!({"id":1}), json!(true)).await;
        }
    );
    assert_eq!(result.unwrap(), true);
    session.shutdown().await.unwrap();
}

#[path = "session/roborock.rs"]
mod roborock;

#[path = "session/dreame.rs"]
mod dreame;

#[path = "session/viomi.rs"]
mod viomi;

#[path = "session/live.rs"]
mod live;

fn telemetry(model: &str) -> Vec<Value> {
    std::fs::read(format!("tests/reference/{model}.jsonl"))
        .unwrap()
        .split(|&b| b == b'\n')
        .filter(|s| !s.is_empty())
        .map(|line| serde_json::from_slice(line).unwrap())
        .collect()
}

#[tokio::test]
async fn stalled_telemetry_consumer_does_not_block_replies_and_observes_lag() {
    let (mut session, _local, mut cloud) = setup(RR).await;
    cloud.packet(0, None).await;
    cloud.receive().await;
    assert_eq!(event(&mut session).await, Event::CloudConnected);
    let capacity = session.events.max_capacity();
    for id in 1..=capacity + 4 {
        cloud
            .packet(
                42,
                Some(json!({"id":id,"method":"event.bin_full","params":[]})),
            )
            .await;
        assert_eq!(cloud.message().await["id"], id);
    }
    assert_eq!(session.events.len(), capacity);
    let (result, ()) = tokio::join!(
        session
            .client
            .command("get_status", json!([]), Options::default()),
        async {
            let message = cloud.message().await;
            cloud.reply(&message, json!(["ack"])).await;
        }
    );
    assert_eq!(result.unwrap(), json!(["ack"]));
    for _ in 0..capacity {
        assert_eq!(event(&mut session).await, Event::DustBinFull);
    }
    assert_eq!(event(&mut session).await, Event::Lagged(4));
    cloud
        .packet(
            42,
            Some(json!({"id":999,"method":"event.bin_full","params":[]})),
        )
        .await;
    assert_eq!(event(&mut session).await, Event::DustBinFull);
    session.shutdown().await.unwrap();
}

#[tokio::test]
async fn wifi_failure_keeps_the_method_but_omits_the_submitted_password() {
    let (session, _local, _cloud) = setup(RR).await;
    let error = session.client.set_wifi_configuration(&json!({
        "ssid":"fixture",
        "credentials":{"type":"wpa2_psk","typeSpecificSettings":{"password":"synthetic-private"}}
    })).await.unwrap_err();
    assert!(matches!(error, Error::Surrender(_)));
    assert!(error.to_string().contains("miIO.config_router"));
    assert!(!error.to_string().contains("synthetic-private"));
    assert!(!format!("{error:?}").contains("synthetic-private"));
    session.shutdown().await.unwrap();
}

#[tokio::test]
async fn cloud_command_limit_is_released_by_a_reply_and_shutdown() {
    let (mut session, _local, mut cloud) = setup(RR).await;
    cloud.packet(0, None).await;
    cloud.receive().await;
    assert_eq!(event(&mut session).await, Event::CloudConnected);
    let options = Options {
        interface: Interface::Cloud,
        timeout: Some(Duration::from_secs(60)),
        ..Options::default()
    };
    let mut tasks = tokio::task::JoinSet::new();
    let mut last = Value::Null;
    for i in 0..64 {
        let client = session.client.clone();
        tasks.spawn(async move { client.command("status", json!([i]), options).await });
        last = cloud.message().await;
        assert_eq!(last["params"][0], i);
    }
    let rejected = timeout(
        Duration::from_secs(2),
        session.client.command("overflow", json!([]), options),
    )
    .await
    .unwrap();
    assert!(matches!(rejected, Err(Error::Busy)));
    cloud.reply(&last, json!("complete")).await;
    assert_eq!(
        tasks.join_next().await.unwrap().unwrap().unwrap(),
        "complete"
    );
    let (answer, ()) = tokio::join!(session.client.command("next", json!([]), options), async {
        let msg = cloud.message().await;
        assert_eq!(msg["method"], "next");
        cloud.reply(&msg, json!("ready")).await;
    });
    assert_eq!(answer.unwrap(), "ready");
    session.shutdown().await.unwrap();
    assert_eq!(tasks.len(), 63);
    while let Some(result) = tasks.join_next().await {
        assert!(matches!(result.unwrap(), Err(Error::Closed)));
    }
}

#[tokio::test]
async fn original_multi_property_bursts_survive_a_busy_reducer() {
    let cases: Vec<Value> = serde_json::from_slice(include_bytes!("reference/burst.json")).unwrap();
    assert_eq!(cases.len(), 2);
    for case in cases {
        let (mut session, _, mut cloud) = setup(case["model"].as_str().unwrap()).await;
        let expected = case["events"].as_array().unwrap();
        assert_eq!(expected.len(), 150);
        cloud.packet(30, Some(case["msg"].clone())).await;
        // Do not drain the event queue until a subsequent command completes.
        assert_eq!(cloud.message().await, case["reply"]);
        let (reply, ()) = tokio::join!(
            session
                .client
                .command("get_status", json!([]), Options::default()),
            async {
                let msg = cloud.message().await;
                cloud.reply(&msg, json!(["ok"])).await;
            }
        );
        assert_eq!(reply.unwrap(), json!(["ok"]));
        for (index, expected) in expected.iter().enumerate() {
            let actual = match event(&mut session).await {
                Event::State(v) => json!(["state", v]),
                Event::MapData(v) => json!(["map", v]),
                other => panic!("unexpected {other:?} at {index}"),
            };
            assert_eq!(actual, *expected);
        }
        assert_eq!(event(&mut session).await, Event::CloudConnected);
        session.shutdown().await.unwrap();
    }
}

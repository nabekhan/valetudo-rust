use super::*;
use crate::host::Fixture;
use simple_dns::{CLASS, Name, Packet, Question, TYPE, rdata::RData};
use std::net::{Ipv4Addr, SocketAddrV4};
use tokio::time::advance;

const DISCOVERY: &str = "/api/v2/networkadvertisement/config";
const NTP: &str = "/api/v2/ntpclient/config";
const STATUS: &str = "/api/v2/ntpclient/status";
const NAME: &str = "/api/v2/valetudo/config/customizations";

fn config() -> Value {
    let mut cfg = settings("MockValetudoRobot", json!({}));
    cfg["embedded"] = true.into();
    cfg["networkAdvertisement"] = json!({"enabled":false});
    cfg["ntpClient"] =
        json!({"server":"127.0.0.1","port":123,"interval":120000,"timeout":1000,"enabled":false});
    cfg
}

async fn fixture(cfg: Value, options: Fixture) -> (tempfile::TempDir, Application) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("settings.json");
    fs::write(&path, cfg.to_string()).unwrap();
    let app = Application::bind_fixture(&path, Some(0), options)
        .await
        .unwrap();
    (dir, app)
}

async fn udp() -> (UdpSocket, SocketAddrV4) {
    let socket = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let SocketAddr::V4(addr) = socket.local_addr().unwrap() else {
        unreachable!()
    };
    (socket, addr)
}

async fn datagram(socket: &UdpSocket) -> (Vec<u8>, SocketAddr) {
    let mut data = vec![0; 4096];
    let (n, addr) = timeout(WAIT, socket.recv_from(&mut data))
        .await
        .unwrap()
        .unwrap();
    data.truncate(n);
    (data, addr)
}

// Tokio advances paused time to the next deadline when every task waits
// for I/O. Keep this task runnable while the kernel delivers loopback packets.
async fn paused_datagram(socket: &UdpSocket) -> (Vec<u8>, SocketAddr) {
    let deadline = std::time::Instant::now() + WAIT;
    let mut data = vec![0; 4096];
    loop {
        assert!(
            std::time::Instant::now() < deadline,
            "missing loopback datagram"
        );
        tokio::select! {
            result = socket.recv_from(&mut data) => {
                let (n,addr)=result.unwrap();
                data.truncate(n);
                return (data,addr);
            }
            _ = tokio::task::yield_now()=>{}
        }
    }
}

async fn step(ms: u64) {
    advance(Duration::from_millis(ms)).await;
    for _ in 0..8 {
        tokio::task::yield_now().await;
    }
}

async fn get(server: &Server, path: &str) -> Value {
    let (code, body) = server.request("GET", path, &Value::Null).await.unwrap();
    assert_eq!(code, 200);
    body
}

#[tokio::test]
async fn fixture_rejects_vendor_standalone_and_external_peers_without_writes() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("settings.json");
    let mut hardware = config();
    hardware["robot"]["implementation"] = RR.into();
    let forbidden = "192.0.2.10:1900".parse().unwrap();
    for (cfg, options) in [
        (hardware, Fixture::default()),
        (settings("MockValetudoRobot", json!({})), Fixture::default()),
        (
            config(),
            Fixture {
                ntp_peer: Some(forbidden),
                ..Fixture::default()
            },
        ),
        (
            config(),
            Fixture {
                bonjour_peer: Some(forbidden),
                ..Fixture::default()
            },
        ),
        (
            config(),
            Fixture {
                gateway_peer: Some(forbidden),
                ..Fixture::default()
            },
        ),
        (
            config(),
            Fixture {
                ssdp_port: 42,
                mdns_port: 42,
                ..Fixture::default()
            },
        ),
    ] {
        fs::write(&path, cfg.to_string()).unwrap();
        assert!(
            Application::bind_fixture(&path, Some(0), options)
                .await
                .is_err()
        );
        assert_eq!(fs::read_to_string(&path).unwrap(), cfg.to_string());
    }
    assert!(Application::bind(&path, Some(0)).await.is_err());
}

#[tokio::test]
async fn http_drives_discovery_republication_withdrawal_and_reset() {
    let (client, peer) = udp().await;
    let (dir, app) = fixture(
        config(),
        Fixture {
            bonjour_peer: Some(peer),
            ..Fixture::default()
        },
    )
    .await;
    let server = app.server.clone();
    let addr = app.listener.local_addr().unwrap();
    let (stop, rx) = oneshot::channel();
    let task = tokio::spawn(app.serve(dir.path().join("assets"), async move {
        rx.await.unwrap();
    }));
    let enable = br#"{"enabled":true}"#;
    request(addr, "PUT", DISCOVERY, br#"{"enabled":1}"#, 400).await;
    assert!(
        server
            .streams
            .history()
            .lines()
            .all(|s| !s.contains("listening"))
    );
    request(addr, "PUT", DISCOVERY, enable, 200).await;
    let (ad, mdns) = datagram(&client).await;
    let announced = Packet::parse(&ad).unwrap();
    assert_eq!(
        announced
            .answers
            .iter()
            .filter(|r| matches!(&r.rdata,RData::SRV(s) if s.port==addr.port()))
            .count(),
        2
    );
    assert_eq!(
        get(&server, "/api/v2/networkadvertisement/properties").await["port"],
        addr.port()
    );
    let ssdp: SocketAddr = server
        .streams
        .history()
        .lines()
        .find_map(|s| s.strip_prefix("SSDP fixture listening at "))
        .unwrap()
        .parse()
        .unwrap();
    client
        .send_to(b"M-SEARCH * HTTP/1.1\r\nST: upnp:rootdevice\r\n\r\n", ssdp)
        .await
        .unwrap();
    let (response, source) = datagram(&client).await;
    assert_eq!(source, ssdp);
    let response = String::from_utf8(response).unwrap();
    assert!(response.ends_with(&format!(
        "LOCATION: http://{addr}/_ssdp/valetudo.xml\r\n\r\n"
    )));
    let id = response
        .split("USN: ")
        .nth(1)
        .unwrap()
        .split("::")
        .next()
        .unwrap();
    let xml = request(addr, "GET", "/_ssdp/valetudo.xml", &[], 200).await;
    assert!(xml.contains(&format!("<UDN>{id}</UDN>")));

    let mut packet = Packet::new_query(44);
    packet.questions.push(Question::new(
        Name::new("_valetudo._tcp.local").unwrap(),
        TYPE::PTR.into(),
        CLASS::IN.into(),
        true,
    ));
    client
        .send_to(&packet.build_bytes_vec().unwrap(), mdns)
        .await
        .unwrap();
    let (response, _) = datagram(&client).await;
    let reply = Packet::parse(&response).unwrap();
    assert_eq!(reply.id(), 44);
    assert_eq!(reply.answers.len(), 1);
    assert!(
        matches!(&reply.answers[0].rdata,RData::PTR(instance) if instance.0.to_string().contains("Valetudo "))
    );
    assert_eq!(reply.additional_records.len(), 3);

    request(addr, "PUT", NAME, br#"{"friendlyName":"Kitchen"}"#, 200).await;
    let (bye, _) = datagram(&client).await;
    assert!(
        Packet::parse(&bye)
            .unwrap()
            .answers
            .iter()
            .all(|r| r.ttl == 0)
    );
    let (fresh, _) = datagram(&client).await;
    assert_eq!(Packet::parse(&fresh).unwrap().answers.iter().filter(|r|
        matches!(&r.rdata,RData::TXT(txt) if txt.attributes()["name"].as_deref()==Some("Kitchen"))).count(),2);
    request(addr, "PUT", DISCOVERY, br#"{"enabled":false}"#, 200).await;
    let (bye, _) = datagram(&client).await;
    assert!(
        Packet::parse(&bye)
            .unwrap()
            .answers
            .iter()
            .all(|r| r.ttl == 0)
    );
    request(
        addr,
        "PUT",
        "/api/v2/valetudo/action",
        br#"{"action":"restoreDefaultConfiguration"}"#,
        200,
    )
    .await;
    let (fresh, last) = datagram(&client).await;
    assert!(
        Packet::parse(&fresh)
            .unwrap()
            .answers
            .iter()
            .all(|r| r.ttl > 0)
    );
    let saved: Value =
        serde_json::from_slice(&fs::read(dir.path().join("settings.json")).unwrap()).unwrap();
    assert_eq!(saved["robot"], config()["robot"]);
    assert_eq!(saved["valetudo"]["customizations"]["friendlyName"], "");
    stop.send(()).unwrap();
    timeout(WAIT, task).await.unwrap().unwrap().unwrap();
    let (bye, _) = datagram(&client).await;
    assert!(
        Packet::parse(&bye)
            .unwrap()
            .answers
            .iter()
            .all(|r| r.ttl == 0)
    );
    UdpSocket::bind(last).await.unwrap();
    UdpSocket::bind(ssdp).await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn embedded_ntp_applies_only_to_robot_time_then_runs_scheduled_presets_and_cleanup() {
    let (peer, endpoint) = udp().await;
    let mut cfg = config();
    cfg["ntpClient"]["enabled"] = true.into();
    cfg["ntpClient"]["port"] = endpoint.port().into();
    let (dir, app) = fixture(
        cfg,
        Fixture {
            ntp_peer: Some(endpoint),
            ..Fixture::default()
        },
    )
    .await;
    let server = app.server.clone();
    server.services.lock().await.set_clock(|| 5_000);
    let timer = json!({"enabled":true,"dow":[4],"hour":0,"minute":0,"action":{"type":"full_cleanup"},"pre_actions":[{"type":"fan_speed_control","params":{"value":"high"}}]});
    assert_eq!(
        server
            .request("POST", "/api/v2/timers", &timer)
            .await
            .unwrap()
            .0,
        200
    );
    let (stop, rx) = oneshot::channel();
    let task = tokio::spawn(app.serve(dir.path().join("assets"), async move {
        rx.await.unwrap();
    }));
    step(0).await;
    step(9_999).await;
    assert!(peer.try_recv(&mut [0; 48]).is_err());
    step(1).await;
    let (packet, source) = paused_datagram(&peer).await;
    assert_eq!(packet.len(), 48);
    assert_eq!(packet[0], 0x1b);
    let mut reply = [0u8; 48];
    reply[32..36].copy_from_slice(&2_208_988_810u32.to_be_bytes());
    reply[40..44].copy_from_slice(&0x8000_0000u32.to_be_bytes());
    peer.send_to(&reply, source).await.unwrap();
    let deadline = std::time::Instant::now() + WAIT;
    while get(&server, STATUS).await["state"]["__class"] == "ValetudoNTPClientEnabledState" {
        assert!(std::time::Instant::now() < deadline, "missing NTP response");
        tokio::task::yield_now().await;
    }
    let status = get(&server, STATUS).await;
    assert_eq!(status["state"]["offset"], -4500, "{status}");
    assert_eq!(status["robotTime"], "1970-01-01T00:00:10.500Z");
    let timers = get(&server, "/api/v2/timers").await;
    let id = timers.as_object().unwrap().keys().next().unwrap();
    let message = format!("Executing timer {id}");
    step(49_999).await;
    assert!(!server.streams.content().0.contains(&message));
    assert!(!get(&server, ATTRS).await.to_string().contains("\"high\""));
    step(1).await;
    assert!(get(&server, ATTRS).await.to_string().contains("\"high\""));
    assert_eq!(server.streams.content().0.matches(&message).count(), 1);
    step(4_999).await;
    assert!(
        !get(&server, ATTRS)
            .await
            .to_string()
            .contains("\"cleaning\"")
    );
    step(1).await;
    assert!(
        get(&server, ATTRS)
            .await
            .to_string()
            .contains("\"cleaning\"")
    );
    stop.send(()).unwrap();
    task.await.unwrap().unwrap();
}

#[tokio::test(start_paused = true)]
async fn ntp_reconfiguration_cancels_pending_io_and_resets_retry() {
    let (peer, addr) = udp().await;
    let (_dir, app) = fixture(
        config(),
        Fixture {
            ntp_peer: Some(addr),
            ..Fixture::default()
        },
    )
    .await;
    let server = app.server.clone();
    let task = tokio::spawn(
        server
            .clone()
            .run_ntp(host::TimeSource::Fixture(Some(addr))),
    );
    step(0).await;
    step(11_000).await;
    assert!(peer.try_recv(&mut [0; 48]).is_err());
    let mut settings = get(&server, NTP).await;
    settings["enabled"] = true.into();
    settings["port"] = addr.port().into();
    let put = |body: Value| {
        let s = server.clone();
        async move {
            assert_eq!(s.request("PUT", NTP, &body).await.unwrap().0, 200);
        }
    };
    put(settings.clone()).await;
    let (_, source) = paused_datagram(&peer).await;
    step(1_001).await;
    let status = get(&server, STATUS).await;
    assert_eq!(status["state"]["type"], "connection");
    assert_eq!(
        status["state"]["message"],
        format!("Timeout waiting for NTP response from {addr}")
    );
    step(59_999).await;
    assert!(peer.try_recv(&mut [0; 48]).is_err());
    step(1).await;
    let (_, retry) = paused_datagram(&peer).await;
    settings["enabled"] = false.into();
    put(settings.clone()).await;
    peer.send_to(&[0; 48], retry).await.unwrap();
    step(180_000).await;
    assert_eq!(
        get(&server, STATUS).await["state"]["__class"],
        "ValetudoNTPClientDisabledState"
    );
    assert!(peer.try_recv(&mut [0; 48]).is_err());
    settings["enabled"] = true.into();
    settings["server"] = "not-allowed.invalid".into();
    put(settings.clone()).await;
    step(0).await;
    assert_eq!(
        get(&server, STATUS).await["state"]["type"],
        "name_resolution"
    );
    settings["server"] = "127.0.0.1".into();
    put(settings).await;
    let (_, pending) = paused_datagram(&peer).await;
    app.closing.send_replace(());
    task.await.unwrap().unwrap();
    for endpoint in [source, retry, pending] {
        UdpSocket::bind(endpoint).await.unwrap();
    }
}

#[tokio::test(start_paused = true)]
async fn standalone_stays_silent_even_with_enabled_settings() {
    let (peer, addr) = udp().await;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("settings.json");
    let mut cfg = config();
    cfg["embedded"] = false.into();
    cfg["ntpClient"]["port"] = addr.port().into();
    cfg["ntpClient"]["enabled"] = true.into();
    cfg["networkAdvertisement"]["enabled"] = true.into();
    fs::write(&path, cfg.to_string()).unwrap();
    let app = Application::bind(&path, Some(0)).await.unwrap();
    let server = app.server.clone();
    let (stop, rx) = oneshot::channel();
    let task = tokio::spawn(app.serve(dir.path().join("assets"), async move {
        rx.await.unwrap();
    }));
    step(0).await;
    step(15 * 60_000).await;
    assert_eq!(
        get(&server, STATUS).await["state"]["__class"],
        "ValetudoNTPClientEnabledState"
    );
    assert!(peer.try_recv(&mut [0; 48]).is_err());
    assert!(!server.streams.history().contains("fixture listening"));
    assert_eq!(
        server
            .request(
                "PUT",
                "/api/v2/valetudo/action",
                &json!({"action":"restoreDefaultConfiguration"})
            )
            .await
            .unwrap()
            .0,
        500
    );
    assert_eq!(fs::read_to_string(path).unwrap(), cfg.to_string());
    stop.send(()).unwrap();
    task.await.unwrap().unwrap();
}

#[tokio::test(start_paused = true)]
async fn stabilizer_probes_every_fifteen_minutes_and_cancels_pending_echo() {
    let (peer, addr) = udp().await;
    let (stop, closed) = watch::channel(());
    let task = tokio::spawn(host::stabilize(addr, closed));
    step(0).await;
    step(899_999).await;
    assert!(peer.try_recv(&mut [0; 64]).is_err());
    step(1).await;
    let (packet, client) = paused_datagram(&peer).await;
    assert_eq!(packet, b"valetudo");
    peer.send_to(&packet, client).await.unwrap();
    // The next sleep starts after the client consumes the echo. Keep virtual
    // time frozen until the first socket closes, independent of I/O latency.
    let deadline = std::time::Instant::now() + WAIT;
    loop {
        match std::net::UdpSocket::bind(client) {
            Ok(_) => break,
            Err(err) if err.kind() == std::io::ErrorKind::AddrInUse => {
                assert!(std::time::Instant::now() < deadline, "echo not consumed");
                tokio::task::yield_now().await;
            }
            Err(err) => panic!("checking probe socket: {err}"),
        }
    }
    step(899_999).await;
    assert!(peer.try_recv(&mut [0; 64]).is_err());
    step(1).await;
    let (second, pending) = paused_datagram(&peer).await;
    assert_eq!(second, b"valetudo");
    stop.send_replace(());
    task.await.unwrap().unwrap();
    UdpSocket::bind(pending).await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn network_change_restarts_publication_but_interface_reordering_does_not() {
    let (peer, addr) = udp().await;
    let mut cfg = config();
    cfg["networkAdvertisement"]["enabled"] = true.into();
    let options = Fixture {
        bonjour_peer: Some(addr),
        ..Fixture::default()
    };
    let (_dir, app) = fixture(cfg, options).await;
    let a = std::net::IpAddr::V4(Ipv4Addr::LOCALHOST);
    let b = std::net::IpAddr::V6(std::net::Ipv6Addr::LOCALHOST);
    let (tx, rx) = watch::channel(vec![a, b]);
    let task = tokio::spawn(
        app.server
            .clone()
            .run_discovery(options, move || rx.borrow().clone()),
    );
    let (first, source) = paused_datagram(&peer).await;
    assert!(
        Packet::parse(&first)
            .unwrap()
            .answers
            .iter()
            .any(|r| matches!(r.rdata, RData::AAAA(_)))
    );
    tx.send_replace(vec![b, a, a]);
    for seconds in [3, 9, 18] {
        step(seconds * 1000).await;
        if seconds != 18 {
            let (ad, from) = paused_datagram(&peer).await;
            assert_eq!(from, source);
            assert!(
                Packet::parse(&ad)
                    .unwrap()
                    .answers
                    .iter()
                    .all(|r| r.ttl > 0)
            );
        }
    }
    assert!(peer.try_recv(&mut [0; 4096]).is_err());
    tx.send_replace(vec![a]);
    step(9_000).await;
    let _ = paused_datagram(&peer).await;
    step(21_000).await;
    let (bye, _) = paused_datagram(&peer).await;
    assert!(
        Packet::parse(&bye)
            .unwrap()
            .answers
            .iter()
            .all(|r| r.ttl == 0)
    );
    let (ad, _) = paused_datagram(&peer).await;
    assert_eq!(
        Packet::parse(&ad)
            .unwrap()
            .answers
            .iter()
            .filter(|r| matches!(r.rdata, RData::A(_)))
            .count(),
        1
    );
    app.closing.send_replace(());
    task.await.unwrap().unwrap();
}

#[tokio::test(start_paused = true)]
async fn shutdown_during_manual_preset_wait_cancels_cleanup() {
    let (_dir, app) = fixture(config(), Fixture::default()).await;
    let server = app.server.clone();
    let timer = json!({"enabled":false,"dow":[0],"hour":1,"minute":0,"action":{"type":"full_cleanup"},"pre_actions":[{"type":"fan_speed_control","params":{"value":"high"}}]});
    assert_eq!(
        server
            .request("POST", "/api/v2/timers", &timer)
            .await
            .unwrap()
            .0,
        200
    );
    let timers = get(&server, "/api/v2/timers").await;
    let id = timers.as_object().unwrap().keys().next().unwrap();
    let path = format!("/api/v2/timers/{id}/action");
    let runner = server.clone();
    let pending = tokio::spawn(async move {
        runner
            .request("PUT", &path, &json!({"action":"execute_now"}))
            .await
            .unwrap()
            .0
    });
    step(0).await;
    assert!(get(&server, ATTRS).await.to_string().contains("\"high\""));
    app.closing.send_replace(());
    assert_eq!(pending.await.unwrap(), 500);
    step(10_000).await;
    assert!(
        !get(&server, ATTRS)
            .await
            .to_string()
            .contains("\"cleaning\"")
    );
}

#[tokio::test(start_paused = true)]
async fn discovery_recovers_a_busy_ssdp_port_without_losing_bonjour() {
    let (busy, ssdp) = udp().await;
    let (peer, addr) = udp().await;
    let mut cfg = config();
    cfg["networkAdvertisement"]["enabled"] = true.into();
    let options = Fixture {
        ssdp_port: ssdp.port(),
        bonjour_peer: Some(addr),
        ..Fixture::default()
    };
    let (_dir, app) = fixture(cfg, options).await;
    let task = tokio::spawn(
        app.server
            .clone()
            .run_discovery(options, || vec![Ipv4Addr::LOCALHOST.into()]),
    );
    let (ad, _) = paused_datagram(&peer).await;
    assert_eq!(Packet::parse(&ad).unwrap().answers.len(), 7);
    assert!(
        app.server
            .streams
            .history()
            .contains("Unable to start SSDP")
    );
    drop(busy);
    step(30_000).await;
    let (goodbye, _) = paused_datagram(&peer).await;
    assert!(
        Packet::parse(&goodbye)
            .unwrap()
            .answers
            .iter()
            .all(|r| r.ttl == 0)
    );
    let (new, _) = paused_datagram(&peer).await;
    assert!(
        Packet::parse(&new)
            .unwrap()
            .answers
            .iter()
            .all(|r| r.ttl > 0)
    );
    peer.send_to(b"M-SEARCH\r\nST: upnp:rootdevice\r\n\r\n", ssdp)
        .await
        .unwrap();
    let (reply, from) = paused_datagram(&peer).await;
    assert_eq!(from, SocketAddr::V4(ssdp));
    assert!(reply.starts_with(b"HTTP/1.1 200 OK"));
    app.closing.send_replace(());
    task.await.unwrap().unwrap();
    UdpSocket::bind(ssdp).await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn early_clock_write_polls_immediately_and_boot_reconfiguration_still_runs() {
    let (peer, endpoint) = udp().await;
    let (_dir, app) = fixture(
        config(),
        Fixture {
            ntp_peer: Some(endpoint),
            ..Fixture::default()
        },
    )
    .await;
    let server = app.server.clone();
    let task = tokio::spawn(
        server
            .clone()
            .run_ntp(host::TimeSource::Fixture(Some(endpoint))),
    );
    step(0).await;
    step(500).await;
    let mut settings = get(&server, NTP).await;
    settings["enabled"] = true.into();
    settings["port"] = endpoint.port().into();
    settings["timeout"] = 60_000.into();
    assert_eq!(server.request("PUT", NTP, &settings).await.unwrap().0, 200);
    let (first, _) = paused_datagram(&peer).await;
    assert_eq!(first[0], 0x1b);
    step(9_499).await;
    assert!(peer.try_recv(&mut [0; 48]).is_err());
    step(1).await;
    let (second, _) = paused_datagram(&peer).await;
    assert_eq!(first, second);
    app.closing.send_replace(());
    task.await.unwrap().unwrap();
}

#[tokio::test(start_paused = true)]
async fn imported_timer_diagnostics_are_ordered_and_do_not_dispatch_partial_presets() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("settings.json");
    let mut cfg = settings("MockValetudoRobot", json!({}));
    let mut timers = json!({});
    for (id, action, presets) in [
        ("old", json!({"type":"old_cleanup"}), json!([])),
        (
            "preset",
            json!({"type":"full_cleanup"}),
            json!([
                {"type":"fan_speed_control","params":{"value":"high"}},
                {"type":"old_mode"}
            ]),
        ),
        ("missing", Value::Null, json!([])),
    ] {
        timers[id] = json!({"id":id, "enabled":true,"hour":0,"minute":0,"dow":[4],
            "action":action, "pre_actions":presets});
    }
    cfg["timers"] = timers;
    fs::write(&path, cfg.to_string()).unwrap();
    let app = Application::bind(&path, Some(0)).await.unwrap();
    let server = app.server.clone();
    // 2100-01-07 is Thursday. Evaluate the preceding minute.
    server.services.lock().await.set_clock(|| 4_102_963_260_000);
    let task = tokio::spawn(server.clone().run_clock(server.closed.clone()));
    step(0).await;
    step(60_000).await;
    let log = server.streams.history();
    let diagnostics: Vec<_> = log.lines().filter(|s| s.contains("timer ")).collect();
    assert_eq!(
        diagnostics,
        [
            "Executing timer old",
            "Error while executing timer old Couldn't find timer action for type: old_cleanup",
            "Executing timer preset",
            "Error while executing timer preset Couldn't find timer pre_action for type: old_mode",
            "Executing timer missing",
            "Error while executing timer missing",
        ]
    );
    step(5_000).await;
    let attrs = get(&server, ATTRS).await.to_string();
    assert!(!attrs.contains("\"high\"") && !attrs.contains("\"cleaning\""));
    app.closing.send_replace(());
    task.await.unwrap().unwrap();
}

#[tokio::test]
async fn network_time_uses_configured_endpoint_and_updates_scheduler_without_os_changes() {
    let (peer, addr) = udp().await;
    let (_dir, app) = fixture(config(), Fixture::default()).await;
    let server = app.server.clone();
    let task = tokio::spawn(server.clone().run_ntp(host::TimeSource::Network));
    let mut settings = get(&server, NTP).await;
    settings["enabled"] = true.into();
    settings["port"] = addr.port().into();
    settings["server"] = "localhost".into();
    assert_eq!(server.request("PUT", NTP, &settings).await.unwrap().0, 200);
    let (packet, source) = datagram(&peer).await;
    assert_eq!(packet.len(), 48);
    let mut reply = [0u8; 48];
    reply[32..36].copy_from_slice(&2_208_988_810u32.to_be_bytes());
    peer.send_to(&reply, source).await.unwrap();
    timeout(Duration::from_secs(3), async {
        while get(&server, STATUS).await["state"]["__class"] != "ValetudoNTPClientSyncedState" {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    assert!((10_000..14_000).contains(&server.services.lock().await.time_ms()));
    app.closing.send_replace(());
    task.await.unwrap().unwrap();
}

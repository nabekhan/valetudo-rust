use super::*;
use serde_json::json;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpStream, UdpSocket},
    sync::oneshot,
    time::timeout,
};
use valetudo_drivers::live::Endpoints;
use valetudo_protocols::miio::{Codec, hello};

const RR: &str = "RoborockS7ValetudoRobot";
const DR: &str = "DreameD9ValetudoRobot";
const VI: &str = "ViomiV8ValetudoRobot";
const J12: &str = "MideaJ12UltraValetudoRobot";
const START: &str = "/api/v2/robot/capabilities/BasicControlCapability";
const ATTRS: &str = "/api/v2/robot/state/attributes";
const LOCAL: [u8; 16] = *b"1234567890abcdef";
const CLOUD: [u8; 16] = [42; 16];

fn settings(name: &str, specific: Value) -> Value {
    json!({"embedded":false,"robot":{"implementation":name,"implementationSpecificConfig":specific}})
}
fn miio(port: u16) -> Value {
    json!({"deviceId":9,"localSecret":std::str::from_utf8(&LOCAL).unwrap(),"cloudSecret":"2a".repeat(16),
           "ip":"127.0.0.1","localPort":port,"cloudPort":0,"uploadPort":0})
}

#[tokio::test]
async fn refusal_does_not_rewrite_settings_or_contact_a_peer() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.json");
    let peer = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let good = miio(peer.local_addr().unwrap().port());
    let mut invalid = vec![
        json!({}),
        settings("auto", good.clone()),
        settings("unknown", good.clone()),
        settings("MockValetudoRobot", good.clone()),
        settings(RR, json!({})),
        settings(J12, good.clone()),
        settings(
            J12,
            json!({"caPem":"invalid","keyPem":"invalid","mqttPort":0,"httpsPort":0}),
        ),
    ];
    for (key, value) in [
        ("embedded", json!(true)),
        ("embedded", Value::Null),
        ("webserver", json!({"port":-1})),
        (
            "mqtt",
            json!({"enabled":true,"connection":{"host":"example.invalid","port":1883}}),
        ),
    ] {
        let mut cfg = settings(RR, good.clone());
        cfg[key] = value;
        invalid.push(cfg);
    }
    for (key, value) in [
        ("deviceId", json!(0)),
        ("deviceId", json!("123garbage")),
        ("deviceId", json!(4294967296u64)),
        ("localPort", json!(0)),
        ("localPort", json!(65536)),
        ("localSecret", json!("bad-token")),
        ("cloudSecret", json!("z".repeat(32))),
        ("cloudSecret", json!("+a".repeat(16))),
        ("cloudSecret", json!("0".repeat(32))),
        ("ip", json!("192.0.2.1")),
        ("dummycloudBindIp", json!("0.0.0.0")),
        ("dummycloudIp", json!("example.invalid")),
        ("mapUploadUrlPrefix", json!("http://example.invalid")),
        ("localPorT", json!(1234)),
    ] {
        let mut cfg = good.clone();
        cfg[key] = value;
        invalid.push(settings(RR, cfg));
    }
    for cfg in invalid {
        let original = cfg.to_string();
        fs::write(&path, &original).unwrap();
        let Err(error) = Application::bind(&path, Some(0)).await else {
            panic!("invalid settings accepted: {cfg}")
        };
        assert!(!error.to_string().contains("1234567890abcdef"));
        assert_eq!(fs::read_to_string(&path).unwrap(), original);
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    }
    assert!(peer.try_recv(&mut [0; 64]).is_err());
}

use tokio::io::{AsyncBufReadExt, BufReader};

const WAIT: Duration = Duration::from_secs(5);
const EVENTS: &str = "/api/v2/events";

struct Running {
    dir: tempfile::TempDir,
    addr: SocketAddr,
    uploads: Option<SocketAddr>,
    endpoints: Endpoints,
    stop: oneshot::Sender<()>,
    task: tokio::task::JoinHandle<Result<(), Error>>,
}

impl Running {
    async fn start(cfg: Value) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        fs::write(&path, cfg.to_string()).unwrap();
        let application = Application::bind(&path, Some(0)).await.unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), cfg.to_string());
        Self::from_app(dir, application)
    }
    fn from_app(dir: tempfile::TempDir, application: Application) -> Self {
        let addr = application.listener.local_addr().unwrap();
        assert!(addr.ip().is_loopback());
        let uploads = application
            .uploads
            .as_ref()
            .map(|s| s.local_addr().unwrap());
        let endpoints = application.session.as_ref().unwrap().endpoints;
        let (stop, rx) = oneshot::channel();
        let task = tokio::spawn(application.serve(dir.path().join("assets"), async move {
            let _ = rx.await;
        }));
        Self {
            addr,
            uploads,
            endpoints,
            stop,
            task,
            dir,
        }
    }

    async fn close(self) {
        self.stop.send(()).unwrap();
        timeout(WAIT, self.task).await.unwrap().unwrap().unwrap();
        let _main = TcpListener::bind(self.addr).await.unwrap();
        match self.endpoints {
            Endpoints::Miio { local, cloud } => {
                let _local = UdpSocket::bind(local).await.unwrap();
                let _cloud = UdpSocket::bind(cloud).await.unwrap();
                let _uploads = TcpListener::bind(self.uploads.unwrap()).await.unwrap();
            }
            Endpoints::MSmart { mqtt, https } => {
                let _mqtt = TcpListener::bind(mqtt).await.unwrap();
                let _https = TcpListener::bind(https).await.unwrap();
            }
        }
    }

    async fn get(&self, path: &str) -> Value {
        serde_json::from_str(&request(self.addr, "GET", path, &[], 200).await).unwrap()
    }
}

async fn open(
    addr: SocketAddr,
    method: &str,
    path: &str,
    data: &[u8],
    expected: u16,
) -> BufReader<TcpStream> {
    let mut stream = TcpStream::connect(addr).await.unwrap();
    let header = format!(
        "{method} {path} HTTP/1.0\r\nHost: localhost\r\nConnection: close\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n",
        data.len()
    );
    stream.write_all(header.as_bytes()).await.unwrap();
    stream.write_all(data).await.unwrap();
    let mut reader = BufReader::new(stream);
    let mut lines = String::new();
    timeout(WAIT, async {
        while !lines.ends_with("\r\n\r\n") {
            assert!(reader.read_line(&mut lines).await.unwrap() > 0);
        }
    })
    .await
    .expect("response headers");
    assert_eq!(
        lines.split_whitespace().nth(1).unwrap(),
        expected.to_string(),
        "{path} {lines}"
    );
    reader
}

async fn request(addr: SocketAddr, method: &str, path: &str, data: &[u8], expected: u16) -> String {
    let mut reader = open(addr, method, path, data, expected).await;
    let mut body = String::new();
    timeout(WAIT, reader.read_to_string(&mut body))
        .await
        .unwrap()
        .unwrap();
    body
}

async fn event(reader: &mut BufReader<TcpStream>, name: &str) -> Value {
    let mut text = String::new();
    timeout(WAIT, async {
        while !text.ends_with("\n\n") {
            assert!(reader.read_line(&mut text).await.unwrap() > 0);
        }
    })
    .await
    .expect("SSE message");
    assert!(text.starts_with(&format!("event: {name}\ndata: ")));
    serde_json::from_str(text.split_once("data: ").unwrap().1).unwrap()
}

struct Peer {
    socket: UdpSocket,
    codec: Codec,
}
impl Peer {
    async fn send(&self, data: Value) {
        let bytes = self.codec.encode(Some(&data), 9, 42).unwrap();
        self.socket.send(&bytes).await.unwrap();
    }
    async fn receive(&mut self) -> Value {
        let mut buf = [0; 8192];
        let size = timeout(WAIT, self.socket.recv(&mut buf))
            .await
            .expect("MiIO response")
            .unwrap();
        self.codec.decode(&buf[..size]).unwrap().message.unwrap()
    }
    async fn reply(&mut self, method: &str, result: Value) -> Value {
        let msg = self.receive().await;
        assert_eq!(msg["method"], method);
        self.send(json!({"id":msg["id"],"result":result})).await;
        msg["params"].clone()
    }
}
async fn connect(name: &str) -> (Running, Peer, Peer) {
    let socket = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let app = Running::start(settings(name, miio(socket.local_addr().unwrap().port()))).await;
    let (local, cloud) = handshake(&app, socket).await;
    (app, local, cloud)
}

async fn handshake(app: &Running, socket: UdpSocket) -> (Peer, Peer) {
    handshake_endpoints(app.endpoints, socket).await
}

async fn handshake_endpoints(endpoints: Endpoints, socket: UdpSocket) -> (Peer, Peer) {
    let Endpoints::Miio { local, cloud } = endpoints else {
        panic!("wrong driver")
    };
    socket.connect(local).await.unwrap();
    let mut buf = [0; 64];
    let len = timeout(WAIT, socket.recv(&mut buf)).await.unwrap().unwrap();
    assert_eq!(buf[..len], hello());
    let local = Peer {
        socket,
        codec: Codec::new(LOCAL),
    };
    local
        .socket
        .send(&local.codec.encode(None, 9, 42).unwrap())
        .await
        .unwrap();
    let socket = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    socket.connect(cloud).await.unwrap();
    (
        local,
        Peer {
            socket,
            codec: Codec::new(CLOUD),
        },
    )
}

#[tokio::test]
async fn miio_http_routes_encrypted_commands_and_pushes_for_three_families() {
    for (name, method, params, reply, push) in [
        (
            RR,
            "app_start",
            json!([]),
            json!(["ok"]),
            json!({"method":"props","params":{"battery":77}}),
        ),
        (
            DR,
            "action",
            json!({"did":9,"siid":2,"aiid":1,"in":[]}),
            json!({"code":0}),
            json!({"method":"properties_changed","params":[{"siid":3,"piid":1,"value":77}]}),
        ),
        (
            VI,
            "set_mode_withroom",
            json!([0, 1, 0]),
            json!(["ok"]),
            json!({"method":"prop.battary_life","params":[77]}),
        ),
    ] {
        let (app, _local, mut cloud) = connect(name).await;
        let Endpoints::Miio { cloud: addr, .. } = app.endpoints else {
            unreachable!()
        };
        let identity = app.get(ROBOT).await;
        assert_eq!(identity["implementation"], name);
        assert_eq!(app.get(EVENTS).await, json!([]));
        let xml = request(app.addr, "GET", "/_ssdp/valetudo.xml", &[], 200).await;
        assert!(xml.contains(&format!(
            "<modelName>{}</modelName>",
            identity["modelName"].as_str().unwrap()
        )));
        assert!(!xml.contains("MockValetudoRobot"));
        let discovery = app.get("/gslb?timestamp=42").await;
        assert_eq!(discovery["info"]["host_list"][0]["port"], addr.port());
        assert_eq!(discovery["timestamp"], "42");
        let mut stream = open(
            app.addr,
            "GET",
            "/api/v2/robot/state/attributes/sse",
            &[],
            200,
        )
        .await;
        let mut push = push;
        push["id"] = json!(101);
        cloud.send(push).await;
        if name != VI {
            assert_eq!(cloud.receive().await["result"], "ok");
        }
        let attrs = event(&mut stream, "StateAttributesUpdated").await;
        assert!(
            attrs
                .as_array()
                .unwrap()
                .iter()
                .any(|a| a["__class"] == "BatteryStateAttribute" && a["level"] == 77)
        );
        let (body, actual) = tokio::join!(
            request(app.addr, "PUT", START, br#"{"action":"start"}"#, 200),
            cloud.reply(method, reply)
        );
        assert_eq!(body, "OK");
        assert_eq!(actual, params);
        cloud
            .send(json!({"method":"_otc.info","id":102,"params":[]}))
            .await;
        assert_eq!(
            cloud.receive().await["result"]["otc_list"][0]["port"],
            addr.port()
        );
        app.close().await;
        assert_eq!(stream.read(&mut [0; 1]).await.unwrap(), 0);
    }
}

#[tokio::test]
async fn explicit_poll_error_events_and_shutdown_during_pending_request() {
    let (app, mut local, mut cloud) = connect(RR).await;
    let (attrs, _) = tokio::join!(
        app.get(ATTRS),
        local.reply("get_status", json!([{"state":3,"battery":52}]))
    );
    assert!(attrs.as_array().unwrap().iter().any(|a| a["level"] == 52));
    let (error, ()) = tokio::join!(request(app.addr, "GET", ATTRS, &[], 500), async {
        let msg = local.receive().await;
        local
            .send(json!({"id":msg["id"],"error":{"code":-2,"message":"busy"}}))
            .await;
    });
    assert_eq!(error, "MiioErrorResponseRobotFirmwareError: busy");
    cloud
        .send(json!({"id":88,"method":"event.bin_full","params":[]}))
        .await;
    assert_eq!(cloud.receive().await["id"], 88);
    let events = timeout(WAIT, async {
        loop {
            let events = app.get(EVENTS).await;
            if !events[0].is_null() {
                return events;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    assert_eq!(events[0]["__class"], "DustBinFullValetudoEvent");
    let path = format!("{EVENTS}/{}/interact", events[0]["id"].as_str().unwrap());
    request(app.addr, "PUT", &path, br#"{"interaction":"ok"}"#, 200).await;
    assert_eq!(app.get(EVENTS).await[0]["processed"], true);
    let addr = app.addr;
    let pending = tokio::spawn(request(addr, "GET", ATTRS, &[], 500));
    assert_eq!(cloud.receive().await["method"], "get_status");
    assert_eq!(app.get(ROBOT).await["implementation"], RR);
    app.close().await;
    assert!(pending.await.unwrap().contains("closed"));
}

#[tokio::test]
async fn separate_fds_listener_publishes_viomi_map_and_http_readback() {
    let (app, _local, mut cloud) = connect(VI).await;
    let upload = app.uploads.unwrap();
    cloud
        .send(json!({"method":"_sync.gen_presigned_url","params":{"suffix":"map"},"id":7}))
        .await;
    let response = cloud.receive().await;
    let url = response["result"]["map"]["url"].as_str().unwrap();
    let route = url.strip_prefix(&format!("http://{upload}")).unwrap();
    let mut stream = open(app.addr, "GET", "/api/v2/robot/state/map/sse", &[], 200).await;
    let data =
        include_bytes!("../../../backend/test/lib/robots/3irobotix/res/map/converted_3790.bin");
    assert_eq!(request(upload, "PUT", route, data, 200).await, "OK");
    let map = event(&mut stream, "MapUpdated").await;
    let expected: Value = serde_json::from_str(include_str!(
        "../../../backend/test/lib/robots/3irobotix/res/map/converted_3790.json"
    ))
    .unwrap();
    assert_eq!(
        map["metaData"]["vendorMapId"],
        expected["metaData"]["vendorMapId"]
    );
    assert_eq!(app.get("/api/v2/robot/state/map").await, map);
    assert!(
        !app.get("/api/v2/robot/capabilities/MapSegmentationCapability")
            .await
            .as_array()
            .unwrap()
            .is_empty()
    );
    app.close().await;
}

mod broker;
mod msmart;

use bytes::BytesMut;
use rumqttc::Packet;
use tokio::io::{AsyncRead, AsyncWrite};

struct MqttStream<S> {
    socket: S,
    buffer: BytesMut,
}
impl<S: AsyncRead + AsyncWrite + Unpin> MqttStream<S> {
    fn new(socket: S) -> Self {
        Self {
            socket,
            buffer: BytesMut::new(),
        }
    }
    async fn write(&mut self, packet: Packet) {
        let mut bytes = BytesMut::new();
        packet.write(&mut bytes, 1 << 23).unwrap();
        self.socket.write_all(&bytes).await.unwrap();
    }
    async fn read(&mut self) -> Packet {
        loop {
            match Packet::read(&mut self.buffer, 1 << 23) {
                Ok(p) => return p,
                Err(rumqttc::mqttbytes::Error::InsufficientBytes(_)) => {
                    assert!(
                        timeout(WAIT, self.socket.read_buf(&mut self.buffer))
                            .await
                            .unwrap()
                            .unwrap()
                            > 0
                    );
                }
                Err(e) => panic!("{e}"),
            }
        }
    }
}

#[tokio::test]
async fn consumable_interaction_only_retires_after_firmware_success() {
    let (app, mut peer, _cloud) = connect(RR).await;
    let supplies = "/api/v2/robot/capabilities/ConsumableMonitoringCapability";
    let (items, _) = tokio::join!(
        app.get(supplies),
        peer.reply("get_consumable", json!([{"main_brush_work_time":1080000}]))
    );
    assert_eq!(items[0]["remaining"]["value"], 0);
    let id = "consumable_depleted_brush_main";
    let path = format!("{EVENTS}/{id}/interact");
    let event_path = format!("{EVENTS}/{id}");
    let body = br#"{"interaction":"reset"}"#;
    timeout(WAIT, async {
        while app.get(EVENTS).await[0]["id"] != id {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    let (error, ()) = tokio::join!(request(app.addr, "PUT", &path, body, 500), async {
        let msg = peer.receive().await;
        assert_eq!(msg["method"], "reset_consumable");
        assert_eq!(app.get(&event_path).await["processed"], false);
        peer.send(json!({"id":msg["id"],"error":{"code":-2,"message":"busy"}}))
            .await;
    });
    assert_eq!(error, "Failed to interact with event: busy");
    assert_eq!(app.get(&event_path).await["processed"], false);
    let (response, params) = tokio::join!(
        request(app.addr, "PUT", &path, body, 200),
        peer.reply("reset_consumable", json!(["ok"]))
    );
    assert_eq!(params, json!(["main_brush_work_time"]));
    assert_eq!(
        serde_json::from_str::<Value>(&response).unwrap()["processed"],
        true
    );
    assert_eq!(app.get(&event_path).await["processed"], true);
    request(app.addr, "PUT", &path, body, 500).await;
    app.close().await;
}

#[tokio::test]
async fn manual_timer_uses_selected_capabilities_and_propagates_rejection() {
    let (app, mut local, _cloud) = connect(RR).await;
    assert_eq!(
        app.get("/api/v2/timers/properties").await["supportedPreActions"],
        json!(["fan_speed_control", "water_usage_control"])
    );
    let timer = json!({"enabled":false,"dow":[1],"minute":1,"hour":0,"action":{"type":"full_cleanup"},"pre_actions":[{"type":"fan_speed_control","params":{"value":"high"}}]});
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
    let body = br#"{"action":"execute_now"}"#;
    let (_, ()) = tokio::join!(request(app.addr, "PUT", &path, body, 500), async {
        let preset = local.receive().await;
        assert_eq!(preset["method"], "set_custom_mode");
        local
            .send(json!({"id":preset["id"],"error":{"code":-2,"message":"busy"}}))
            .await;
    });
    let mut timer = timer;
    timer["pre_actions"] = json!([]);
    request(
        app.addr,
        "PUT",
        &format!("/api/v2/timers/{id}"),
        timer.to_string().as_bytes(),
        200,
    )
    .await;
    let (_, params) = tokio::join!(
        request(app.addr, "PUT", &path, body, 200),
        local.reply("app_start", json!(["ok"]))
    );
    assert_eq!(params, json!([]));
    app.close().await;
}

#[tokio::test]
async fn standalone_registry_selects_all_models_without_fallback() {
    use valetudo_robot::registry::{Family, profiles};
    let mut params = rcgen::CertificateParams::default();
    params.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
    let key = rcgen::KeyPair::generate().unwrap();
    let ca = params.self_signed(&key).unwrap();
    let msmart = json!({"caPem":ca.pem(),"keyPem":key.serialize_pem(),"mqttPort":0,"httpsPort":0});
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("matrix.json");
    let peer = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let udp = miio(peer.local_addr().unwrap().port());
    let mut counts = [0; 3];
    for profile in profiles() {
        let specific = match profile.family() {
            Family::Mock => json!({}),
            Family::Midea => msmart.clone(),
            _ => udp.clone(),
        };
        fs::write(
            &path,
            settings(&profile.implementation, specific).to_string(),
        )
        .unwrap();
        let app = Application::bind(&path, Some(0)).await.unwrap();
        let read = async |path: &str| {
            app.server
                .request("GET", path, &Value::Null)
                .await
                .unwrap()
                .1
        };
        assert_eq!(read(ROBOT).await, profile.identity());
        let caps: Vec<_> = profile.capabilities(false).map(|cap| &cap.name).collect();
        assert_eq!(read("/api/v2/robot/capabilities").await, json!(caps));
        for cap in [
            "MapSegmentationCapability",
            "CombinedVirtualRestrictionsCapability",
        ] {
            let path = format!("/api/v2/robot/capabilities/{cap}");
            let response = app.server.request("GET", &path, &Value::Null).await;
            if profile.capability(false, cap).is_some() {
                let (code, value) = response.unwrap();
                assert_eq!(code, 200, "{} {cap} {value}", profile.implementation);
                if cap == "MapSegmentationCapability" {
                    assert!(value.is_array());
                } else {
                    assert!(
                        value["restrictedZones"].is_array() && value["virtualWalls"].is_array()
                    );
                }
            } else {
                assert!(response.is_none(), "{} {cap}", profile.implementation);
            }
        }
        let options = read("/api/v2/mqtt/properties").await;
        for option in options["optionalExposableCapabilities"].as_array().unwrap() {
            assert!(caps.iter().any(|name| option == *name));
        }
        let events = read(EVENTS).await;
        match (profile.family(), app.session.as_ref().map(|s| s.endpoints)) {
            (Family::Mock, None) => {
                counts[0] += 1;
                assert_eq!(events.as_array().unwrap().len(), 4);
                assert!(app.uploads.is_none());
            }
            (Family::Midea, Some(Endpoints::MSmart { mqtt, https })) => {
                counts[1] += 1;
                assert!(mqtt.ip().is_loopback() && https.ip().is_loopback());
                assert!(app.uploads.is_none());
                assert_eq!(events, json!([]));
            }
            (
                Family::Roborock | Family::Viomi | Family::Dreame,
                Some(Endpoints::Miio { local, cloud }),
            ) => {
                counts[2] += 1;
                assert!(local.ip().is_loopback() && cloud.ip().is_loopback());
                assert!(app.uploads.is_some());
                assert_eq!(events, json!([]));
            }
            _ => panic!("wrong backend for {}", profile.implementation),
        }
        if let Some(session) = app.session {
            session.shutdown().await.unwrap();
        }
    }
    assert_eq!(counts, [1, 6, 49]);
}

#[tokio::test]
async fn occupied_listener_aborts_startup_without_leaking_sockets() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("conflict.json");
    let peer = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let conflict = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let upload = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let upload_addr = upload.local_addr().unwrap();
    let mut cfg = miio(peer.local_addr().unwrap().port());
    cfg["cloudPort"] = json!(conflict.local_addr().unwrap().port());
    cfg["uploadPort"] = json!(upload_addr.port());
    let original = settings(VI, cfg).to_string();
    fs::write(&path, &original).unwrap();
    assert!(Application::bind(&path, Some(0)).await.is_err());
    drop(upload);
    assert!(Application::bind(&path, Some(0)).await.is_err());
    let _rebound = TcpListener::bind(upload_addr).await.unwrap();
    assert_eq!(fs::read_to_string(&path).unwrap(), original);
    assert!(peer.try_recv(&mut [0; 64]).is_err());
}

#[tokio::test]
async fn changing_auth_protects_model_routes_and_keeps_the_transport_private() {
    let (app, _local, _cloud) = connect(DR).await;
    let auth = "/api/v2/valetudo/config/interfaces/http/auth/basic";
    let cfg = br#"{"enabled":true,"username":"fixture","password":"local-test"}"#;
    let discovery = app.get("/gslb").await;
    assert!(discovery["sign"].is_string());
    assert!(!discovery.to_string().contains(&"2a".repeat(16)));
    let summary = app.get("/api/v2/valetudo").await;
    assert!(summary.get("robot").is_none());
    request(app.addr, "PUT", auth, cfg, 200).await;
    for path in [
        ROBOT,
        "/gslb",
        "/api/v2/robot/state/sse",
        "/api/v2/valetudo/log/content",
    ] {
        request(app.addr, "GET", path, &[], 401).await;
    }
    let stored: Value =
        serde_json::from_slice(&fs::read(app.dir.path().join("settings.json")).unwrap()).unwrap();
    assert_eq!(stored["robot"]["implementation"], DR);
    assert_eq!(
        stored["robot"]["implementationSpecificConfig"]["localSecret"],
        "1234567890abcdef"
    );
    app.close().await;
}
mod media;
mod services;
mod updater;

mod audit;

#[tokio::test]
async fn incomplete_request_cannot_keep_a_generation_alive() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("settings.json");
    mock_config(&path, 0).unwrap();
    let app = Application::bind(&path, Some(0)).await.unwrap();
    let addr = app.listener.local_addr().unwrap();
    let weak = Arc::downgrade(&app.server);
    let (stop, rx) = oneshot::channel();
    let task = tokio::spawn(app.serve(dir.path().join("assets"), async move {
        rx.await.unwrap();
    }));
    let mut client = BufReader::new(TcpStream::connect(addr).await.unwrap());
    client.get_mut().write_all(
        b"PUT /api/v2/valetudo/action HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/json\r\nContent-Length: 200\r\nExpect: 100-continue\r\n\r\n"
    ).await.unwrap();
    // Wait until Hyper has dispatched the request and is reading its body.
    let mut line = String::new();
    timeout(WAIT, client.read_line(&mut line))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(line, "HTTP/1.1 100 Continue\r\n");
    stop.send(()).unwrap();
    timeout(Duration::from_secs(3), task)
        .await
        .expect("stalled body blocked shutdown")
        .unwrap()
        .unwrap();
    assert!(weak.upgrade().is_none());
    let mut remaining = Vec::new();
    timeout(WAIT, client.read_to_end(&mut remaining))
        .await
        .unwrap()
        .unwrap();
    let _listener = TcpListener::bind(addr).await.unwrap();
}

#[tokio::test]
async fn driver_event_store_precedes_reply_even_when_stream_consumer_lags() {
    let socket = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("settings.json");
    let cfg = settings(RR, miio(socket.local_addr().unwrap().port()));
    fs::write(&path, cfg.to_string()).unwrap();
    let mut app = Application::bind(&path, Some(0)).await.unwrap();
    let session = app.session.as_mut().unwrap();
    let (mut peer, _cloud) = handshake_endpoints(session.endpoints, socket).await;
    // Sending a handshake reply does not guarantee the driver received it.
    let ready = timeout(WAIT, session.updates.recv())
        .await
        .unwrap()
        .unwrap();
    assert!(matches!(ready, live::Update::Miio(ref event)
        if matches!(event.as_ref(), valetudo_drivers::miio::Event::LocalReady)));
    // Leave the broadcast receiver idle. A capability must commit its events
    // before returning even if no one is draining telemetry.
    let supplies = "/api/v2/robot/capabilities/ConsumableMonitoringCapability";
    let event = "/api/v2/events/consumable_depleted_brush_main";
    for _ in 0..66 {
        let (reply, _) = tokio::join!(
            app.server.request("GET", supplies, &Value::Null),
            peer.reply("get_consumable", json!([{"main_brush_work_time":1080000}]))
        );
        assert_eq!(reply.unwrap().0, 200);
    }
    assert!(matches!(
        session.updates.try_recv(),
        Err(tokio::sync::broadcast::error::TryRecvError::Lagged(_))
    ));
    let read = || app.server.request("GET", event, &Value::Null);
    assert_eq!(read().await.unwrap().1["processed"], false);
    let reset = format!("{supplies}/brush/main");
    let input = json!({"action":"reset"});
    let (reply, _) = tokio::join!(
        app.server.request("PUT", &reset, &input),
        peer.reply("reset_consumable", json!(["ok"]))
    );
    assert_eq!(reply.unwrap().0, 200);
    assert_eq!(read().await.unwrap().1["processed"], true);
    app.session.take().unwrap().shutdown().await.unwrap();
}

#[test]
fn firmware_lan_uses_only_assigned_private_ipv4_addresses() {
    let addresses = ["127.0.0.1", "::1", "0.0.0.0", "203.0.113.10", "224.0.0.1"];
    assert_eq!(
        device_lan(addresses.map(|s| s.parse().unwrap()).into_iter()),
        None
    );
    let assigned = ["192.168.5.4", "10.2.0.3", "172.16.0.1"];
    assert_eq!(
        device_lan(assigned.map(|s| s.parse().unwrap()).into_iter()),
        Some(std::net::Ipv4Addr::new(10, 2, 0, 3))
    );
}

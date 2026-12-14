use super::*;
use rumqttc::{Connect, Publish, QoS, Subscribe};
use tokio_rustls::{
    TlsConnector,
    client::TlsStream,
    rustls::{self, ClientConfig, RootCertStore},
};

async fn connect_tls(addr: SocketAddr, connector: &TlsConnector) -> TlsStream<TcpStream> {
    let tcp = TcpStream::connect(addr).await.unwrap();
    timeout(
        WAIT,
        connector.connect("localhost".try_into().unwrap(), tcp),
    )
    .await
    .unwrap()
    .unwrap()
}

#[tokio::test]
async fn j12_tls_https_mqtt_command_notification_and_map() {
    let mut params = rcgen::CertificateParams::default();
    params.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
    params.key_usages = vec![rcgen::KeyUsagePurpose::KeyCertSign];
    let key = rcgen::KeyPair::generate().unwrap();
    let ca = params.self_signed(&key).unwrap();
    let mut roots = RootCertStore::empty();
    roots.add(ca.der().clone()).unwrap();
    let client = ClientConfig::builder_with_provider(Arc::new(
        rustls::crypto::aws_lc_rs::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .unwrap()
    .with_root_certificates(roots)
    .with_no_client_auth();
    let connector = TlsConnector::from(Arc::new(client));
    let app = Running::start(settings(
        J12,
        json!({"mqttPort":0,"httpsPort":0,"caPem":ca.pem(),"keyPem":key.serialize_pem()}),
    ))
    .await;
    let Endpoints::MSmart { mqtt, https } = app.endpoints else {
        panic!("wrong transport")
    };
    assert!(app.uploads.is_none());
    assert_eq!(app.get(ROBOT).await["implementation"], J12);
    assert_eq!(app.get(EVENTS).await, json!([]));
    let ota = request(
        app.addr,
        "POST",
        "/v1/ota/version/check",
        br#"{"isModule":"1"}"#,
        200,
    )
    .await;
    assert_eq!(
        serde_json::from_str::<Value>(&ota).unwrap()["data"]["isModule"],
        "1"
    );
    for payload in [b"{}".as_slice(), b"[]", br#"{"isModule":false}"#] {
        let ota = request(app.addr, "POST", "/V1/OTA/Version/Check/", payload, 200).await;
        assert_eq!(
            serde_json::from_str::<Value>(&ota).unwrap()["data"]["isModule"],
            "0"
        );
    }
    let report = request(app.addr, "POST", "/v1/ota/status/update", b"", 200).await;
    assert_eq!(
        serde_json::from_str::<Value>(&report).unwrap(),
        json!({"msg":"OK","code":"0"})
    );
    let mut web = connect_tls(https, &connector).await;
    web.write_all(b"GET /m7-server/actuator/health/ping HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n").await.unwrap();
    let mut reader = BufReader::new(web);
    let mut headers = String::new();
    while !headers.ends_with("\r\n\r\n") {
        assert!(
            timeout(WAIT, reader.read_line(&mut headers))
                .await
                .unwrap()
                .unwrap()
                > 0
        );
    }
    assert!(headers.starts_with("HTTP/1.1 200"));
    let mut health = [0; 15];
    reader.read_exact(&mut health).await.unwrap();
    assert_eq!(&health, br#"{"status":"UP"}"#);

    let mut peer = MqttStream::new(connect_tls(mqtt, &connector).await);
    peer.write(Packet::Connect(Connect::new("synthetic"))).await;
    assert!(matches!(peer.read().await, Packet::ConnAck(_)));
    let mut sub = Subscribe::new("device/test/down", QoS::AtMostOnce);
    sub.add("map/test/down".into(), QoS::AtMostOnce);
    sub.pkid = 42;
    peer.write(Packet::Subscribe(sub)).await;
    assert!(matches!(peer.read().await,Packet::SubAck(ack) if ack.pkid==42));
    let fixture: Value =
        serde_json::from_str(include_str!("../../../drivers/tests/midea-wire.json")).unwrap();
    let start = &fixture[J12][1];
    assert_eq!(start["method"], "start");
    let mut state = open(app.addr, "GET", "/api/v2/robot/state/sse", &[], 200).await;
    let (response, ()) = tokio::join!(
        request(app.addr, "PUT", START, br#"{"action":"start"}"#, 200),
        async {
            for wire in start["wire"].as_array().unwrap() {
                let Packet::Publish(msg) = peer.read().await else {
                    panic!("expected B8 command")
                };
                assert_eq!(msg.topic, "device/test/down");
                let command: Value = serde_json::from_slice(&msg.payload).unwrap();
                assert_eq!(command["data"], wire["command"]);
                let response = json!({"nonce":command["nonce"],"data":wire["reply"]});
                peer.write(Packet::Publish(Publish::new(
                    "device/test/up",
                    QoS::AtMostOnce,
                    response.to_string(),
                )))
                .await;
            }
        }
    );
    assert_eq!(response, "OK");
    assert_eq!(
        event(&mut state, "StateUpdated").await["attributes"],
        start["attributes"]
    );
    let maps: Value =
        serde_json::from_str(include_str!("../../../protocols/tests/midea.json")).unwrap();
    let mut maps_sse = open(app.addr, "GET", "/api/v2/robot/state/map/sse", &[], 200).await;
    let push = json!({"protocol":"map","data":{"fullMap":maps["updates"][3][1]}});
    peer.write(Packet::Publish(Publish::new(
        "device/test/up",
        QoS::AtMostOnce,
        push.to_string(),
    )))
    .await;
    let map = event(&mut state, "StateUpdated").await["map"].take();
    assert_eq!(event(&mut maps_sse, "MapUpdated").await, map);
    assert_eq!(map["size"], maps["snapshots"][3]["size"]);
    assert_eq!(app.get("/api/v2/robot/state/map").await, map);
    app.close().await;
}

#[tokio::test]
async fn rejects_leaf_as_authority_and_mismatched_keys_before_binding() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("conf.json");
    let key = rcgen::KeyPair::generate().unwrap();
    let leaf = rcgen::CertificateParams::default()
        .self_signed(&key)
        .unwrap();
    let mut params = rcgen::CertificateParams::default();
    params.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
    let ca = params
        .self_signed(&rcgen::KeyPair::generate().unwrap())
        .unwrap();
    for cert in [leaf, ca] {
        let cfg = settings(
            J12,
            json!({"mqttPort":0,"httpsPort":0,"caPem":cert.pem(),"keyPem":key.serialize_pem()}),
        );
        fs::write(&path, cfg.to_string()).unwrap();
        let Err(error) = Application::bind(&path, Some(0)).await else {
            panic!("accepted invalid CA")
        };
        assert_eq!(
            error.to_string(),
            "Invalid MSmart signing certificate or key"
        );
        assert_eq!(fs::read_to_string(&path).unwrap(), cfg.to_string());
    }
}

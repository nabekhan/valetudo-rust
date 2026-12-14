use super::*;
use std::sync::atomic::{AtomicBool, Ordering};
use valetudo_drivers::{live::Driver, roborock::camera::CameraHost};

const CONFIG: &str = "/api/v2/valetudo/config/duststreaming";
const STREAM: &str = "/api/v2/robot/capabilities/DuststreamingCapability/stream";
const IMAGE: &str = "/api/v2/robot/capabilities/ObstacleImagesCapability/img/Ab%2fCD";
const KILL: &str = "/_killswitch/camera";

struct SyntheticCamera {
    installed: Arc<AtomicBool>,
    running: Arc<AtomicBool>,
}

impl CameraHost for SyntheticCamera {
    fn installed(&self) -> bool {
        self.installed.load(Ordering::SeqCst)
    }
    fn start(&mut self, args: &[&str]) -> std::io::Result<()> {
        assert!(args.contains(&"--port-ts"));
        self.running.store(true, Ordering::SeqCst);
        Ok(())
    }
    fn stop(&mut self) {
        self.running.store(false, Ordering::SeqCst);
    }
    fn uninstall(&mut self) -> std::io::Result<()> {
        self.installed.store(false, Ordering::SeqCst);
        Ok(())
    }
}

#[tokio::test]
async fn camera_authorization_streaming_disablement_and_global_kill_limit() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("config.json");
    let peer = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let config = settings(
        "DreameD10SPlusValetudoRobot",
        miio(peer.local_addr().unwrap().port()),
    );
    fs::write(&file, config.to_string()).unwrap();
    let app = Application::bind(&file, Some(0)).await.unwrap();
    let addr = app.listener.local_addr().unwrap();
    let handle = app.session.as_ref().unwrap().robot.0.clone();
    let (stop, rx) = oneshot::channel();
    let task = tokio::spawn(app.serve(dir.path().join("assets"), async move {
        let _ = rx.await;
    }));
    request(addr, "GET", STREAM, &[], 403).await;
    for status in [404, 404, 404, 429] {
        request(addr, "GET", IMAGE, &[], status).await;
    }
    request(addr, "PUT", CONFIG, br#"{"enabled":true}"#, 200).await;
    request(addr, "GET", STREAM, &[], 503).await;
    let installed = Arc::new(AtomicBool::new(true));
    let running = Arc::new(AtomicBool::new(false));
    let host = SyntheticCamera {
        installed: installed.clone(),
        running: running.clone(),
    };
    handle
        .with_driver(move |d| {
            let Driver::Dreame(robot) = d else {
                panic!("wrong transport")
            };
            robot.set_camera_host(host).unwrap();
        })
        .await
        .unwrap();
    let mut response = open(addr, "GET", STREAM, &[], 200).await;
    assert!(running.load(Ordering::SeqCst));
    handle
        .with_driver(|d| {
            let Driver::Dreame(robot) = d else {
                panic!("wrong transport")
            };
            let camera = robot.camera().unwrap();
            camera.playing();
            camera.datagram(bytes::Bytes::from_static(&[0x47, 0, 0xff, 0x80]));
        })
        .await
        .unwrap();
    let mut packet = [0; 4];
    timeout(WAIT, response.read_exact(&mut packet))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(packet, [0x47, 0, 0xff, 0x80]);
    request(
        addr,
        "PUT",
        CONFIG,
        br#"{"enabled":false,"ignore":true}"#,
        200,
    )
    .await;
    assert!(!running.load(Ordering::SeqCst));
    assert!(!installed.load(Ordering::SeqCst));
    assert_eq!(
        timeout(WAIT, response.read(&mut packet))
            .await
            .unwrap()
            .unwrap(),
        0
    );
    let saved: Value = serde_json::from_slice(&fs::read(file).unwrap()).unwrap();
    assert_eq!(saved["duststreaming"], json!({"enabled":false}));
    installed.store(true, Ordering::SeqCst);
    request(
        addr,
        "PUT",
        "/api/v2/valetudo/config/interfaces/http/auth/basic",
        br#"{"enabled":true,"username":"local","password":"synthetic"}"#,
        200,
    )
    .await;
    request(addr, "GET", STREAM, &[], 401).await;
    request(addr, "GET", IMAGE, &[], 401).await;
    request(addr, "PUT", KILL, b"{}", 401).await;
    for status in [200, 200, 200, 200, 200, 429] {
        request(addr, "GET", KILL, &[], status).await;
        assert!(!installed.load(Ordering::SeqCst));
    }
    stop.send(()).unwrap();
    timeout(WAIT, task).await.unwrap().unwrap().unwrap();
}

#[tokio::test]
async fn peer_access_precedes_special_routes_and_does_not_trust_forwarded_addresses() {
    use axum::{
        Router,
        body::{Body, to_bytes},
        extract::ConnectInfo,
        http::Request,
    };
    use tower::ServiceExt;
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("settings.json");
    let mut config = settings("MockValetudoRobot", json!({}));
    config["webserver"] = json!({"port":0,"blockExternalAccess":true,"basicAuth":{"enabled":true,"username":"local","password":"test"}});
    fs::write(&file, config.to_string()).unwrap();
    let app = Application::bind(&file, Some(0)).await.unwrap();
    let router = http::router(app.server.clone(), dir.path().join("assets"), Router::new());
    for (peer, code) in [
        ("203.0.113.5", 418),
        ("2001:db8::4", 418),
        ("::ffff:192.168.1.10", 401),
        ("127.0.0.1", 401),
        ("::1", 401),
        ("fd00::3", 401),
        ("fe80::a", 401),
    ] {
        let req = Request::builder()
            .uri(KILL)
            .header("X-Forwarded-For", "127.0.0.1")
            .extension(ConnectInfo(SocketAddr::new(peer.parse().unwrap(), 3456)))
            .body(Body::empty())
            .unwrap();
        let res = router.clone().oneshot(req).await.unwrap();
        assert_eq!(res.status(), code, "{peer}");
        if code == 418 {
            assert_eq!(
                to_bytes(res.into_body(), 128).await.unwrap(),
                "External access to Valetudo is blocked."
            );
        }
    }
}

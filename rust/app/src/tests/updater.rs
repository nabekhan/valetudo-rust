use super::*;
use axum::{Router, routing::get};

const UPDATE: &str = "/api/v2/updater";
const STATE: &str = "/api/v2/updater/state";
const PROVIDER: &str = "/api/v2/updater/config";
const HASH: &str = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";

async fn action(addr: SocketAddr, action: &str, expected: u16) {
    request(
        addr,
        "PUT",
        UPDATE,
        json!({"action":action}).to_string().as_bytes(),
        expected,
    )
    .await;
}

async fn state(addr: SocketAddr, class: &str) -> Value {
    timeout(WAIT, async {
        loop {
            let v: Value =
                serde_json::from_str(&request(addr, "GET", STATE, &[], 200).await).unwrap();
            if v["__class"] == format!("ValetudoUpdater{class}State") && v["busy"] == false {
                return v;
            }
            // The original marks an error state busy during a retry and
            // replaces it only after the asynchronous check has completed.
            if v["__class"] == "ValetudoUpdaterErrorState" && v["busy"] == false {
                panic!("unexpected updater error {v}")
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap()
}

fn metadata() -> Router {
    let overview = json!([{
        "draft":false,"prerelease":false,"url":"https://api.github.com/release",
        "tag_name":"next","published_at":"2026-10-30T00:00:00Z","body":"fixture release"
    }]);
    let release = json!({"assets":[
        {"name":"valetudo_release_manifest.json","browser_download_url":"https://github.com/manifest"},
        {"name":"valetudo-armv7-lowmem.upx","browser_download_url":"https://github.com/binary"}
    ]});
    let manifest = json!({"version":"next","sha256sums":{"valetudo-armv7-lowmem.upx":HASH}});
    Router::new()
        .route(
            "/repos/Hypfer/Valetudo/releases",
            get(move || async move { axum::Json(overview) }),
        )
        .route("/release", get(move || async move { axum::Json(release) }))
        .route(
            "/manifest",
            get(move || async move { axum::Json(manifest) }),
        )
}

fn release_server() -> Router {
    metadata().route("/binary", get(|| async { "abc" }))
}

#[tokio::test]
async fn update_http_stages_verified_bytes_and_recovers_after_apply() {
    let mut options = small();
    options["phoenix"] = json!(true);
    let app = TestRuntime::start(release_server(), options).await;
    let addr = app.addr;
    let root = &app.root;
    let original_events: Value =
        serde_json::from_str(&request(addr, "GET", EVENTS, &[], 200).await).unwrap();
    action(addr, "download", 400).await;
    action(addr, "check", 200).await;
    let pending = state(addr, "ApprovalPending").await;
    assert_eq!(pending["expectedHash"], HASH);
    action(addr, "download", 200).await;
    let apply = state(addr, "ApplyPending").await;
    assert_eq!(pending["downloadPath"], apply["downloadPath"]);
    let staged = PathBuf::from(apply["downloadPath"].as_str().unwrap());
    assert!(staged.starts_with(root.path()));
    assert_eq!(fs::read(&staged).unwrap(), b"abc");
    request(
        addr,
        "PUT",
        PROVIDER,
        br#"{"updateProvider":"github"}"#,
        200,
    )
    .await;
    assert!(!staged.exists());
    action(addr, "check", 200).await;
    state(addr, "ApprovalPending").await;
    action(addr, "download", 200).await;
    state(addr, "ApplyPending").await;
    action(addr, "apply", 200).await;
    timeout(WAIT, async {
        loop {
            if root.path().join("valetudo").is_file() && TcpStream::connect(addr).await.is_ok() {
                let info: Value = serde_json::from_str(
                    &request(addr, "GET", "/api/v2/system/runtime/info", &[], 200).await,
                )
                .unwrap();
                if info["phoenix"]["generation"] == 1 {
                    break;
                }
            }
            tokio::time::sleep(Duration::from_millis(15)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(fs::read(root.path().join("valetudo")).unwrap(), b"abc");
    let events: Value =
        serde_json::from_str(&request(addr, "GET", EVENTS, &[], 200).await).unwrap();
    assert_eq!(events[0]["__class"], "ValetudoUpdatedValetudoEvent");
    assert_eq!(events[0]["newVersion"], "next");
    // Phoenix rehydrates into the live store (ValetudoEventStore.js).
    // Fixed IDs keep their insertion positions. The two random startup
    // IDs are distinct from the restored ones, so both pairs survive.
    let saved = original_events.as_array().unwrap();
    assert_eq!(saved.len(), 4);
    assert_eq!(events.as_array().unwrap().len(), 7);
    for (index, previous) in [(1, 0), (2, 3), (4, 1), (5, 2)] {
        assert_eq!(events[index], saved[previous]);
    }
    for (index, previous) in [(3, 0), (6, 3)] {
        let mut fresh = events[index].clone();
        assert_ne!(fresh["id"], saved[previous]["id"]);
        uuid::Uuid::parse_str(fresh["id"].as_str().unwrap()).unwrap();
        assert!(fresh["timestamp"].is_string());
        for field in ["id", "timestamp"] {
            fresh[field] = saved[previous][field].clone();
        }
        assert_eq!(fresh, saved[previous]);
    }
    assert!(!root.path().join("valetudo_phnx_map.json").exists());
    assert!(!root.path().join("valetudo_phnx_events.json").exists());
    app.close().await;
}

struct TestRuntime {
    _dir: tempfile::TempDir,
    root: Arc<Sandbox>,
    addr: SocketAddr,
    server: Shared,
    task: tokio::task::JoinHandle<Result<(), Error>>,
    stop: oneshot::Sender<()>,
    provider: tokio::task::JoinHandle<std::io::Result<()>>,
}
impl TestRuntime {
    async fn start(routes: Router, mut fixture: Value) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        fixture["updatePeer"] = json!(listener.local_addr().unwrap());
        let provider = tokio::spawn(axum::serve(listener, routes).into_future());
        let dir = tempfile::tempdir().unwrap();
        let config = dir.path().join("config.json");
        fs::write(&config,json!({
            "embedded":true,
            "robot":{"implementation":"MockValetudoRobot"},
            "networkAdvertisement":{"enabled":false},
            "ntpClient":{"enabled":false,"server":"127.0.0.1","port":123,"interval":28800000,"timeout":10000}
        }).to_string()).unwrap();
        let app =
            Application::bind_fixture(&config, Some(0), serde_json::from_value(fixture).unwrap())
                .await
                .unwrap();
        let addr = app.listener.local_addr().unwrap();
        let server = app.server.clone();
        let root = app.sandbox.clone();
        let (stop, rx) = oneshot::channel();
        let task = tokio::spawn(app.serve(dir.path().join("assets"), async move {
            let _ = rx.await;
        }));
        Self {
            addr,
            root,
            server,
            task,
            stop,
            provider,
            _dir: dir,
        }
    }
    async fn close(self) {
        self.stop.send(()).unwrap();
        timeout(WAIT, self.task).await.unwrap().unwrap().unwrap();
        self.provider.abort();
        TcpListener::bind(self.addr).await.unwrap();
    }
    async fn download(&self) -> PathBuf {
        action(self.addr, "check", 200).await;
        let pending = state(self.addr, "ApprovalPending").await;
        action(self.addr, "download", 200).await;
        pending["downloadPath"].as_str().unwrap().into()
    }
}

fn small() -> Value {
    json!({"rss":10485760,"totalMemory":268435456,"capacity":104857600})
}

#[tokio::test]
async fn staged_corruption_and_approval_expiry_preserve_previous_file() {
    let app = TestRuntime::start(release_server(), small()).await;
    let previous = app.root.path().join("valetudo");
    fs::write(&previous, b"previous").unwrap();
    let path = app.download().await;
    state(app.addr, "ApplyPending").await;
    fs::write(&path, b"tampered").unwrap();
    action(app.addr, "apply", 200).await;
    let err = state(app.addr, "Error").await;
    assert_eq!(err["type"], "invalid_checksum");
    assert_eq!(fs::read(&previous).unwrap(), b"previous");
    assert!(!path.exists());
    let next = app.download().await;
    state(app.addr, "ApplyPending").await;
    tokio::time::pause();
    tokio::time::advance(Duration::from_secs(599)).await;
    tokio::task::yield_now().await;
    assert!(next.is_file());
    tokio::time::advance(Duration::from_secs(2)).await;
    tokio::task::yield_now().await;
    tokio::time::resume();
    state(app.addr, "Idle").await;
    assert!(!next.exists());
    action(app.addr, "apply", 400).await;
    app.close().await;
}

#[tokio::test]
async fn nightly_no_update_force_and_bad_checksum() {
    const BRANCH: &str = "/repos/Hypfer/valetudo-nightly-builds/branches/master";
    const MANIFEST: &str = "/Hypfer/valetudo-nightly-builds/master/valetudo_release_manifest.json";
    // Releases use build_metadata when present, otherwise the service
    // advertises "unknown". The HTTP header can have a different Git ID.
    let advertised = Arc::new(std::sync::OnceLock::<Value>::new());
    let version = advertised.clone();
    let branch = json!({"commit":{"sha":"branch","commit":{
        "committer":{"date":"2026-01-01T00:00:00Z"},"message":"branch"
    }}});
    let routes = Router::new()
        .route(BRANCH, get(move || async move { axum::Json(branch) }))
        .route(
            MANIFEST,
            get(move || {
                let response = json!({"version":version.get().unwrap(),"changelog":"manifest",
                "sha256sums":{"valetudo-aarch64":HASH}});
                async move { axum::Json(response) }
            }),
        )
        .route(
            "/Hypfer/valetudo-nightly-builds/master/aarch64/valetudo",
            get(|| async { "bad" }),
        );
    let app = TestRuntime::start(
        routes,
        json!({"architecture":"arm64","rss":1,"totalMemory":314572800}),
    )
    .await;
    let version: Value =
        serde_json::from_str(&request(app.addr, "GET", "/api/v2/valetudo/version", &[], 200).await)
            .unwrap();
    let commit = version["commit"].clone();
    assert!(commit.is_string());
    advertised.set(commit.clone()).unwrap();
    request(
        app.addr,
        "PUT",
        PROVIDER,
        br#"{"updateProvider":"github_nightly"}"#,
        200,
    )
    .await;
    action(app.addr, "check", 200).await;
    let current = state(app.addr, "NoUpdateRequired").await;
    assert_eq!(current["changelog"], "manifest");
    request(
        app.addr,
        "PUT",
        UPDATE,
        br#"{"action":"check","force":true}"#,
        200,
    )
    .await;
    let selected = state(app.addr, "ApprovalPending").await;
    assert_eq!(selected["version"], commit);
    action(app.addr, "download", 200).await;
    let err = state(app.addr, "Error").await;
    assert_eq!(err["type"], "invalid_checksum");
    assert!(!Path::new(selected["downloadPath"].as_str().unwrap()).exists());
    assert!(!app.root.path().join("valetudo").exists());
    app.close().await;
}

#[tokio::test]
async fn undocked_and_storage_failure_precede_metadata_requests() {
    let app = TestRuntime::start(Router::new(), json!({"writable":false})).await;
    action(app.addr, "check", 200).await;
    assert_eq!(state(app.addr, "Error").await["type"], "not_writable");
    request(app.addr, "PUT", START, br#"{"action":"start"}"#, 200).await;
    action(app.addr, "check", 200).await;
    assert_eq!(state(app.addr, "Error").await["type"], "not_docked");
    app.close().await;
}

#[tokio::test]
async fn reconfiguration_interrupts_pending_metadata_and_allows_another_check() {
    let entered = Arc::new(tokio::sync::Notify::new());
    let signal = entered.clone();
    let routes = Router::new().route(
        "/repos/Hypfer/Valetudo/releases",
        get(move || {
            let signal = signal.clone();
            async move {
                signal.notify_one();
                std::future::pending::<String>().await
            }
        }),
    );
    let app = TestRuntime::start(routes, json!({})).await;
    action(app.addr, "check", 200).await;
    timeout(WAIT, entered.notified()).await.unwrap();
    action(app.addr, "check", 400).await;
    let current: Value =
        serde_json::from_str(&request(app.addr, "GET", STATE, &[], 200).await).unwrap();
    assert_eq!(current["busy"], true);
    request(
        app.addr,
        "PUT",
        PROVIDER,
        br#"{"updateProvider":"github_nightly"}"#,
        200,
    )
    .await;
    action(app.addr, "check", 200).await;
    assert_eq!(state(app.addr, "Error").await["type"], "download_failed");
    app.close().await;
}

#[tokio::test]
async fn log_level_changes_filter_disk_and_multiline_sse_with_global_quota() {
    const LEVEL: &str = "/api/v2/valetudo/log/level";
    const LOG: &str = "/api/v2/valetudo/log/content";
    let app = TestRuntime::start(Router::new(), json!({})).await;
    let mut reader = open(
        app.addr,
        "GET",
        "/api/v2/valetudo/log/content/sse",
        &[],
        200,
    )
    .await;
    request(app.addr, "PUT", LEVEL, br#"{"level":"warn"}"#, 200).await;
    app.server.streams.log("filtered-out");
    app.server.streams.warn("accepted\nsecond");
    let mut data = String::new();
    timeout(WAIT, async {
        while !data.ends_with("second\n\n") {
            assert!(reader.read_line(&mut data).await.unwrap() > 0);
        }
    })
    .await
    .unwrap();
    assert_eq!(data.matches("event: LogMessage").count(), 2);
    assert!(data.contains("] [WARN] accepted"));
    assert!(!data.contains("filtered-out"));
    let history = request(app.addr, "GET", LOG, &[], 200).await;
    assert!(history.contains("[WARN] accepted\nsecond\n"));
    assert!(!history.contains("filtered-out"));
    for _ in 1..30 {
        request(app.addr, "GET", LOG, &[], 200).await;
    }
    request(app.addr, "GET", LOG, &[], 429).await;
    tokio::time::pause();
    tokio::time::advance(Duration::from_secs(31)).await;
    tokio::time::resume();
    request(app.addr, "GET", LOG, &[], 200).await;
    assert_eq!(
        app.server.services.lock().await.config()["logLevel"],
        "info"
    );
    app.close().await;
}

#[tokio::test]
async fn memory_limit_shuts_down_and_repeated_recovery_is_bounded() {
    for phoenix in [false, true] {
        let app = TestRuntime::start(
            Router::new(),
            json!({"rss":104857601,"totalMemory":314572800,"phoenix":phoenix}),
        )
        .await;
        let err = timeout(WAIT, app.task).await.unwrap().unwrap().unwrap_err();
        let history = fs::read_to_string(app.root.path().join("valetudo.log")).unwrap();
        if phoenix {
            assert!(err.to_string().contains("Crashloop"));
            assert_eq!(history.matches("Operation Phoenix initiated").count(), 3);
            assert!(history.contains("Current generation: 3"));
        } else {
            assert!(err.to_string().contains("RSS"));
            assert!(!history.contains("Operation Phoenix"));
        }
        TcpListener::bind(app.addr).await.unwrap();
        app.provider.abort();
    }
}

#[tokio::test]
async fn partial_download_reports_progress_and_closes_on_reset_and_shutdown() {
    let routes = metadata().route(
        "/binary",
        get(|| async {
            let stream = async_stream::stream! {
                yield Ok::<_,std::io::Error>(bytes::Bytes::from_static(b"a"));
                std::future::pending::<()>().await;
            };
            axum::http::Response::builder()
                .header("content-length", "3")
                .body(axum::body::Body::from_stream(stream))
                .unwrap()
        }),
    );
    let app = TestRuntime::start(routes, small()).await;
    for reset in [true, false] {
        let path = app.download().await;
        timeout(WAIT, async {
            loop {
                let v: Value =
                    serde_json::from_str(&request(app.addr, "GET", STATE, &[], 200).await).unwrap();
                assert_eq!(v["__class"], "ValetudoUpdaterDownloadingState");
                if v["metaData"]["progress"] == 33 {
                    break;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        assert!(path.exists());
        action(app.addr, "apply", 400).await;
        if reset {
            request(
                app.addr,
                "PUT",
                PROVIDER,
                br#"{"updateProvider":"github"}"#,
                200,
            )
            .await;
            state(app.addr, "Idle").await;
        } else {
            app.close().await;
            assert!(!path.exists());
            return;
        }
        timeout(WAIT, async {
            while path.exists() {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
    }
}

#[tokio::test]
async fn bad_metadata_and_redirect_do_not_create_payloads() {
    let routes = Router::new().route(
        "/repos/Hypfer/Valetudo/releases",
        get(|| async { "not json" }),
    );
    let app = TestRuntime::start(routes, small()).await;
    action(app.addr, "check", 200).await;
    let error = state(app.addr, "Error").await;
    assert_eq!(error["type"], "download_failed");
    assert_eq!(error["message"], "Error while fetching releases");
    app.close().await;
    let routes = metadata()
        .route(
            "/binary",
            get(|| async { axum::response::Redirect::temporary("/other") }),
        )
        .route("/other", get(|| async { "abc" }));
    let app = TestRuntime::start(routes, small()).await;
    let path = app.download().await;
    assert_eq!(state(app.addr, "Error").await["type"], "download_failed");
    assert!(!path.exists());
    app.close().await;
}

#[tokio::test]
async fn disabled_and_nonembedded_checks_do_not_fetch_releases() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("mock.json");
    for enabled in [false, true] {
        let mut cfg = settings("MockValetudoRobot", json!({}));
        cfg["updater"] = json!({"enabled":enabled,"updateProvider":{"type":"github","implementationSpecificConfig":{}}});
        fs::write(&path, cfg.to_string()).unwrap();
        let app = Application::bind(&path, Some(0)).await.unwrap();
        let addr = app.listener.local_addr().unwrap();
        let (stop, rx) = oneshot::channel();
        let task =
            tokio::spawn(app.serve(dir.path().join("assets"), async move { rx.await.unwrap() }));
        if enabled {
            action(addr, "check", 200).await;
            assert_eq!(state(addr, "Error").await["type"], "not_embedded");
        } else {
            action(addr, "check", 400).await;
            state(addr, "Disabled").await;
        }
        stop.send(()).unwrap();
        task.await.unwrap().unwrap();
    }
}

#[tokio::test]
async fn system_information_uses_fixture_limits_without_exposing_environment() {
    let app = TestRuntime::start(Router::new(), small()).await;
    let host: Value =
        serde_json::from_str(&request(app.addr, "GET", "/api/v2/system/host/info", &[], 200).await)
            .unwrap();
    assert_eq!(host["arch"], "arm");
    assert_eq!(host["mem"]["total"], 268435456);
    assert_eq!(host["mem"]["valetudo_current"], 10485760);
    assert_eq!(host["mem"]["valetudo_max"], 10485760);
    assert!(host["load"]["15"].is_number());
    let runtime: Value = serde_json::from_str(
        &request(app.addr, "GET", "/api/v2/system/runtime/info", &[], 200).await,
    )
    .unwrap();
    assert_eq!(
        runtime["phoenix"],
        json!({"canReincarnate":false,"generation":0})
    );
    assert_eq!(runtime["env"], json!({}));
    app.close().await;
}

#[tokio::test]
async fn blocked_update_peers_and_invalid_process_controls_are_rejected() {
    for input in [
        json!({"updatePeer":"192.0.2.1:443"}),
        json!({"updatePeer":"127.0.0.1:0"}),
        json!({"priority":20}),
        json!({"oomScoreAdj":1001}),
    ] {
        let fixture: host::Fixture = serde_json::from_value(input).unwrap();
        assert!(fixture.validate().is_err());
    }
}

#[tokio::test]
async fn shutdown_cleans_verified_file_even_if_a_client_still_holds_server() {
    let app = TestRuntime::start(release_server(), small()).await;
    let path = app.download().await;
    state(app.addr, "ApplyPending").await;
    let server = app.server.clone();
    let _sandbox = app.root.clone();
    app.close().await;
    assert!(!path.exists());
    let result = server.request("GET", STATE, &Value::Null).await.unwrap();
    assert_eq!(result.1["__class"], "ValetudoUpdaterDisabledState");
}

#[cfg(unix)]
#[tokio::test]
async fn pinned_update_checks_downloads_and_atomically_installs_then_exits() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let target = root.join("valetudo");
    let source = root.join("candidate");
    let policy = root.join("release.json");
    let config = root.join("config.json");
    // Non-runnable ELF header samples. Neither file is executed.
    let sample = |version: &str| {
        let mut bytes = b"\x7fELF\x02\x01".to_vec();
        bytes.extend([0; 10]);
        bytes.extend([3, 0, 183, 0]);
        bytes.extend(format!("Valetudo-Rust-Release:{version}\0").bytes());
        bytes
    };
    let original = sample(env!("CARGO_PKG_VERSION"));
    let candidate = sample("next");
    fs::write(&target, &original).unwrap();
    fs::set_permissions(&target, fs::Permissions::from_mode(0o755)).unwrap();
    fs::write(&source, &candidate).unwrap();
    fs::write(&policy,json!({"target":target,"source":source,"version":"next","sha256":"a80a9d211f3deb07becfd2f7ae609b5649b920e2c6a214b4e2cb9e90b58e6ff1"}).to_string()).unwrap();
    fs::set_permissions(&policy, fs::Permissions::from_mode(0o600)).unwrap();
    fs::write(&config,json!({"embedded":true,"robot":{"implementation":"MockValetudoRobot"},"networkAdvertisement":{"enabled":false}}).to_string()).unwrap();
    let mut sandbox = Sandbox::new(&config).unwrap();
    sandbox.install = Some(crate::update::Install::load(&policy, &target).unwrap());
    let app = Application::bind_services(
        sandbox.services().unwrap(),
        Some(0),
        Some(host::Fixture::default()),
        Arc::new(sandbox),
        Cycle::default(),
    )
    .await
    .unwrap();
    let addr = app.listener.local_addr().unwrap();
    let task = tokio::spawn(app.serve(root.join("assets"), std::future::pending()));
    action(addr, "check", 200).await;
    let pending = state(addr, "ApprovalPending").await;
    assert_eq!(pending["downloadUrl"], "valetudo://pinned");
    action(addr, "download", 200).await;
    state(addr, "ApplyPending").await;
    assert_eq!(fs::read(&target).unwrap(), original);
    action(addr, "apply", 200).await;
    timeout(WAIT, task).await.unwrap().unwrap().unwrap();
    assert_eq!(fs::read(&target).unwrap(), candidate);
    assert_eq!(fs::read(root.join("valetudo.previous")).unwrap(), original);
    assert_eq!(
        fs::metadata(&target).unwrap().permissions().mode() & 0o777,
        0o755
    );
}

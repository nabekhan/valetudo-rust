//! One standalone Valetudo instance. Listeners default to loopback.
#![forbid(unsafe_code)]
#[cfg(not(any(
    feature = "roborock",
    feature = "dreame",
    feature = "viomi",
    feature = "midea"
)))]
compile_error!("Select a vendor feature or use the default universal build");
mod browser;
mod device;
mod discovery;
mod duststreamer;
mod host;
mod http;
mod lifecycle;
mod runtime;
mod selection;
mod stream;
mod update;

use lifecycle::Sandbox;
#[cfg(feature = "simulator")]
use runtime::Simulation;
use runtime::{Backend, Server};
use serde_json::Value;
use std::{
    env, fs,
    net::SocketAddr,
    path::{Path, PathBuf},
    sync::{Arc, atomic::AtomicUsize},
    time::Duration,
};
use tokio::{
    net::TcpListener,
    sync::{Mutex, watch},
    task::JoinSet,
};
use valetudo_drivers::live;
use valetudo_services::{
    Services,
    phoenix::{Cycle, Rebirth},
};

type Error = Box<dyn std::error::Error + Send + Sync>;
type Shared = Arc<Server>;
#[cfg(feature = "simulator")]
const DEFAULTS: &str = include_str!("../../../backend/lib/res/default_config.json");
const ROBOT: &str = "/api/v2/robot";

// Bind only an assigned private IPv4 address. The callback sockets stay local.
fn device_lan(addresses: impl Iterator<Item = std::net::IpAddr>) -> Option<std::net::Ipv4Addr> {
    addresses
        .filter_map(|address| match address {
            std::net::IpAddr::V4(ip) if ip.is_private() => Some(ip),
            _ => None,
        })
        .min()
}

struct Application {
    sandbox: Arc<Sandbox>,
    cycle: Cycle,
    warnings: Vec<&'static str>,
    server: Shared,
    fixture: Option<host::Fixture>,
    closing: watch::Sender<()>,
    session: Option<live::Session>,
    listener: TcpListener,
    uploads: Option<TcpListener>,
    lan: Option<TcpListener>,
}

impl Application {
    async fn bind(path: &Path, port: Option<u16>) -> Result<Self, Error> {
        Self::bind_services(
            Services::open_standalone(path)?,
            port,
            None,
            Arc::new(Sandbox::new(path)?),
            Cycle::default(),
        )
        .await
    }

    async fn bind_fixture(
        path: &Path,
        port: Option<u16>,
        fixture: host::Fixture,
    ) -> Result<Self, Error> {
        Self::bind_embedded(path, port, fixture, None).await
    }

    async fn bind_embedded(
        path: &Path,
        port: Option<u16>,
        fixture: host::Fixture,
        device: Option<device::Device>,
    ) -> Result<Self, Error> {
        fixture.validate()?;
        let mut sandbox = Sandbox::new(path)?;
        sandbox.device = device.map(Arc::new);
        let services = sandbox.services()?;
        let mut cycle = Cycle::default();
        let mut invalid_cycle = false;
        if fixture.phoenix
            && let Ok(payload) = env::var("VALETUDO_PHOENIX_CYCLE_DATA")
            && !payload.is_empty()
        {
            match Cycle::resume(&payload) {
                Ok(previous) => cycle = previous,
                Err(_) => invalid_cycle = true,
            }
        }
        let mut app =
            Self::bind_services(services, port, Some(fixture), Arc::new(sandbox), cycle).await?;
        if invalid_cycle {
            app.warnings.push("Failed to parse phoenix cycle data.");
        }
        Ok(app)
    }

    async fn bind_services(
        mut services: Services,
        port: Option<u16>,
        fixture: Option<host::Fixture>,
        sandbox: Arc<Sandbox>,
        cycle: Cycle,
    ) -> Result<Self, Error> {
        let configured = services.config()["webserver"]["port"]
            .as_u64()
            .and_then(|n| u16::try_from(n).ok())
            .ok_or("Invalid webserver.port")?;
        let firmware = fixture.is_none() && sandbox.on_firmware();
        let allow_remote_mqtt = fixture.is_none()
            && match env::var("VALETUDO_ALLOW_REMOTE_MQTT") {
                Ok(value) => value == "1",
                Err(env::VarError::NotPresent) => firmware,
                Err(err) => return Err(err.into()),
            };
        if !valetudo_mqtt::broker_allowed(&services.config()["mqtt"], allow_remote_mqtt) {
            return Err("MQTT requires a loopback broker and explicit TLS trust settings unless remote access is configured".into());
        }
        let logger = services.logger();
        logger.attach(sandbox.log.try_clone()?);
        let initialization_failed = || {
            // Transport errors can contain submitted values. Keep the persisted
            // diagnostic independent of the failed configuration.
            for line in logger.record(
                "error",
                "Error while initializing robot implementation. Shutting down",
            ) {
                eprintln!("{line}");
            }
        };
        let selection = selection::Selection::parse(
            &services,
            sandbox.transport_file.as_deref(),
            sandbox
                .device
                .as_deref()
                .and_then(device::Device::firmware_root),
        )
        .inspect_err(|_| initialization_failed())?;
        let listener = TcpListener::bind(("127.0.0.1", port.unwrap_or(configured))).await?;
        // Keep vendor callbacks and firmware uploads on their own loopback sockets.
        let address = match env::var_os("VALETUDO_BIND_ADDRESS") {
            Some(value) if value == "off" => None,
            None if firmware => device_lan(if_addrs::get_if_addrs()?.into_iter().map(|i| i.ip()))
                .map(|ip| ip.to_string().into()),
            value => value,
        };
        let lan = match (fixture, address) {
            (None, Some(address)) => {
                let address = address
                    .to_str()
                    .ok_or("Invalid VALETUDO_BIND_ADDRESS")?
                    .parse::<std::net::IpAddr>()?;
                if address.is_unspecified() || address.is_multicast() || address.is_loopback() {
                    return Err("Choose one interface address for VALETUDO_BIND_ADDRESS".into());
                }
                let bound = listener.local_addr()?.port();
                let lan = TcpListener::bind((address, bound)).await?;
                services.set_bound_port(bound);
                Some(lan)
            }
            _ => None,
        };
        if sandbox.device.is_some() {
            services.set_bound_port(listener.local_addr()?.port());
        }
        if let Some(options) = fixture {
            services.fixture_resources(options.total_memory, options.rss, options.arch());
            services.set_bound_port(listener.local_addr()?.port());
            if let Some(mac) = options.interface_mac {
                let address = mac.map(|octet| format!("{octet:02x}")).join(":");
                services.set_discovery_macs(&[address]);
            }
        }
        let signals = Arc::new(host::Signals::default());
        let changes = signals.clone();
        services.on_change(move |change| changes.wake(change));
        let mut warnings = vec![];
        if sandbox.rejected_index {
            services.stop_updater();
        }
        let block_external = services.config()["webserver"]["blockExternalAccess"] == true;
        let (backend, session, uploads, services) = if let Some(selection) = selection {
            let mut config = live::Config::select(
                &services.profile().implementation,
                sandbox.device.is_some(),
                &Default::default(),
            )
            .inspect_err(|_| initialization_failed())?;
            if let Some(device) = &sandbox.device {
                config.firmware(|path| device.read(path));
            }
            if let Some(fixture) = fixture {
                config.low_memory = fixture.total_memory.is_some_and(|n| n < 300 * 1024 * 1024);
                warnings = sandbox.restore(&cycle, fixture, &mut services, |map| {
                    config.restore_map(map)
                });
            }
            if fixture.is_none() && sandbox.device.is_some() {
                config.low_memory = cfg!(feature = "low-memory")
                    || services.diagnostics().memory().1 < 300 * 1024 * 1024;
            }
            if sandbox.supervised() {
                warnings = sandbox.restore(
                    &cycle,
                    host::Fixture {
                        phoenix: true,
                        ..Default::default()
                    },
                    &mut services,
                    |map| config.restore_map(map),
                );
            }
            let services = Arc::new(Mutex::new(services));
            let (driver, listener) = selection
                .bind(config, sandbox.device.clone(), services.clone())
                .await
                .inspect_err(|_| initialization_failed())?;
            (
                Backend::Live(driver.robot.0.clone()),
                Some(driver),
                listener,
                services,
            )
        } else {
            #[cfg(not(feature = "simulator"))]
            return Err("This build requires a vendor configuration".into());
            #[cfg(feature = "simulator")]
            {
                let mut sim = Simulation::new();
                sim.robot
                    .0
                    .set_embedded(services.config()["embedded"] == true);
                if let Some(fixture) = fixture {
                    warnings = sandbox.restore(&cycle, fixture, &mut services, |map| {
                        sim.robot.0.restore_map(map)
                    });
                }
                (
                    Backend::Simulator(Box::new(Mutex::new(sim))),
                    None,
                    None,
                    Arc::new(Mutex::new(services)),
                )
            }
        };
        if sandbox.rejected_index {
            warnings.push("Native update index rejected. Installation disabled.");
        }
        let (closing, closed) = watch::channel(());
        let server = Arc::new(Server {
            closed,
            signals,
            limits: http::Limits::default(),
            block_external,
            services,
            backend,
            device: sandbox.device.clone(),
            allow_remote_mqtt,
            mqtt_status: Mutex::new(valetudo_mqtt::Controller::default().status()),
            requests: AtomicUsize::new(0),
            streams: stream::Streams::with_logger(logger),
        });
        Ok(Self {
            server,
            sandbox,
            cycle,
            warnings,
            fixture,
            closing,
            session,
            listener,
            uploads,
            lan,
        })
    }

    async fn generation(
        mut self,
        assets: PathBuf,
        stop: impl Future<Output = ()>,
    ) -> Result<Option<Cycle>, Error> {
        let server = self.server.clone();
        let (model, logger, system_id) = {
            let services = server.services.lock().await;
            (
                services.profile().implementation.as_str(),
                services.logger(),
                services.system_id().to_owned(),
            )
        };
        let label = if self.session.is_some() {
            model
        } else {
            "simulator"
        };
        eprintln!(
            "Valetudo {label} running at http://{}",
            self.listener.local_addr()?
        );
        if let Some(session) = &self.session {
            eprintln!("Firmware listeners {:?}", session.endpoints);
        }
        if !assets.join("index.html").is_file() {
            eprintln!(
                "Browser bundle absent. Run sh rust/browser/build.sh or set VALETUDO_ASSETS."
            );
        }
        let version = server
            .request("GET", "/api/v2/valetudo/version", &Value::Null)
            .await
            .ok_or("Missing version")?
            .1;
        let release = version["release"].as_str().unwrap_or("unknown");
        server.streams.log(&format!("Starting Valetudo {release}"));
        server.streams.log(&format!(
            "Commit ID: {}",
            version["commit"].as_str().unwrap_or("unknown")
        ));
        server.streams.log(&format!("Robot: {model}"));
        server.streams.log(&format!(
            "Arch: {}",
            self.fixture.map_or(std::env::consts::ARCH, |f| f.arch())
        ));
        server
            .streams
            .log(&format!("Autogenerated System ID: {system_id}"));
        if let Some(fixture) = self.fixture {
            self.resource_settings(fixture);
            if self.cycle.generation() > 0 {
                server
                    .streams
                    .log(&format!("Current generation: {}", self.cycle.generation()));
            }
        }
        for warning in &self.warnings {
            server.streams.warn(warning);
        }
        server.streams.log(&format!("HTTP {label} ready"));
        let routes = self
            .session
            .as_mut()
            .map(|s| std::mem::take(&mut s.routes))
            .unwrap_or_default();
        let public = self.lan.map(|listener| {
            (
                listener,
                http::router(server.clone(), assets.clone(), Default::default()),
            )
        });
        let router = http::router(server.clone(), assets, routes);
        let closed = server.closed.clone();
        let mut tasks = JoinSet::<Result<(), Error>>::new();
        if let (Some(listener), Some(router)) = (
            self.uploads,
            self.session.as_mut().and_then(|s| s.uploads.take()),
        ) {
            eprintln!("FDS uploads at http://{}", listener.local_addr()?);
            tasks.spawn(serve_http(listener, router, closed.clone()));
        }
        let ready_addr = self.listener.local_addr()?;
        tasks.spawn(serve_http(self.listener, router, closed.clone()));
        if let Some((listener, ui)) = public {
            let addr = listener.local_addr()?;
            server
                .streams
                .log(&format!("HTTP interface listening at {addr}"));
            if let std::net::IpAddr::V4(interface) = addr.ip() {
                tasks.spawn(server.clone().run_multicast(interface));
            }
            tasks.spawn(serve_http(listener, ui, closed.clone()));
        }
        if let Some(fixture) = self.fixture {
            tasks.spawn(
                server
                    .clone()
                    .run_discovery(fixture, || vec![std::net::Ipv4Addr::LOCALHOST.into()]),
            );
            if let Some(peer) = fixture.gateway_peer {
                tasks.spawn(host::stabilize(peer, closed.clone()));
            }
        }
        let source = if self.fixture.is_none() && self.sandbox.device.is_some() {
            if env::var("VALETUDO_GATEWAY_PING").as_deref() == Ok("1") {
                tasks.spawn(host::probe_gateway(closed.clone()));
            }
            match env::var("VALETUDO_NTP_MODE").as_deref() {
                Ok("system") => host::TimeSource::System,
                Ok("network") => host::TimeSource::Network,
                Err(env::VarError::NotPresent) if self.sandbox.on_firmware() => {
                    host::TimeSource::Network
                }
                Ok("off") | Err(env::VarError::NotPresent) => host::TimeSource::Fixture(None),
                _ => return Err("Invalid VALETUDO_NTP_MODE".into()),
            }
        } else {
            host::TimeSource::Fixture(self.fixture.and_then(|f| f.ntp_peer))
        };
        tasks.spawn(server.clone().run_ntp(source));
        tasks.spawn(server.clone().run_clock(closed.clone()));
        tasks.spawn(server.clone().run_mqtt(closed));
        if let Some(socket) = env::var_os("VALETUDO_READY_SOCKET") {
            tokio::time::timeout(Duration::from_secs(15), notify_ready(ready_addr, socket))
                .await??;
        }
        let phoenix = self.fixture.is_some_and(|f| f.phoenix);
        let result = tokio::select! {
            () = stop => Ok(None),
            new = server.run_updates(self.fixture.unwrap_or_default(), &self.sandbox) => {
                if self.sandbox.install.is_some() {
                    if self.sandbox.supervised() {
                        let reason=Rebirth::Updated{previous:release.into(),new};
                        if server.checkpoint(&self.sandbox,&self.cycle,reason).await.is_err(){
                            server.streams.warn("Update installed but checkpoint failed");
                        }
                    }
                    server.streams.log("Updater: Installed native update. Exiting for supervisor restart");
                    Ok(None)
                } else if phoenix {
                    let reason = Rebirth::Updated { previous: release.into(), new };
                    server.checkpoint(&self.sandbox, &self.cycle, reason).await.map(Some)
                } else {
                    server.streams.log("Updater: Cold restart of embedded fixture");
                    Ok(Some(Cycle::default()))
                }
            },
            description = server.memory_guard(self.fixture.is_some() || self.sandbox.supervised()) => {
                if self.sandbox.supervised(){
                    let reason=Rebirth::Memory{description};
                    server.checkpoint(&self.sandbox,&self.cycle,reason).await.map(|_|None)
                }else if phoenix {
                    let reason = Rebirth::Memory { description };
                    server.checkpoint(&self.sandbox, &self.cycle, reason).await.map(Some)
                } else {
                    Err(description.into())
                }
            },
            task = tasks.join_next() => match task {
                Some(Ok(Err(error))) => Err(error),
                Some(Err(error)) => Err(error.into()),
                _ => Err("Runtime task exited unexpectedly".into()),
            },
            result = server.consume_updates(self.session.as_mut()) => result.map(|()|None),
        };
        // Interrupt firmware calls before waiting for in-flight HTTP and MQTT work.
        server.streams.log("Valetudo shutdown in progress...");
        self.closing.send_replace(());
        server.streams.close();
        let finished = tokio::time::timeout(Duration::from_secs(5), async {
            let driver = match self.session {
                Some(driver) => driver.shutdown().await,
                None => Ok(()),
            };
            let mut outcome = result;
            while let Some(task) = tasks.join_next().await {
                if let Err(e) = task.map_err(Error::from).and_then(|v| v)
                    && outcome.is_ok()
                {
                    outcome = Err(e);
                }
            }
            server.services.lock().await.stop_updater();
            driver?;
            outcome
        })
        .await;
        if let Some(device) = &server.device {
            device.finish_camera().await?;
        }
        match &finished {
            Ok(Ok(_)) => server.streams.log("Valetudo shutdown done"),
            Ok(Err(_)) => server
                .streams
                .record("error", "Valetudo stopped with an error"),
            Err(_) => server
                .streams
                .warn("Failed to shutdown valetudo in a timely manner. Using (the) force"),
        }
        logger.close();
        finished?
    }
}

async fn notify_ready(addr: SocketAddr, socket: std::ffi::OsString) -> Result<(), Error> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let mut client = tokio::net::TcpStream::connect(addr).await?;
    client
        .write_all(b"GET /api/v2/robot HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")
        .await?;
    let mut status = [0; 12];
    client.read_exact(&mut status).await?;
    if !matches!(&status, b"HTTP/1.1 200" | b"HTTP/1.1 401") {
        return Err("Service readiness probe failed".into());
    }
    tokio::net::UnixDatagram::unbound()?
        .send_to(b"ready", socket)
        .await?;
    Ok(())
}

// Own the connection tasks. Dropping an outer axum::serve future alone
// leaves in-flight handlers running, possibly across a fixture restart.
async fn serve_http(
    mut listener: TcpListener,
    router: axum::Router,
    mut closed: watch::Receiver<()>,
) -> Result<(), Error> {
    use axum::{extract::ConnectInfo, serve::Listener};
    use hyper::{
        server::conn::http1,
        service::{Service, service_fn},
    };
    use hyper_util::{
        rt::{TokioIo, TokioTimer},
        service::TowerToHyperService,
    };

    let mut connections = JoinSet::new();
    let service = TowerToHyperService::new(router);
    loop {
        tokio::select! {
            biased;
            _ = closed.changed() => break,
            Some(result) = connections.join_next() => result?,
            (stream, peer) = Listener::accept(&mut listener) => {
                let service = service.clone();
                let mut closing = closed.clone();
                connections.spawn(async move {
                    let handler = service_fn(move |mut req| {
                        req.extensions_mut().insert(ConnectInfo::<SocketAddr>(peer));
                        service.call(req)
                    });
                    let connection = http1::Builder::new()
                        .timer(TokioTimer::new())
                        .header_read_timeout(Duration::from_secs(60))
                        .serve_connection(TokioIo::new(stream), handler);
                    tokio::pin!(connection);
                    tokio::select! {
                        _ = &mut connection => {},
                        _ = closing.changed() => {
                            // Let ready responses drain, but a partial upload or
                            // unread SSE response must not exhaust the host's
                            // five-second shutdown budget.
                            connection.as_mut().graceful_shutdown();
                            let _ = tokio::time::timeout(Duration::from_secs(1), connection).await;
                        }
                    }
                });
            }
        }
    }
    drop(listener);
    while let Some(result) = connections.join_next().await {
        result?;
    }
    Ok(())
}

#[cfg(feature = "simulator")]
fn mock_config(path: &Path, port: u16) -> Result<(), Error> {
    let mut config: Value = serde_json::from_str(DEFAULTS)?;
    config["embedded"] = false.into();
    config["robot"]["implementation"] = "MockValetudoRobot".into();
    config["webserver"]["port"] = port.into();
    for key in ["ntpClient", "networkAdvertisement", "updater", "mqtt"] {
        config[key]["enabled"] = false.into();
    }
    fs::write(path, serde_json::to_vec_pretty(&config)?)?;
    Ok(())
}

async fn shutdown() {
    #[cfg(unix)]
    if let Ok(mut term) = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
    {
        tokio::select! { _=tokio::signal::ctrl_c()=>{},_=term.recv()=>{} }
        return;
    }
    let _ = tokio::signal::ctrl_c().await;
}

fn main() -> Result<(), Error> {
    lifecycle::process_settings()?;
    let mut runtime = tokio::runtime::Builder::new_multi_thread();
    if cfg!(feature = "low-memory") {
        runtime.worker_threads(1).max_blocking_threads(8);
    }
    runtime.enable_all().build()?.block_on(run())
}

async fn run() -> Result<(), Error> {
    let port = env::var("PORT")
        .ok()
        .map(|s| s.parse::<u16>())
        .transpose()?;
    let mut temp = tempfile::Builder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        temp.permissions(fs::Permissions::from_mode(0o700));
    }
    let tmp = temp.tempdir()?;
    let assets = browser::root(tmp.path())?;
    let config = if let Some(file) = env::var_os("VALETUDO_CONFIG_PATH") {
        PathBuf::from(file)
    } else {
        #[cfg(not(feature = "simulator"))]
        return Err("Set VALETUDO_CONFIG_PATH to a supported vendor configuration".into());
        #[cfg(feature = "simulator")]
        {
            let path = tmp.path().join("config.json");
            mock_config(&path, port.unwrap_or(8080))?;
            path
        }
    };
    browser::separate_settings(&assets, &config)?;
    let transport_file = env::var_os("VALETUDO_TRANSPORT_PATH").map(PathBuf::from);
    if let Some(path) = &transport_file {
        if env::var_os("VALETUDO_DEVICE_PATH").is_none()
            || env::var_os("VALETUDO_SERVICE_FIXTURE").is_some()
        {
            return Err("Private transport settings require device mode".into());
        }
        browser::separate_settings(&assets, path)?;
    }
    let application = match env::var("VALETUDO_SERVICE_FIXTURE") {
        Ok(input) => {
            let mut input: Value = serde_json::from_str(&input)?;
            let device = input.as_object_mut().and_then(|o| o.remove("device"));
            let fixture = serde_json::from_value(input)?;
            match device {
                Some(data) => {
                    Application::bind_embedded(
                        &config,
                        port,
                        fixture,
                        Some(device::Device::parse_fixture(data)?),
                    )
                    .await?
                }
                None => Application::bind_fixture(&config, port, fixture).await?,
            }
        }
        Err(env::VarError::NotPresent) => {
            if let Some(file) = env::var_os("VALETUDO_DEVICE_PATH") {
                if env::var_os("VALETUDO_CONFIG_PATH").is_none() {
                    return Err(
                        "VALETUDO_DEVICE_PATH requires a persistent VALETUDO_CONFIG_PATH".into(),
                    );
                }
                let file = PathBuf::from(file);
                browser::separate_settings(&assets, &file)?;
                let mut sandbox = Sandbox::production(&config)?;
                sandbox.transport_file = transport_file;
                let device = device::Device::from_file(&file)?;
                browser::prepare_settings(&assets, &config)?;
                let services = Services::open_device(&config, device.info())?;
                sandbox.device = Some(Arc::new(device));
                let cycle = if let Some(dir) = env::var_os("VALETUDO_RECOVERY_DIR") {
                    let dir = PathBuf::from(dir);
                    browser::separate_settings(&assets, &dir)?;
                    sandbox.resume(&dir)?
                } else {
                    Cycle::default()
                };
                Application::bind_services(services, port, None, Arc::new(sandbox), cycle).await?
            } else {
                Application::bind(&config, port).await?
            }
        }
        Err(error) => return Err(error.into()),
    };
    application.serve(assets, shutdown()).await
}

#[cfg(all(test, feature = "universal"))]
mod tests;

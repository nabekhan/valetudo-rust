//! Application boundary for a single physical-model session.
//!
//! The transport runs on its own thread so synchronous [Robot] calls never
//! block the session that must answer them. Async callers use
//! [LiveRobot::request_async]. Keep [Session] alive until shutdown.
mod camera;
mod device;
mod updates;

#[cfg(feature = "dreame")]
use crate::dreame;
#[cfg(feature = "midea")]
use crate::midea;
#[cfg(any(feature = "roborock", feature = "dreame", feature = "viomi"))]
use crate::miio;
#[cfg(feature = "midea")]
use crate::msmart;
#[cfg(feature = "roborock")]
use crate::roborock;
#[cfg(feature = "viomi")]
use crate::viomi;

use axum::Router;
use device::Device;
use serde_json::{Value, json};
use std::{
    net::SocketAddr,
    sync::{Arc, mpsc as sync},
    thread,
};
use tokio::sync::{broadcast, mpsc, oneshot, watch};
pub use updates::Update;
use valetudo_robot::{
    Robot, ValetudoRobot,
    registry::{self, DeviceInfo, ModelProfile},
};

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{0}")]
    Selection(String),
    #[error("Transport does not match {0}")]
    Transport(String),
    #[error("Robot session closed")]
    Closed,
    #[error("Robot command queue full")]
    Busy,
    #[error("Robot worker terminated unexpectedly")]
    Worker,
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[cfg(feature = "roborock")]
    #[error(transparent)]
    Roborock(#[from] roborock::Error),
    #[cfg(feature = "dreame")]
    #[error(transparent)]
    Dreame(#[from] dreame::Error),
    #[cfg(feature = "viomi")]
    #[error(transparent)]
    Viomi(#[from] viomi::Error),
    #[cfg(feature = "midea")]
    #[error(transparent)]
    Midea(#[from] midea::Error),
    #[cfg(any(feature = "roborock", feature = "dreame", feature = "viomi"))]
    #[error(transparent)]
    Miio(#[from] miio::Error),
    #[cfg(feature = "midea")]
    #[error(transparent)]
    MSmart(#[from] msmart::Error),
}
type Result<T> = std::result::Result<T, Error>;

#[cfg(any(feature = "roborock", feature = "dreame", feature = "viomi"))]
fn miio_name(e: &miio::Error) -> &'static str {
    match e {
        miio::Error::Firmware { .. } => "MiioErrorResponseRobotFirmwareError",
        miio::Error::Timeout(_) | miio::Error::Surrender(_) => "MiioTimeoutError",
        miio::Error::Disconnected(_) => "MiioDummycloudNotConnectedError",
        _ => "Error",
    }
}

impl Error {
    // RobotRouter sends err.toString(), whereas CapabilityRouter sends err.message.
    fn state_message(self) -> String {
        let name = match &self {
            #[cfg(feature = "roborock")]
            Self::Roborock(roborock::Error::Transport(e)) => miio_name(e),
            #[cfg(feature = "dreame")]
            Self::Dreame(dreame::Error::Transport(e)) => miio_name(e),
            #[cfg(feature = "viomi")]
            Self::Viomi(viomi::Error::Transport(e)) => miio_name(e),
            #[cfg(feature = "midea")]
            Self::Midea(midea::Error::Transport(msmart::Error::Timeout { .. })) => {
                "MSmartTimeoutError"
            }
            _ => "Error",
        };
        let message = self.to_string();
        if message.is_empty() {
            name.to_owned()
        } else {
            format!("{name}: {message}")
        }
    }
}

/// Explicit session inputs. No default keys or implicit fallback to another vendor.
pub enum Transport {
    #[cfg(any(feature = "roborock", feature = "dreame", feature = "viomi"))]
    Miio(miio::Config),
    #[cfg(feature = "midea")]
    MSmart(msmart::Config),
}

#[derive(Debug, Clone, Copy)]
pub enum Endpoints {
    #[cfg(any(feature = "roborock", feature = "dreame", feature = "viomi"))]
    Miio {
        local: SocketAddr,
        cloud: SocketAddr,
    },
    #[cfg(feature = "midea")]
    MSmart { mqtt: SocketAddr, https: SocketAddr },
}

/// Select from a supplied device snapshot before opening sockets.
pub struct Config {
    profile: &'static ModelProfile,
    embedded: bool,
    properties: Value,
    pub low_memory: bool,
    recovered_map: Option<Value>,
}
impl Config {
    /// The simulator remains available independently through Robot::default.
    pub fn select(implementation: &str, embedded: bool, info: &DeviceInfo) -> Result<Self> {
        let profile =
            registry::resolve(implementation, embedded, info).map_err(Error::Selection)?;
        if profile.family() == registry::Family::Mock {
            return Err(Error::Selection("Simulator has no firmware session".into()));
        }
        Ok(Self {
            profile,
            embedded,
            properties: profile.properties(embedded, |_| None),
            low_memory: false,
            recovered_map: None,
        })
    }
    pub fn profile(&self) -> &'static ModelProfile {
        self.profile
    }
    /// Restore normalized geometry before publishing the first snapshot.
    /// A Phoenix restart creates a new map nonce and clears firmware caches.
    pub fn restore_map(&mut self, mut map: Value) -> bool {
        if map["__class"] != "ValetudoMap"
            || map["metaData"]["version"] != 2
            || !map["layers"].is_array()
            || !map["entities"].is_array()
            || !map["size"]["x"].is_number()
            || !map["size"]["y"].is_number()
            || !map["pixelSize"].is_number()
        {
            return false;
        }
        map["metaData"]["nonce"] = json!(uuid::Uuid::new_v4().to_string());
        self.recovered_map = Some(map);
        true
    }

    /// Supply firmware metadata from the host snapshot. No reader is retained.
    pub fn firmware(&mut self, read: impl FnMut(&str) -> Option<String>) {
        self.properties = self.profile.properties(self.embedded, read);
    }
}

/// Borrowed only on the owner thread, for host providers and media callbacks.
pub enum Driver<'a> {
    #[cfg(feature = "roborock")]
    Roborock(&'a mut roborock::Roborock),
    #[cfg(feature = "dreame")]
    Dreame(&'a mut dreame::Dreame),
    #[cfg(feature = "viomi")]
    Viomi(&'a mut viomi::Viomi),
    #[cfg(feature = "midea")]
    Midea(&'a mut midea::Midea),
}

/// Consistent cached state for SSE and MQTT publishers. Clones share the
/// map across attribute updates and are safe to retain across awaits.
#[derive(Clone, Debug)]
pub struct Snapshot {
    pub attributes: Arc<Value>,
    pub map: Arc<Value>,
    pub revision: u64,
}
impl Snapshot {
    #[must_use]
    pub fn state(&self) -> Value {
        valetudo_robot::robot_state(self.attributes.as_ref().clone(), self.map.as_ref().clone())
    }
}

struct Metadata {
    profile: &'static ModelProfile,
    properties: Value,
    capabilities: Vec<&'static str>,
    embedded: bool,
    #[cfg(any(feature = "roborock", feature = "dreame", feature = "viomi"))]
    miio: Option<miio::Client>,
    camera: Option<mpsc::Sender<camera::Request>>,
}

/// Cloneable command handle. Cached reads never acquire a firmware lock.
#[derive(Clone)]
pub struct LiveRobot {
    metadata: Arc<Metadata>,
    snapshot: watch::Receiver<Snapshot>,
    commands: mpsc::Sender<Command>,
}

type Completion = sync::SyncSender<Result<Value>>;
// Return the completion separately so observers see cached changes before
// a host callback's result is delivered, just like a capability response.
type HostCall = Box<dyn FnOnce(Driver<'_>) -> Box<dyn FnOnce()> + Send>;

enum Command {
    Poll(Completion),
    Execute {
        capability: String,
        operation: String,
        args: Value,
        reply: Completion,
    },
    #[cfg(any(feature = "roborock", feature = "dreame", feature = "viomi"))]
    Upload(miio::Upload, oneshot::Sender<Result<bool>>),
    Host(HostCall),
}

impl LiveRobot {
    /// Return the latest complete state without polling or copying map layers.
    #[must_use]
    pub fn snapshot(&self) -> Snapshot {
        self.snapshot.borrow().clone()
    }

    /// Wait for a new state publication on this handle. Rapid changes can
    /// coalesce. Use a separate clone if also calling Robot::request or revision.
    pub async fn changed(&mut self) -> Result<Snapshot> {
        self.snapshot.changed().await.map_err(|_| Error::Closed)?;
        Ok(self.snapshot.borrow_and_update().clone())
    }

    /// Respond to an unhandled MiIO request received through Update::Miio.
    #[cfg(any(feature = "roborock", feature = "dreame", feature = "viomi"))]
    pub async fn reply(&self, id: Value, result: std::result::Result<Value, Value>) -> Result<()> {
        let client = self
            .metadata
            .miio
            .as_ref()
            .ok_or_else(|| Error::Transport(self.profile().implementation.clone()))?;
        Ok(client.reply(id, result).await?)
    }

    fn call(&self, build: impl FnOnce(Completion) -> Command) -> Result<Value> {
        let (tx, rx) = sync::sync_channel(1);
        self.commands.try_send(build(tx)).map_err(|e| match e {
            mpsc::error::TrySendError::Closed(_) => Error::Closed,
            mpsc::error::TrySendError::Full(_) => Error::Busy,
        })?;
        rx.recv().map_err(|_| Error::Closed)?
    }
    /// Blocking positional capability call for internal services. The driver
    /// verifies registration and returns the typed vendor error on failure.
    pub fn execute(&self, capability: &str, operation: &str, args: Value) -> Result<Value> {
        if capability == camera::CAPABILITY
            && let Some(tx) = &self.metadata.camera
        {
            return self.camera_command(tx, operation);
        }
        self.call(|reply| Command::Execute {
            capability: capability.into(),
            operation: operation.into(),
            args,
            reply,
        })
    }
    /// Run the same synchronous API v2 router off the caller's async executor.
    pub async fn request_async(
        &self,
        method: &str,
        path: &str,
        body: &Value,
    ) -> Option<(u16, Value)> {
        let mut robot = Robot(self.clone());
        let (method, path, body) = (method.to_owned(), path.to_owned(), body.clone());
        tokio::task::spawn_blocking(move || robot.request(&method, &path, &body))
            .await
            .unwrap_or_else(|_| Some((500, json!(Error::Worker.to_string()))))
    }
    /// Forward a complete FDS upload, including the filename and query.
    #[cfg(any(feature = "roborock", feature = "dreame", feature = "viomi"))]
    pub async fn upload(&self, upload: miio::Upload) -> Result<bool> {
        let (tx, rx) = oneshot::channel();
        self.commands
            .send(Command::Upload(upload, tx))
            .await
            .map_err(|_| Error::Closed)?;
        rx.await.map_err(|_| Error::Closed)?
    }
    /// Run a short synchronous provider callback on the owner. Do not block
    /// or submit another command from inside the callback.
    pub async fn with_driver<T: Send + 'static>(
        &self,
        call: impl FnOnce(Driver<'_>) -> T + Send + 'static,
    ) -> Result<T> {
        let (tx, rx) = oneshot::channel();
        self.commands
            .send(Command::Host(Box::new(move |driver| {
                let result = call(driver);
                Box::new(move || {
                    let _ = tx.send(result);
                })
            })))
            .await
            .map_err(|_| Error::Closed)?;
        rx.await.map_err(|_| Error::Closed)
    }
    pub fn profile(&self) -> &'static ModelProfile {
        self.metadata.profile
    }
}
// Use the same registration and dispatch path for live and offline drivers.
// Viomi can omit curVoice entirely. Keep that distinct from an explicit JSON
// null without changing the scalar API used by direct driver callers.
pub(crate) fn dispatch_capability(
    profile: &'static ModelProfile,
    embedded: bool,
    method: &str,
    capability: &str,
    resource: &str,
    body: &Value,
    mut execute: impl FnMut(&str, Value) -> std::result::Result<Value, String>,
) -> Option<(u16, Value)> {
    profile.capability(embedded, capability)?;
    let mut missing_language = false;
    let (code, mut result) =
        valetudo_robot::dispatch(method, capability, resource, body, |op, args| {
            if op == "getCurrentVoiceLanguage" && profile.family() == registry::Family::Viomi {
                let fields = execute("getVoiceLanguageFields", args)?;
                missing_language = fields.get("currentLanguage").is_none();
                Ok(fields["currentLanguage"].clone())
            } else {
                execute(op, args)
            }
        })?;
    if code == 200
        && missing_language
        && let Some(fields) = result.as_object_mut()
    {
        fields.remove("currentLanguage");
    }
    Some((code, result))
}

impl ValetudoRobot for LiveRobot {
    fn capability_profile(&self, name: &str) -> Option<&'static registry::CapabilityProfile> {
        self.profile().capability(self.metadata.embedded, name)
    }
    fn identity(&self) -> Value {
        self.profile().identity()
    }
    fn properties(&self) -> Value {
        self.metadata.properties.clone()
    }
    fn attributes(&self) -> Value {
        self.snapshot().attributes.as_ref().clone()
    }
    fn map(&self) -> Value {
        self.snapshot().map.as_ref().clone()
    }
    fn state(&self) -> Value {
        self.snapshot().state()
    }
    fn capabilities(&self) -> &[&'static str] {
        &self.metadata.capabilities
    }
    fn capability_request(
        &mut self,
        method: &str,
        capability: &str,
        resource: &str,
        body: &Value,
    ) -> Option<(u16, Value)> {
        dispatch_capability(
            self.profile(),
            self.metadata.embedded,
            method,
            capability,
            resource,
            body,
            |op, args| {
                self.execute(capability, op, args)
                    .map_err(|e| e.to_string())
            },
        )
    }
    fn poll(&mut self) {
        // The owner advances all timers independently. Acknowledge the
        // latest snapshot without forcing a potentially slow firmware poll.
        self.snapshot.borrow_and_update();
    }
    fn poll_state(&mut self) -> std::result::Result<(), String> {
        self.call(Command::Poll)
            .map(|_| ())
            .map_err(Error::state_message)
    }
    fn map_revision(&self) -> u64 {
        self.snapshot.borrow().revision
    }
}

/// Session owner. Dropping it signals shutdown even if handles or routers
/// still exist. Explicit shutdown also waits for sockets to be released.
pub struct Session {
    pub robot: Robot<LiveRobot>,
    pub endpoints: Endpoints,
    /// Drain continuously. A slow receiver gets RecvError::Lagged after 64
    /// notifications. Use LiveRobot::snapshot to resynchronize cached state.
    pub updates: broadcast::Receiver<Update>,
    /// Model-specific routes for the primary application listener.
    pub routes: Router,
    /// MiIO FDS routes for the separate upload listener.
    pub uploads: Option<Router>,
    stop: oneshot::Sender<()>,
    worker: thread::JoinHandle<Result<()>>,
}

struct Started {
    robot: LiveRobot,
    endpoints: Endpoints,
    routes: Router,
    updates: broadcast::Receiver<Update>,
}

impl Session {
    /// Bind a registry-selected robot on a dedicated Tokio runtime.
    /// Returns selection, socket or driver errors before exposing a handle.
    pub async fn bind(config: Config, transport: Transport) -> Result<Self> {
        Self::bind_with(config, transport, |_| Ok(())).await
    }
    /// Install model-specific host providers before accepting commands.
    pub async fn bind_with(
        config: Config,
        transport: Transport,
        configure: impl FnOnce(Driver<'_>) -> Result<()> + Send + 'static,
    ) -> Result<Self> {
        Self::bind_with_events(config, transport, configure, async |_| {}).await
    }

    /// Apply event store changes in driver order before returning command results.
    /// The observer receives only Raise and Processed. It must never await another
    /// operation on this session. The broadcast remains available for telemetry.
    pub async fn bind_with_events(
        mut config: Config,
        transport: Transport,
        configure: impl FnOnce(Driver<'_>) -> Result<()> + Send + 'static,
        mut observe: impl AsyncFnMut(&Update) + Send + 'static,
    ) -> Result<Self> {
        let (ready, started) = oneshot::channel();
        let (stop, shutdown) = oneshot::channel();
        let worker = thread::Builder::new()
            .name("valetudo-robot".into())
            .spawn(move || {
                let runtime = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()?;
                runtime.block_on(async move {
                    let (mut device, routes) = Device::bind(&mut config, transport).await?;
                    configure(device.driver())?;
                    let (camera, video) = camera::attach(device.driver());
                    let endpoints = device.endpoints();
                    let (commands, queue) = mpsc::channel(64);
                    let (state, snapshot) = watch::channel(device.snapshot(None));
                    let (events, updates) = broadcast::channel(64);
                    let metadata = Arc::new(Metadata {
                        profile: config.profile,
                        #[cfg(any(feature = "roborock", feature = "dreame", feature = "viomi"))]
                        miio: device.miio_client(),
                        camera,
                        properties: config.properties,
                        embedded: config.embedded,
                        capabilities: config
                            .profile
                            .capabilities(config.embedded)
                            .map(|c| c.name.as_str())
                            .collect(),
                    });
                    let robot = LiveRobot {
                        metadata,
                        snapshot,
                        commands,
                    };
                    device.publish(&state, &events, &mut observe).await;
                    if ready
                        .send(Started {
                            robot,
                            endpoints,
                            routes,
                            updates,
                        })
                        .is_ok()
                    {
                        tokio::select! {
                            biased;
                            _ = shutdown => {},
                            _ = device.run(queue, &state, &events, &mut observe) => {},
                            _ = video => {},
                        }
                    }
                    device.shutdown().await
                })
            })?;
        let Ok(Started {
            robot,
            endpoints,
            routes,
            updates,
        }) = started.await
        else {
            join(worker).await?;
            return Err(Error::Closed);
        };
        #[cfg(any(feature = "roborock", feature = "dreame", feature = "viomi"))]
        let uploads = matches!(endpoints, Endpoints::Miio { .. }).then(|| {
            let handle = robot.clone();
            miio::upload_router(move |upload| {
                let robot = handle.clone();
                async move {
                    let _ = robot.upload(upload).await;
                }
            })
        });
        #[cfg(not(any(feature = "roborock", feature = "dreame", feature = "viomi")))]
        let uploads = None;
        Ok(Self {
            robot: Robot(robot),
            endpoints,
            routes,
            updates,
            uploads,
            stop,
            worker,
        })
    }
    /// Interrupt active requests and release both sockets regardless of clones.
    pub async fn shutdown(self) -> Result<()> {
        let _ = self.stop.send(());
        join(self.worker).await
    }
}
async fn join(worker: thread::JoinHandle<Result<()>>) -> Result<()> {
    tokio::task::spawn_blocking(move || worker.join())
        .await
        .map_err(|_| Error::Worker)?
        .map_err(|_| Error::Worker)?
}

//! Shared dispatch for HTTP, timers and MQTT. Never hold the service lock
//! while waiting for firmware. Only explicit state GETs request a refresh.
use crate::{Error, ROBOT, Shared, stream};
use serde_json::Value;
use std::{sync::atomic::AtomicUsize, time::Duration};
use tokio::{
    sync::{Mutex, broadcast::error::RecvError, watch},
    time::MissedTickBehavior,
};
use valetudo_drivers::live::{self, LiveRobot, Update};
#[cfg(any(feature = "roborock", feature = "dreame", feature = "viomi"))]
use valetudo_drivers::miio;
#[cfg(feature = "midea")]
use valetudo_drivers::msmart;
use valetudo_mqtt::Controller;
#[cfg(feature = "simulator")]
use valetudo_robot::ValetudoRobot;
use valetudo_robot::{DynRobot, Robot};
use valetudo_services::{Services, TimerJob, TimerRun};

pub(super) struct Server {
    pub services: std::sync::Arc<Mutex<Services>>,
    pub signals: std::sync::Arc<crate::host::Signals>,
    pub closed: watch::Receiver<()>,
    pub backend: Backend,
    pub device: Option<std::sync::Arc<crate::device::Device>>,
    pub allow_remote_mqtt: bool,
    pub mqtt_status: Mutex<Value>,
    pub streams: stream::Streams,
    pub requests: AtomicUsize,
    pub limits: crate::http::Limits,
    pub block_external: bool,
}

pub(super) enum Backend {
    #[cfg(feature = "simulator")]
    Simulator(Box<Mutex<Simulation>>),
    Live(LiveRobot),
}

#[cfg(feature = "simulator")]
pub(super) struct Simulation {
    pub robot: Robot,
    pub map_revision: u64,
    pub previous_attrs: Value,
}

#[cfg(feature = "simulator")]
impl Simulation {
    pub fn new() -> Self {
        let mut robot = if cfg!(feature = "replay") {
            Robot::with_random_source(|| 0.5)
        } else {
            Robot::default()
        };
        Self {
            map_revision: robot.revision(),
            previous_attrs: robot.0.attributes(),
            robot,
        }
    }
}

type Response = Option<(u16, Value)>;

impl Server {
    pub async fn request(&self, method: &str, path: &str, input: &Value) -> Response {
        if method == "GET"
            && matches!(
                path,
                "/api/v2/system/host/info" | "/api/v2/system/runtime/info"
            )
        {
            let diagnostics = self.services.lock().await.diagnostics();
            let runtime = path.ends_with("runtime/info");
            return Some(
                tokio::task::spawn_blocking(move || (200, diagnostics.info(runtime)))
                    .await
                    .unwrap_or((500, Value::Null)),
            );
        }
        if method == "GET" && path == "/api/v2/mqtt/status" {
            return Some((200, self.mqtt_status.lock().await.clone()));
        }
        if method == "PUT"
            && path == "/api/v2/valetudo/config/interfaces/mqtt"
            && !valetudo_mqtt::broker_allowed(input, self.allow_remote_mqtt)
        {
            return Some((400, Value::Null));
        }
        if method == "PUT"
            && let Some(id) = path
                .strip_prefix("/api/v2/events/")
                .and_then(|s| s.strip_suffix("/interact"))
            && !id.contains('/')
        {
            return Some(self.interact(id, input).await);
        }
        if method == "PUT"
            && let Some(id) = path
                .strip_prefix("/api/v2/timers/")
                .and_then(|s| s.strip_suffix("/action"))
            && !id.contains('/')
        {
            let run = self.services.lock().await.manual_timer_run(id, input);
            let code = match run {
                Ok(run) => {
                    let success = match self.prepare_run(run) {
                        Ok(Some(job)) => self.execute_timer(job).await,
                        Ok(None) => true,
                        Err(()) => false,
                    };
                    if success {
                        200
                    } else {
                        self.streams.record(
                            "error",
                            &format!(
                                "Error while manually executing timer {}",
                                id.escape_default()
                            ),
                        );
                        500
                    }
                }
                Err(code) => code,
            };
            return Some((code, Value::Null));
        }
        if path != ROBOT && !path.starts_with("/api/v2/robot/") {
            return self.services.lock().await.request_http(method, path, input);
        }
        self.robot_request(method, path, input).await
    }

    async fn interact(&self, id: &str, input: &Value) -> (u16, Value) {
        let action = self.services.lock().await.prepare_interaction(id, input);
        match action {
            Err(response) => return response,
            Ok(Some((path, body))) => {
                let failure = match self.robot_request("PUT", &path, &body).await {
                    Some((200..=299, _)) => None,
                    Some((_, Value::String(message))) => Some(message),
                    Some(_) => Some("Invalid Interaction".to_owned()),
                    None => {
                        let name = path
                            .trim_start_matches("/api/v2/robot/capabilities/")
                            .split('/')
                            .next()
                            .unwrap_or_default();
                        Some(format!("Robot is missing the required {name}"))
                    }
                };
                if let Some(message) = failure {
                    return (
                        500,
                        Value::String(format!("Failed to interact with event: {message}")),
                    );
                }
            }
            Ok(None) => {}
        }
        self.services.lock().await.finish_interaction(id)
    }

    async fn robot_request(&self, method: &str, path: &str, input: &Value) -> Response {
        match &self.backend {
            Backend::Live(handle) => handle.request_async(method, path, input).await,
            #[cfg(feature = "simulator")]
            Backend::Simulator(simulation) => {
                let out = simulation.lock().await.robot.request(method, path, input);
                // The replay harness counts actual simulator writes. Emit only
                // fixed labels, never user-supplied paths or payloads.
                #[cfg(feature = "replay")]
                if method == "PUT" && std::env::var_os("VALETUDO_TRACE_OUTPUT").is_some() {
                    let label = match path {
                        "/api/v2/robot/capabilities/BasicControlCapability" => {
                            match input["action"].as_str() {
                                Some("start") => "start",
                                Some("pause") => "pause",
                                _ => "other",
                            }
                        }
                        "/api/v2/robot/capabilities/FanSpeedControlCapability/preset"
                            if input["name"] == "turbo" =>
                        {
                            "turbo"
                        }
                        _ => "other",
                    };
                    println!("DISPATCH {label}");
                }
                // Live drivers raise and retire their own events.
                const SUPPLIES: &str = "/api/v2/robot/capabilities/ConsumableMonitoringCapability";
                if let Some((200..=299, v)) = &out {
                    if method == "GET" && path == SUPPLIES {
                        self.services.lock().await.observe_consumables(v);
                    } else if method == "PUT"
                        && let Some(rest) = path
                            .strip_prefix(SUPPLIES)
                            .and_then(|p| p.strip_prefix('/'))
                    {
                        let mut parts = rest.split('/');
                        if let Some(kind) = parts.next() {
                            self.services
                                .lock()
                                .await
                                .consumable_reset(kind, parts.next());
                        }
                    }
                }
                out
            }
        }
    }

    pub async fn consume_updates(&self, session: Option<&mut live::Session>) -> Result<(), Error> {
        let Some(session) = session else {
            return std::future::pending().await;
        };
        loop {
            match session.updates.recv().await {
                Ok(update @ (Update::Attributes | Update::Map)) => {
                    self.signals.mqtt.notify_one();
                    let snapshot = session.robot.0.snapshot();
                    self.streams.publish(
                        &snapshot,
                        matches!(update, Update::Attributes),
                        matches!(update, Update::Map),
                    );
                }
                // Already committed on the session thread. Replaying here could
                // resurrect a resolved event when broadcast delivery lags.
                Ok(Update::Raise(_) | Update::Processed(_)) => {}
                // Firmware errors and unknown requests may contain private payloads.
                Ok(Update::Fault(_)) => self.streams.warn("Robot update failed"),
                #[cfg(any(feature = "roborock", feature = "dreame", feature = "viomi"))]
                Ok(Update::Miio(event)) => match event.as_ref() {
                    miio::Event::Lagged(n) => self.streams.warn(&format!("Missed {n} MiIO events")),
                    miio::Event::LocalReady => self.streams.log("MiIO local ready"),
                    miio::Event::CloudConnected => self.streams.log("MiIO cloud connected"),
                    miio::Event::CloudDisconnected => self.streams.log("MiIO cloud disconnected"),
                    miio::Event::InvalidPacket(..) => self.streams.warn("Invalid MiIO packet"),
                    miio::Event::Unknown(_) => self.streams.warn("Unhandled MiIO message"),
                    _ => {}
                },
                #[cfg(feature = "midea")]
                Ok(Update::MSmart(event)) => match event.as_ref() {
                    msmart::Event::Connected(_) => self.streams.log("MSmart connected"),
                    msmart::Event::Disconnected(_) => self.streams.log("MSmart disconnected"),
                    _ => {}
                },
                Err(RecvError::Lagged(n)) => {
                    self.signals.mqtt.notify_one();
                    self.streams.warn(&format!("Missed {n} robot updates"));
                    self.streams
                        .publish(&session.robot.0.snapshot(), true, true);
                }
                Err(RecvError::Closed) => return Err("Robot session stopped unexpectedly".into()),
            }
        }
    }

    pub async fn sync_simulator(&self) {
        #[cfg(feature = "simulator")]
        if let Backend::Simulator(simulation) = &self.backend {
            self.streams.sync(&mut *simulation.lock().await);
        }
    }

    fn prepare_run(&self, run: TimerRun) -> Result<Option<TimerJob>, ()> {
        match run {
            TimerRun::Ready(job) => Ok(Some(job)),
            TimerRun::Unsupported { id, reason } => {
                self.streams.warn(&format!(
                    "Error while executing timer {} {reason}",
                    id.escape_default()
                ));
                Ok(None)
            }
            TimerRun::Invalid { .. } => Err(()),
        }
    }

    async fn execute_timer(&self, job: TimerJob) -> bool {
        let mut closed = self.closed.clone();
        tokio::select! {
            biased;
            _ = closed.changed() => false,
            completed = self.run_timer(job) => completed,
        }
    }

    async fn run_timer(&self, job: TimerJob) -> bool {
        if !job.presets.is_empty() {
            for (path, body) in job.presets {
                if !body["name"].is_string()
                    || !matches!(
                        self.robot_request("PUT", &path, &body).await,
                        Some((200..=299, _))
                    )
                {
                    return false;
                }
            }
            tokio::time::sleep(Duration::from_secs(5)).await;
        }
        let Some((path, body)) = job.cleanup else {
            return false;
        };
        matches!(
            self.robot_request("PUT", &path, &body).await,
            Some((200..=299, _))
        )
    }

    pub async fn run_clock(self: Shared, mut closed: watch::Receiver<()>) -> Result<(), Error> {
        let mut clock = tokio::time::interval(Duration::from_secs(1));
        clock.set_missed_tick_behavior(MissedTickBehavior::Skip);
        let minute = Duration::from_secs(60);
        let mut evaluation = tokio::time::interval_at(tokio::time::Instant::now() + minute, minute);
        evaluation.set_missed_tick_behavior(MissedTickBehavior::Delay);
        let mut jobs = tokio::task::JoinSet::new();
        loop {
            tokio::select! {
                biased;
                _ = closed.changed() => { jobs.shutdown().await; return Ok(()); },
                Some(result) = jobs.join_next(), if !jobs.is_empty() => {
                    result?;
                }
                _ = clock.tick() => {
                    self.services.lock().await.tick_updater();
                    self.sync_simulator().await;
                }
                _ = evaluation.tick() => {
                    let timers = {
                        let mut services = self.services.lock().await;
                        let now = services.time_ms();
                        services.timer_runs(now)
                    };
                    for run in timers {
                        let id = run.id().escape_default().to_string();
                        self.streams.log(&format!("Executing timer {id}"));
                        let job = match self.prepare_run(run) {
                            Ok(Some(job)) => job,
                            Ok(None) => continue,
                            Err(()) => {
                                self.streams.record("error", &format!("Error while executing timer {id}"));
                                continue;
                            }
                        };
                        let server = self.clone();
                        jobs.spawn(async move {
                            if !server.execute_timer(job).await {
                                server.streams.record("error", &format!("Error while executing timer {id}"));
                            }
                        });
                    }
                }
            }
        }
    }

    pub async fn run_mqtt(self: Shared, mut closed: watch::Receiver<()>) -> Result<(), Error> {
        let mut mqtt = Controller::default();
        let mut clock = tokio::time::interval(Duration::from_secs(1));
        clock.set_missed_tick_behavior(MissedTickBehavior::Skip);
        let mut active = false;
        loop {
            tokio::select! {
                biased;
                _ = closed.changed() => break,
                _ = self.signals.mqtt.notified() => {},
                _ = mqtt.notified() => {},
                _ = clock.tick() => {},
                _ = self.signals.events.notified(), if active => {
                    let events = self.services.lock().await.event_snapshot();
                    mqtt.publish_events(&events);
                    *self.mqtt_status.lock().await = mqtt.status();
                    continue;
                }
            }
            let input = {
                let services = self.services.lock().await;
                let config = &services.config()["mqtt"];
                let enabled = config["enabled"] == true
                    && valetudo_mqtt::broker_allowed(config, self.allow_remote_mqtt);
                if !active && !enabled {
                    continue;
                }
                active = enabled;
                MqttInput::new(&services)
            };
            if !active {
                mqtt.shutdown().await;
                *self.mqtt_status.lock().await = mqtt.status();
                continue;
            }
            let actions = match &self.backend {
                #[cfg(feature = "simulator")]
                Backend::Simulator(sim) => {
                    let actions = input.sync(&mut mqtt, &mut sim.lock().await.robot);
                    if let Some(items) = mqtt.take_consumables() {
                        self.services.lock().await.observe_consumables(&items);
                    }
                    actions
                }
                Backend::Live(handle) => {
                    // Optional MQTT getters and segment checks can wait on firmware.
                    // Keep the broker task and all unrelated HTTP routes responsive.
                    let mut robot = Robot(handle.clone());
                    let (controller, actions) = tokio::task::spawn_blocking(move || {
                        let actions = input.sync(&mut mqtt, &mut robot);
                        (mqtt, actions)
                    })
                    .await?;
                    mqtt = controller;
                    actions
                }
            };
            *self.mqtt_status.lock().await = mqtt.status();
            for command in actions {
                let success = matches!(
                    self.request("PUT", &command.path, &command.body).await,
                    Some((200..=299, _))
                );
                mqtt.complete(command, success);
                if !success {
                    self.streams.warn("MQTT command failed");
                }
            }
        }
        mqtt.shutdown().await;
        Ok(())
    }
}

struct MqttInput {
    config: Value,
    id: String,
    name: String,
    hostname: String,
    events: Value,
}
impl MqttInput {
    fn new(services: &Services) -> Self {
        Self {
            config: services.config()["mqtt"].clone(),
            id: services.system_id().to_owned(),
            name: services.friendly_name(),
            hostname: services.zeroconf_hostname(),
            events: services.event_snapshot(),
        }
    }
    fn sync(&self, mqtt: &mut Controller, robot: &mut DynRobot) -> Vec<valetudo_mqtt::Command> {
        mqtt.sync(
            &self.config,
            &self.id,
            &self.name,
            &self.hostname,
            robot,
            &self.events,
        )
    }
}

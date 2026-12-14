//! Local Valetudo services and their JSON routes. Device commands are drained by the host.
mod config;
use config::Validation;
mod logging;
pub use logging::Logger;
mod discovery;
mod events;
pub mod ntp;
mod scheduler;
pub use scheduler::{TimerJob, TimerRun};
pub mod phoenix;
pub mod system;
#[cfg(test)]
mod tests;
pub mod updater;

use chrono::{DateTime, SecondsFormat, Utc};
use serde_json::{Value, json};
use std::path::Path;
use valetudo_robot::registry::{self, DeviceInfo, Family, ModelProfile};

type Error = Box<dyn std::error::Error + Send + Sync>;
type Response = (u16, Value);
type Action = (String, Value);

fn now() -> String {
    Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true)
}
fn status(code: u16) -> Response {
    (code, Value::Null)
}
fn capability(name: &str, body: Value) -> Action {
    (format!("/api/v2/robot/capabilities/{name}"), body)
}

const LEVELS: [&str; 5] = ["trace", "debug", "info", "warn", "error"];
const MQTT_OPTIONS: [&str; 9] = [
    "CarpetModeControlCapability",
    "ConsumableMonitoringCapability",
    "SpeakerVolumeControlCapability",
    "KeyLockCapability",
    "ObstacleAvoidanceControlCapability",
    "CurrentStatisticsCapability",
    "TotalStatisticsCapability",
    "PetObstacleAvoidanceControlCapability",
    "CarpetSensorModeControlCapability",
];

/// Notification after a successful mutation. Subscribers should read fresh state.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Change {
    /// NTP polling settings were saved.
    Ntp,
    /// Network advertisement was reconfigured.
    Discovery,
    /// MQTT connection or topic settings changed.
    Mqtt,
    /// A friendly name affects both discovery and MQTT.
    FriendlyName,
    /// An event was raised or processed.
    Events,
    /// Weekly schedules changed.
    Timers,
    /// Embedded defaults replaced all settings except robot selection.
    Reset,
    /// An update job was accepted or its provider changed.
    Updater,
    /// Web, onboarding or streaming settings changed.
    Other,
}

fn iso_time(ms: i64) -> String {
    DateTime::from_timestamp_millis(ms).map_or_else(now, |time| {
        time.to_rfc3339_opts(SecondsFormat::Millis, true)
    })
}

/// Configuration, timers, and event handlers for one robot.
pub struct Services {
    config: config::Configuration,
    listener: Option<Box<dyn Fn(Change) + Send + Sync>>,
    clock: Box<dyn Fn() -> i64 + Send + Sync>,
    build_ms: Option<i64>,
    bound_port: Option<u16>,
    discovery_uuid: Option<uuid::Uuid>,
    profile: &'static ModelProfile,
    scheduler: scheduler::Scheduler,
    events: events::EventStore,
    actions: Vec<Action>,
    system_id: String,
    diagnostics: system::Diagnostics,
    version: Value,
    logger: Logger,
    ntp: ntp::Client,
    updater: updater::Updater,
    updater_stopped: bool,
}

impl Services {
    /// Initialize the mock service layer, loading or creating the configuration.
    ///
    /// # Errors
    /// Returns an error on configuration I/O failures or unreadable build metadata.
    pub fn new(config_path: &Path) -> Result<Self, Error> {
        let (version, build_ms) = Self::build_info()?;
        let config = config::Configuration::load(config_path, &version["release"])?;
        let profile = registry::resolve("MockValetudoRobot", false, &DeviceInfo::default())?;
        Ok(Self::from_config(config, version, build_ms, profile))
    }

    /// Open an explicit standalone robot configuration without modifying the source.
    ///
    /// # Errors
    /// Rejects unreadable, invalid, embedded, auto or unknown configurations.
    pub fn open_standalone(path: &Path) -> Result<Self, Error> {
        Self::open(path, config::Mode::Standalone, &DeviceInfo::default())
    }

    /// Open an explicitly embedded simulator fixture without fallback or file writes.
    ///
    /// # Errors
    /// Rejects invalid settings, standalone mode and every hardware implementation.
    pub fn open_embedded_mock(path: &Path) -> Result<Self, Error> {
        Self::open(path, config::Mode::EmbeddedFixture, &DeviceInfo::default())
    }

    /// Initialize persistent embedded settings and select a physical vendor.
    ///
    /// # Errors
    /// Returns configuration and model selection errors without resetting invalid settings.
    pub fn open_device(path: &Path, info: &DeviceInfo) -> Result<Self, Error> {
        let (version, build_ms) = Self::build_info()?;
        let config = config::Configuration::device(path, &version["release"])?;
        let name = config.settings["robot"]["implementation"]
            .as_str()
            .ok_or("Missing implementation")?;
        let profile = registry::resolve(name, true, info)?;
        if profile.family() == Family::Mock {
            return Err("Device mode requires a vendor implementation".into());
        }
        Ok(Self::from_config(config, version, build_ms, profile))
    }

    /// Resolve an embedded model from an explicitly supplied synthetic snapshot.
    ///
    /// # Errors
    /// Rejects a missing detector match, mock selection or invalid settings.
    pub fn open_vendor_fixture(path: &Path, info: &DeviceInfo) -> Result<Self, Error> {
        let services = Self::open(path, config::Mode::VendorFixture, info)?;
        if services.profile.family() == Family::Mock {
            return Err("Device fixture requires a vendor implementation".into());
        }
        Ok(services)
    }

    fn open(path: &Path, mode: config::Mode, info: &DeviceInfo) -> Result<Self, Error> {
        let (version, build_ms) = Self::build_info()?;
        let config = config::Configuration::existing(path, &version["release"], mode)?;
        let name = config.settings["robot"]["implementation"]
            .as_str()
            .ok_or("Missing implementation")?;
        let profile = registry::resolve(name, mode == config::Mode::VendorFixture, info)?;
        Ok(Self::from_config(config, version, build_ms, profile))
    }

    /// The implementation selected from the same snapshot used by all services.
    #[must_use]
    pub fn profile(&self) -> &'static ModelProfile {
        self.profile
    }

    fn build_info() -> Result<(Value, Option<i64>), Error> {
        let metadata: Value =
            serde_json::from_str(include_str!(concat!(env!("OUT_DIR"), "/metadata.json")))?;
        let build_ms = match &metadata["buildTimestamp"] {
            Value::Null => Some(0),
            Value::String(s) => DateTime::parse_from_rfc3339(s)
                .ok()
                .map(|d| d.timestamp_millis()),
            number => number.as_i64(),
        }
        .filter(|ms| *ms >= 0);
        let package: Value = serde_json::from_str(include_str!("../version.json"))?;
        let version = json!({"release":metadata.get("version").unwrap_or(&package["version"]),"commit":metadata["commit"].as_str().unwrap_or("unknown")});
        Ok((version, build_ms))
    }

    fn from_config(
        config: config::Configuration,
        version: Value,
        build_ms: Option<i64>,
        profile: &'static ModelProfile,
    ) -> Self {
        let mock = profile.family() == Family::Mock;
        Self {
            profile,
            diagnostics: system::Diagnostics::default(),
            listener: None,
            bound_port: None,
            discovery_uuid: None,
            clock: Box::new(|| Utc::now().timestamp_millis()),
            build_ms,
            ntp: ntp::Client::new(&config.settings["ntpClient"]),
            updater_stopped: false,
            updater: updater::Updater::new(&config.settings["updater"], &version),
            logger: Logger::new(config.settings["logLevel"].as_str().unwrap_or("info")),
            config,
            scheduler: scheduler::Scheduler::default(),
            events: if mock {
                events::EventStore::mock()
            } else {
                events::EventStore::default()
            },
            actions: vec![],
            system_id: std::env::var("VALETUDO_HUMAN_READABLE_SYSTEM_ID")
                .ok()
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| {
                    if mock {
                        "valetudo-mock".to_owned()
                    } else {
                        format!(
                            "valetudo-{}",
                            profile
                                .implementation
                                .trim_end_matches("ValetudoRobot")
                                .to_ascii_lowercase()
                        )
                    }
                }),
            version,
        }
    }

    /// Set the runtime wall clock used by status, synchronization and scheduled work.
    pub fn set_clock(&mut self, clock: impl Fn() -> i64 + Send + Sync + 'static) {
        self.clock = Box::new(clock);
    }

    /// Current robot wall time in Unix milliseconds.
    #[must_use]
    pub fn time_ms(&self) -> i64 {
        (self.clock)()
    }

    /// Register a synchronous notification sink. It must never block or reenter services.
    pub fn on_change(&mut self, listener: impl Fn(Change) + Send + Sync + 'static) {
        self.listener = Some(Box::new(listener));
    }

    fn notify(&self, change: Change) {
        if let Some(callback) = &self.listener {
            callback(change);
        }
    }

    /// Evaluate one host minute interval, skipping implausible clocks without advancing the cursor.
    #[must_use]
    pub fn evaluate_timers(&mut self, now_ms: i64) -> Vec<TimerJob> {
        self.timer_runs(now_ms)
            .into_iter()
            .filter_map(|run| run.job().ok().flatten())
            .collect()
    }

    /// Evaluate the clock once, retaining skipped and malformed definitions.
    #[must_use]
    pub fn timer_runs(&mut self, now_ms: i64) -> Vec<TimerRun> {
        let embedded = self.config()["embedded"] == true;
        let synced = self.ntp.state["__class"] == "ValetudoNTPClientSyncedState";
        if !(self.build_ms.map_or(!embedded, |build| build < now_ms) || embedded && synced) {
            return Vec::new();
        }
        self.scheduler
            .evaluate(now_ms, &self.config.settings["timers"])
    }

    /// Advance the update expiration clock separately from weekly timer evaluation.
    pub fn tick_updater(&mut self) {
        self.updater.tick(self.time_ms().div_euclid(1000));
    }

    /// Stable local identifier shared by the web API and the MQTT controller.
    #[must_use]
    pub fn system_id(&self) -> &str {
        &self.system_id
    }

    /// Current private settings, including credentials. Keep out of public responses.
    #[must_use]
    pub fn config(&self) -> &Value {
        &self.config.settings
    }

    /// Drain scheduled jobs as complete sequences for an async host.
    /// Use this in place of tick when the host handles command completion.
    #[must_use]
    pub fn due_timers(&mut self, unix_seconds: i64) -> Vec<TimerJob> {
        self.updater.tick(unix_seconds);
        self.scheduler
            .jobs(unix_seconds, &self.config.settings["timers"])
    }

    /// Build a manually triggered job without also queuing a scheduled action.
    /// An unsupported action or preset resolves successfully without a job.
    ///
    /// # Errors
    /// Returns an HTTP status for an unknown timer, bad action or invalid definition.
    pub fn manual_timer(&self, id: &str, body: &Value) -> Result<Option<TimerJob>, u16> {
        self.manual_timer_run(id, body)?.job()
    }

    /// Prepare a manual execution including the reason a definition cannot run.
    ///
    /// # Errors
    /// Returns an HTTP status for an unknown timer or invalid request.
    pub fn manual_timer_run(&self, id: &str, body: &Value) -> Result<TimerRun, u16> {
        let timer = self.config.settings["timers"].get(id).ok_or(404u16)?;
        if body["action"] != "execute_now" {
            return Err(400);
        }
        Ok(scheduler::Scheduler::plan(timer))
    }

    /// Evaluate scheduled cleanups and drain pending robot PUT paths and bodies.
    #[must_use]
    pub fn tick(&mut self, unix_seconds: i64) -> Vec<(String, Value)> {
        self.updater.tick(unix_seconds);
        let mut actions = std::mem::take(&mut self.actions);
        actions.extend(
            self.scheduler
                .tick(unix_seconds, &self.config.settings["timers"]),
        );
        actions
    }

    /// Serialize the current store in the same newest-first order as the HTTP API.
    #[must_use]
    pub fn event_snapshot(&self) -> Value {
        self.events.all()
    }

    /// Reconstruct stored events, newest first, after restarting an instance.
    pub fn rehydrate_events(&mut self, events: &Value) {
        if self
            .events
            .rehydrate_with_clock(events, || iso_time((self.clock)()))
        {
            self.notify(Change::Events);
        }
    }

    /// Validate an interaction without marking an event processed. Execute the
    /// optional robot PUT and call `finish_interaction` only after it succeeds.
    ///
    /// # Errors
    /// Returns the HTTP response for an invalid or already processed interaction.
    pub fn prepare_interaction(&self, id: &str, body: &Value) -> Result<Option<Action>, Response> {
        self.events.interaction(id, body)
    }

    /// Return the updated event after a successful interaction.
    pub fn finish_interaction(&mut self, id: &str) -> Response {
        self.mark_processed(id);
        self.events.get(id)
    }

    /// Retire a previously raised event when the robot reports it resolved.
    pub fn mark_processed(&mut self, id: &str) {
        if self.events.mark_processed(id) {
            self.notify(Change::Events);
        }
    }

    /// Raise events for depleted items from the robot's consumable monitoring response.
    pub fn observe_consumables(&mut self, consumables: &Value) {
        if let Some(items) = consumables.as_array() {
            for item in items.iter().filter(|item| item["remaining"]["value"] == 0) {
                self.rehydrate_events(&json!([{"__class":"ConsumableDepletedValetudoEvent","type":item["type"],"subType":item["subType"]}]));
            }
        }
    }

    /// Retire a corresponding event after a successful reset from any interface.
    pub fn consumable_reset(&mut self, kind: &str, sub_type: Option<&str>) {
        let id = format!(
            "consumable_depleted_{kind}_{}",
            sub_type.unwrap_or("undefined")
        );
        self.mark_processed(&id);
    }

    /// Dispatch a full API path without query or trailing slash. Unknown routes return None.
    pub fn request(&mut self, method: &str, path: &str, body: &Value) -> Option<(u16, Value)> {
        self.dispatch(method, path, body, Validation::Schema)
    }

    /// Route a request parsed by WebServer's fallback body validator.
    pub fn request_http(&mut self, method: &str, path: &str, body: &Value) -> Option<Response> {
        self.dispatch(method, path, body, Validation::Router)
    }

    fn dispatch(
        &mut self,
        method: &str,
        path: &str,
        body: &Value,
        validation: Validation,
    ) -> Option<Response> {
        let path = path.strip_prefix("/api/v2/")?;
        let parts: Vec<_> = path.split('/').collect();
        match parts.as_slice() {
            ["timers", tail @ ..] => {
                let response = self.scheduler.request(
                    method,
                    tail,
                    body,
                    &mut self.config,
                    self.profile,
                    validation,
                )?;
                if response.0 == 200 && method != "GET" && tail.len() < 2 {
                    self.notify(Change::Timers);
                }
                return Some(response);
            }
            ["events", tail @ ..] => {
                let response = self.events.request(method, tail, body, &mut self.actions)?;
                if response.0 == 200 && method == "PUT" {
                    self.notify(Change::Events);
                }
                return Some(response);
            }
            _ => {}
        }
        match method {
            "GET" => self.get(path).map(|v| (200, v)),
            "PUT" => self.put(path, body, validation),
            _ => None,
        }
    }

    fn get(&self, path: &str) -> Option<Value> {
        let cfg = self.config();
        Some(match path {
            "valetudo" => {
                json!({"embedded":cfg["embedded"],"systemId":self.system_id,"welcomeDialogDismissed":cfg["oobe"]["welcomeDialogDismissed"]})
            }
            "valetudo/version" => self.version.clone(),
            "valetudo/log/level" => json!({"current":self.logger.level(),"presets":LEVELS}),
            "valetudo/log/content" => json!(self.logger.content().unwrap_or_default()),
            "valetudo/config/interfaces/mqtt" => config::public_mqtt(cfg["mqtt"].clone()),
            "valetudo/config/interfaces/http/auth/basic" => {
                let mut auth = cfg["webserver"]["basicAuth"].clone();
                auth["password"] = json!("");
                auth
            }
            "valetudo/config/customizations" => cfg["valetudo"]["customizations"].clone(),
            "valetudo/config/duststreaming" => cfg["duststreaming"].clone(),
            "mqtt/properties" => {
                let options: Vec<_> = self
                    .profile
                    .capabilities(cfg["embedded"] == true)
                    .map(|c| c.name.as_str())
                    .filter(|name| MQTT_OPTIONS.contains(name))
                    .collect();
                json!({"defaults":{"identity":{"identifier":self.system_id},"customizations":{"topicPrefix":"valetudo"}},"optionalExposableCapabilities":options})
            }
            "mqtt/status" => {
                json!({"state":"disconnected","stats":{"messages":{"count":{"received":0,"sent":0},"bytes":{"received":0,"sent":0}},"connection":{"connects":0,"disconnects":0,"reconnects":0,"errors":0}}})
            }
            "ntpclient/config" => cfg["ntpClient"].clone(),
            "ntpclient/status" => {
                json!({"state":self.ntp.state,"robotTime":iso_time(self.time_ms())})
            }
            "networkadvertisement/config" => cfg["networkAdvertisement"].clone(),
            "networkadvertisement/properties" => {
                json!({"port":self.discovery_port(),"zeroconfHostname":self.zeroconf_hostname()})
            }
            "updater/config" => json!({"updateProvider":cfg["updater"]["updateProvider"]["type"]}),
            "updater/state" => self.updater.state.clone(),
            "system/host/info" => self.diagnostics.info(false),
            "system/runtime/info" => self.diagnostics.info(true),
            _ => return None,
        })
    }

    fn put(&mut self, path: &str, body: &Value, validation: Validation) -> Option<Response> {
        let mut next = self.config().clone();
        let mut reset = false;
        match path {
            "valetudo/action" => match body["action"].as_str() {
                Some("dismissWelcomeDialog") => {
                    if next["oobe"]["welcomeDialogDismissed"] == true {
                        return Some(status(200));
                    }
                    next["oobe"]["welcomeDialogDismissed"] = json!(true);
                }
                Some("restoreDefaultConfiguration") => {
                    if next["embedded"] != true {
                        return Some((
                            500,
                            json!("Refusing to restore config to defaults as we're not embedded."),
                        ));
                    }
                    let robot = next["robot"].take();
                    next = config::defaults();
                    next["robot"] = robot;
                    reset = true;
                }
                _ => return Some((500, json!("Invalid action"))),
            },
            "valetudo/log/level" => {
                let Some(level) = body["level"].as_str() else {
                    return Some(status(400));
                };
                return Some(status(if self.logger.set(level) {
                    200
                } else if validation == Validation::Router {
                    500
                } else {
                    400
                }));
            }
            "valetudo/config/interfaces/mqtt" => {
                let Some(mqtt) = config::update_mqtt(&next["mqtt"], body, validation) else {
                    return Some(status(if validation == Validation::Router {
                        500
                    } else {
                        400
                    }));
                };
                next["mqtt"] = mqtt;
            }
            "valetudo/config/interfaces/http/auth/basic" => {
                if !body["enabled"].is_boolean()
                    || !body["username"].is_string()
                    || !body["password"].is_string()
                {
                    return Some(status(400));
                }
                if body["password"] == ""
                    && next["webserver"]["basicAuth"]["enabled"] == false
                    && body["enabled"] == true
                {
                    return Some(status(400));
                }
                next["webserver"]["basicAuth"] = json!({
                    "enabled":body["enabled"], "username":body["username"], "password":body["password"]
                });
            }
            "valetudo/config/customizations" => {
                let Some(name) = body["friendlyName"].as_str() else {
                    return Some(status(400));
                };
                next["valetudo"]["customizations"]["friendlyName"] = json!(name);
            }
            "valetudo/config/duststreaming" | "networkadvertisement/config" => {
                let Some(enabled) = body["enabled"].as_bool() else {
                    return Some(status(400));
                };
                let section = if path == "networkadvertisement/config" {
                    "networkAdvertisement"
                } else {
                    "duststreaming"
                };
                next[section]["enabled"] = json!(enabled);
            }
            "ntpclient/config" => {
                next["ntpClient"] = ["enabled", "server", "port", "interval", "timeout"]
                    .into_iter()
                    .filter_map(|key| body.get(key).map(|v| (key.to_owned(), v.clone())))
                    .collect::<serde_json::Map<_, _>>()
                    .into();
            }
            "updater/config" => {
                if !matches!(
                    body["updateProvider"].as_str(),
                    Some("github" | "github_nightly")
                ) {
                    return Some(status(400));
                }
                next["updater"]["updateProvider"] =
                    json!({"type":body["updateProvider"],"implementationSpecificConfig":{}});
            }
            "updater" => return Some(self.queue_update(body)),
            _ => return None,
        }
        let result = self.config.commit(next, validation);
        if result.0 == 200 {
            if reset || path == "ntpclient/config" {
                self.reconfigure_ntp();
            }
            if !self.updater_stopped && (reset || path == "updater/config") {
                self.updater =
                    updater::Updater::new(&self.config.settings["updater"], &self.version);
            }
            self.notify(match path {
                _ if reset => Change::Reset,
                "valetudo/config/interfaces/mqtt" => Change::Mqtt,
                "valetudo/config/customizations" => Change::FriendlyName,
                "updater/config" => Change::Updater,
                "ntpclient/config" => Change::Ntp,
                "networkadvertisement/config" => Change::Discovery,
                _ => Change::Other,
            });
        }
        Some(result)
    }
}

//! Roborock MiIO driver. One owner serializes state mutations, including
//! responses to commands that read firmware state before modifying it.
pub mod camera;
mod commands;
mod errors;
mod manual;
pub use manual::ManualControl;
mod map;
mod quirks;
mod reports;
mod state;

use crate::miio::{self, Client, Event, Options, Vendor, integer};
pub use errors::robot_error;
use serde_json::{Value, json};
use std::{collections::BTreeMap, time::Duration};
use tokio::time::Instant;
use valetudo_robot::registry::{CapabilityProfile, ModelProfile};

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error(transparent)]
    Transport(#[from] miio::Error),
    #[error(transparent)]
    Map(#[from] valetudo_protocols::Error),
    #[error("{0}")]
    Invalid(&'static str),
    #[error("{0}")]
    Rejected(String),
    #[error("Failed to reset map: {0}")]
    ResetFailed(String),
    #[error("Unsupported capability or operation: {0}.{1}")]
    Unsupported(String, String),
    #[error("Requires the host provider for {0}")]
    Host(String),
}
pub type Result<T> = std::result::Result<T, Error>;

/// Notifications for the application event store and state publishers.
#[derive(Debug, PartialEq)]
pub enum Update {
    Attributes,
    Map,
    DustBinFull,
    PendingMapChange,
    ErrorState(String),
    ConsumableDepleted { kind: String, sub_type: String },
    Processed(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MapStatus {
    pub present: bool,
    pub segments: bool,
    pub slot: i32,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LabStatus {
    pub persistent: bool,
    pub multi: bool,
}

pub struct Roborock {
    client: Client,
    embedded: bool,
    camera: Option<camera::Camera>,
    pub wifi: Option<crate::wifi::Wifi>,
    attributes: Vec<Value>,
    updates: Vec<Update>,
    ultra: bool,
    pub lab_status: Option<LabStatus>,
    pub map_status: Option<MapStatus>,
    current_time: Option<Value>,
    current_area: Option<Value>,
    pub(crate) map: Value,
    map_revision: u64,
    vendor_id: Option<u64>,
    names: Option<BTreeMap<i64, Value>>,
    legacy_poll: bool,
    cooldown: u8,
    huge: bool,
    pub low_memory: bool,
    next_poll: Option<Instant>,
    manual: ManualControl,
    /// JavaScript getTimezoneOffset convention (UTC minus local, minutes).
    /// None uses the current host offset.
    pub timezone_offset: Option<i32>,
}

impl Roborock {
    pub fn new(client: Client, embedded: bool) -> Result<Self> {
        let model = client.model();
        if model.vendor() != Vendor::Roborock {
            return Err(Error::Invalid("Expected a Roborock model"));
        }
        let profile = model.profile();
        // S8 Pro Ultra has an Ultra dock but no manual wash trigger.
        let ultra = matches!(
            profile.implementation.as_str(),
            "RoborockG10SValetudoRobot"
                | "RoborockS7ProUltraValetudoRobot"
                | "RoborockS8ProUltraValetudoRobot"
        );
        let mut attributes = Vec::new();
        for kind in profile.model_details["supportedAttachments"]
            .as_array()
            .into_iter()
            .flatten()
        {
            attributes.push(json!({"__class":"AttachmentStateAttribute","metaData":{},"type":kind,"attached":false}));
        }
        if ultra {
            attributes
                .push(json!({"__class":"DockStatusStateAttribute","metaData":{},"value":"idle"}));
        }
        Ok(Self {
            client,
            embedded,
            wifi: None,
            camera: None,
            attributes,
            updates: vec![],
            ultra,
            lab_status: None,
            map_status: None,
            current_time: None,
            current_area: None,
            map: crate::default_map(),
            map_revision: 0,
            vendor_id: None,
            names: None,
            legacy_poll: false,
            cooldown: 0,
            huge: false,
            low_memory: false,
            next_poll: None,
            manual: ManualControl::default(),
            timezone_offset: None,
        })
    }
    pub fn profile(&self) -> &'static ModelProfile {
        self.client.model().profile()
    }
    pub fn capabilities(&self) -> impl ExactSizeIterator<Item = &'static CapabilityProfile> {
        self.profile().capabilities(self.embedded)
    }
    pub fn capability(&self, name: &str) -> Option<&'static CapabilityProfile> {
        self.profile().capability(self.embedded, name)
    }
    /// Original embedded path selection. No filesystem access is performed.
    pub fn device_paths(&self, reserve_exists: bool) -> (&'static str, &'static str) {
        let implementation = self.profile().implementation.as_str();
        let conf = if reserve_exists && implementation == "RoborockS5MaxValetudoRobot" {
            "/mnt/reserve/device.conf"
        } else {
            "/mnt/default/device.conf"
        };
        let token = if implementation == "RoborockM1SValetudoRobot" {
            "/data/miio/device.token"
        } else {
            "/mnt/data/miio/device.token"
        };
        (conf, token)
    }
    pub fn properties(&self, read: impl FnMut(&str) -> Option<String>) -> Value {
        self.profile().properties(self.embedded, read)
    }
    pub fn attributes(&self) -> &[Value] {
        &self.attributes
    }
    pub fn map(&self) -> &Value {
        &self.map
    }
    pub fn state(&self) -> Value {
        valetudo_robot::robot_state(Value::Array(self.attributes.clone()), self.map.clone())
    }
    pub fn drain_updates(&mut self) -> impl Iterator<Item = Update> + '_ {
        self.updates.drain(..)
    }
    /// Wait for either an inbound session event or a scheduled map poll.
    /// This wait may be cancelled in select!. Once it returns, pass the event
    /// to handle and allow its command sequence to finish before polling again.
    pub async fn next_event(
        &mut self,
        events: &mut tokio::sync::mpsc::Receiver<Event>,
    ) -> Option<Event> {
        loop {
            if events.is_closed() && events.is_empty() {
                return None;
            }
            let now = Instant::now();
            if let Some(camera) = self.camera.as_mut() {
                camera.tick();
            }
            if self.next_poll.is_some_and(|t| t <= now) {
                return Some(Event::PollMap);
            }
            let next_camera = self.camera.as_ref().and_then(camera::Camera::deadline);
            let Some(deadline) = self.next_poll.into_iter().chain(next_camera).min() else {
                return events.recv().await;
            };
            tokio::select! {
                event = events.recv() => return event,
                _ = tokio::time::sleep_until(deadline) => {},
                () = camera::Camera::receive(&mut self.camera) => {},
            }
        }
    }

    /// Return unconsumed transport events to the session owner.
    pub async fn handle(&mut self, event: Event) -> Result<Option<Event>> {
        match event {
            Event::State(data) => self.apply(&data)?,
            Event::PollState => self.poll_state().await?,
            Event::PollMap => {
                self.poll_map().await?;
            }
            Event::DustBinFull => self.updates.push(Update::DustBinFull),
            Event::PendingMapChange => self.updates.push(Update::PendingMapChange),
            other => return Ok(Some(other)),
        }
        Ok(None)
    }
    async fn call(&self, method: &str, params: Value) -> Result<Value> {
        Ok(self
            .client
            .command(method, params, Options::default())
            .await?)
    }
    async fn read(&self, method: &str) -> Result<Value> {
        self.call(method, json!([])).await
    }
    async fn write(&self, method: &str, params: Value) -> Result<Value> {
        self.call(method, params).await?;
        Ok(Value::Null)
    }
    async fn timed(&self, method: &str, params: Value, ms: u64) -> Result<Value> {
        Ok(self
            .client
            .command(
                method,
                params,
                Options {
                    timeout: Some(Duration::from_millis(ms)),
                    ..Options::default()
                },
            )
            .await?)
    }
}

fn js_string(v: Option<&Value>) -> String {
    match v {
        None => "undefined".into(),
        Some(Value::String(s)) => s.clone(),
        Some(Value::Object(_)) => "[object Object]".into(),
        Some(Value::Array(a)) => a
            .iter()
            .map(|v| {
                if v.is_null() {
                    String::new()
                } else {
                    js_string(Some(v))
                }
            })
            .collect::<Vec<_>>()
            .join(","),
        Some(Value::Number(n)) if n.is_f64() => n.as_f64().unwrap_or_default().to_string(),
        Some(v) => v.to_string(),
    }
}
// JavaScript numbers written as 3 and 3.0 match the same switch case.
fn numeric_code(v: &Value) -> Option<i64> {
    v.as_i64().or_else(|| {
        let n = v.as_f64()?;
        (n.fract() == 0.).then_some(n as i64)
    })
}

fn first(v: &Value) -> Result<&Value> {
    v.get(0)
        .filter(|e| !e.is_null())
        .ok_or(Error::Invalid("Received invalid response"))
}

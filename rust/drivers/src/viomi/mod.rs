//! Viomi V6, V7 and V8 adapters over an existing MiIO session.
mod commands;
mod map;
mod settings;
mod state;
pub mod threeirobotix;

use crate::miio::{self, Client, Event, Interface, Options, Vendor};
use serde_json::{Value, json};
use std::time::Duration;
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
    /// A successful MiIO response carrying a vendor-level rejection.
    #[error("{0}")]
    Firmware(&'static str),
    #[error("Unsupported capability or operation: {0}.{1}")]
    Unsupported(String, String),
    #[error("Requires the host Wi-Fi provider")]
    WifiUnavailable,
}
pub type Result<T> = std::result::Result<T, Error>;

#[derive(Debug, PartialEq, Eq)]
pub enum Update {
    Attributes,
    Map,
    ErrorState(String),
    ConsumableDepleted {
        kind: &'static str,
        sub_type: &'static str,
    },
}

#[derive(Debug, Clone)]
enum Operation {
    // An empty room list means a resumable whole-house clean.
    Rooms(Vec<i64>),
    Zone,
}

/// Optional constructor tables, in firmware selection order. The registry
/// supplies defaults whenever a table is absent.
#[derive(Debug, Default, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PresetOverrides {
    pub fan_speeds: Option<serde_json::Map<String, Value>>,
    pub water_grades: Option<serde_json::Map<String, Value>>,
}

impl PresetOverrides {
    fn table(&self, cap: &str) -> Option<&serde_json::Map<String, Value>> {
        match cap {
            "FanSpeedControlCapability" => self.fan_speeds.as_ref(),
            "WaterUsageControlCapability" => self.water_grades.as_ref(),
            _ => None,
        }
    }
}

/// Ordered firmware state, poll schedule and host snapshots for a single robot.
pub struct Viomi {
    presets: PresetOverrides,
    client: Client,
    embedded: bool,
    pub wifi: Option<crate::wifi::Wifi>,
    pub low_memory: bool,
    attributes: Vec<Value>,
    updates: Vec<Update>,
    last: Option<Operation>,
    outline: bool,
    carpet: Option<bool>,
    persistent: Option<bool>,
    statistics: [Option<Value>; 2],
    pub(crate) map: Value,
    map_revision: u64,
    next_poll: Option<Instant>,
    pending_polls: usize,
    cooldown: u8,
    huge: bool,
}

impl Viomi {
    pub fn new(client: Client, embedded: bool) -> Result<Self> {
        Self::with_presets(client, embedded, PresetOverrides::default())
    }

    pub fn with_presets(client: Client, embedded: bool, presets: PresetOverrides) -> Result<Self> {
        if client.model().vendor() != Vendor::Viomi {
            return Err(Error::Invalid("Expected a Viomi model"));
        }
        let attributes = array(&client.model().profile().model_details["supportedAttachments"])?
            .iter()
            .map(|kind| {
                json!({
                    "__class":"AttachmentStateAttribute",
                    "metaData":{},
                    "type":kind,
                    "attached":false
                })
            })
            .collect();
        Ok(Self {
            presets,
            client,
            embedded,
            attributes,
            updates: vec![],
            wifi: None,
            low_memory: false,
            last: None,
            outline: false,
            carpet: None,
            persistent: None,
            statistics: [None, None],
            map: crate::default_map(),
            map_revision: 0,
            next_poll: None,
            pending_polls: 0,
            cooldown: 0,
            huge: false,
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
    pub fn properties(&self, read: impl FnMut(&str) -> Option<String>) -> Value {
        self.profile().properties(self.embedded, read)
    }
    pub fn device_paths(&self) -> (&'static str, &'static str) {
        ("/etc/miio/device.conf", "/etc/miio/device.token")
    }
    pub fn attributes(&self) -> &[Value] {
        &self.attributes
    }
    pub fn map(&self) -> &Value {
        &self.map
    }
    pub fn map_revision(&self) -> u64 {
        self.map_revision
    }
    pub fn state(&self) -> Value {
        valetudo_robot::robot_state(Value::Array(self.attributes.clone()), self.map.clone())
    }
    pub fn drain_updates(&mut self) -> impl Iterator<Item = Update> + '_ {
        self.updates.drain(..)
    }

    /// Consume property pushes and poll requests. Binary maps arrive separately via FDS.
    pub async fn handle(&mut self, event: Event) -> Result<Option<Event>> {
        match event {
            Event::State(data) => self.apply(&data)?,
            Event::PollState => self.poll_state().await?,
            Event::PollMap => self.poll_map().await?,
            other => return Ok(Some(other)),
        }
        Ok(None)
    }
    async fn send(&self, method: &str, params: Value) -> Result<Value> {
        Ok(self
            .client
            .command(method, params, Options::default())
            .await?)
    }
}
fn array(v: &Value) -> Result<&[Value]> {
    v.as_array()
        .map(Vec::as_slice)
        .ok_or(Error::Invalid("Expected array"))
}
fn numeric(v: &Value) -> Option<f64> {
    v.as_f64()
        .or_else(|| v.as_str()?.trim().parse().ok())
        .filter(|x| x.is_finite())
}
fn text(v: &Value) -> String {
    v.as_str()
        .map(str::to_owned)
        .unwrap_or_else(|| v.to_string())
}

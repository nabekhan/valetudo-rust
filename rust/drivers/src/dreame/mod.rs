//! Dreame MiOT driver. One owner reduces ordered deltas and dispatches capabilities.
mod commands;
mod map;
mod quirks;
mod reports;
mod settings;
mod state;
pub use crate::camera::{Camera, CameraHost};
use crate::miio::{self, Client, Event, Interface, Options, Vendor};
use serde_json::{Value, json};
pub use state::robot_error;
use std::{collections::HashMap, sync::LazyLock, time::Duration};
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
    #[error("Unsupported capability or operation: {0}.{1}")]
    Unsupported(String, String),
    #[error("Requires the host provider for {0}")]
    Host(String),
}
pub type Result<T> = std::result::Result<T, Error>;
// Service ID followed by a property or action ID.
type Pair = (u8, u8);
#[derive(serde::Deserialize)]
struct Device {
    camera: Option<Vec<String>>,
    poll: Vec<Pair>,
    delay: u64,
    detail: bool,
    gen4: bool,
    separate_key: bool,
    new_order: bool,
    modes: HashMap<i64, String>,
    water: HashMap<i64, String>,
    filter_water: bool,
    consumables: HashMap<String, Pair>,
    resets: HashMap<String, Pair>,
}
static MODELS: LazyLock<HashMap<String, Device>> = LazyLock::new(|| {
    serde_json::from_str(include_str!("models.json")).expect("Dreame model declarations")
});

#[derive(Debug, PartialEq)]
pub enum Update {
    Attributes,
    Map,
    PendingMapChange,
    MopAttachmentReminder,
    ErrorState(String),
    ConsumableDepleted { kind: String, sub_type: String },
    Processed(String),
}
/// State, timers and host providers belonging to a single Dreame or Mova robot.
pub struct Dreame {
    camera: Option<Camera>,
    client: Client,
    embedded: bool,
    device: &'static Device,
    first: bool,
    pub wifi: Option<crate::wifi::Wifi>,
    attributes: Vec<Value>,
    updates: Vec<Update>,
    state: state::Transient,
    pub(crate) map: Value,
    map_revision: u64,
    started: Instant,
    next_poll: Option<Instant>,
    cooldown: u8,
    huge: bool,
    pub low_memory: bool,
    manual: bool,
    keep_alive: Option<Instant>,
    last_command: Option<Instant>,
}
impl Dreame {
    /// Bind model-specific state to an existing session. The owner keeps both sockets alive.
    pub fn new(client: Client, embedded: bool) -> Result<Self> {
        let model = client.model();
        if model.vendor() != Vendor::Dreame {
            return Err(Error::Invalid("Expected a Dreame model"));
        }
        let profile = model.profile();
        let device = MODELS
            .get(&profile.implementation)
            .ok_or(Error::Invalid("Missing Dreame declarations"))?;
        let first = profile.implementation == "Dreame1CValetudoRobot";
        let mut attributes = Vec::new();
        for kind in items(&profile.model_details["supportedAttachments"]) {
            attributes.push(json!({"__class":"AttachmentStateAttribute","metaData":{},"type":kind,"attached":false}));
        }
        for kind in items(&profile.model_details["supportedDockComponents"]) {
            attributes.push(json!({"__class":"DockComponentStateAttribute","metaData":{},"type":kind,"value":"unknown"}));
        }
        if device.poll.iter().any(|p| matches!(p, (4, 25) | (15, 5))) {
            attributes
                .push(json!({"__class":"DockStatusStateAttribute","metaData":{},"value":"idle"}));
        }
        Ok(Self {
            camera: None,
            client,
            embedded,
            device,
            first,
            wifi: None,
            attributes,
            updates: vec![],
            state: state::Transient::default(),
            map: crate::default_map(),
            map_revision: 0,
            started: Instant::now(),
            next_poll: None,
            cooldown: 0,
            huge: false,
            low_memory: false,
            manual: false,
            keep_alive: None,
            last_command: None,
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
    /// Resolve embedded firmware metadata from a caller-supplied snapshot.
    pub fn properties(&self, read: impl FnMut(&str) -> Option<String>) -> Value {
        self.profile().properties(self.embedded, read)
    }
    /// Configuration and token paths, plus the key override when stored separately.
    pub fn device_paths(&self) -> (&'static str, &'static str, Option<&'static str>) {
        (
            "/data/config/miio/device.conf",
            "/data/config/miio/device.token",
            self.device
                .separate_key
                .then_some("/mnt/private/ULI/factory/key.txt"),
        )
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
    /// Consume publication requests and application events in firmware order.
    pub fn drain_updates(&mut self) -> impl Iterator<Item = Update> + '_ {
        self.updates.drain(..)
    }
    /// Reduce vendor events and return unrelated transport events to the owner.
    pub async fn handle(&mut self, event: Event) -> Result<Option<Event>> {
        match event {
            Event::State(data) => self.apply(&data).await?,
            Event::PollState => self.poll_state().await?,
            Event::PollMap => self.poll_map().await?,
            Event::MapData(data) => {
                self.upload(string(&data)?.as_bytes())?;
            }
            other => return Ok(Some(other)),
        }
        Ok(None)
    }
    /// Batch reads retain individual firmware errors so a partial poll can be reduced.
    pub async fn read_properties(&self, props: &[Pair]) -> Result<Vec<Value>> {
        let params: Vec<_> = props
            .iter()
            .map(|&(s, p)| json!({"did":self.client.device_id(),"siid":s,"piid":p}))
            .collect();
        self.batch("get_properties", params).await
    }
    async fn batch(&self, method: &str, params: Vec<Value>) -> Result<Vec<Value>> {
        let len = params.len();
        if let Value::Array(rows) = self
            .client
            .command(method, Value::Array(params), Options::default())
            .await?
            && rows.len() == len
        {
            return Ok(rows);
        }
        Err(Error::Invalid("Received invalid response"))
    }
    /// Read a single property and reject nonzero firmware codes.
    pub async fn read_property(&self, s: u8, p: u8) -> Result<Value> {
        let mut rows = self.read_properties(&[(s, p)]).await?;
        check(&rows[0])?;
        Ok(rows[0]["value"].take())
    }
    fn write_params(&self, s: u8, p: u8, v: &Value) -> Value {
        json!({"did":self.client.device_id(),"siid":s,"piid":p,"value":v})
    }
    async fn notify_property(&self, s: u8, p: u8, v: Value) {
        self.client
            .notify(
                "set_properties",
                Value::Array(vec![self.write_params(s, p, &v)]),
            )
            .await;
    }
    /// Write a batch, check each result, then observe the model-specific settling delay.
    pub async fn write_properties(&self, props: &[(u8, u8, Value)]) -> Result<()> {
        let params = props
            .iter()
            .map(|(s, p, v)| self.write_params(*s, *p, v))
            .collect();
        for row in self.batch("set_properties", params).await? {
            check(&row)?
        }
        if self.device.delay > 0 {
            tokio::time::sleep(Duration::from_millis(self.device.delay)).await
        }
        Ok(())
    }
    pub async fn write_property(&self, s: u8, p: u8, v: Value) -> Result<Value> {
        self.write_properties(&[(s, p, v)]).await?;
        Ok(Value::Null)
    }
    fn action_params(&self, s: u8, a: u8, input: Value) -> Value {
        json!({"did":self.client.device_id(),"siid":s,"aiid":a,"in":input})
    }
    async fn raw_action(&self, s: u8, a: u8, input: Value, options: Options) -> Result<Value> {
        Ok(self
            .client
            .command("action", self.action_params(s, a, input), options)
            .await?)
    }
    /// Send a MiOT action with positional PIID/value input and require a successful code.
    pub async fn action(&self, s: u8, a: u8, input: Value) -> Result<Value> {
        check(&self.raw_action(s, a, input, Options::default()).await?)?;
        Ok(Value::Null)
    }
}
fn check(row: &Value) -> Result<()> {
    if row["code"] == 0 {
        Ok(())
    } else {
        Err(Error::Rejected(format!(
            "Error code {}",
            row.get("code")
                .map(text)
                .unwrap_or_else(|| "undefined".into())
        )))
    }
}
fn array(v: &Value) -> Result<&[Value]> {
    v.as_array()
        .map(Vec::as_slice)
        .ok_or(Error::Invalid("Expected array"))
}
fn items(v: &Value) -> impl Iterator<Item = &Value> {
    v.as_array().into_iter().flatten()
}
fn text(v: &Value) -> String {
    v.as_str()
        .map(str::to_owned)
        .unwrap_or_else(|| v.to_string())
}
fn string(v: &Value) -> Result<&str> {
    v.as_str().ok_or(Error::Invalid("Expected string"))
}
fn num(v: &Value) -> i64 {
    v.as_i64()
        .or_else(|| v.as_str()?.parse().ok())
        .unwrap_or_default()
}
fn misc(v: &Value) -> Value {
    let data: Value = serde_json::from_str(v.as_str().unwrap_or_default()).unwrap_or_default();
    let mut obj = json!({});
    for row in items(&data) {
        if let Some(k) = row["k"].as_str() {
            obj[k] = row["v"].clone()
        }
    }
    obj
}

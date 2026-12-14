//! Eureka E20 and J-series adapters. The caller owns the session and drives
//! the event loop, including deadlines returned by next_event.
mod commands;
mod edits;
mod host;
mod map;
mod quirks;
mod settings;
mod state;
pub use crate::camera::{Camera, CameraHost};
use crate::msmart::{self, Client, Event, Options, Target};
pub use host::RoomStore;
use serde_json::{Value, json};
use std::{net::SocketAddr, time::Duration};
use tokio::time::Instant;
use valetudo_protocols::{
    maps::midea::Map,
    msmart::{Packet, payload},
};
use valetudo_robot::registry::{self, CapabilityProfile, DeviceInfo, ModelProfile};

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error(transparent)]
    Transport(#[from] msmart::Error),
    #[error(transparent)]
    Protocol(#[from] valetudo_protocols::Error),
    #[error("{0}")]
    Invalid(&'static str),
    #[error("{0}")]
    Rejected(String),
    #[error("Unsupported capability or operation: {0}.{1}")]
    Unsupported(String, String),
    #[error("Missing host provider for {0}")]
    Host(&'static str),
    #[error(transparent)]
    Io(#[from] std::io::Error),
}
pub type Result<T> = std::result::Result<T, Error>;
#[derive(Debug, PartialEq, Eq)]
pub enum Update {
    Attributes,
    Map,
    ErrorState(String),
    MissingResource {
        id: &'static str,
        message: &'static str,
    },
}

pub struct Midea {
    client: Client,
    profile: &'static ModelProfile,
    embedded: bool,
    legacy: bool,
    attributes: Vec<Value>,
    ephemeral: Value,
    statistics: [Option<u64>; 2],
    updates: Vec<Update>,
    parser: Map,
    pub(crate) map: Value,
    revision: u64,
    next_poll: Option<Instant>,
    connection_polls: std::collections::VecDeque<Instant>,
    publish_at: Option<Instant>,
    pending: usize,
    cooldown: u8,
    huge: bool,
    pub low_memory: bool,
    camera: Option<Camera>,
    rooms: Option<Box<dyn RoomStore>>,
    speaker: Option<Box<dyn Fn() -> std::io::Result<()> + Send + Sync>>,
    pub wifi: Option<crate::wifi::Wifi>,
    /// None disables provisioning when an isolated host has no firmware peer.
    pub provisioning_address: Option<SocketAddr>,
}

impl Midea {
    pub fn new(
        client: Client,
        implementation: &str,
        embedded: bool,
        info: &DeviceInfo,
    ) -> Result<Self> {
        let profile = registry::resolve(implementation, embedded, info).map_err(Error::Rejected)?;
        Self::from_profile(client, profile, embedded)
    }
    pub(crate) fn from_profile(
        client: Client,
        profile: &'static ModelProfile,
        embedded: bool,
    ) -> Result<Self> {
        if profile.family() != registry::Family::Midea {
            return Err(Error::Invalid("Expected a Midea model"));
        }
        let legacy = profile.implementation.starts_with("MideaE20");
        let mut attributes = vec![
            json!({"__class":"AttachmentStateAttribute","metaData":{},"type":"mop","attached":false}),
        ];
        for kind in array(&profile.model_details["supportedDockComponents"])? {
            attributes.push(json!({"__class":"DockComponentStateAttribute","metaData":{},"type":kind,"value":"unknown"}));
        }
        attributes.push(json!({"__class":"DockStatusStateAttribute","metaData":{},"value":"idle"}));
        Ok(Self {
            client,
            profile,
            embedded,
            legacy,
            attributes,
            ephemeral: json!({}),
            statistics: [None; 2],
            updates: vec![],
            parser: Map::default(),
            map: crate::default_map(),
            revision: 0,
            next_poll: None,
            connection_polls: Default::default(),
            publish_at: None,
            pending: 0,
            cooldown: 0,
            huge: false,
            low_memory: false,
            camera: None,
            rooms: None,
            speaker: None,
            wifi: None,
            provisioning_address: Some(([127, 0, 0, 1], 9999).into()),
        })
    }
    pub fn profile(&self) -> &'static ModelProfile {
        self.profile
    }
    pub fn capabilities(&self) -> impl ExactSizeIterator<Item = &'static CapabilityProfile> {
        self.profile.capabilities(self.embedded)
    }
    pub fn capability(&self, name: &str) -> Option<&'static CapabilityProfile> {
        self.profile.capability(self.embedded, name)
    }
    pub fn properties(&self, read: impl FnMut(&str) -> Option<String>) -> Value {
        self.profile.properties(self.embedded, read)
    }
    pub fn attributes(&self) -> &[Value] {
        &self.attributes
    }
    pub fn map(&self) -> &Value {
        &self.map
    }
    pub fn map_revision(&self) -> u64 {
        self.revision
    }
    pub fn state(&self) -> Value {
        valetudo_robot::robot_state(Value::Array(self.attributes.clone()), self.map.clone())
    }
    pub fn drain_updates(&mut self) -> impl Iterator<Item = Update> + '_ {
        self.updates.drain(..)
    }
    pub async fn handle(&mut self, event: Event) -> Result<Option<Event>> {
        match event {
            Event::Connected(_) => {
                self.connection_polls
                    .push_back(Instant::now() + Duration::from_millis(3500));
            }
            Event::Packet(ref frame) => {
                let dto = Packet::decode(frame)?.parse()?;
                if dto.get("work_status").is_some() {
                    self.apply(&dto)
                } else if dto.get("zones").is_some() {
                    self.upload("evt_active_zones", &dto)?
                } else if dto != "SKIP"
                    && dto.get("error_type").is_none()
                    && dto.get("dust_collection_count").is_none()
                {
                    return Ok(Some(event));
                }
            }
            Event::Upload(kind, data) => self.upload(&kind, &data)?,
            Event::PollMap => self.poll_map().await?,
            Event::PublishMap => self.publish_map(),
            other => return Ok(Some(other)),
        }
        Ok(None)
    }
    async fn exchange(&self, kind: u8, data: &[u8]) -> Result<Vec<u8>> {
        Ok(self
            .client
            .request(&Packet::vacuum(kind, data), None)
            .await?)
    }
    async fn action(&self, code: u8) -> Result<Value> {
        let data = match (self.legacy, code) {
            (true, 1) => vec![0x32, 1],
            (true, 0x20) => vec![0x32, 8],
            (true, 0x27) => vec![0x35, 0x12],
            (true, 0x90) => vec![0x32, 5],
            _ => payload(code, &[]),
        };
        let frame = self.exchange(3, &data).await?;
        Ok(Packet::decode(&frame)?.parse()?)
    }
    async fn status_dto(&self) -> Result<Value> {
        let dto = self.action(1).await?;
        if dto.get("work_status").is_none() {
            return Err(Error::Invalid("Invalid response from robot"));
        }
        Ok(dto)
    }
    pub async fn poll_state(&mut self) -> Result<()> {
        let dto = self.action(1).await?;
        if dto.get("work_status").is_some() {
            self.apply(&dto)
        }
        Ok(())
    }
    async fn set(&self, code: u8, data: &[u8]) -> Result<()> {
        self.exchange(2, &payload(code, data)).await?;
        Ok(())
    }
    async fn legacy_set(&self, code: u8, data: &[u8]) -> Result<()> {
        self.exchange(2, &[&[0x22, code][..], data].concat())
            .await?;
        Ok(())
    }
    async fn checked_set(&self, code: u8, data: &[u8], message: &'static str) -> Result<()> {
        let frame = self.exchange(2, &payload(code, data)).await?;
        if Packet::decode(&frame)?.payload.get(3) != Some(&0) {
            return Err(Error::Invalid(message));
        }
        Ok(())
    }
}
fn array(v: &Value) -> Result<&[Value]> {
    v.as_array()
        .map(Vec::as_slice)
        .ok_or(Error::Invalid("Expected array"))
}
fn byte(v: &Value) -> Result<u8> {
    v.as_u64()
        .and_then(|n| n.try_into().ok())
        .ok_or(Error::Invalid("Expected byte"))
}
fn text(v: &Value) -> String {
    match v {
        Value::Null => "undefined".into(),
        Value::String(s) => s.clone(),
        _ => v.to_string(),
    }
}

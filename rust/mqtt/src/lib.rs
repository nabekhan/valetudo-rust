//! Valetudo MQTT controller for the selected robot.
#![forbid(unsafe_code)]
mod connection;
mod discovery;
mod state;
mod tls;
mod topics;

pub use connection::broker_allowed;
use connection::{Closing, Connection, Notice};
use rumqttc::{Publish, QoS};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    hash::{DefaultHasher, Hash, Hasher},
    time::{Duration, Instant},
};
pub use topics::Command;
use topics::Topics;
use valetudo_robot::DynRobot;

#[derive(Default)]
struct Stats {
    sent: u64,
    received: u64,
    bytes_sent: u64,
    bytes_received: u64,
    connects: u64,
    disconnects: u64,
    reconnects: u64,
    errors: u64,
}

#[derive(Default, Clone, Copy, PartialEq, Eq)]
enum Phase {
    #[default]
    Disconnected,
    Subscribing,
    Announcing,
    Ready,
    Lost,
    Alert(Option<Instant>),
}

impl Phase {
    fn homie(self) -> &'static str {
        match self {
            Self::Disconnected => "disconnected",
            Self::Subscribing | Self::Announcing => "init",
            Self::Ready => "ready",
            Self::Lost => "lost",
            Self::Alert(_) => "alert",
        }
    }
}

type MapResult = std::io::Result<(Vec<u8>, Vec<u8>)>;

struct Session {
    connection: Connection,
    topics: Topics,
    cache: HashMap<String, u64>,
    pending: VecDeque<Publish>,
    pending_bytes: usize,
    dirty: HashSet<String>,
    last_refresh: Option<Instant>,
    last_commands: HashMap<String, String>,
    prepared: VecDeque<(&'static str, Vec<u8>)>,
    revision: Option<u64>,
    segments: Value,
    consumables: Option<Value>,
    maps: Option<tokio::sync::oneshot::Receiver<MapResult>>,
}

/// One controller per robot, driven by the server tick. Disabled until explicitly configured.
#[derive(Default)]
pub struct Controller {
    config: Value,
    identity: Option<(String, String, String)>,
    session: Option<Session>,
    closing: Option<Closing>,
    state: Phase,
    stats: Stats,
}

impl Controller {
    #[must_use]
    pub fn status(&self) -> Value {
        let s = &self.stats;
        json!({"state":self.state.homie(),"stats":{
            "messages":{"count":{"received":s.received,"sent":s.sent},"bytes":{"received":s.bytes_received,"sent":s.bytes_sent}},
            "connection":{"connects":s.connects,"disconnects":s.disconnects,"reconnects":s.reconnects,"errors":s.errors}
        }})
    }

    /// Publish an event-store change without polling firmware again. A full
    /// refresh can itself raise consumable events.
    pub fn publish_events(&mut self, events: &Value) {
        if self.state == Phase::Ready
            && let Some(session) = &mut self.session
        {
            for (topic, payload) in session.topics.event_readings(events) {
                session.send(topic, payload, true, &mut self.stats);
            }
        }
    }

    /// Take the optional consumable reading from the latest refresh for
    /// simulators that cannot raise events themselves.
    pub fn take_consumables(&mut self) -> Option<Value> {
        self.session.as_mut()?.consumables.take()
    }

    /// Wake the host for broker messages and completed map jobs between refresh ticks.
    pub async fn notified(&self) {
        match &self.session {
            Some(session) => session.connection.wake.notified().await,
            None => std::future::pending().await,
        }
    }

    fn stop(&mut self) -> Option<Closing> {
        let state = std::mem::take(&mut self.state);
        let session = self.session.take()?;
        self.stats.disconnects += 1;
        Some(session.connection.close(&session.topics, state))
    }

    pub async fn shutdown(&mut self) {
        if let Some(task) = self.stop().or_else(|| self.closing.take())
            && let Ok((sent, bytes)) = task.await
        {
            self.stats.sent += sent;
            self.stats.bytes_sent += bytes;
        }
        self.identity = None;
    }

    fn configure(
        &mut self,
        config: &Value,
        id: &str,
        name: &str,
        hostname: &str,
        robot: &DynRobot,
    ) {
        if self.config == *config
            && self
                .identity
                .as_ref()
                .is_some_and(|(a, b, c)| a == id && b == name && c == hostname)
        {
            return;
        }
        // A broker may disconnect one of two clients sharing the same client ID.
        // Finish the old unsubscribe sequence before opening the replacement.
        if let Some(task) = self.stop() {
            self.closing = Some(task);
            self.identity = None;
        }
        if let Some(closing) = &mut self.closing {
            match closing.try_recv() {
                Ok((sent, bytes)) => {
                    self.stats.sent += sent;
                    self.stats.bytes_sent += bytes;
                }
                Err(tokio::sync::oneshot::error::TryRecvError::Empty) => return,
                Err(_) => self.stats.errors += 1,
            }
            self.closing = None;
        }
        self.config = config.clone();
        self.identity = Some((id.into(), name.into(), hostname.into()));
        if config["enabled"] != true {
            return;
        }
        let mut topics = Topics::new(config, id, name, hostname);
        topics.select(robot);
        let Some(connection) = Connection::open(config, id, &topics) else {
            self.state = Phase::Alert(None);
            self.stats.errors += 1;
            return;
        };
        self.session = Some(Session {
            connection,
            topics,
            cache: HashMap::new(),
            pending: VecDeque::new(),
            pending_bytes: 0,
            dirty: HashSet::new(),
            last_refresh: None,
            last_commands: HashMap::new(),
            prepared: VecDeque::new(),
            revision: None,
            segments: Value::Null,
            consumables: None,
            maps: None,
        });
    }

    /// Apply configuration changes and return validated PUT requests to the host dispatcher.
    /// Call on the Tokio runtime, regularly and after attribute changes.
    pub fn sync(
        &mut self,
        config: &Value,
        system_id: &str,
        friendly_name: &str,
        hostname: &str,
        robot: &mut DynRobot,
        events: &Value,
    ) -> Vec<Command> {
        self.configure(config, system_id, friendly_name, hostname, robot);
        let Some(session) = &mut self.session else {
            return Vec::new();
        };
        let stats = &mut self.stats;
        for _ in 0..64 {
            let Ok(notice) = session.connection.rx.try_recv() else {
                break;
            };
            match notice {
                Notice::Connected => {
                    stats.connects += 1;
                    self.state = session.initialize(stats);
                }
                Notice::Subscribed(grants) if self.state == Phase::Subscribing => {
                    session.topics.denied = session
                        .topics
                        .subscriptions()
                        .into_iter()
                        .zip(grants)
                        .filter_map(|(topic, grant)| {
                            (grant == rumqttc::SubscribeReasonCode::Failure).then_some(topic)
                        })
                        .collect();
                    self.state = session.describe(robot, stats);
                }
                Notice::Subscribed(_) | Notice::Unsubscribed => {}
                Notice::Lost | Notice::Closed => {
                    if matches!(notice, Notice::Lost) {
                        stats.errors += 1;
                    }
                    session.maps = None;
                    session.prepared.clear();
                    // Only a ready session may dispatch its final batch. Never
                    // authorize pending commands against the next session's grants.
                    let ready = self.state == Phase::Ready;
                    self.state = Phase::Lost;
                    if ready {
                        return session.commands(robot, events, stats);
                    }
                    session.pending.clear();
                    session.pending_bytes = 0;
                }
                Notice::Rejected => self.state = session.alert(stats),
                Notice::Reconnecting => stats.reconnects += 1,
                Notice::Message(msg) => {
                    stats.received += 1;
                    stats.bytes_received +=
                        (2 + msg.topic.len()
                            + msg.payload.len()
                            + if msg.pkid == 0 { 0 } else { 2 }) as u64;
                    // A persistent broker may send queued QoS 1 commands immediately
                    // after CONNACK, before we have even sent our SUBSCRIBE.
                    if !msg.retain
                        && matches!(
                            self.state,
                            Phase::Subscribing | Phase::Announcing | Phase::Ready
                        )
                    {
                        session.queue(msg, stats);
                    }
                }
            }
        }
        if matches!(self.state,Phase::Alert(Some(deadline)) if Instant::now()>=deadline) {
            self.state = session.initialize(stats);
        }
        if self.state == Phase::Announcing && session.connection.drained() {
            self.state = if session.announce("ready", stats) {
                Phase::Ready
            } else {
                session.alert(stats)
            };
        }
        if self.state != Phase::Ready {
            return Vec::new();
        }
        let actions = session.commands(robot, events, stats);
        let full = session
            .last_refresh
            .is_none_or(|last| last.elapsed() >= Duration::from_secs(30));
        if full {
            session.last_refresh = Some(Instant::now());
            // As in RobotMqttHandle.refresh, a failed poll still allows the
            // latest cached attributes and independent getters to be read.
            let _ = robot.0.poll_state();
        }
        if session
            .topics
            .observe_status(&robot.0.identity()["modelDetails"], &robot.0.attributes())
        {
            self.state = if session.announce("init", stats) {
                session.describe(robot, stats)
            } else {
                session.alert(stats)
            };
            if full {
                session
                    .dirty
                    .extend(robot.0.capabilities().iter().map(|name| (*name).to_owned()));
            }
            return actions;
        }
        session.refresh(robot, events, full, stats);
        actions
    }

    /// A setter failure must never be reflected as a successful Homie command.
    pub fn complete(&mut self, command: Command, success: bool) {
        let Some(session) = &mut self.session else {
            return;
        };
        // ValetudoEventsNodeMqttHandle catches interaction errors internally.
        // Its command property reflects receipt even if the event handler failed.
        if !success && !command.path.starts_with("/api/v2/events/") {
            return;
        }
        if let Some((topic, payload)) = command.echo {
            session.echo(topic, payload, &mut self.stats);
        }
        if let Some(path) = command.path.strip_prefix("/api/v2/robot/capabilities/") {
            session
                .dirty
                .insert(path.split('/').next().unwrap_or_default().to_owned());
        }
        session.connection.wake.notify_one();
    }
}

impl Session {
    fn queue(&mut self, mut msg: Publish, stats: &mut Stats) {
        // Keep the previous worst-case payload budget (64 maximum packets).
        // A sync batch is not a limit on how many small messages may arrive
        // while waiting for SUBACK or for the broker to acknowledge discovery.
        const MAX_BYTES: usize = 64 * 256 * 1024;
        const MAX_MESSAGES: usize = 1024;
        let size = msg.topic.len() + msg.payload.len();
        if self.pending.len() >= MAX_MESSAGES || size > MAX_BYTES - self.pending_bytes {
            stats.errors += 1;
            return;
        }
        // A short slice can otherwise retain a large shared transport buffer.
        msg.payload = msg.payload.to_vec().into();
        self.pending_bytes += size;
        self.pending.push_back(msg);
    }

    fn commands(
        &mut self,
        robot: &mut DynRobot,
        events: &Value,
        stats: &mut Stats,
    ) -> Vec<Command> {
        let mut result = Vec::new();
        self.pending_bytes = 0;
        while let Some(msg) = self.pending.pop_front() {
            let Ok(payload) = std::str::from_utf8(&msg.payload) else {
                continue;
            };
            let command = self.topics.command(&msg.topic, payload, robot);
            if msg.topic
                == self
                    .topics
                    .topic("ValetudoEvents/valetudo_events/interact/set")
                && !self.topics.denied.contains(&msg.topic)
                && !command.as_ref().is_some_and(|command| {
                    events.as_array().into_iter().flatten().any(|event| {
                        event["id"].as_str().is_some_and(|id| {
                            command.path == format!("/api/v2/events/{id}/interact")
                        })
                    })
                })
            {
                // The upstream setter warns and returns normally for unknown IDs.
                self.echo(
                    self.topics.topic("ValetudoEvents/valetudo_events/interact"),
                    payload.to_owned(),
                    stats,
                );
            } else if let Some(command) = command {
                result.push(command);
            }
        }
        result
    }

    fn echo(&mut self, topic: String, payload: String, stats: &mut Stats) {
        self.last_commands.insert(topic.clone(), payload.clone());
        self.send(topic, payload, false, stats);
    }

    fn send(&mut self, topic: String, value: String, retain: bool, stats: &mut Stats) -> bool {
        // MQTT.js counts JavaScript string length (UTF-16 units), but uses
        // Buffer.length for binary data.
        let length = value.encode_utf16().count();
        self.publish(topic, value.into_bytes(), length, retain, stats)
    }

    fn publish(
        &mut self,
        topic: String,
        value: Vec<u8>,
        length: usize,
        retain: bool,
        stats: &mut Stats,
    ) -> bool {
        let mut hash = DefaultHasher::new();
        value.hash(&mut hash);
        let digest = hash.finish();
        if self.cache.get(&topic) == Some(&digest) {
            return true;
        }
        let qos = if topic.ends_with("/$state") {
            QoS::AtMostOnce
        } else {
            QoS::AtLeastOnce
        };
        if !self.connection.publish(&topic, qos, retain, value) {
            return false;
        }
        stats.sent += 1;
        stats.bytes_sent += length as u64;
        self.cache.insert(topic, digest);
        true
    }

    fn announce(&mut self, state: &str, stats: &mut Stats) -> bool {
        self.send(self.topics.topic("$state"), state.into(), true, stats)
    }

    fn alert(&mut self, stats: &mut Stats) -> Phase {
        stats.errors += 1;
        self.pending.clear();
        self.pending_bytes = 0;
        self.announce("alert", stats);
        Phase::Alert(Some(Instant::now() + Duration::from_secs(3)))
    }

    fn initialize(&mut self, stats: &mut Stats) -> Phase {
        self.cache.clear();
        self.last_refresh = None;
        self.revision = None;
        self.maps = None;
        self.prepared.clear();
        if self.announce("init", stats) && self.connection.subscribe(&self.topics) {
            Phase::Subscribing
        } else {
            self.alert(stats)
        }
    }

    fn describe(&mut self, robot: &DynRobot, stats: &mut Stats) -> Phase {
        if self
            .topics
            .metadata()
            .into_iter()
            .chain(self.topics.discovery(robot))
            .all(|(topic, value)| self.send(topic, value, true, stats))
        {
            Phase::Announcing
        } else {
            self.alert(stats)
        }
    }

    fn refresh(&mut self, robot: &mut DynRobot, events: &Value, full: bool, stats: &mut Stats) {
        self.refresh_map(robot, stats);
        if full {
            for (topic, value) in self.last_commands.clone() {
                self.send(topic, value, false, stats);
            }
        }
        let (mut messages, mut consumables) =
            self.topics.readings(robot, events, &self.segments, full);
        if !full && !self.dirty.is_empty() {
            let (extra, items) = self
                .topics
                .capability_readings(robot, |cap| self.dirty.contains(cap));
            messages.extend(extra);
            consumables = items;
        }
        self.dirty.clear();
        if consumables.is_some() {
            self.consumables = consumables;
        }
        for (topic, payload) in messages {
            self.send(topic, payload, true, stats);
        }
    }

    fn refresh_map(&mut self, robot: &mut DynRobot, stats: &mut Stats) {
        let revision = robot.revision();
        if let Some(rx) = &mut self.maps {
            use tokio::sync::oneshot::error::TryRecvError;
            match rx.try_recv() {
                Ok(Ok((raw, png))) => {
                    self.maps = None;
                    if self.revision == Some(revision) {
                        self.prepared
                            .extend([("map-data", raw), ("map-data-hass", png)]);
                    }
                }
                Err(TryRecvError::Empty) => {}
                _ => {
                    self.maps = None;
                    self.revision = None;
                    stats.errors += 1;
                }
            }
        }
        if self.revision == Some(revision) {
            // Never recompress in a tight loop when a slow broker cannot
            // accept the second half of the pair. PUBACK wakes the host.
            while !self.prepared.is_empty() && self.connection.writable() {
                let (suffix, data) = self.prepared.pop_front().unwrap();
                let len = data.len();
                let topic = self.topics.topic(&format!("MapData/{suffix}"));
                if !self.publish(topic, data, len, true, stats) {
                    stats.errors += 1;
                }
            }
        } else if self.maps.is_none() {
            self.prepared.clear();
            let map = robot.0.map();
            self.segments = state::segments(&map);
            self.revision = Some(revision);
            if map.is_null() {
                return;
            }
            let (tx, rx) = tokio::sync::oneshot::channel();
            self.maps = Some(rx);
            let wake = self.connection.wake.clone();
            tokio::task::spawn_blocking(move || {
                let result = state::maps(&map, || tx.is_closed());
                if tx.send(result).is_ok() {
                    wake.notify_one();
                }
            });
        }
    }
}

#[cfg(all(test, feature = "simulator"))]
mod tests;

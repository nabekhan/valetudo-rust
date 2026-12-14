//! The event loop is the only owner of the broker transport.
use crate::{Phase, topics::Topics};
use rumqttc::{
    AsyncClient, ConnectionError, Event, Incoming, LastWill, MqttOptions, Outgoing, Publish, QoS,
    StateError, SubscribeFilter, SubscribeReasonCode,
};
use serde_json::Value;
use std::{
    collections::{HashMap, HashSet, VecDeque},
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{
    sync::{Notify, mpsc, oneshot},
    task::JoinHandle,
    time::{Instant, timeout_at},
};

/// Check an application broker destination without performing DNS or network I/O.
/// DNS names need explicit permission even when they currently resolve to loopback.
pub fn broker_allowed(config: &Value, allow_remote: bool) -> bool {
    if config["enabled"] != true {
        return true;
    }
    let connection = &config["connection"];
    let Some(host) = connection["host"].as_str() else {
        return false;
    };
    if !matches!(connection["port"].as_u64(), Some(1..=65535)) {
        return false;
    }
    let local = match host.parse::<std::net::IpAddr>() {
        Ok(ip) => ip.is_loopback(),
        Err(_) if allow_remote && rustls::pki_types::DnsName::try_from(host).is_ok() => false,
        Err(_) => return false,
    };
    if !local && !allow_remote {
        return false;
    }
    let tls = &connection["tls"];
    if tls["enabled"] != true {
        return true;
    }
    if tls["ignoreCertificateErrors"] == true {
        return local;
    }
    allow_remote || tls["ca"].as_str().is_some_and(|ca| !ca.trim().is_empty())
}

fn options(config: &Value, system_id: &str, topics: &Topics) -> Option<MqttOptions> {
    let connection = &config["connection"];
    let host = connection["host"].as_str().filter(|s| !s.is_empty())?;
    let port = u16::try_from(connection["port"].as_u64()?).ok()?;
    if system_id.len() > 65000
        || system_id.contains('\0')
        || topics.id.len() > 32000
        || topics.base.len() + topics.id.len() > 65000
        || port == 0
        || topics.base.contains(['#', '+', '\0'])
    {
        return None;
    }
    let mut options = MqttOptions::new(format!("valetudo_{system_id}"), host, port);
    options
        .set_clean_session(false)
        .set_keep_alive(Duration::from_secs(60))
        .set_max_packet_size(256 * 1024, 8 * 1024 * 1024)
        .set_last_will(LastWill::new(
            topics.topic("$state"),
            "lost",
            QoS::AtLeastOnce,
            true,
        ));
    let credentials = &connection["authentication"]["credentials"];
    if credentials["enabled"] == true {
        let username = credentials["username"].as_str()?;
        let password = credentials["password"].as_str().unwrap_or_default();
        if username.len() > u16::MAX as usize
            || password.len() > u16::MAX as usize
            || username.contains('\0')
        {
            return None;
        }
        options.set_credentials(username, password);
    }
    if connection["tls"]["enabled"] == true {
        options.set_transport(crate::tls::transport(connection)?);
    }
    Some(options)
}

pub(crate) enum Notice {
    Connected,
    Subscribed(Vec<SubscribeReasonCode>),
    Lost,
    Closed,
    Reconnecting,
    Rejected,
    Unsubscribed,
    Message(Publish),
}

// Bound queued payloads as well as the request count. Allow a single large
// map through an empty queue. Track PUBACKs so "ready" cannot overtake discovery.
#[derive(Default)]
struct Window {
    online: bool,
    queued: VecDeque<usize>,
    inflight: HashMap<u16, usize>,
    bytes: usize,
    waiting: bool,
}

const BUFFER_LIMIT: usize = 1024 * 1024;

impl Window {
    fn idle(&self) -> bool {
        self.queued.is_empty() && self.inflight.is_empty()
    }

    fn wake_if_drained(&mut self, notify: &Notify) {
        if self.waiting && self.idle() {
            self.waiting = false;
            notify.notify_one();
        }
    }

    fn written(&mut self, id: u16) {
        if let Some(size) = self.queued.pop_front() {
            if id == 0 {
                self.bytes -= size;
            } else {
                self.inflight.insert(id, size);
            }
        }
    }

    fn acknowledged(&mut self, id: u16) {
        if let Some(size) = self.inflight.remove(&id) {
            self.bytes -= size;
        }
    }
}

pub(crate) struct Connection {
    client: AsyncClient,
    pub rx: mpsc::Receiver<Notice>,
    pub wake: Arc<Notify>,
    window: Arc<Mutex<Window>>,
    task: JoinHandle<()>,
}

pub(crate) type Closing = oneshot::Receiver<(u64, u64)>;

impl Connection {
    pub fn open(config: &Value, system_id: &str, topics: &Topics) -> Option<Self> {
        Self::with_ack_timeout(config, system_id, topics, Duration::from_secs(30))
    }

    pub(super) fn with_ack_timeout(
        config: &Value,
        system_id: &str,
        topics: &Topics,
        ack_timeout: Duration,
    ) -> Option<Self> {
        let (client, mut event_loop) = AsyncClient::new(options(config, system_id, topics)?, 1024);
        let (tx, rx) = mpsc::channel(64);
        let expected = topics.subscriptions().len();
        let window = Arc::new(Mutex::new(Window::default()));
        let outgoing = Arc::clone(&window);
        let wake = Arc::new(Notify::new());
        let notify = Arc::clone(&wake);
        let task = tokio::spawn(async move {
            let mut subscribing = None;
            let mut unsubscribing = HashSet::new();
            let mut deadline = None;
            loop {
                // Only receipt of an acknowledgement restarts this deadline.
                // Unrelated traffic must not conceal a stalled subscription.
                let waiting = subscribing.is_some() || event_loop.state.inflight() > 0;
                let event = if waiting {
                    let until = *deadline.get_or_insert_with(|| Instant::now() + ack_timeout);
                    timeout_at(until, event_loop.poll())
                        .await
                        .unwrap_or(Err(ConnectionError::NetworkTimeout))
                } else {
                    event_loop.poll().await
                };
                let message = match event {
                    Ok(Event::Incoming(Incoming::ConnAck(_))) => {
                        outgoing.lock().unwrap().online = true;
                        Notice::Connected
                    }
                    Ok(Event::Incoming(Incoming::Publish(msg))) => Notice::Message(msg),
                    Ok(Event::Outgoing(Outgoing::Subscribe(id))) => {
                        subscribing = Some(id);
                        continue;
                    }
                    Ok(Event::Incoming(Incoming::SubAck(ack))) if subscribing == Some(ack.pkid) => {
                        subscribing = None;
                        deadline = None;
                        if ack.return_codes.len() == expected {
                            Notice::Subscribed(ack.return_codes)
                        } else {
                            Notice::Rejected
                        }
                    }
                    Ok(Event::Outgoing(Outgoing::Publish(id))) => {
                        let mut window = outgoing.lock().unwrap();
                        window.written(id);
                        window.wake_if_drained(&notify);
                        continue;
                    }
                    Ok(Event::Incoming(Incoming::PubAck(ack))) => {
                        let mut window = outgoing.lock().unwrap();
                        deadline = None;
                        window.acknowledged(ack.pkid);
                        window.wake_if_drained(&notify);
                        continue;
                    }
                    Ok(Event::Outgoing(Outgoing::Unsubscribe(id))) => {
                        unsubscribing.insert(id);
                        continue;
                    }
                    Ok(Event::Incoming(Incoming::UnsubAck(ack)))
                        if unsubscribing.remove(&ack.pkid) =>
                    {
                        Notice::Unsubscribed
                    }
                    Ok(Event::Outgoing(Outgoing::Disconnect)) => break,
                    Ok(_) => continue,
                    Err(error) => {
                        *outgoing.lock().unwrap() = Window::default();
                        subscribing = None;
                        unsubscribing.clear();
                        deadline = None;
                        // rumqttc reads several frames per poll. If the batch ends
                        // at EOF, valid publications can still be in the event
                        // queue even though poll returned an error.
                        while let Some(event) = event_loop.state.events.pop_front() {
                            if let Event::Incoming(Incoming::Publish(msg)) = event {
                                if tx.send(Notice::Message(msg)).await.is_err() {
                                    return;
                                }
                                notify.notify_one();
                            }
                        }
                        // A resumed broker may have commands for us. Its last
                        // retained state will be rebuilt from the current robot,
                        // so do not replay the old queue (especially stale ready).
                        event_loop.clean();
                        event_loop.pending.clear();
                        event_loop.state =
                            rumqttc::MqttState::new(event_loop.mqtt_options.inflight(), false);
                        let notice = if matches!(
                            error,
                            ConnectionError::MqttState(StateError::ConnectionAborted)
                        ) {
                            Notice::Closed
                        } else {
                            Notice::Lost
                        };
                        if tx.send(notice).await.is_err() {
                            break;
                        }
                        notify.notify_one();
                        tokio::time::sleep(Duration::from_secs(3)).await;
                        Notice::Reconnecting
                    }
                };
                if tx.send(message).await.is_err() {
                    break;
                }
                notify.notify_one();
            }
        });
        Some(Self {
            client,
            rx,
            task,
            window,
            wake,
        })
    }

    pub fn subscribe(&self, topics: &Topics) -> bool {
        let filters = topics
            .subscriptions()
            .into_iter()
            .map(|s| SubscribeFilter::new(s, QoS::AtLeastOnce));
        self.window.lock().unwrap().online && self.client.try_subscribe_many(filters).is_ok()
    }

    pub fn publish(&self, topic: &str, qos: QoS, retain: bool, value: Vec<u8>) -> bool {
        let mut window = self.window.lock().unwrap();
        let size = topic.len() + value.len() + 4;
        if !window.online || window.bytes > BUFFER_LIMIT || size > 8 * 1024 * 1024 {
            return false;
        }
        if self.client.try_publish(topic, qos, retain, value).is_err() {
            return false;
        }
        window.queued.push_back(size);
        window.bytes += size;
        true
    }

    pub fn writable(&self) -> bool {
        let mut window = self.window.lock().unwrap();
        if window.bytes > BUFFER_LIMIT {
            window.waiting = true;
            return false;
        }
        window.online
    }

    pub fn drained(&self) -> bool {
        let mut window = self.window.lock().unwrap();
        window.waiting = !window.idle();
        window.online && !window.waiting
    }

    pub(super) fn close(mut self, topics: &Topics, phase: Phase) -> Closing {
        let state = topics.topic("$state");
        let subscriptions = topics.active_subscriptions();
        let (tx, rx) = oneshot::channel();
        tokio::spawn(async move {
            let mut sent = 0;
            let mut bytes = 0;
            let shutdown = async {
                if !self.window.lock().unwrap().online {
                    return;
                }
                // A large unacknowledged map can fill the telemetry budget.
                // Queue the whole Homie shutdown sequence on the client,
                // including the transition to init before unsubscribing.
                if matches!(phase, Phase::Ready | Phase::Alert(_)) {
                    if self
                        .client
                        .publish(&state, QoS::AtMostOnce, true, "init")
                        .await
                        .is_err()
                    {
                        return;
                    }
                    sent += 1;
                    bytes += 4;
                }
                let mut pending = 0;
                for topic in subscriptions {
                    if self.client.unsubscribe(topic).await.is_ok() {
                        pending += 1;
                    }
                }
                while pending > 0 {
                    match self.rx.recv().await {
                        Some(Notice::Unsubscribed) => pending -= 1,
                        Some(Notice::Lost | Notice::Closed) | None => return,
                        _ => {}
                    }
                }
                // Homie finishes deconfiguration first. HA only recognizes lost.
                for message in ["disconnected", "lost", "disconnected"] {
                    if self
                        .client
                        .publish(&state, QoS::AtMostOnce, true, message)
                        .await
                        .is_err()
                    {
                        return;
                    }
                    sent += 1;
                    bytes += message.len() as u64;
                }
                let _ = self.client.disconnect().await;
                let _ = (&mut self.task).await;
            };
            let _ = tokio::time::timeout(Duration::from_millis(1500), shutdown).await;
            self.task.abort();
            let _ = tx.send((sent, bytes));
        });
        rx
    }
}

impl Drop for Connection {
    fn drop(&mut self) {
        self.task.abort();
    }
}

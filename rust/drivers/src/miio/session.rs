use super::{
    Config, Error, Event, Interface, Model, Options,
    adapter::{Reply, truthy},
    local_id, now_ms,
};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, VecDeque},
    io,
    net::{SocketAddr, SocketAddrV4},
    time::Duration,
};
use tokio::{
    net::UdpSocket,
    sync::{mpsc, oneshot},
    task::JoinHandle,
    time::{Instant, sleep_until},
};
use valetudo_protocols::miio::{Codec, Stamp, hello};

const COMMAND_LIMIT: usize = 64;
const HANDSHAKE_INTERVAL: Duration = Duration::from_millis(300);
const LOCAL_TIMEOUT: Duration = Duration::from_millis(500);
const CLOUD_TIMEOUT: Duration = Duration::from_secs(2);
#[cfg(feature = "viomi")]
const VIOMI_TIMEOUT: Duration = Duration::from_secs(3);

/// Owns the receive loop. Dropping it also terminates outstanding requests.
pub struct Session {
    pub client: Client,
    pub events: mpsc::Receiver<Event>,
    local_addr: SocketAddr,
    cloud_addr: SocketAddr,
    task: JoinHandle<io::Result<()>>,
}

impl Session {
    pub async fn bind(model: Model, config: Config) -> io::Result<Self> {
        let local = Endpoint::bind(
            config.local_bind,
            Some(config.local_peer),
            config.device_id,
            config.local_secret,
        )
        .await?;
        let cloud = Endpoint::bind(
            config.cloud_bind,
            None,
            config.device_id,
            config.cloud_secret,
        )
        .await?;
        let local_addr = local.socket.local_addr()?;
        let cloud_addr = cloud.socket.local_addr()?;
        let (tx, rx) = mpsc::channel(COMMAND_LIMIT);
        let (events, incoming) = mpsc::channel(128);
        let worker = Worker {
            model,
            local,
            cloud,
            events: Events {
                tx: events,
                deferred: VecDeque::new(),
            },
            commands: rx,
            cloud_address: SocketAddrV4::new(
                config.advertised_ip,
                config.advertised_port.unwrap_or(cloud_addr.port()),
            ),
            prefix: config.upload_prefix(),
            token_provider: config
                .token_provider
                .unwrap_or_else(|| Box::new(move || config.local_secret)),
            connected: false,
            next_id: CloudIds(1),
            pending: HashMap::new(),
            polls: VecDeque::new(),
            handshake: Handshake::Initial(Instant::now()),
            queue: VecDeque::new(),
            active: None,
        };
        Ok(Self {
            client: Client {
                tx,
                model,
                device_id: config.device_id,
            },
            events: incoming,
            local_addr,
            cloud_addr,
            task: tokio::spawn(worker.run()),
        })
    }
    pub fn local_addr(&self) -> SocketAddr {
        self.local_addr
    }
    pub fn cloud_addr(&self) -> SocketAddr {
        self.cloud_addr
    }
    pub async fn shutdown(mut self) -> io::Result<()> {
        let _ = self.client.tx.send(Command::Shutdown).await;
        (&mut self.task).await.map_err(io::Error::other)?
    }
}
impl Drop for Session {
    fn drop(&mut self) {
        self.task.abort();
    }
}

#[derive(Clone)]
pub struct Client {
    device_id: u32,
    tx: mpsc::Sender<Command>,
    model: Model,
}

impl Client {
    pub fn device_id(&self) -> u32 {
        self.device_id
    }
    pub fn model(&self) -> Model {
        self.model
    }
    /// Auto selects cloud when connected, otherwise local. A cloud timeout affects
    /// subsequent calls only. Firmware errors are terminal on either interface.
    pub async fn command(
        &self,
        method: &str,
        params: Value,
        options: Options,
    ) -> Result<Value, Error> {
        let (done, rx) = oneshot::channel();
        let request = Request {
            message: json!({"method":method,"params":params}),
            options,
            done: Some(done),
        };
        self.tx
            .send(Command::Request(request))
            .await
            .map_err(|_| Error::Closed)?;
        rx.await.map_err(|_| Error::Closed)?
    }
    /// Queue a best-effort command in order. The worker still correlates replies,
    /// runs retries and detects a lost cloud connection after a timeout.
    #[cfg(feature = "dreame")]
    pub(crate) async fn notify(&self, method: &str, params: Value) {
        let _ = self
            .tx
            .send(Command::Request(Request {
                message: json!({"method":method,"params":params}),
                options: Options::default(),
                done: None,
            }))
            .await;
    }
    /// Answer a vendor extension request using its original ID, without creating
    /// an outstanding command. Err is the firmware-facing error object.
    pub async fn reply(&self, id: Value, result: Result<Value, Value>) -> Result<(), Error> {
        let (done, rx) = oneshot::channel();
        self.tx
            .send(Command::Reply { id, result, done })
            .await
            .map_err(|_| Error::Closed)?;
        rx.await.map_err(|_| Error::Closed)?
    }
}

enum Command {
    Request(Request),
    Reply {
        id: Value,
        result: Result<Value, Value>,
        done: oneshot::Sender<Result<(), Error>>,
    },
    Shutdown,
}

struct Request {
    message: Value,
    options: Options,
    done: Option<oneshot::Sender<Result<Value, Error>>>,
}

impl Request {
    fn complete(self, result: Result<Value, Error>) {
        if let Some(done) = self.done {
            let _ = done.send(result);
        }
    }
    fn fail(mut self, error: fn(Value) -> Error) {
        if let Some(done) = self.done {
            // Transport diagnostics reach the capability error response.
            // Keep the command shape, never echo a submitted Wi-Fi secret.
            if self.message["method"] == "miIO.config_router"
                && let Some(password) = self.message.pointer_mut("/params/passwd")
            {
                *password = json!("<redacted>");
            }
            let _ = done.send(Err(error(self.message)));
        }
    }
    fn retry(&mut self) -> Retry {
        if self.options.retries.is_some_and(|r| r > 100) {
            return Retry::Surrender;
        }
        let count = self.options.retries.map_or(0, |r| r + 1);
        self.options.retries = Some(count);
        if let Some(msg) = self.message.as_object_mut() {
            msg.remove("id");
        }
        if count >= 10 && count.is_multiple_of(10) {
            Retry::Refresh
        } else {
            Retry::Again
        }
    }
}
#[derive(PartialEq, Eq, Debug)]
enum Retry {
    Again,
    Refresh,
    Surrender,
}

struct Pending {
    request: Request,
    deadline: Instant,
}

struct Endpoint {
    socket: UdpSocket,
    peer: Option<SocketAddr>,
    device: u32,
    codec: Codec,
    stamp: Option<Stamp>,
}

impl Endpoint {
    async fn bind(
        addr: SocketAddr,
        peer: Option<SocketAddr>,
        device: u32,
        token: [u8; 16],
    ) -> io::Result<Self> {
        Ok(Self {
            socket: UdpSocket::bind(addr).await?,
            peer,
            device,
            codec: Codec::new(token),
            stamp: None,
        })
    }
    fn observe(&mut self, stamp: u32) {
        let now = now_ms();
        self.stamp = Some(Stamp {
            value: if stamp == 0 {
                (now / 1000) as u32
            } else {
                stamp
            },
            observed_ms: now,
        });
    }
    fn fresh(&self, now: u64) -> bool {
        self.stamp
            .is_some_and(|s| s.value != 0 && now.saturating_sub(s.observed_ms) < 120_000)
    }
    async fn send(&self, bytes: &[u8]) -> io::Result<()> {
        let addr = self
            .peer
            .ok_or_else(|| io::Error::from(io::ErrorKind::NotConnected))?;
        self.socket.send_to(bytes, addr).await?;
        Ok(())
    }
    async fn message(&self, msg: &Value) -> Result<(), Error> {
        let now = now_ms();
        let stamp = self
            .stamp
            .unwrap_or(Stamp {
                value: 0,
                observed_ms: now,
            })
            .at(now)?;
        let bytes = self.codec.encode(Some(msg), self.device, stamp)?;
        self.send(&bytes).await?;
        Ok(())
    }
}

// The initial handshake runs in the background. A forced refresh owns the
// local request slot until the next loopHandshake tick after a positive stamp.
#[derive(Clone, Copy)]
enum Handshake {
    Initial(Instant),
    Ready,
    Refresh(Instant),
    Acknowledged(Instant),
}

impl Handshake {
    fn deadline(self) -> Option<Instant> {
        match self {
            Self::Ready => None,
            Self::Initial(t) | Self::Refresh(t) | Self::Acknowledged(t) => Some(t),
        }
    }

    fn acknowledge(&mut self, stamp: u32) -> bool {
        if stamp == 0 {
            return false;
        }
        *self = match *self {
            Self::Initial(_) => Self::Ready,
            Self::Refresh(t) => Self::Acknowledged(t),
            _ => return false,
        };
        true
    }
}

struct CloudIds(u32);

impl CloudIds {
    fn take(&mut self) -> u32 {
        let id = self.0;
        self.0 = if id == i32::MAX as u32 { 1 } else { id + 1 };
        id
    }
}

struct Worker {
    model: Model,
    events: Events,
    commands: mpsc::Receiver<Command>,
    cloud_address: SocketAddrV4,
    prefix: String,
    local: Endpoint,
    cloud: Endpoint,
    token_provider: Box<dyn FnMut() -> [u8; 16] + Send>,
    connected: bool,
    next_id: CloudIds,
    pending: HashMap<u32, Pending>,
    polls: VecDeque<Instant>,
    handshake: Handshake,
    queue: VecDeque<Request>,
    active: Option<Pending>,
}

async fn wait_until(next: Option<Instant>) {
    match next {
        Some(deadline) => sleep_until(deadline).await,
        None => std::future::pending().await,
    }
}

// Never wait on a telemetry consumer to process a command reply. The
// consumer can itself be waiting for that reply in a vendor handler.
struct Events {
    tx: mpsc::Sender<Event>,
    deferred: VecDeque<Event>,
}

// One properties_changed datagram can expand into more than 128 ordered
// state deltas, sometimes with a map frame in the middle. Keep a bounded
// reserve for the reducer and connection state. Transient notifications
// and malformed packets must not exhaust it while firmware awaits an ACK.
const DELTA_RESERVE: usize = 32;

impl Events {
    fn emit(&mut self, event: Event) {
        while !self.deferred.is_empty() {
            let Ok(slot) = self.tx.try_reserve() else {
                break;
            };
            slot.send(self.deferred.pop_front().expect("nonempty buffer"));
        }
        if self.deferred.is_empty()
            && let Ok(slot) = self.tx.try_reserve()
        {
            slot.send(event);
            return;
        }
        if self.deferred.len() < DELTA_RESERVE
            && matches!(
                event,
                Event::State(_)
                    | Event::MapData(_)
                    | Event::LocalReady
                    | Event::CloudConnected
                    | Event::CloudDisconnected
                    | Event::PollState
                    | Event::PollMap
            )
        {
            self.deferred.push_back(event);
        } else if let Some(Event::Lagged(n)) = self.deferred.back_mut() {
            *n = n.saturating_add(1);
        } else {
            // At most one trailing loss marker beyond the reserve. A
            // later retained delta must never overtake the marker.
            self.deferred.push_back(Event::Lagged(1));
        }
    }
}

impl Worker {
    async fn run(mut self) -> io::Result<()> {
        let events = self.events.tx.clone();
        let mut local = vec![0; 65536];
        let mut cloud = vec![0; 65536];
        loop {
            self.timers();
            self.drive_local().await;
            self.tick_handshake().await?;
            let next = self
                .pending
                .values()
                .map(|p| p.deadline)
                .chain(self.active.as_ref().map(|p| p.deadline))
                .chain(self.handshake.deadline())
                .chain(self.polls.front().copied())
                .min();
            tokio::select! {
                Ok(slot) = events.reserve(), if !self.events.deferred.is_empty() => {
                    slot.send(self.events.deferred.pop_front().expect("nonempty buffer"));
                }
                packet = self.local.socket.recv_from(&mut local) => {
                    let (len, addr) = packet?;
                    self.receive(Interface::Local, addr, &local[..len]).await?;
                }
                packet = self.cloud.socket.recv_from(&mut cloud) => {
                    let (len, addr) = packet?;
                    self.receive(Interface::Cloud, addr, &cloud[..len]).await?;
                }
                command = self.commands.recv() => match command {
                    None | Some(Command::Shutdown) => return Ok(()),
                    Some(Command::Request(request)) => self.route(request).await,
                    Some(Command::Reply { id, result, done }) => {
                        let _ = done.send(self.reply(id, result).await);
                    }
                },
                () = wait_until(next) => {}
            }
        }
    }

    fn cloud_id(&mut self) -> u32 {
        loop {
            let id = self.next_id.take();
            if !self.pending.contains_key(&id) {
                return id;
            }
        }
    }

    async fn route(&mut self, mut req: Request) {
        // The channel bound alone does not cover commands already drained
        // into the retry queue or waiting for a cloud response.
        if self.pending.len() + self.queue.len() + usize::from(self.active.is_some())
            >= COMMAND_LIMIT
        {
            req.complete(Err(Error::Busy));
            return;
        }
        #[cfg(feature = "viomi")]
        if self.model.vendor() == super::Vendor::Viomi {
            req.options.timeout.get_or_insert(VIOMI_TIMEOUT);
        }
        match req.options.interface {
            Interface::Cloud if !self.connected => {
                req.fail(Error::Disconnected);
                return;
            }
            Interface::Local => {
                self.queue.push_back(req);
                return;
            }
            Interface::Auto if !self.connected => {
                self.queue.push_back(req);
                return;
            }
            _ => {}
        }
        let id = self.cloud_id();
        req.message["id"] = json!(id);
        let deadline = Instant::now() + req.options.timeout.unwrap_or(CLOUD_TIMEOUT);
        match self.cloud.message(&req.message).await {
            Ok(()) => {
                self.pending.insert(
                    id,
                    Pending {
                        request: req,
                        deadline,
                    },
                );
            }
            Err(err) => req.complete(Err(err)),
        }
    }

    // An already-running handshake returns immediately from RetryWrapper.handshake.
    // A newly forced handshake holds the local semaphore until its next 300ms tick.
    fn retry(&mut self, mut req: Request) {
        match req.retry() {
            Retry::Surrender => {
                req.fail(Error::Surrender);
                return;
            }
            Retry::Refresh => {
                self.local.codec = Codec::new((self.token_provider)());
                if matches!(self.handshake, Handshake::Ready) {
                    self.handshake = Handshake::Refresh(Instant::now());
                }
            }
            Retry::Again => {}
        }
        self.queue.push_front(req);
    }

    async fn drive_local(&mut self) {
        while self.active.is_none()
            && matches!(self.handshake, Handshake::Initial(_) | Handshake::Ready)
        {
            let Some(mut req) = self.queue.pop_front() else {
                return;
            };
            if req.done.as_ref().is_some_and(oneshot::Sender::is_closed) {
                continue;
            }
            let now = now_ms();
            if !self.local.fresh(now) {
                self.retry(req);
                continue;
            }
            req.message["id"] = json!(local_id(now));
            let deadline = Instant::now() + req.options.timeout.unwrap_or(LOCAL_TIMEOUT);
            match self.local.message(&req.message).await {
                Ok(()) => {
                    self.active = Some(Pending {
                        request: req,
                        deadline,
                    })
                }
                Err(err) => req.complete(Err(err)),
            }
        }
    }

    async fn tick_handshake(&mut self) -> io::Result<()> {
        let now = Instant::now();
        let next = now + HANDSHAKE_INTERVAL;
        self.handshake = match self.handshake {
            Handshake::Initial(t) if t <= now => Handshake::Initial(next),
            Handshake::Refresh(t) if t <= now => Handshake::Refresh(next),
            _ => return Ok(()),
        };
        self.local.send(&hello()).await
    }

    fn timers(&mut self) {
        let now = Instant::now();
        if matches!(self.handshake, Handshake::Acknowledged(t) if t <= now) {
            self.handshake = Handshake::Ready;
        }
        if let Some(p) = self.active.take_if(|p| p.deadline <= now) {
            self.retry(p.request);
        }
        let expired: Vec<_> = self.pending.extract_if(|_, p| p.deadline <= now).collect();
        if !expired.is_empty() && self.connected {
            self.connected = false;
            self.events.emit(Event::CloudDisconnected);
        }
        for (_, p) in expired {
            p.request.fail(Error::Timeout);
        }
        while self.polls.front().is_some_and(|t| *t <= now) {
            self.polls.pop_front();
            self.events.emit(Event::PollMap);
        }
    }

    async fn receive(
        &mut self,
        interface: Interface,
        addr: SocketAddr,
        bytes: &[u8],
    ) -> io::Result<()> {
        let cloud = interface == Interface::Cloud;
        let endpoint = if cloud {
            &mut self.cloud
        } else {
            &mut self.local
        };
        let packet = match endpoint.codec.decode(bytes) {
            Ok(packet) => packet,
            Err(err) => {
                self.events.emit(Event::InvalidPacket(interface, err));
                return Ok(());
            }
        };
        endpoint.peer = Some(addr);
        if packet.device_id != u32::MAX {
            endpoint.device = packet.device_id;
        }
        if let Some(msg) = packet.message.filter(|v| !v.is_null()) {
            endpoint.observe(packet.stamp);
            self.incoming(cloud, msg).await?;
        } else if cloud {
            if packet.stamp == 0 {
                let mut time = hello();
                time[12..16].copy_from_slice(&((now_ms() / 1000) as u32).to_be_bytes());
                endpoint.send(&time).await?;
            } else if endpoint.stamp.is_none_or(|s| s.value < packet.stamp) {
                endpoint.observe(packet.stamp);
                endpoint.send(bytes).await?;
            }
        } else {
            endpoint.observe(packet.stamp);
            if self.handshake.acknowledge(packet.stamp) {
                self.events.emit(Event::LocalReady);
            }
        }
        if cloud && !self.connected {
            self.connected = true;
            self.events.emit(Event::CloudConnected);
            self.polls
                .push_back(Instant::now() + Duration::from_secs(5));
        }
        Ok(())
    }

    async fn incoming(&mut self, cloud: bool, msg: Value) -> io::Result<()> {
        let id = &msg["id"];
        if truthy(id) && (msg.get("result").is_some() || msg.get("error").is_some()) {
            let Some(id) = id
                .as_u64()
                .and_then(|id| u32::try_from(id).ok())
                .or_else(|| {
                    let text = id.as_str()?;
                    let number: u32 = text.parse().ok()?;
                    (number.to_string() == text).then_some(number)
                })
            else {
                return Ok(());
            };
            let pending = if cloud {
                self.pending.remove(&id)
            } else {
                self.active.take_if(|p| p.request.message["id"] == id)
            };
            if let Some(p) = pending {
                let result = if let Some(error) = msg.get("error") {
                    Err(Error::Firmware {
                        message: error["message"].as_str().unwrap_or_default().to_owned(),
                        response: error.clone(),
                    })
                } else {
                    Ok(msg["result"].clone())
                };
                p.request.complete(result);
            }
        } else if cloud && !truthy(&msg["error"]) {
            let result = match self
                .model
                .dispatch(&msg, self.cloud_address, &self.prefix, |e| {
                    self.events.emit(e)
                }) {
                Reply::Silent => return Ok(()),
                Reply::Result(v) => Ok(v),
                #[cfg(feature = "roborock")]
                Reply::Error(v) => Err(v),
            };
            if let Err(err) = self.reply(id.clone(), result).await {
                match err {
                    Error::Protocol(err) => self
                        .events
                        .emit(Event::InvalidPacket(Interface::Cloud, err)),
                    other => return Err(io::Error::other(other)),
                }
            }
        }
        Ok(())
    }

    async fn reply(&mut self, mut id: Value, result: Result<Value, Value>) -> Result<(), Error> {
        if !truthy(&id) {
            id = json!(self.cloud_id())
        }
        let msg = match result {
            Ok(result) => json!({"id":id,"result":result}),
            Err(error) => json!({"id":id,"error":error}),
        };
        self.cloud.message(&msg).await
    }
}

#[cfg(all(
    test,
    feature = "roborock",
    feature = "dreame",
    feature = "viomi",
    feature = "midea"
))]
impl Client {
    pub(crate) fn replay(
        model: Model,
        replies: Vec<Value>,
    ) -> (Self, tokio::task::JoinHandle<Vec<Value>>) {
        let (tx, mut rx) = mpsc::channel(32);
        let task = tokio::spawn(async move {
            let mut trace = Vec::new();
            while let Some(command) = rx.recv().await {
                let Command::Request(request) = command else {
                    panic!("unexpected reply")
                };
                let reply = replies.get(trace.len()).cloned().unwrap_or(Value::Null);
                assert!(trace.len() < 64, "excessive commands in fixture");
                trace.push(json!([request.message, reply]));
                request.complete(Ok(reply));
            }
            trace
        });
        (
            Self {
                device_id: 123,
                model,
                tx,
            },
            task,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cloud_ids_include_max_then_wrap_to_one() {
        let mut ids = CloudIds(2_147_483_646);
        assert_eq!(
            [ids.take(), ids.take(), ids.take()],
            [2_147_483_646, 2_147_483_647, 1]
        );
    }

    #[test]
    fn retry_counter_matches_undefined_preincrement_and_strict_cutoff() {
        let mut req = Request {
            message: json!({"method":"probe"}),
            options: Options::default(),
            done: Some(oneshot::channel().0),
        };
        let mut refreshes = Vec::new();
        for attempt in 1..=103 {
            req.message["id"] = json!(attempt);
            match req.retry() {
                Retry::Surrender => {
                    assert_eq!(attempt, 103);
                    assert_eq!(req.message["id"], 103);
                    assert_eq!(refreshes, [11, 21, 31, 41, 51, 61, 71, 81, 91, 101]);
                    return;
                }
                Retry::Refresh => refreshes.push(attempt),
                Retry::Again => {}
            }
            assert!(req.message.get("id").is_none());
        }
        panic!("RetryWrapper must surrender after attempt 103");
    }

    #[tokio::test]
    async fn stamp_freshness_includes_zero_and_expiry_boundaries() {
        let mut ep = Endpoint::bind((std::net::Ipv4Addr::LOCALHOST, 0).into(), None, 1, [41; 16])
            .await
            .unwrap();
        assert!(!ep.fresh(500));
        ep.stamp = Some(Stamp {
            value: 0,
            observed_ms: 500,
        });
        assert!(!ep.fresh(500));
        ep.stamp = Some(Stamp {
            value: 1,
            observed_ms: 500,
        });
        assert!(ep.fresh(499));
        assert!(ep.fresh(120499));
        assert!(!ep.fresh(120500));
    }

    #[test]
    fn delta_reserve_preserves_order_and_bounds_loss_markers() {
        let (tx, mut rx) = mpsc::channel(1);
        let mut events = Events {
            tx,
            deferred: VecDeque::new(),
        };
        events.emit(Event::LocalReady);
        for i in 0..2000 {
            events.emit(Event::State(json!({"battery":i})));
        }
        assert_eq!(events.deferred.len(), DELTA_RESERVE + 1);
        assert_eq!(rx.try_recv().unwrap(), Event::LocalReady);
        for i in 0..DELTA_RESERVE {
            events.emit(Event::CloudConnected);
            assert_eq!(rx.try_recv().unwrap(), Event::State(json!({"battery":i})));
        }
        events.emit(Event::PollState);
        // The first new connection was also dropped while the remaining
        // 31 deltas and their loss marker still occupied the reserve.
        assert_eq!(
            rx.try_recv().unwrap(),
            Event::Lagged(2000 - DELTA_RESERVE as u64 + 1)
        );
        assert!(matches!(
            events.deferred.front(),
            Some(Event::CloudConnected)
        ));
        assert!(matches!(events.deferred.back(), Some(Event::PollState)));
    }
}

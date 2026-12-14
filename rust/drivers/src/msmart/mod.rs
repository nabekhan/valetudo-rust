//! MSmart local cloud. Firmware initiates both connections. Only a matching
//! UUID can complete a request, including when multiple clients are connected.
mod broker;
mod provision;
mod tls;
pub use tls::local_tls;
mod web;
pub use provision::provision;
use serde_json::{Value, json};
use std::{
    net::SocketAddr,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{
    net::TcpListener,
    sync::{mpsc, oneshot, watch},
    task::{JoinHandle, JoinSet},
    time::timeout,
};
use tokio_rustls::TlsAcceptor;
pub use tokio_rustls::rustls;
use uuid::Uuid;
use valetudo_protocols::msmart::Packet;
pub use web::{Registration, ota_routes};

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error("Failed to parse MSmart response: {0}")]
    Packet(#[from] valetudo_protocols::Error),
    #[error("Invalid hex in MSmart response")]
    Hex,
    #[error("Request with nonce {nonce} timed out")]
    Timeout { nonce: String, command: Value },
    #[error("Operation timed out after 15 seconds. Current state: {0}")]
    ProvisionTimeout(&'static str),
    #[error("MSmart command queue full")]
    Busy,
    #[error("MSmart session shut down")]
    Closed,
    #[error("Robot acknowledged provisioning with error code: 0x{0:x}")]
    Provision(u8),
    #[error("MSmart requires loopback addresses")]
    Address,
}
pub type Result<T> = std::result::Result<T, Error>;
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum Target {
    #[default]
    Device,
    Ai,
    Map,
}
#[derive(Debug, Default, Clone, Copy)]
pub struct Options {
    pub target: Target,
    pub timeout: Option<Duration>,
    pub fire_and_forget: bool,
}
#[derive(Debug)]
pub enum Event {
    Connected(String),
    Disconnected(String),
    Packet(Vec<u8>),
    Upload(String, Value),
    Tracking(Value, Value),
    PollMap,
    PublishMap,
}
struct Pending {
    nonce: String,
    reply: oneshot::Sender<Result<Vec<u8>>>,
}
#[derive(Default)]
struct Routing {
    pending: Option<Pending>,
    topics: std::collections::HashMap<Target, (String, mpsc::Sender<rumqttc::Packet>)>,
}
struct Shared {
    routing: Mutex<Routing>,
    timeout: Duration,
}
impl Shared {
    fn routing(&self) -> std::sync::MutexGuard<'_, Routing> {
        self.routing.lock().expect("MSmart routing lock")
    }
}
struct InFlight<'a>(&'a Shared);
impl Drop for InFlight<'_> {
    fn drop(&mut self) {
        self.0.routing().pending = None;
    }
}
type Completion = oneshot::Sender<Result<Option<Vec<u8>>>>;
struct Command {
    data: Value,
    options: Options,
    completion: Option<Completion>,
}

impl Shared {
    // The firmware accepts one outstanding request. Detached commands still
    // hold their place until an acknowledgement or timeout, just like JS.
    async fn run(self: Arc<Self>, mut queue: mpsc::Receiver<Command>) {
        while let Some(command) = queue.recv().await {
            let response = self.publish(command.data, command.options);
            if let Some(mut completion) = command.completion {
                tokio::select! {
                    biased;
                    _ = completion.closed() => continue,
                    result = response => { let _ = completion.send(result); }
                }
            } else {
                let _ = response.await;
            }
        }
    }
    async fn publish(&self, data: Value, options: Options) -> Result<Option<Vec<u8>>> {
        let nonce = Uuid::new_v4().to_string();
        let envelope = json!({
            "data": data,
            "nonce": nonce,
            "version": 1,
            "timestamp": (chrono::Utc::now().timestamp_millis() + 500) / 1000,
            "productId": "valetudo"
        });
        let (reply, rx) = oneshot::channel();
        let route = {
            let mut routing = self.routing();
            if !options.fire_and_forget {
                routing.pending = Some(Pending {
                    nonce: nonce.clone(),
                    reply,
                });
            }
            routing.topics.get(&options.target).cloned()
        };
        let _cleanup = InFlight(self);
        let send = async {
            if let Some((topic, tx)) = route {
                let publish =
                    rumqttc::Publish::new(topic, rumqttc::QoS::AtMostOnce, envelope.to_string());
                // A publish with no subscriber still succeeds at the broker.
                let _ = tx.send(rumqttc::Packet::Publish(publish)).await;
            }
            if options.fire_and_forget {
                return Ok(None);
            }
            rx.await.map_err(|_| Error::Closed)?.map(Some)
        };
        timeout(options.timeout.unwrap_or(self.timeout), send)
            .await
            .map_err(|_| Error::Timeout {
                nonce,
                command: data,
            })?
    }
}

#[derive(Clone)]
pub struct Client(mpsc::Sender<Command>);
impl Client {
    /// Returns the complete validated frame, or None for unacknowledged publishes.
    pub async fn send(&self, data: Value, options: Options) -> Result<Option<Vec<u8>>> {
        let (completion, rx) = oneshot::channel();
        self.0
            .send(Command {
                data,
                options,
                completion: Some(completion),
            })
            .await
            .map_err(|_| Error::Closed)?;
        rx.await.map_err(|_| Error::Closed)?
    }

    pub(crate) fn background(&self, packet: &Packet<'_>) -> Result<()> {
        self.0
            .try_send(Command {
                data: json!(hex::encode(packet.encode()?)),
                options: Options::default(),
                completion: None,
            })
            .map_err(|error| match error {
                mpsc::error::TrySendError::Full(_) => Error::Busy,
                mpsc::error::TrySendError::Closed(_) => Error::Closed,
            })
    }

    pub async fn request(&self, packet: &Packet<'_>, wait: Option<Duration>) -> Result<Vec<u8>> {
        self.send(
            json!(hex::encode(packet.encode()?)),
            Options {
                timeout: wait,
                ..Options::default()
            },
        )
        .await?
        .ok_or(Error::Closed)
    }
}
pub struct Config {
    pub mqtt: SocketAddr,
    pub https: SocketAddr,
    pub tls: Arc<rustls::ServerConfig>,
    pub registration: Registration,
    pub timeout: Duration,
}
impl Config {
    pub fn local(tls: Arc<rustls::ServerConfig>, registration: Registration) -> Self {
        Self {
            mqtt: ([127, 0, 13, 37], 8883).into(),
            https: ([127, 0, 13, 37], 443).into(),
            tls,
            registration,
            timeout: Duration::from_secs(5),
        }
    }
}
pub struct Session {
    pub client: Client,
    pub events: mpsc::Receiver<Event>,
    pub mqtt: SocketAddr,
    pub https: SocketAddr,
    stop: watch::Sender<bool>,
    task: Option<JoinHandle<()>>,
}
impl Session {
    pub async fn bind(config: Config) -> Result<Self> {
        if !config.mqtt.ip().is_loopback() || !config.https.ip().is_loopback() {
            return Err(Error::Address);
        }
        let mqtt = TcpListener::bind(config.mqtt).await?;
        let https = TcpListener::bind(config.https).await?;
        let addresses = (mqtt.local_addr()?, https.local_addr()?);
        let tls = TlsAcceptor::from(config.tls);
        let (tx, events) = mpsc::channel(128);
        let (stop, mut closed) = watch::channel(false);
        let shared = Arc::new(Shared {
            routing: Mutex::default(),
            timeout: config.timeout,
        });
        let (commands, queue) = mpsc::channel(64);
        let client = Client(commands);
        let router = web::routes(config.registration, tx.clone());
        let task = tokio::spawn(async move {
            let mut peers = JoinSet::new();
            peers.spawn(shared.clone().run(queue));
            loop {
                let (socket, http) = tokio::select! {
                    _ = closed.changed() => break,
                    Some(_) = peers.join_next() => continue,
                    result = mqtt.accept() => (result, false),
                    result = https.accept() => (result, true),
                };
                let Ok((socket, addr)) = socket else {
                    tokio::time::sleep(Duration::from_millis(100)).await;
                    continue;
                };
                let tls = tls.clone();
                let tx = tx.clone();
                let shared = shared.clone();
                let router = router.clone();
                peers.spawn(async move {
                    let Ok(Ok(stream)) = timeout(Duration::from_secs(10), tls.accept(socket)).await
                    else {
                        return;
                    };
                    if http {
                        web::serve(stream, router, addr).await
                    } else {
                        broker::serve(stream, shared, tx).await
                    }
                });
            }
            peers.shutdown().await;
        });
        Ok(Self {
            mqtt: addresses.0,
            https: addresses.1,
            client,
            events,
            stop,
            task: Some(task),
        })
    }
    pub async fn shutdown(mut self) {
        self.stop.send_replace(true);
        if let Some(task) = self.task.take() {
            let _ = task.await;
        }
    }
}
impl Drop for Session {
    fn drop(&mut self) {
        self.stop.send_replace(true);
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
    pub(crate) fn replay(replies: Vec<Value>) -> (Self, tokio::task::JoinHandle<Vec<Value>>) {
        let (tx, mut rx) = mpsc::channel::<Command>(32);
        let task = tokio::spawn(async move {
            let mut trace = Vec::new();
            while let Some(command) = rx.recv().await {
                let reply = replies.get(trace.len()).cloned().unwrap_or(Value::Null);
                assert!(trace.len() < 64, "excessive commands in fixture");
                trace.push(json!([command.data, reply]));
                if let Some(done) = command.completion {
                    let _ = done.send(Ok(reply.as_str().map(|hex| hex::decode(hex).unwrap())));
                }
            }
            trace
        });
        (Self(tx), task)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn full_background_queue_reports_overload_and_foreground_waits_for_space() {
        use futures_util::FutureExt;
        let (tx, mut rx) = mpsc::channel(1);
        let client = Client(tx);
        let frame = Packet::vacuum(2, &[0x93, 32]);
        client.background(&frame).unwrap();
        assert!(matches!(client.background(&frame), Err(Error::Busy)));
        let request = client.send(json!("next"), Options::default());
        tokio::pin!(request);
        assert!(request.as_mut().now_or_never().is_none());
        assert!(rx.recv().await.unwrap().completion.is_none());
        assert!(request.as_mut().now_or_never().is_none());
        let command = rx.recv().await.unwrap();
        assert_eq!(command.data, "next");
        command.completion.unwrap().send(Ok(Some(vec![1]))).unwrap();
        assert_eq!(request.await.unwrap(), Some(vec![1]));
        drop(rx);
        assert!(matches!(client.background(&frame), Err(Error::Closed)));
    }
}

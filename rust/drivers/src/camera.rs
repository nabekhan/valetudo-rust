//! Shared Duststreamer capability. The host owns the process and UDP socket.
//! Hosts can supply a connected UDP receiver or feed lifecycle and datagram callbacks.
use serde_json::{Value, json};
use std::time::Duration;
use tokio::time::Instant;
use valetudo_robot::registry::CapabilityProfile;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{0}")]
    Invalid(&'static str),
    #[error("{0}")]
    Rejected(String),
}

use axum::body::Bytes;
use std::collections::VecDeque;
use tokio::sync::mpsc;

pub const S8_ARGS: [&str; 16] = [
    "--platform",
    "dreame_mr813",
    "--device",
    "/dev/video1",
    "--width",
    "640",
    "--height",
    "480",
    "--framerate",
    "30",
    "--bitrate",
    "1000000",
    "--host",
    "127.127.127.127",
    "--port-ts",
    "12727",
];

/// The application must authorize and provide these effects explicitly.
/// The host must discard callbacks from earlier streams on stop.
pub trait CameraHost: Send + Sync {
    /// A self-contained source can run beside firmware commands in a live
    /// session. Callback hosts retain direct access through the vendor driver.
    fn independent(&self) -> bool {
        false
    }
    fn installed(&self) -> bool;
    fn start(&mut self, args: &[&str]) -> std::io::Result<()>;
    /// A connected UDP source can use the first packet as its playback signal.
    /// Process-based hosts can instead push explicit playing/datagram callbacks.
    fn receiver(&self) -> Option<&tokio::net::UdpSocket> {
        None
    }
    /// An explicit process sends once on PLAYING and closes on exit.
    /// Dropping the receiver asks the supervisor to terminate this generation.
    fn take_playback(&mut self) -> Option<mpsc::Receiver<()>> {
        None
    }
    fn stop(&mut self);
    fn uninstall(&mut self) -> std::io::Result<()>;
}

#[derive(Clone, Copy)]
enum Phase {
    Idle,
    Starting(Instant),
    Streaming(Instant),
    Failed(Instant),
}
struct Subscriber {
    output: mpsc::Sender<Bytes>,
    blocked: u16,
}
pub struct Camera {
    args: Vec<&'static str>,
    host: Box<dyn CameraHost>,
    subscribers: VecDeque<Subscriber>,
    phase: Phase,
    idle_until: Option<Instant>,
    buffer: Vec<u8>,
    playback: Option<mpsc::Receiver<()>>,
}

impl Camera {
    pub fn new(host: impl CameraHost + 'static) -> Self {
        Self::with_args(host, S8_ARGS.to_vec())
    }
    pub(crate) fn with_args(host: impl CameraHost + 'static, args: Vec<&'static str>) -> Self {
        Self {
            host: Box::new(host),
            args,
            subscribers: VecDeque::new(),
            phase: Phase::Idle,
            idle_until: None,
            buffer: Vec::new(),
            playback: None,
        }
    }
    #[cfg(any(feature = "roborock", feature = "dreame", feature = "midea"))]
    pub(crate) fn independent(&self) -> bool {
        self.host.independent()
    }

    pub(crate) fn command(
        camera: Option<&mut Camera>,
        cap: &CapabilityProfile,
        method: &str,
    ) -> Option<Value> {
        match method {
            "getProperties" => {
                let mut properties = cap.properties.clone();
                properties["duststreamerInstalled"] = json!(camera.is_some_and(|c| c.installed()));
                Some(properties)
            }
            "isDuststreamerInstalled" => Some(json!(camera.is_some_and(|c| c.installed()))),
            "canSubscribe" => Some(json!(camera.is_none_or(|c| c.can_subscribe()))),
            "shutdown" => {
                if let Some(camera) = camera {
                    camera.stop();
                }
                Some(Value::Null)
            }
            "selfDestruct" => {
                camera?.uninstall();
                Some(Value::Null)
            }
            _ => None,
        }
    }

    pub fn installed(&self) -> bool {
        self.host.installed()
    }
    pub fn can_subscribe(&self) -> bool {
        !matches!(self.phase,Phase::Failed(until) if Instant::now()<until)
    }
    /// Call only after the application checks the duststreaming opt-in.
    pub fn subscribe(&mut self) -> Result<mpsc::Receiver<Bytes>, Error> {
        self.tick();
        if !self.installed() || !self.can_subscribe() {
            return Err(Error::Invalid("Duststreamer unavailable"));
        }
        if matches!(self.phase, Phase::Idle) {
            self.phase = Phase::Starting(Instant::now() + Duration::from_secs(15));
            if let Err(e) = self.host.start(&self.args) {
                self.failed();
                return Err(Error::Rejected(e.to_string()));
            }
            self.playback = self.host.take_playback();
        }
        if self.subscribers.len() >= 4 {
            self.subscribers.pop_front();
        }
        let (output, input) = mpsc::channel(1);
        self.subscribers
            .push_back(Subscriber { output, blocked: 0 });
        self.idle_until = None;
        Ok(input)
    }
    /// Cancel-safe alongside transport, command and watchdog waits.
    #[cfg(any(test, feature = "roborock", feature = "dreame", feature = "midea"))]
    pub(crate) async fn receive(camera: &mut Option<Self>) {
        let Some(camera) = camera else {
            return std::future::pending().await;
        };
        camera.next_input().await;
    }

    pub(crate) async fn next_input(&mut self) {
        let explicit = self.playback.is_some();
        let playback = async {
            match &mut self.playback {
                Some(rx) => rx.recv().await,
                None => std::future::pending().await,
            }
        };
        let packet = async {
            let Some(socket) = self.host.receiver() else {
                return std::future::pending().await;
            };
            self.buffer.resize(65535, 0);
            socket.recv(&mut self.buffer).await
        };
        // Establish the idle deadline at the last disconnect, even when
        // the source is quiet. The subscriber set contains at most four.
        let disconnected = async {
            for subscriber in &self.subscribers {
                subscriber.output.closed().await;
            }
        };
        tokio::select! {
            () = disconnected, if !self.subscribers.is_empty() => self.tick(),
            signal = playback => match signal {
                Some(()) => self.playing(),
                None => self.failed(),
            },
            result = packet => match result {
                Ok(n) => {
                    if !explicit {
                        self.playing();
                    }
                    self.datagram(Bytes::copy_from_slice(&self.buffer[..n]));
                }
                Err(_) => self.failed(),
            }
        }
    }

    pub fn playing(&mut self) {
        if matches!(self.phase, Phase::Starting(_)) {
            self.phase = Phase::Streaming(Instant::now() + Duration::from_secs(5));
        }
    }
    pub fn datagram(&mut self, bytes: Bytes) {
        if matches!(self.phase, Phase::Streaming(_)) {
            self.phase = Phase::Streaming(Instant::now() + Duration::from_secs(5));
        }
        self.subscribers
            .retain_mut(|s| match s.output.try_send(bytes.clone()) {
                Ok(()) => {
                    s.blocked = 0;
                    true
                }
                Err(mpsc::error::TrySendError::Closed(_)) => false,
                Err(mpsc::error::TrySendError::Full(_)) => {
                    s.blocked += 1;
                    s.blocked <= 384
                }
            });
        self.tick();
    }
    pub fn failed(&mut self) {
        if matches!(self.phase, Phase::Starting(_) | Phase::Streaming(_)) {
            self.stop();
            self.phase = Phase::Failed(Instant::now() + Duration::from_secs(60));
        }
    }
    pub fn deadline(&self) -> Option<Instant> {
        let control = match self.phase {
            Phase::Idle => None,
            Phase::Starting(t) | Phase::Streaming(t) | Phase::Failed(t) => Some(t),
        };
        control.into_iter().chain(self.idle_until).min()
    }
    /// Call on subscriber close and at the next deadline.
    pub fn tick(&mut self) {
        let now = Instant::now();
        self.subscribers.retain(|s| !s.output.is_closed());
        match self.phase {
            Phase::Starting(t) | Phase::Streaming(t) if now >= t => self.failed(),
            Phase::Failed(t) if now >= t => self.phase = Phase::Idle,
            Phase::Starting(_) | Phase::Streaming(_) if self.subscribers.is_empty() => {
                let end = self
                    .idle_until
                    .get_or_insert(now + Duration::from_secs(180));
                if now >= *end {
                    self.stop()
                }
            }
            _ => {}
        }
    }
    pub fn stop(&mut self) {
        if matches!(self.phase, Phase::Starting(_) | Phase::Streaming(_)) {
            self.playback = None;
            self.host.stop();
        }
        self.phase = Phase::Idle;
        self.idle_until = None;
        self.subscribers.clear();
    }
    pub(crate) fn uninstall(&mut self) {
        self.stop();
        // The Linux capability treats an already absent binary as success.
        let _ = self.host.uninstall();
    }
}
impl Drop for Camera {
    fn drop(&mut self) {
        self.stop()
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use tokio::time::{advance, timeout};

    struct Process {
        socket: tokio::net::UdpSocket,
        playback: Option<mpsc::Receiver<()>>,
    }

    impl CameraHost for Process {
        fn installed(&self) -> bool {
            true
        }
        fn start(&mut self, _: &[&str]) -> std::io::Result<()> {
            Ok(())
        }
        fn receiver(&self) -> Option<&tokio::net::UdpSocket> {
            Some(&self.socket)
        }
        fn take_playback(&mut self) -> Option<mpsc::Receiver<()>> {
            self.playback.take()
        }
        fn stop(&mut self) {}
        fn uninstall(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    #[tokio::test]
    async fn packets_cannot_substitute_for_playing_and_exit_disconnects_viewers() {
        let socket = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let address = socket.local_addr().unwrap();
        let sender = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();
        sender.send_to(b"early", address).await.unwrap();
        timeout(Duration::from_secs(1), socket.readable())
            .await
            .unwrap()
            .unwrap();
        tokio::time::pause();
        let (tx, rx) = mpsc::channel(1);
        let mut slot = Some(Camera::new(Process {
            socket,
            playback: Some(rx),
        }));
        let start = Instant::now();
        let mut viewer = slot.as_mut().unwrap().subscribe().unwrap();
        timeout(Duration::from_secs(1), Camera::receive(&mut slot))
            .await
            .unwrap();
        assert_eq!(viewer.try_recv().unwrap(), "early");
        assert_eq!(
            slot.as_ref().unwrap().deadline(),
            Some(start + Duration::from_secs(15))
        );
        tx.send(()).await.unwrap();
        Camera::receive(&mut slot).await;
        assert_eq!(
            slot.as_ref().unwrap().deadline(),
            Some(Instant::now() + Duration::from_secs(5))
        );
        drop(tx);
        Camera::receive(&mut slot).await;
        assert!(viewer.is_closed());
        let camera = slot.as_mut().unwrap();
        advance(Duration::from_secs(59)).await;
        assert!(camera.subscribe().is_err());
        advance(Duration::from_secs(1)).await;
        assert!(camera.can_subscribe());
    }

    async fn process_camera() -> (Camera, mpsc::Sender<()>) {
        let socket = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let (tx, rx) = mpsc::channel(1);
        (
            Camera::new(Process {
                socket,
                playback: Some(rx),
            }),
            tx,
        )
    }

    #[tokio::test(start_paused = true)]
    async fn no_playing_trips_startup_watchdog_despite_incoming_packets() {
        let (mut camera, tx) = process_camera().await;
        let viewer = camera.subscribe().unwrap();
        advance(Duration::from_secs(14)).await;
        camera.datagram("early".into());
        assert!(!viewer.is_closed());
        advance(Duration::from_secs(1)).await;
        camera.tick();
        assert!(viewer.is_closed() && tx.is_closed());
        assert!(!camera.can_subscribe());
    }

    #[tokio::test(start_paused = true)]
    async fn disconnect_starts_idle_timeout_and_rejoining_cancels_it() {
        let (mut camera, tx) = process_camera().await;
        let first = camera.subscribe().unwrap();
        tx.send(()).await.unwrap();
        camera.next_input().await;
        drop(first);
        camera.next_input().await;
        for _ in 0..44 {
            advance(Duration::from_secs(4)).await;
            camera.datagram("active".into());
        }
        let next = camera.subscribe().unwrap();
        advance(Duration::from_secs(4)).await;
        camera.datagram("active".into());
        assert!(!tx.is_closed());
        drop(next);
        camera.next_input().await;
        for _ in 0..45 {
            advance(Duration::from_secs(4)).await;
            camera.datagram("active".into());
        }
        assert!(tx.is_closed());
        assert!(camera.can_subscribe());
        assert!(camera.deadline().is_none());
    }
}

//! Clock and gateway adapters for isolated fixtures and explicitly enabled device services.
use crate::{Error, Server, Shared};
use serde::Deserialize;
use std::{
    net::{Ipv4Addr, SocketAddrV4},
    sync::{
        Arc,
        atomic::{AtomicI64, Ordering},
    },
    time::Duration,
};
use tokio::{
    net::UdpSocket,
    sync::{Notify, watch},
    time::{Instant, sleep, timeout},
};
use valetudo_services::{
    Change,
    ntp::{Query, TimeError},
};

#[derive(Debug, Default, Deserialize, Clone, Copy)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub(super) struct Fixture {
    pub interface_mac: Option<[u8; 6]>,
    pub ssdp_port: u16,
    pub mdns_port: u16,
    pub bonjour_peer: Option<SocketAddrV4>,
    pub ntp_peer: Option<SocketAddrV4>,
    pub update_peer: Option<SocketAddrV4>,
    pub architecture: Option<Architecture>,
    pub total_memory: Option<u64>,
    pub rss: Option<u64>,
    pub oom_score_adj: Option<i32>,
    pub priority: Option<i32>,
    pub capacity: Option<u64>,
    pub available: Option<u64>,
    pub temporary: Option<u64>,
    pub shared: Option<u64>,
    pub writable: Option<bool>,
    pub phoenix: bool,
    pub gateway_peer: Option<SocketAddrV4>,
}

#[derive(Debug, Deserialize, Clone, Copy)]
#[serde(rename_all = "lowercase")]
pub(super) enum Architecture {
    Arm,
    Arm64,
}

impl Fixture {
    pub fn arch(&self) -> &'static str {
        match self.architecture.unwrap_or(Architecture::Arm) {
            Architecture::Arm => "arm",
            Architecture::Arm64 => "arm64",
        }
    }
    pub fn validate(&self) -> Result<(), Error> {
        if self
            .oom_score_adj
            .is_some_and(|n| !(-1000..=1000).contains(&n))
            || self.priority.is_some_and(|n| !(-20..=19).contains(&n))
        {
            return Err("Invalid fixture process controls".into());
        }
        if self.ssdp_port != 0 && self.ssdp_port == self.mdns_port {
            return Err("SSDP and mDNS fixture ports conflict".into());
        }
        for peer in [
            self.ntp_peer,
            self.bonjour_peer,
            self.gateway_peer,
            self.update_peer,
        ]
        .into_iter()
        .flatten()
        {
            if !peer.ip().is_loopback() || peer.port() == 0 {
                return Err(
                    "Service fixtures require literal IPv4 loopback peers with nonzero ports"
                        .into(),
                );
            }
        }
        Ok(())
    }
}

/// Each consumer has a single waiter. Repeated writes may coalesce, and
/// consumers always reread committed state after waking.
#[derive(Default)]
pub(super) struct Signals {
    pub discovery: Notify,
    pub mqtt: Notify,
    pub events: Notify,
    ntp: Notify,
    pub updater: Notify,
}
impl Signals {
    pub fn wake(&self, change: Change) {
        use Change::{Discovery, Events, FriendlyName, Mqtt, Ntp, Reset};
        if matches!(change, Change::Updater | Reset) {
            self.updater.notify_one();
        }
        if matches!(change, Discovery | FriendlyName | Reset) {
            self.discovery.notify_one();
        }
        if change == Events {
            self.events.notify_one();
        }
        if matches!(change, Mqtt | FriendlyName | Reset) {
            self.mqtt.notify_one();
        }
        if matches!(change, Ntp | Reset) {
            self.ntp.notify_one();
        }
    }
}

/// Anchor the simulated wall time to monotonic elapsed time, including across
/// backwards NTP jumps. No operating-system clock setter is involved.
#[derive(Clone)]
struct RobotClock {
    start: Instant,
    epoch_ms: Arc<AtomicI64>,
}
impl RobotClock {
    fn elapsed(&self) -> i64 {
        i64::try_from(self.start.elapsed().as_millis()).unwrap_or(i64::MAX)
    }
    fn now(&self) -> i64 {
        self.epoch_ms
            .load(Ordering::Acquire)
            .saturating_add(self.elapsed())
    }
    fn set(&self, ms: i64) {
        self.epoch_ms
            .store(ms.saturating_sub(self.elapsed()), Ordering::Release);
    }
}

fn socket_error(error: std::io::Error) -> TimeError {
    use std::io::ErrorKind;
    let code = match error.kind() {
        ErrorKind::NetworkUnreachable => Some("ENETUNREACH"),
        ErrorKind::NetworkDown => Some("ENETDOWN"),
        ErrorKind::WouldBlock => Some("EAGAIN"),
        ErrorKind::ConnectionAborted => Some("ECONNABORTED"),
        ErrorKind::ConnectionReset => Some("ECONNRESET"),
        ErrorKind::BrokenPipe => Some("EPIPE"),
        _ => None,
    };
    TimeError {
        code: code.map(String::from),
        message: error.to_string(),
    }
}

#[derive(Clone, Copy)]
pub(super) enum TimeSource {
    Fixture(Option<SocketAddrV4>),
    Network,
    System,
}

impl TimeSource {
    fn apply(self, clock: &RobotClock, time: i64) -> Result<(), String> {
        if matches!(self, Self::System) {
            #[cfg(unix)]
            {
                use rustix::time::{ClockId, Timespec, clock_settime};
                let stamp = Timespec {
                    tv_sec: time.div_euclid(1000),
                    tv_nsec: (time.rem_euclid(1000) * 1_000_000) as _,
                };
                clock_settime(ClockId::Realtime, stamp).map_err(|e| e.to_string())?;
            }
            #[cfg(not(unix))]
            return Err("System clock changes require Unix".into());
        }
        clock.set(time);
        Ok(())
    }
}

async fn exchange(
    query: &Query,
    source: TimeSource,
    clock: &RobotClock,
) -> Result<(Vec<u8>, i64), TimeError> {
    let Some(port) = query.port.filter(|p| *p != 0) else {
        return Err(TimeError {
            code: None,
            message: "Invalid NTP port".into(),
        });
    };
    let interface = match source {
        TimeSource::Fixture(Some(p))
            if p.ip().is_loopback()
                && p.port() == port
                && Some(*p.ip()) == query.server.parse().ok() =>
        {
            Ipv4Addr::LOCALHOST
        }
        TimeSource::Fixture(_) => {
            return Err(TimeError {
                code: Some("ENOTFOUND".into()),
                message: "NTP server is outside the supplied loopback fixture".into(),
            });
        }
        TimeSource::Network | TimeSource::System => Ipv4Addr::UNSPECIFIED,
    };
    let wait = match query.timeout_ms {
        ms @ 1..=2_147_483_647 => ms,
        _ => 1,
    };
    timeout(Duration::from_millis(wait), async {
        let socket = UdpSocket::bind((interface, 0)).await?;
        socket.connect((query.server.as_str(), port)).await?;
        socket.send(&query.packet()).await?;
        let mut reply = vec![0; 65535];
        let n = socket.recv(&mut reply).await?;
        reply.truncate(n);
        Ok((reply, clock.now()))
    })
    .await
    .map_err(|_| TimeError {
        code: None,
        message: format!(
            "Timeout waiting for NTP response from {}:{port}",
            query.server
        ),
    })?
    .map_err(socket_error)
}

impl Server {
    pub async fn run_ntp(self: Shared, source: TimeSource) -> Result<(), Error> {
        let mut closed = self.closed.clone();
        let boot = Instant::now() + Duration::from_secs(10);
        let clock = {
            let mut services = self.services.lock().await;
            let clock = RobotClock {
                start: Instant::now(),
                epoch_ms: Arc::new(AtomicI64::new(services.time_ms())),
            };
            if services.config()["embedded"] == true {
                let read = clock.clone();
                services.set_clock(move || read.now());
            }
            clock
        };
        let mut startup = true;
        let mut delay = None;
        loop {
            tokio::select! {
                biased;
                _ = closed.changed() => return Ok(()),
                _ = tokio::time::sleep_until(boot), if startup => {
                    startup = false;
                    self.services.lock().await.reconfigure_ntp();
                }
                _ = self.signals.ntp.notified() => {},
                _ = sleep(delay.unwrap_or_default()), if delay.is_some() => {},
            }
            let Some(query) = self.services.lock().await.ntp_query() else {
                delay = None;
                continue;
            };
            let reply = tokio::select! {
                biased;
                _ = closed.changed() => return Ok(()),
                _ = tokio::time::sleep_until(boot), if startup => {
                    delay = None;
                    continue;
                }
                _ = self.signals.ntp.notified() => {
                    delay = Some(Duration::ZERO);
                    continue;
                }
                result = exchange(&query,source,&clock) => result,
            };
            delay = self
                .services
                .lock()
                .await
                .complete_ntp(query, reply, |time| source.apply(&clock, time));
        }
    }
}

/// Model the stabilizer's single gateway probe with a local UDP echo peer.
/// Both missing replies and socket errors are nonfatal, as with a failed ping.
pub(super) async fn stabilize(
    peer: SocketAddrV4,
    mut closed: watch::Receiver<()>,
) -> Result<(), Error> {
    loop {
        tokio::select! {
            biased;
            _ = closed.changed() => return Ok(()),
            _ = async {
                sleep(Duration::from_secs(15*60)).await;
                let _ = timeout(Duration::from_secs(5), async {
                    let socket = UdpSocket::bind((Ipv4Addr::LOCALHOST,0)).await?;
                    socket.connect(peer).await?;
                    socket.send(b"valetudo").await?;
                    socket.recv(&mut [0;64]).await
                }).await;
            } => {}
        }
    }
}

fn default_gateway(routes: &str) -> Option<Ipv4Addr> {
    routes
        .lines()
        .filter_map(|line| {
            let mut fields = line.split_whitespace();
            let _interface = fields.next()?;
            if fields.next()? != "00000000" {
                return None;
            }
            let gateway =
                Ipv4Addr::from(u32::from_str_radix(fields.next()?, 16).ok()?.to_le_bytes());
            let flags = u32::from_str_radix(fields.next()?, 16).ok()?;
            let metric = fields.nth(2)?.parse::<u32>().ok()?;
            (fields.next()? == "00000000"
                && flags & 3 == 3
                && !gateway.is_unspecified()
                && !gateway.is_multicast())
            .then_some((metric, gateway))
        })
        .min()
        .map(|(_, ip)| ip)
}

pub(super) async fn probe_gateway(mut closed: watch::Receiver<()>) -> Result<(), Error> {
    loop {
        tokio::select! {
            _=closed.changed()=>return Ok(()),
            _=sleep(Duration::from_secs(900))=>{}
        }
        let Ok(routes) = tokio::fs::read_to_string("/proc/net/route").await else {
            continue;
        };
        let Some(gateway) = default_gateway(&routes) else {
            continue;
        };
        let probe = tokio::process::Command::new("ping")
            .env_clear()
            .env("PATH", "/usr/sbin:/usr/bin:/sbin:/bin")
            .args(["-c", "1", &gateway.to_string()])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .kill_on_drop(true)
            .spawn();
        if let Ok(mut child) = probe {
            tokio::select! {
                _=closed.changed()=>return Ok(()),
                _=timeout(Duration::from_secs(5),child.wait())=>{}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn gateway_uses_lowest_metric_active_default_route() {
        let routes = "eth0 00000000 0100000A 0000 0 0 0 00000000\nwlan0 00000000 0101A8C0 0003 0 0 20 00000000\neth1 00000000 0102A8C0 0003 0 0 5 00000000";
        assert_eq!(default_gateway(routes), Some(Ipv4Addr::new(192, 168, 2, 1)));
        assert_eq!(
            default_gateway("eth0 00000000 0100000A 0003 0 0 1 00FFFFFF"),
            None
        );
    }
}

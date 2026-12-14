//! Embedded Linux Wi-Fi capability. Providers supply snapshots of iw output.
//! The driver never launches a scan or enumerates host interfaces itself.
use serde_json::{Value, json};
use std::{io, pin::Pin, time::Duration};
use tokio::{
    task::JoinHandle,
    time::{sleep, timeout},
};

/// A single link observation and the host's addresses at that time.
#[derive(Default)]
pub struct Link {
    pub stdout: String,
    pub addresses: Vec<String>,
}
type Observation = Pin<Box<dyn Future<Output = Link> + Send>>;
type Scan = Pin<Box<dyn Future<Output = io::Result<String>> + Send>>;

pub struct Wifi {
    link: Box<dyn Fn() -> Observation + Send + Sync>,
    scan: Box<dyn Fn() -> Scan + Send + Sync>,
    cache: Value,
    pending: Option<JoinHandle<Option<Value>>>,
}
impl Drop for Wifi {
    fn drop(&mut self) {
        if let Some(p) = self.pending.take() {
            p.abort()
        }
    }
}
impl Wifi {
    /// Supply the output of iw dev wlan0 link and iw dev wlan0 scan.
    /// The scan future must release the provider's resources on cancellation.
    pub fn new<F>(
        link: impl Fn() -> Link + Send + Sync + 'static,
        scan: impl Fn() -> F + Send + Sync + 'static,
    ) -> Self
    where
        F: Future<Output = io::Result<String>> + Send + 'static,
    {
        Self::asynchronous(move || std::future::ready(link()), scan)
    }

    /// Hosts with subprocess-backed observations must not block the session's
    /// reactor. Both futures are dropped if the session shuts down.
    pub fn asynchronous<L, S>(
        link: impl Fn() -> L + Send + Sync + 'static,
        scan: impl Fn() -> S + Send + Sync + 'static,
    ) -> Self
    where
        L: Future<Output = Link> + Send + 'static,
        S: Future<Output = io::Result<String>> + Send + 'static,
    {
        Self {
            link: Box::new(move || Box::pin(link())),
            scan: Box::new(move || Box::pin(scan())),
            cache: json!([]),
            pending: None,
        }
    }
    pub async fn status(&self) -> Value {
        let Link {
            stdout,
            mut addresses,
        } = (self.link)().await;
        let mut status = parse_link(&stdout);
        if status["state"] == "connected" {
            addresses.retain(|ip| ip != "127.0.0.1" && ip != "::1");
            addresses.sort_unstable();
            addresses.dedup();
            status["details"]["ips"] = json!(addresses);
        }
        status
    }
    async fn collect(&mut self) {
        if let Some(task) = &mut self.pending {
            let output = task.await;
            self.pending = None;
            if let Ok(Some(networks)) = output {
                self.cache = networks;
            }
        }
    }
    /// One active scan per adapter. A slow scan can populate the next reply.
    pub async fn scan(&mut self) -> Value {
        const SOFT: Duration = Duration::from_millis(2200);
        if self.pending.as_ref().is_some_and(|p| !p.is_finished()) {
            sleep(SOFT / 2).await;
            if self.pending.as_ref().is_some_and(JoinHandle::is_finished) {
                self.collect().await;
            }
            return self.cache.clone();
        }
        self.collect().await;
        let scan = (self.scan)();
        self.pending = Some(tokio::spawn(async move {
            let text = timeout(SOFT * 10, scan).await.ok()?.ok()?;
            let end = text.floor_char_boundary(text.len().min(128 * 1024 - 1));
            let networks = parse_scan(&text[..end]);
            networks
                .as_array()
                .is_some_and(|v| !v.is_empty())
                .then_some(networks)
        }));
        let _ = timeout(SOFT, self.collect()).await;
        self.cache.clone()
    }
}

fn bssid(s: &str) -> Option<&str> {
    let b = s.get(..17)?;
    b.bytes()
        .enumerate()
        .all(|(i, c)| {
            if i % 3 == 2 {
                c == b':'
            } else {
                c.is_ascii_hexdigit() && !c.is_ascii_uppercase()
            }
        })
        .then_some(b)
}
fn number(s: &str) -> Option<Value> {
    let n = s
        .split(|c: char| !c.is_ascii_digit() && c != '-' && c != '.')
        .find(|v| !v.is_empty())?
        .parse::<f64>()
        .ok()?;
    Some(if n.fract() == 0. {
        json!(n as i64)
    } else {
        json!(n)
    })
}
pub fn parse_link(text: &str) -> Value {
    let mut out =
        json!({"__class":"ValetudoWifiStatus","metaData":{},"state":"unknown","details":{}});
    if let Some(id) = text.strip_prefix("Connected to ").and_then(bssid) {
        out["state"] = json!("connected");
        let details = &mut out["details"];
        details["bssid"] = json!(id);
        details["frequency"] = json!("2.4ghz");
        for line in text.lines().skip(1) {
            let Some((key, value)) = line.split_once(": ") else {
                continue;
            };
            match key.trim() {
                "SSID" => details["ssid"] = json!(value.trim()),
                "signal" | "tx bitrate" => {
                    if let Some(n) = number(value) {
                        details[if key.trim() == "signal" {
                            "signal"
                        } else {
                            "upspeed"
                        }] = n
                    }
                }
                _ => {}
            }
        }
    } else if text.trim() == "Not connected." {
        out["state"] = json!("not_connected")
    }
    out
}
pub fn parse_scan(text: &str) -> Value {
    let mut networks = Vec::new();
    let mut id = None;
    let mut details = json!({});
    for line in text.lines().chain(["BSS "]) {
        let mut s = line;
        if let Some(station) = line.strip_prefix("BSS ") {
            if let Some(previous) = id.take() {
                networks.push(json!({"__class":"ValetudoWifiNetwork","metaData":{},"bssid":previous,"details":details}));
                if networks.len() == 50 {
                    break;
                }
            }
            details = json!({});
            s = station;
        }
        if id.is_some() && details.get("signal").is_some() && details.get("ssid").is_some() {
            continue;
        }
        let s = s.trim();
        if let Some(b) = bssid(s) {
            id = Some(b)
        } else if let Some(ssid) = s.strip_prefix("SSID: ") {
            details["ssid"] = json!(ssid)
        } else if let Some(signal) = s
            .strip_prefix("signal: ")
            .and_then(|s| s.strip_suffix(" dBm"))
        {
            details["signal"] = json!(number(signal))
        }
    }
    Value::Array(networks)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn original_iw_fixtures() {
        let root = "../../backend/test/lib/robots/common/linuxCapabilities/res";
        for name in [
            "iw_3.4_connected",
            "iw_3.4_connected_with_counters",
            "iw_3.4_not_connected",
            "no_output",
            "iw_3.4_scan",
        ] {
            let text = if name == "no_output" {
                String::new()
            } else {
                std::fs::read_to_string(format!("{root}/{name}.txt")).unwrap()
            };
            let expected: Value =
                serde_json::from_slice(&std::fs::read(format!("{root}/{name}.json")).unwrap())
                    .unwrap();
            let actual = if name.ends_with("scan") {
                parse_scan(&text)
            } else {
                parse_link(&text)
            };
            assert_eq!(actual, expected, "{name}");
        }
    }
    #[tokio::test(start_paused = true)]
    async fn late_scan_reuses_cache_and_bounds_results() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let calls = AtomicUsize::new(0);
        let mut wifi = Wifi::new(Link::default, move || {
            let i = calls.fetch_add(1, Ordering::Relaxed);
            async move {
                match i {
                    0 => {
                        sleep(Duration::from_secs(3)).await;
                        Ok("BSS aa:bb:cc:dd:ee:ff\nSSID: A\n".repeat(80))
                    }
                    1 => Err(io::Error::other("unavailable")),
                    _ => Ok(String::new()),
                }
            }
        });
        assert_eq!(wifi.scan().await, json!([]));
        let cached = wifi.scan().await;
        assert_eq!(cached.as_array().unwrap().len(), 50);
        assert_eq!(wifi.scan().await, cached);
        assert_eq!(wifi.scan().await, cached);
    }
}

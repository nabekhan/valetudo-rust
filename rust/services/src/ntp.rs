//! Clock synchronization with an injected transport and clock. No host clock access.
use crate::{Services, iso_time, now};
use serde_json::{Value, json};
use std::time::Duration;

const RETRY_MS: i64 = 60_000;
const MAX_RETRY_MS: i64 = 8 * 60 * 60 * 1000;
const NTP_EPOCH: i64 = 2_208_988_800;

pub(super) struct Client {
    pub state: Value,
    due: Option<i64>,
    retry: i64,
    generation: u64,
}

/// Network and clock operations supplied by an embedding application.
pub trait TimeSource {
    /// Exchange one packet and return the response and receipt time in Unix milliseconds.
    ///
    /// # Errors
    /// Return the transport error and optional platform code.
    fn exchange(
        &mut self,
        server: &str,
        port: u16,
        timeout_ms: u64,
        packet: &[u8; 48],
    ) -> Result<(Vec<u8>, i64), TimeError>;
    /// Apply a timestamp to the robot clock.
    ///
    /// # Errors
    /// Return the clock adapter's failure message if it cannot accept the new time.
    fn set_time(&mut self, unix_ms: i64) -> Result<(), String>;
}

/// Transport failure details, including the platform error code when known.
#[derive(Debug)]
pub struct TimeError {
    /// Optional Node-compatible socket error code.
    pub code: Option<String>,
    /// Human-readable error supplied to the status route.
    pub message: String,
}
impl TimeError {
    fn kind(&self) -> &'static str {
        match self.code.as_deref() {
            Some(
                "EAI_AGAIN" | "ENETUNREACH" | "ENETDOWN" | "EAGAIN" | "ECONNABORTED" | "ECONNRESET"
                | "EPIPE",
            ) => "transient",
            Some("ENOTFOUND") => "name_resolution",
            None if self.message.starts_with("Timeout waiting") => "connection",
            _ => "unknown",
        }
    }
}

fn decode(packet: &[u8]) -> Option<i64> {
    // Match the offsets used by the pinned @destinationstransfers/ntp dependency.
    let n = packet.len();
    if n < 48 {
        return None;
    }
    let seconds = i64::from(u32::from_be_bytes(packet[n - 16..n - 12].try_into().ok()?));
    let fraction = i64::from(u32::from_be_bytes(packet[n - 8..n - 4].try_into().ok()?));
    Some((seconds - NTP_EPOCH) * 1000 + ((fraction * 1000) >> 32))
}

impl Client {
    pub fn new(config: &Value) -> Self {
        let class = if config["enabled"] == true {
            "ValetudoNTPClientEnabledState"
        } else {
            "ValetudoNTPClientDisabledState"
        };
        Self {
            state: json!({"__class":class,"metaData":{},"timestamp":now()}),
            due: None,
            retry: RETRY_MS,
            generation: 0,
        }
    }

    pub fn reconfigure(&mut self, config: &Value, now_ms: i64) {
        let generation = self.generation.wrapping_add(1);
        *self = Self::new(config);
        self.generation = generation;
        self.state["timestamp"] = json!(iso_time(now_ms));
        self.due = Some(i64::MIN);
    }
}

/// Immutable input to one asynchronous exchange. Do not hold the service lock over I/O.
#[derive(Debug)]
pub struct Query {
    generation: u64,
    /// The configured endpoint. The host decides which endpoints it permits.
    pub server: String,
    /// A missing or out-of-range port is an error, never a fallback destination.
    pub port: Option<u16>,
    /// Upper bound for the transport exchange.
    pub timeout_ms: u64,
}

impl Query {
    /// NTP version 3 client request.
    #[must_use]
    pub fn packet(&self) -> [u8; 48] {
        let mut bytes = [0; 48];
        bytes[0] = 0x1b;
        bytes
    }

    fn apply(
        self,
        response: Result<(Vec<u8>, i64), TimeError>,
        set_time: impl FnOnce(i64) -> Result<(), String>,
    ) -> Result<(i64, i64), (&'static str, String)> {
        let port = self
            .port
            .ok_or_else(|| ("unknown", "Invalid NTP port".to_string()))?;
        let (reply, received) = response.map_err(|e| (e.kind(), e.message))?;
        let time = decode(&reply).ok_or_else(|| {
            (
                "unknown",
                format!(
                    "Received NTP response from {}:{port} is too short: {}",
                    self.server,
                    reply.len()
                ),
            )
        })?;
        set_time(time).map_err(|e| ("persisting", e))?;
        Ok((time, time.saturating_sub(received)))
    }
}

impl Services {
    /// Re-read settings after the initial ten-second grace period. The same
    /// reset runs immediately on each successful settings write.
    pub fn reconfigure_ntp(&mut self) {
        self.ntp
            .reconfigure(&self.config.settings["ntpClient"], self.time_ms());
    }

    /// Capture a query only for an explicitly enabled embedded client.
    #[must_use]
    pub fn ntp_query(&self) -> Option<Query> {
        let config = &self.config()["ntpClient"];
        (self.config()["embedded"] == true && config["enabled"] == true).then(|| Query {
            generation: self.ntp.generation,
            server: config["server"].as_str().unwrap_or_default().to_owned(),
            port: config["port"].as_u64().and_then(|p| u16::try_from(p).ok()),
            timeout_ms: config["timeout"].as_u64().unwrap_or(10_000),
        })
    }

    /// Apply a response only if settings are still current. Returns the monotonic retry delay.
    #[must_use]
    pub fn complete_ntp(
        &mut self,
        query: Query,
        response: Result<(Vec<u8>, i64), TimeError>,
        set_time: impl FnOnce(i64) -> Result<(), String>,
    ) -> Option<Duration> {
        if query.generation != self.ntp.generation
            || self.config()["embedded"] != true
            || self.config()["ntpClient"]["enabled"] != true
        {
            return None;
        }
        let delay = match query.apply(response, set_time) {
            Ok((time, offset)) => {
                self.ntp.state = json!({"__class":"ValetudoNTPClientSyncedState","metaData":{},"timestamp":iso_time(time),"offset":offset});
                self.ntp.retry = RETRY_MS;
                self.config()["ntpClient"]["interval"]
                    .as_i64()
                    .unwrap_or(RETRY_MS)
            }
            Err((kind, message)) => {
                self.ntp.state = json!({"__class":"ValetudoNTPClientErrorState","metaData":{},"timestamp":iso_time(self.time_ms()),"type":kind,"message":message});
                let retry = self.ntp.retry;
                self.ntp.retry = (retry * 2).min(MAX_RETRY_MS);
                retry
            }
        };
        // Node timers clamp nonpositive and overflowing delays to one millisecond.
        Some(Duration::from_millis(
            u64::try_from(delay)
                .ok()
                .filter(|ms| (1..=2_147_483_647).contains(ms))
                .unwrap_or(1),
        ))
    }

    /// Advance the synchronous embedded client using the supplied robot clock.
    pub fn poll_ntp(&mut self, unix_ms: i64, source: &mut impl TimeSource) {
        let Some(query) = self.ntp_query() else {
            return;
        };
        if *self
            .ntp
            .due
            .get_or_insert_with(|| unix_ms.saturating_add(10_000))
            > unix_ms
        {
            return;
        }
        let response = match query.port {
            Some(port) => source.exchange(&query.server, port, query.timeout_ms, &query.packet()),
            None => Err(TimeError {
                code: None,
                message: "Invalid NTP port".into(),
            }),
        };
        let mut base = unix_ms;
        if let Some(delay) = self.complete_ntp(query, response, |time| {
            source.set_time(time)?;
            base = time;
            Ok(())
        }) {
            self.ntp.due =
                Some(base.saturating_add(i64::try_from(delay.as_millis()).unwrap_or(i64::MAX)));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    struct FakeClock {
        count: u8,
        time: Option<i64>,
    }
    impl TimeSource for FakeClock {
        fn exchange(
            &mut self,
            _: &str,
            port: u16,
            timeout: u64,
            packet: &[u8; 48],
        ) -> Result<(Vec<u8>, i64), TimeError> {
            assert_eq!(packet[0], 0x1b);
            assert_eq!(port, 123);
            assert_eq!(timeout, 10000);
            self.count += 1;
            if self.count < 3 {
                return Err(TimeError {
                    code: Some("EAGAIN".into()),
                    message: "try later".into(),
                });
            }
            let mut msg = vec![0; 48];
            msg[32..36].copy_from_slice(&2_208_989_000u32.to_be_bytes());
            msg[40..44].copy_from_slice(&0x8000_0000u32.to_be_bytes());
            Ok((msg, 200_000))
        }
        fn set_time(&mut self, time: i64) -> Result<(), String> {
            self.time = Some(time);
            Ok(())
        }
    }
    #[test]
    fn backoff_recovery_and_disable() {
        let dir = tempfile::tempdir().unwrap();
        let mut svc = Services::new(&dir.path().join("cfg")).unwrap();
        let mut clock = FakeClock {
            count: 0,
            time: None,
        };
        for t in [0, 9999, 10_000, 69_999] {
            svc.poll_ntp(t, &mut clock);
        }
        assert_eq!(clock.count, 1);
        assert_eq!(svc.ntp.state["type"], "transient");
        svc.poll_ntp(70_000, &mut clock);
        svc.poll_ntp(189_999, &mut clock);
        assert_eq!(clock.count, 2);
        svc.poll_ntp(190_000, &mut clock);
        assert_eq!(clock.time, Some(200_500));
        assert_eq!(svc.ntp.state["offset"], 500);
        svc.config.settings["embedded"] = json!(false);
        svc.poll_ntp(200_000_000, &mut clock);
        assert_eq!(clock.count, 3);
        assert!(decode(&[0; 47]).is_none());
    }
}

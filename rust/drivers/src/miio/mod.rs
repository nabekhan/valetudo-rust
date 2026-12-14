//! MiIO local UDP and dummycloud sessions. One session owns both sockets for a robot.
//! Consume [Session::events] in order and clone [Client] for concurrent commands.
mod adapter;
mod session;
mod web;
mod wifi;

pub(crate) use adapter::truthy;
pub use adapter::{Event, Model, Vendor};
use serde_json::Value;
pub use session::{Client, Session};
use std::{
    net::{Ipv4Addr, SocketAddr},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
pub(crate) use web::gslb_router;
pub use web::{Upload, upload_router};

pub const LOCAL_PORT: u16 = 54321;
pub const CLOUD_PORT: u16 = 8053;
pub const UPLOAD_PORT: u16 = 8079;

/// The socket addresses can be overridden independently of advertised endpoints.
/// Keys are supplied by the owner. This library never reads device files.
pub struct Config {
    pub local_bind: SocketAddr,
    pub local_peer: SocketAddr,
    pub cloud_bind: SocketAddr,
    pub advertised_ip: Ipv4Addr,
    /// None advertises the actual bound port, including OS-assigned ports.
    pub advertised_port: Option<u16>,
    pub map_upload_url_prefix: Option<String>,
    pub device_id: u32,
    pub cloud_secret: [u8; 16],
    pub local_secret: [u8; 16],
    /// Called on retry counts 10, 20, ... 100. Must not block the socket task.
    pub token_provider: Option<Box<dyn FnMut() -> [u8; 16] + Send>>,
}

impl Config {
    pub fn new(device_id: u32, local_secret: [u8; 16], cloud_secret: [u8; 16]) -> Self {
        Self {
            local_bind: (Ipv4Addr::LOCALHOST, 0).into(),
            local_peer: (Ipv4Addr::LOCALHOST, LOCAL_PORT).into(),
            cloud_bind: (Ipv4Addr::LOCALHOST, CLOUD_PORT).into(),
            advertised_ip: Ipv4Addr::LOCALHOST,
            advertised_port: Some(CLOUD_PORT),
            map_upload_url_prefix: None,
            device_id,
            cloud_secret,
            local_secret,
            token_provider: None,
        }
    }
    fn upload_prefix(&self) -> String {
        self.map_upload_url_prefix
            .clone()
            .unwrap_or_else(|| format!("http://{}:{UPLOAD_PORT}", self.advertised_ip))
    }
}

/// Convert a signed decimal device.conf DID using the firmware's unsigned cast.
pub fn device_id(value: &str) -> u32 {
    let value = value.trim_start();
    let digits = value.strip_prefix(['-', '+']).unwrap_or(value);
    let n = digits
        .bytes()
        .take_while(u8::is_ascii_digit)
        .fold(0u32, |n, d| {
            n.wrapping_mul(10).wrapping_add(u32::from(d - b'0'))
        });
    if value.starts_with('-') {
        n.wrapping_neg()
    } else {
        n
    }
}

/// Decode a 16-byte key or the first 32 hex characters from a configuration value.
pub fn secret(value: &[u8]) -> Option<[u8; 16]> {
    if value.len() < 32 {
        return value.get(..16)?.try_into().ok();
    }
    let mut key = [0; 16];
    for (out, pair) in key.iter_mut().zip(value.as_chunks::<2>().0) {
        *out = u8::from_str_radix(std::str::from_utf8(pair).ok()?, 16).ok()?;
    }
    Some(key)
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Interface {
    #[default]
    Auto,
    Local,
    Cloud,
}
#[derive(Clone, Copy, Debug, Default)]
pub struct Options {
    pub interface: Interface,
    pub timeout: Option<Duration>,
    /// Initial RetryWrapper counter, not a retry limit. Undefined starts at zero on first failure.
    pub retries: Option<u32>,
}

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("Invalid wifiConfig")]
    InvalidWifi,
    #[error(r#"Due to some broken firmwares, the {0} must not contain any of the following characters: ; \ / # ' ""#)]
    WifiParameter(&'static str),
    #[error("Dummycloud not connected. Failed to send message:{0}")]
    Disconnected(Value),
    #[error("request timed out:{0}")]
    Timeout(Value),
    #[error("request timed out:{0}")]
    Surrender(Value),
    #[error("{message}")]
    Firmware { message: String, response: Value },
    #[error("MiIO command queue full")]
    Busy,
    #[error("MiIO session closed")]
    Closed,
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error(transparent)]
    Protocol(#[from] valetudo_protocols::Error),
}

/// Integer prefix of decimal firmware fields, including string values with units.
pub(crate) fn integer(v: &Value) -> Option<i64> {
    if let Some(n) = v.as_i64() {
        return Some(n);
    }
    if let Some(n) = v.as_f64() {
        return Some(n.trunc() as i64);
    }
    let s = v.as_str()?.trim_start();
    let digits = s.strip_prefix(['-', '+']).unwrap_or(s);
    let len = digits.bytes().take_while(u8::is_ascii_digit).count();
    s[..s.len() - digits.len() + len].parse().ok()
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

fn local_id(ms: u64) -> u32 {
    const OFFSET: u64 = 86400;
    if ms > 2_678_400_000 {
        (OFFSET + (ms / 10 + u64::from(ms % 10 >= 5)) % (i32::MAX as u64 - OFFSET)) as u32
    } else {
        ((ms + 500) / 1000) as u32
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generates_message_ids_correctly() {
        // backend/test/lib/miio/MiioSocket_test.js
        for (ms, expected) in [
            (1000, 1),
            (86_399_000, 86_399),
            (86_400_000, 86_400),
            (2_678_399_000, 2_678_399),
            (2_678_400_000, 2_678_400),
            (2_678_401_000, 267_926_500),
            (85_895_889_870, 2_147_483_646),
            (85_895_889_880, 86_400),
            (107_369_862_340, 2_147_483_646),
            (107_369_862_350, 86_400),
        ] {
            assert_eq!(local_id(ms), expected);
        }
    }
}

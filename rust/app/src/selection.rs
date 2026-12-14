//! Parse the selected implementation's standalone inputs before opening sockets.
//! No file, environment or network fallback for device keys or peer addresses.
use crate::{Error, Value};
use serde::Deserialize;
use std::net::Ipv4Addr;
use tokio::net::TcpListener;
use valetudo_drivers::live::{self, Transport};
#[cfg(any(feature = "roborock", feature = "dreame", feature = "viomi"))]
use valetudo_drivers::miio;
#[cfg(feature = "midea")]
use valetudo_drivers::msmart;
use valetudo_robot::registry::Family;
use valetudo_services::Services;

#[cfg(any(feature = "roborock", feature = "dreame", feature = "viomi"))]
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct MiioSettings {
    device_id: Value,
    local_secret: String,
    cloud_secret: String,
    #[serde(default = "localhost")]
    ip: Ipv4Addr,
    local_port: u16,
    #[serde(default = "localhost")]
    dummycloud_ip: Ipv4Addr,
    #[serde(default = "localhost")]
    dummycloud_bind_ip: Ipv4Addr,
    #[serde(default = "cloud_port")]
    cloud_port: u16,
    #[serde(default = "upload_port")]
    upload_port: u16,
    map_upload_url_prefix: Option<String>,
}

const fn localhost() -> Ipv4Addr {
    Ipv4Addr::LOCALHOST
}
#[cfg(any(feature = "roborock", feature = "dreame", feature = "viomi"))]
const fn cloud_port() -> u16 {
    miio::CLOUD_PORT
}
#[cfg(any(feature = "roborock", feature = "dreame", feature = "viomi"))]
const fn upload_port() -> u16 {
    miio::UPLOAD_PORT
}

#[cfg(any(feature = "roborock", feature = "dreame", feature = "viomi"))]
fn secret(text: &str) -> Result<[u8; 16], Error> {
    if (text.len() == 16 || (text.len() == 32 && text.bytes().all(|b| b.is_ascii_hexdigit())))
        && text.is_ascii()
        && !text.bytes().any(|b| b.is_ascii_control())
        && let Some(key) = miio::secret(text.as_bytes())
        && key != [0; 16]
        && key != [b'0'; 16]
        && !text.trim().is_empty()
    {
        return Ok(key);
    }
    Err("Invalid MiIO secret, expected 16 ASCII bytes or 32 hex digits".into())
}

#[cfg(any(feature = "roborock", feature = "dreame", feature = "viomi"))]
impl MiioSettings {
    fn transport(self) -> Result<Selection, Error> {
        if self.local_port == 0
            || !self.ip.is_loopback()
            || !self.dummycloud_ip.is_loopback()
            || self.dummycloud_ip != self.dummycloud_bind_ip
        {
            return Err(
                "MiIO requires a loopback peer port and matching loopback cloud addresses".into(),
            );
        }
        let id = match self.device_id {
            Value::Number(n) => n.as_i64(),
            Value::String(text) => text.parse::<i64>().ok(),
            _ => None,
        }
        .filter(|&n| n != 0 && (i64::from(i32::MIN)..=i64::from(u32::MAX)).contains(&n))
        .ok_or("Invalid MiIO deviceId")?;
        let mut cfg = miio::Config::new(
            id as u32,
            secret(&self.local_secret)?,
            secret(&self.cloud_secret)?,
        );
        cfg.local_peer = (self.ip, self.local_port).into();
        cfg.cloud_bind = (self.dummycloud_bind_ip, self.cloud_port).into();
        if cfg.local_peer == cfg.cloud_bind {
            return Err("MiIO peer and cloud ports conflict".into());
        }
        cfg.advertised_ip = self.dummycloud_ip;
        cfg.advertised_port = None;
        if let Some(prefix) = self.map_upload_url_prefix
            && (self.upload_port == 0
                || prefix != format!("http://{}:{}", self.dummycloud_ip, self.upload_port))
        {
            return Err("mapUploadUrlPrefix must match the local upload listener".into());
        }
        Ok(Selection::Miio(cfg, self.upload_port))
    }
}

#[cfg(feature = "midea")]
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct MSmartSettings {
    ca_pem: String,
    key_pem: String,
    mqtt_port: u16,
    https_port: u16,
}

#[cfg(feature = "midea")]
impl MSmartSettings {
    fn transport(self) -> Result<Selection, Error> {
        if self.mqtt_port != 0 && self.https_port == self.mqtt_port {
            return Err("MSmart MQTT and HTTPS ports conflict".into());
        }
        let tls = msmart::local_tls(&self.ca_pem, &self.key_pem)
            .map_err(|_| "Invalid MSmart signing certificate or key")?;
        let mut cfg = msmart::Config::local(tls, msmart::Registration::generate()?);
        cfg.mqtt = (localhost(), self.mqtt_port).into();
        cfg.https = (localhost(), self.https_port).into();
        Ok(Selection::MSmart(cfg))
    }
}

pub(super) enum Selection {
    #[cfg(any(feature = "roborock", feature = "dreame", feature = "viomi"))]
    Miio(miio::Config, u16),
    #[cfg(feature = "midea")]
    MSmart(msmart::Config),
}

impl Selection {
    pub(super) fn parse(services: &Services) -> Result<Option<Self>, Error> {
        let settings = &services.config()["robot"]["implementationSpecificConfig"];
        // Do not forward serde errors that can contain private input values.
        match services.profile().family() {
            #[cfg(feature = "simulator")]
            Family::Mock if settings.as_object().is_some_and(|m| m.is_empty()) => Ok(None),
            #[cfg(feature = "simulator")]
            Family::Mock => Err("MockValetudoRobot does not accept transport settings".into()),
            #[cfg(any(feature = "roborock", feature = "dreame", feature = "viomi"))]
            Family::Roborock | Family::Dreame | Family::Viomi => {
                MiioSettings::deserialize(settings)
                    .map_err(|_| "Invalid or incomplete MiIO transport settings")?
                    .transport()
                    .map(Some)
            }
            #[cfg(feature = "midea")]
            Family::Midea => MSmartSettings::deserialize(settings)
                .map_err(|_| "Invalid or incomplete MSmart transport settings")?
                .transport()
                .map(Some),
            #[cfg(not(all(
                feature = "simulator",
                feature = "midea",
                any(feature = "roborock", feature = "dreame", feature = "viomi")
            )))]
            _ => Err("Robot implementation is not available in this build".into()),
        }
    }

    pub(super) async fn bind(
        self,
        config: live::Config,
        device: Option<std::sync::Arc<crate::device::Device>>,
        services: std::sync::Arc<tokio::sync::Mutex<Services>>,
    ) -> Result<(live::Session, Option<TcpListener>), Error> {
        let (transport, uploads) = match self {
            #[cfg(any(feature = "roborock", feature = "dreame", feature = "viomi"))]
            Self::Miio(mut cfg, port) => {
                let listener = TcpListener::bind((cfg.advertised_ip, port)).await?;
                cfg.map_upload_url_prefix = Some(format!("http://{}", listener.local_addr()?));
                (Transport::Miio(cfg), Some(listener))
            }
            #[cfg(feature = "midea")]
            Self::MSmart(cfg) => (Transport::MSmart(cfg), None),
        };
        let session = live::Session::bind_with_events(
            config,
            transport,
            move |driver| {
                if let Some(device) = device {
                    device.attach(driver)?;
                }
                Ok(())
            },
            async move |update: &live::Update| match update {
                live::Update::Raise(event) => services
                    .lock()
                    .await
                    .rehydrate_events(&Value::Array(vec![event.clone()])),
                live::Update::Processed(id) => services.lock().await.mark_processed(id),
                _ => {}
            },
        )
        .await?;
        Ok((session, uploads))
    }
}

/// The app accepts literal loopback brokers only. Recheck writes as well as startup.
pub(super) fn local_mqtt(config: &Value) -> bool {
    if config["enabled"] != true {
        return true;
    }
    let connection = &config["connection"];
    let local = connection["host"]
        .as_str()
        .and_then(|s| s.parse::<std::net::IpAddr>().ok())
        .is_some_and(|ip| ip.is_loopback());
    let port = connection["port"]
        .as_u64()
        .is_some_and(|n| (1..=65535).contains(&n));
    let tls = &connection["tls"];
    let explicit_tls = tls["ignoreCertificateErrors"] == true
        || tls["ca"].as_str().is_some_and(|s| !s.trim().is_empty());
    local && port && (tls["enabled"] != true || explicit_tls)
}

use crate::Services;
use serde_json::{Value, json};
use std::net::Ipv4Addr;
use uuid::{Uuid, uuid};

fn xml(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

const NAMESPACE: Uuid = uuid!("be5f1ffc-c150-4785-9ebb-08fcfe90c933");

impl Services {
    /// Derive the original SSDP identity from an injected, ordered interface snapshot.
    /// Repeated addresses are removed in first-seen order.
    pub fn set_discovery_macs(&mut self, macs: &[String]) {
        let mut unique = std::collections::HashSet::new();
        let key: String = macs
            .iter()
            .filter(|mac| unique.insert(*mac))
            .map(String::as_str)
            .collect();
        self.discovery_uuid = Some(Uuid::new_v5(&NAMESPACE, key.as_bytes()));
    }

    /// Advertise the bound HTTP listener when a fixture overrides the configured port.
    pub fn set_bound_port(&mut self, port: u16) {
        self.bound_port = Some(port);
    }

    pub(super) fn discovery_port(&self) -> Option<u16> {
        self.bound_port.or_else(|| {
            self.config()["webserver"]["port"]
                .as_u64()
                .and_then(|p| u16::try_from(p).ok())
        })
    }

    fn discovery_id(&self) -> Uuid {
        // Use the runtime identifier rather than collecting the host's MAC addresses.
        self.discovery_uuid
            .unwrap_or_else(|| Uuid::new_v5(&NAMESPACE, self.system_id.as_bytes()))
    }

    fn custom_name(&self) -> Option<&str> {
        self.config()["valetudo"]["customizations"]["friendlyName"]
            .as_str()
            .filter(|s| !s.is_empty())
    }

    fn discovery_enabled(&self) -> bool {
        self.config()["embedded"] == true
            && self.config()["networkAdvertisement"]["enabled"] == true
    }

    #[must_use]
    pub fn friendly_name(&self) -> String {
        self.custom_name().map_or_else(
            || format!("Valetudo {} {}", self.profile.model_name, self.system_id),
            str::to_owned,
        )
    }

    #[must_use]
    pub fn zeroconf_hostname(&self) -> String {
        format!("valetudo-{}.local", self.system_id.to_lowercase())
    }

    /// Generate the `UPnP` XML response for a hostname without a scheme or port.
    #[must_use]
    pub fn ssdp_description(&self, address: &str) -> String {
        let name = xml(&self.friendly_name());
        let model = xml(&self.profile.model_name);
        let manufacturer = xml(&self.profile.manufacturer);
        let version = xml(self.version["release"].as_str().unwrap_or("unknown"));
        let address = xml(address);
        let id = self.discovery_id();
        format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<root xmlns="urn:schemas-upnp-org:device-1-0">
  <specVersion>
    <major>1</major>
    <minor>0</minor>
  </specVersion>
  <device>
    <deviceType>urn:schemas-upnp-org:device:Basic:1</deviceType>
    <friendlyName>{name}</friendlyName>
    <manufacturer>{manufacturer}</manufacturer>
    <manufacturerURL>https://valetudo.cloud</manufacturerURL>
    <modelDescription>Valetudo-enabled robot</modelDescription>
    <modelName>{model}</modelName>
    <modelNumber>{version} (Valetudo)</modelNumber>
    <modelURL>https://valetudo.cloud</modelURL>
    <UDN>uuid:{id}</UDN>
    <presentationURL>http://{address}</presentationURL>
  </device>
</root>"#
        )
    }

    /// Encode the SSDP response for a supplied datagram and local interface.
    /// No socket is opened. Non-embedded and disabled configurations remain silent.
    #[must_use]
    pub fn ssdp_reply(&self, request: &[u8], ip: Ipv4Addr) -> Option<String> {
        let contains = |needle: &[u8]| request.windows(needle.len()).any(|window| window == needle);
        if !self.discovery_enabled() || !contains(b"M-SEARCH") || !contains(b"ST: upnp:rootdevice")
        {
            return None;
        }
        let id = self.discovery_id();
        let version = self.version["release"].as_str()?;
        let port = self.discovery_port()?;
        Some(format!(
            "HTTP/1.1 200 OK\r\nST: upnp:rootdevice\r\nUSN: uuid:{id}::upnp:rootdevice\r\nCACHE-CONTROL: max-age=1800\r\nSERVER: Valetudo/{version} UPnP/1.1\r\nLOCATION: http://{ip}:{port}/_ssdp/valetudo.xml\r\n\r\n"
        ))
    }

    /// Build the Bonjour service descriptors for a publisher without opening sockets.
    #[must_use]
    pub fn bonjour_services(&self) -> Vec<Value> {
        if !self.discovery_enabled() {
            return vec![];
        }
        let mut txt = json!({"id":self.system_id,"model":self.profile.model_name,"manufacturer":self.profile.manufacturer,"version":self.version["release"]});
        if let Some(name) = self.custom_name() {
            txt["name"] = json!(name);
        }
        [(" Web", "http"), ("", "valetudo")]
            .into_iter()
            .map(|(suffix, kind)| {
                json!({
                    "name":format!("Valetudo {}{suffix}",self.system_id),
                    "type":kind,
                    "host":self.zeroconf_hostname(),
                    "port":self.discovery_port(),
                    "probe":false,
                    "txt":txt
                })
            })
            .collect()
    }
}

//! Supplied device observations for embedded integration. Firmware paths are
//! dictionary keys only. A missing entry never falls back to the host.
use crate::{Error, Value, duststreamer::Supervisor};
#[cfg(any(feature = "dreame", feature = "midea"))]
use base64::{Engine, engine::general_purpose::STANDARD};
use serde::Deserialize;
#[cfg(any(feature = "dreame", feature = "midea"))]
use std::io::Write;
use std::{
    collections::HashMap,
    io,
    net::SocketAddrV4,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};
#[cfg(any(feature = "dreame", feature = "midea"))]
use tempfile::NamedTempFile;
#[cfg(feature = "midea")]
use valetudo_drivers::midea::RoomStore;
#[cfg(feature = "viomi")]
use valetudo_drivers::viomi::Viomi;
use valetudo_drivers::{
    live::Driver,
    wifi::{Link, Wifi},
};
use valetudo_robot::registry::DeviceInfo;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Input {
    files: HashMap<String, String>,
    #[cfg(any(feature = "dreame", feature = "midea"))]
    #[serde(default)]
    images: HashMap<String, String>,
    #[serde(default)]
    addresses: Vec<String>,
    link: Option<String>,
    scan: Option<String>,
    provisioning_peer: Option<SocketAddrV4>,
    camera: Option<CameraInput>,
}

pub(super) struct Device {
    files: HashMap<String, String>,
    #[cfg(any(feature = "dreame", feature = "midea"))]
    pub images: HashMap<String, NamedTempFile>,
    #[cfg(feature = "midea")]
    rooms: std::sync::Mutex<Option<String>>,
    addresses: Vec<String>,
    link: Option<String>,
    scan: Option<String>,
    #[cfg(feature = "midea")]
    provisioning_peer: Option<SocketAddrV4>,
    camera: Option<CameraInput>,
    supervisor: Option<Arc<Supervisor>>,
    removed: Arc<AtomicBool>,
}

impl Device {
    pub fn parse(value: Value) -> Result<Self, Error> {
        let data: Input = serde_json::from_value(value).map_err(|_| "Invalid device fixture")?;
        if data
            .provisioning_peer
            .is_some_and(|p| !p.ip().is_loopback() || p.port() == 0)
        {
            return Err("Provisioning requires an explicit loopback peer".into());
        }
        let supervisor = match data.camera {
            None => None,
            Some(CameraInput {
                port: 1..,
                peer: Some(peer),
                supervise: false,
            }) if peer.ip().is_loopback() && peer.port() != 0 => None,
            Some(CameraInput {
                port: 1..,
                peer: None,
                supervise: true,
            }) => Some(Arc::new(Supervisor::new()?)),
            _ => {
                return Err(
                    "Camera requires a nonzero port and either a loopback peer or supervision"
                        .into(),
                );
            }
        };
        #[cfg(feature = "midea")]
        let mut data = data;
        // A corrupt document affects room metadata only, never startup.
        #[cfg(feature = "midea")]
        let rooms = data.files.remove("/oem/slam/room_cfg02.settings");
        #[cfg(any(feature = "dreame", feature = "midea"))]
        let mut images = HashMap::new();
        #[cfg(any(feature = "dreame", feature = "midea"))]
        for (name, encoded) in data.images {
            let mut file = NamedTempFile::new()?;
            file.write_all(&STANDARD.decode(encoded)?)?;
            images.insert(name, file);
        }
        Ok(Self {
            files: data.files,
            #[cfg(any(feature = "dreame", feature = "midea"))]
            images,
            #[cfg(feature = "midea")]
            rooms: std::sync::Mutex::new(rooms),
            link: data.link,
            scan: data.scan,
            addresses: data.addresses,
            #[cfg(feature = "midea")]
            provisioning_peer: data.provisioning_peer,
            camera: data.camera,
            supervisor,
            removed: Arc::new(AtomicBool::new(false)),
        })
    }

    pub async fn finish_camera(&self) -> Result<(), Error> {
        if let Some(supervisor) = &self.supervisor {
            supervisor.finish().await?;
        }
        Ok(())
    }

    pub fn read(&self, key: &str) -> Option<String> {
        self.files.get(key).cloned()
    }
    pub fn info(&self) -> DeviceInfo {
        DeviceInfo::from_files(|key| self.read(key))
    }
    pub fn attach(
        self: Arc<Self>,
        mut driver: Driver<'_>,
    ) -> Result<(), valetudo_drivers::live::Error> {
        if let Some(input) = self.camera {
            let camera_host = CameraSource {
                input,
                socket: None,
                supervisor: self.supervisor.clone(),
                playback: None,
                removed: self.removed.clone(),
            };
            match &mut driver {
                #[cfg(feature = "dreame")]
                Driver::Dreame(d) => d.set_camera_host(camera_host)?,
                #[cfg(feature = "midea")]
                Driver::Midea(d) => d.set_camera_host(camera_host)?,
                #[cfg(feature = "roborock")]
                Driver::Roborock(d) => d.set_camera_host(camera_host)?,
                #[cfg(feature = "viomi")]
                Driver::Viomi(_) => {
                    drop(camera_host);
                    return Err(valetudo_drivers::live::Error::Selection(
                        "No camera on Viomi".into(),
                    ));
                }
            }
        }
        let link = self.clone();
        let scan = self.clone();
        let wifi = Wifi::new(
            move || Link {
                stdout: link.link.clone().unwrap_or_default(),
                addresses: link.addresses.clone(),
            },
            move || {
                std::future::ready(
                    scan.scan
                        .clone()
                        .ok_or_else(|| io::Error::from(io::ErrorKind::NotFound)),
                )
            },
        );
        match driver {
            #[cfg(feature = "roborock")]
            Driver::Roborock(d) => d.wifi = Some(wifi),
            #[cfg(feature = "dreame")]
            Driver::Dreame(d) => d.wifi = Some(wifi),
            #[cfg(feature = "viomi")]
            Driver::Viomi(d) => {
                d.wifi = Some(wifi);
                if let Some(text) = self.files.get(Viomi::CARPET_CONFIG_PATH) {
                    d.load_carpet_config(text);
                }
            }
            #[cfg(feature = "midea")]
            Driver::Midea(d) => {
                d.wifi = Some(wifi);
                d.provisioning_address = self.provisioning_peer.map(Into::into);
                d.check_resources(|name| self.files.contains_key(name));
                d.set_room_store(Rooms(self));
            }
        }
        Ok(())
    }
}

// Retain room edits across an in-process Phoenix restart.
#[cfg(feature = "midea")]
struct Rooms(Arc<Device>);
#[cfg(feature = "midea")]
impl RoomStore for Rooms {
    fn load(&self) -> io::Result<Option<Value>> {
        let rooms = self
            .0
            .rooms
            .lock()
            .map_err(|_| io::Error::other("Room store poisoned"))?;
        rooms
            .as_deref()
            .map(serde_json::from_str)
            .transpose()
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))
    }
    fn replace(&self, document: &Value) -> io::Result<()> {
        *self
            .0
            .rooms
            .lock()
            .map_err(|_| io::Error::other("Room store poisoned"))? =
            Some(serde_json::to_string(document)?);
        Ok(())
    }
}

#[derive(Clone, Copy, Deserialize)]
#[serde(deny_unknown_fields)]
struct CameraInput {
    port: u16,
    peer: Option<SocketAddrV4>,
    #[serde(default)]
    supervise: bool,
}

struct CameraSource {
    input: CameraInput,
    socket: Option<tokio::net::UdpSocket>,
    supervisor: Option<Arc<Supervisor>>,
    playback: Option<tokio::sync::mpsc::Receiver<()>>,
    removed: Arc<AtomicBool>,
}

impl valetudo_drivers::camera::CameraHost for CameraSource {
    fn independent(&self) -> bool {
        true
    }
    fn installed(&self) -> bool {
        !self.removed.load(Ordering::Acquire)
            && self
                .supervisor
                .as_ref()
                .is_none_or(|helper| helper.installed())
    }
    fn start(&mut self, args: &[&str]) -> io::Result<()> {
        let bind = || {
            let socket =
                std::net::UdpSocket::bind((std::net::Ipv4Addr::LOCALHOST, self.input.port))?;
            if let Some(peer) = self.input.peer {
                socket.connect(peer)?;
            }
            socket.set_nonblocking(true)?;
            tokio::net::UdpSocket::from_std(socket)
        };
        if let Some(helper) = &self.supervisor {
            let (tx, rx) = tokio::sync::mpsc::channel(1);
            self.playback = Some(rx);
            // The original flushes HTTP headers before asynchronous socket
            // or spawn failures. A closed channel ends that first stream.
            if let Ok(socket) = bind() {
                self.socket = Some(socket);
                helper.start(args, self.input.port, tx);
            }
        } else {
            self.socket = Some(bind()?);
        }
        Ok(())
    }
    fn take_playback(&mut self) -> Option<tokio::sync::mpsc::Receiver<()>> {
        self.playback.take()
    }
    fn receiver(&self) -> Option<&tokio::net::UdpSocket> {
        self.socket.as_ref()
    }
    fn stop(&mut self) {
        self.socket = None;
    }
    fn uninstall(&mut self) -> io::Result<()> {
        self.removed.store(true, Ordering::Release);
        Ok(())
    }
}

#[cfg(all(test, feature = "midea"))]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn room_documents_survive_reattachment_and_distinguish_bad_input_from_absence() {
        let key = "/oem/slam/room_cfg02.settings";
        let snapshot = |files| Arc::new(Device::parse(json!({"files":files})).unwrap());
        assert_eq!(Rooms(snapshot(json!({}))).load().unwrap(), None);
        let bad = Rooms(snapshot(json!({(key):"{"})));
        assert_eq!(bad.load().unwrap_err().kind(), io::ErrorKind::InvalidData);
        let original = json!({"rooms":[{"id":7,"name":"Hall","groundMaterialType":1}],"map":2});
        let device = snapshot(json!({(key):original.to_string()}));
        let first = Rooms(device.clone());
        let mut edited = first.load().unwrap().unwrap();
        assert_eq!(edited, original);
        edited["rooms"][0]["name"] = json!("Den");
        first.replace(&edited).unwrap();
        drop(first);
        assert_eq!(Rooms(device).load().unwrap(), Some(edited));
    }
}

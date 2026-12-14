//! Embedded device inputs. Linux observations require explicit opt-in.
//! Service fixtures never access host network or model information.
mod linux_info;
mod linux_wifi;
#[cfg(any(feature = "midea", feature = "dreame"))]
mod media;
use crate::{Error, Value, duststreamer::Supervisor};
#[cfg(any(feature = "dreame", feature = "midea"))]
use base64::{Engine, engine::general_purpose::STANDARD};
use linux_info::LinuxInfo;
use linux_wifi::LinuxWifi;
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
    #[serde(default)]
    linux_wifi: bool,
    #[serde(default)]
    linux_device_info: bool,
    #[serde(default)]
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
    linux_wifi: Option<LinuxWifi>,
    linux_info: Option<LinuxInfo>,
    info: DeviceInfo,
    files: HashMap<String, String>,
    #[cfg(any(feature = "dreame", feature = "midea"))]
    linux_images: bool,
    #[cfg(feature = "midea")]
    room_root: Option<std::path::PathBuf>,
    #[cfg(feature = "midea")]
    linux_speaker: bool,
    #[cfg(any(feature = "midea", feature = "dreame"))]
    images: HashMap<String, NamedTempFile>,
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
    disabled_marker: Option<std::path::PathBuf>,
}

impl Device {
    pub fn parse(value: Value) -> Result<Self, Error> {
        #[cfg(any(feature = "midea", feature = "dreame"))]
        {
            Self::parse_embedded(
                value,
                cfg!(target_os = "linux").then_some(std::path::Path::new("/")),
            )
        }
        #[cfg(not(any(feature = "midea", feature = "dreame")))]
        Self::parse_with_sources(value, LinuxWifi::system, LinuxInfo::system)
    }
    pub fn from_file(path: &std::path::Path) -> Result<Self, Error> {
        let mut device = Self::parse(serde_json::from_slice(&std::fs::read(path)?)?)?;
        if device.camera.is_some() {
            let mut marker = path.canonicalize()?.into_os_string();
            marker.push(".camera-disabled");
            let marker = std::path::PathBuf::from(marker);
            // A dangling symlink or unreadable marker must never re-enable a camera.
            match marker.symlink_metadata() {
                Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                _ => device.removed.store(true, Ordering::Release),
            }
            device.disabled_marker = Some(marker);
        }
        Ok(device)
    }
    pub fn parse_fixture(value: Value) -> Result<Self, Error> {
        Self::parse_with_sources(
            value,
            || Err("Fixture cannot enable linuxWifi".into()),
            || Err("Fixture cannot enable linuxDeviceInfo".into()),
        )
    }
    #[cfg(all(test, unix))]
    fn parse_with_wifi(
        value: Value,
        host: impl FnOnce() -> Result<LinuxWifi, Error>,
    ) -> Result<Self, Error> {
        Self::parse_with_sources(value, host, || panic!("unexpected host file access"))
    }
    fn parse_with_sources(
        value: Value,
        host: impl FnOnce() -> Result<LinuxWifi, Error>,
        system_info: impl FnOnce() -> Result<LinuxInfo, Error>,
    ) -> Result<Self, Error> {
        if value.get("files").is_none() && value["linuxDeviceInfo"] != true {
            return Err("Invalid device fixture".into());
        }
        let mut data: Input =
            serde_json::from_value(value).map_err(|_| "Invalid device fixture")?;
        if data.linux_wifi
            && (data.link.is_some() || data.scan.is_some() || !data.addresses.is_empty())
        {
            return Err("linuxWifi cannot be combined with Wi-Fi snapshots".into());
        }
        let linux_wifi = data.linux_wifi.then(host).transpose()?;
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
        let linux_info = data.linux_device_info.then(system_info).transpose()?;
        // Extract only registry selectors. Do not keep device.conf text, keys
        // or device IDs in the long-lived file map, even for snapshots.
        let info = DeviceInfo::from_files(|path| {
            let supplied = data.files.remove(path);
            match &linux_info {
                Some(host) => host.selector(path),
                None => supplied,
            }
        });
        data.files.retain(|key, _| !linux_info::is_selector(key));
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
            linux_wifi,
            linux_info,
            info,
            files: data.files,
            #[cfg(any(feature = "dreame", feature = "midea"))]
            linux_images: false,
            #[cfg(feature = "midea")]
            room_root: None,
            #[cfg(feature = "midea")]
            linux_speaker: false,
            #[cfg(any(feature = "midea", feature = "dreame"))]
            images,
            #[cfg(feature = "midea")]
            rooms: std::sync::Mutex::new(rooms),
            link: data.link,
            scan: data.scan,
            addresses: data.addresses,
            #[cfg(feature = "midea")]
            provisioning_peer: data.provisioning_peer.or_else(|| {
                data.linux_wifi
                    .then_some(SocketAddrV4::new(std::net::Ipv4Addr::LOCALHOST, 9999))
            }),
            camera: data.camera,
            supervisor,
            removed: Arc::new(AtomicBool::new(false)),
            disabled_marker: None,
        })
    }

    pub async fn finish_camera(&self) -> Result<(), Error> {
        if let Some(supervisor) = &self.supervisor {
            supervisor.finish().await?;
        }
        Ok(())
    }

    pub fn read(&self, key: &str) -> Option<String> {
        match &self.linux_info {
            Some(host) => host.version(key),
            None => self.files.get(key).cloned(),
        }
    }
    pub fn firmware_root(&self) -> Option<&std::path::Path> {
        self.linux_info.as_ref().map(LinuxInfo::root)
    }
    pub fn info(&self) -> &DeviceInfo {
        &self.info
    }
    fn wifi(self: &Arc<Self>) -> Wifi {
        if let Some(linux) = &self.linux_wifi {
            return linux.provider();
        }
        let link = self.clone();
        let scan = self.clone();
        Wifi::new(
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
        )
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
                disabled_marker: self.disabled_marker.clone(),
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
        let wifi = self.wifi();
        match driver {
            #[cfg(feature = "roborock")]
            Driver::Roborock(d) => d.wifi = Some(wifi),
            #[cfg(feature = "dreame")]
            Driver::Dreame(d) => d.wifi = Some(wifi),
            #[cfg(feature = "viomi")]
            Driver::Viomi(d) => {
                d.wifi = Some(wifi);
                if let Some(text) = self.linux_info.as_ref().and_then(LinuxInfo::carpet) {
                    d.load_carpet_config(&text);
                } else if let Some(text) = self.files.get(Viomi::CARPET_CONFIG_PATH) {
                    d.load_carpet_config(text);
                }
            }
            #[cfg(feature = "midea")]
            Driver::Midea(d) => {
                d.wifi = Some(wifi);
                d.provisioning_address = self.provisioning_peer.map(Into::into);
                d.check_resources(|name| {
                    self.linux_info
                        .as_ref()
                        .map_or_else(|| self.files.contains_key(name), |host| host.has_ai_model())
                });
                if self.linux_speaker {
                    d.set_speaker_async(|| media::play_sound(std::path::Path::new("mp3aplay")));
                }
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
        if let Some(root) = &self.0.room_root {
            return media::load_rooms(root);
        }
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
        if let Some(root) = &self.0.room_root {
            media::open_rooms(root)?;
            return root.join(media::ROOMS).replace(document);
        }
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
    disabled_marker: Option<std::path::PathBuf>,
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
        if let Some(path) = &self.disabled_marker {
            match std::fs::File::create_new(path) {
                Ok(file) => {
                    file.sync_all()?;
                    if let Some(parent) = path.parent() {
                        std::fs::File::open(parent)?.sync_all()?;
                    }
                }
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
                Err(e) => return Err(e),
            }
        }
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

#[cfg(test)]
#[test]
fn camera_kill_survives_device_restart_without_overwriting_a_marker() {
    use valetudo_drivers::camera::CameraHost;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("settings.json");
    std::fs::write(
        &path,
        br#"{"files":{},"camera":{"peer":"127.0.0.1:19101","port":19102}}"#,
    )
    .unwrap();
    let boot = || {
        let d = Device::from_file(&path).unwrap();
        CameraSource {
            input: d.camera.unwrap(),
            socket: None,
            supervisor: None,
            playback: None,
            removed: d.removed,
            disabled_marker: d.disabled_marker,
        }
    };
    let mut first = boot();
    assert!(first.installed());
    first.uninstall().unwrap();
    assert!(!boot().installed());
    let marker = dir.path().join("settings.json.camera-disabled");
    std::fs::write(&marker, "preserve").unwrap();
    boot().uninstall().unwrap();
    assert_eq!(std::fs::read_to_string(&marker).unwrap(), "preserve");
    std::fs::remove_file(marker).unwrap();
    assert!(boot().installed());
}

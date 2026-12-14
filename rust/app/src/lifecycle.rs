//! Per-run files, with opt-in persistent checkpoints for supervised devices.
use crate::{Application, Backend, Error, Server, host::Fixture};
use serde_json::Value;
use std::{
    fs::{self, File},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    time::Duration,
};
use tempfile::{NamedTempFile, TempDir};
use valetudo_services::{
    Services,
    phoenix::{Cycle, Rebirth},
    system::{Control, ProcessControls, configure, memory_excess},
};

const GENERATION: &str = "valetudo_phnx_cycle.json";
const MAP: &str = "valetudo_phnx_map.json";
const EVENTS: &str = "valetudo_phnx_events.json";

pub(super) struct Sandbox {
    pub settings: PathBuf,
    pub transport_file: Option<PathBuf>,
    pub rejected_index: bool,
    pub install: Option<crate::update::Install>,
    pub device: Option<std::sync::Arc<crate::device::Device>>,
    recovery: Option<(PathBuf, File)>,
    folder: TempDir,
    pub log: File,
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        // A concurrent helper spawn can briefly inherit the open descriptor
        // before exec. Release the lock even while that duplicate exists.
        if let Some((_, lock)) = &self.recovery {
            let _ = lock.unlock();
        }
    }
}

impl Sandbox {
    pub fn production(settings: &Path) -> Result<Self, Error> {
        let mut sandbox = Self::new(settings)?;
        match crate::update::Install::from_env() {
            Ok(policy) => sandbox.install = policy,
            Err(_)
                if std::env::var_os("VALETUDO_RUST_UPDATE").is_some_and(|path| {
                    Path::new(&path)
                        .file_name()
                        .is_some_and(|name| name == "valetudo-release.json")
                }) =>
            {
                sandbox.rejected_index = true
            }
            Err(error) => return Err(error),
        }
        Ok(sandbox)
    }

    pub fn new(settings: &Path) -> io::Result<Self> {
        let mut builder = tempfile::Builder::new();
        builder.prefix("valetudo-");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            builder.permissions(fs::Permissions::from_mode(0o700));
        }
        let folder = builder.tempdir()?;
        for dir in ["tmp", "shm"] {
            fs::create_dir(folder.path().join(dir))?;
        }
        let mut options = File::options();
        options.create_new(true).read(true).append(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        // An explicitly supplied log may only name a new file in the same
        // disposable configuration directory. Never read or truncate a user file.
        let external = std::env::var_os("VALETUDO_LOG_PATH")
            .map(PathBuf::from)
            .filter(|path| {
                let Some(dir) = path.parent().and_then(|p| p.canonicalize().ok()) else {
                    return false;
                };
                settings
                    .parent()
                    .and_then(|p| p.canonicalize().ok())
                    .as_ref()
                    == Some(&dir)
                    && std::env::temp_dir()
                        .canonicalize()
                        .is_ok_and(|tmp| dir.starts_with(tmp))
            });
        let log = match external.and_then(|p| options.open(p).ok()) {
            Some(file) => file,
            None => options.open(folder.path().join("valetudo.log"))?,
        };
        Ok(Self {
            settings: settings.to_owned(),
            rejected_index: false,
            install: None,
            device: None,
            transport_file: None,
            recovery: None,
            folder,
            log,
        })
    }
    pub fn on_firmware(&self) -> bool {
        self.device
            .as_ref()
            .is_some_and(|device| device.firmware_root().is_some())
    }

    pub fn services(&self) -> Result<Services, Error> {
        match &self.device {
            Some(device) => Services::open_vendor_fixture(&self.settings, device.info()),
            #[cfg(feature = "simulator")]
            None => Services::open_embedded_mock(&self.settings),
            #[cfg(not(feature = "simulator"))]
            None => Err("Vendor fixtures require a device snapshot".into()),
        }
    }

    pub fn path(&self) -> &Path {
        self.folder.path()
    }
    fn state_dir(&self) -> &Path {
        self.recovery
            .as_ref()
            .map_or_else(|| self.path(), |(path, _)| path.as_path())
    }
    pub fn supervised(&self) -> bool {
        self.recovery.is_some()
    }
    pub fn resume(&mut self, dir: &Path) -> Result<Cycle, Error> {
        let meta = dir.symlink_metadata()?;
        if !meta.is_dir() {
            return Err("Recovery requires a dedicated directory".into());
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            if meta.mode() & 0o077 != 0 {
                return Err("Recovery directory must be private (0700)".into());
            }
        }
        let lock = File::open(dir)?;
        lock.try_lock()?;
        self.recovery = Some((dir.canonicalize()?, lock));
        let Some(payload) = self.read_checkpoint(GENERATION)? else {
            return Ok(Cycle::default());
        };
        if payload["settings"].as_str() != self.settings.canonicalize()?.to_str() {
            return Err("Recovery directory belongs to another configuration".into());
        }
        let cycle = Cycle::resume(payload["cycle"].as_str().ok_or("Invalid checkpoint")?)?;
        fs::remove_file(self.state_dir().join(GENERATION))?;
        Ok(cycle)
    }
    fn commit_cycle(&self, payload: &str) -> Result<(), Error> {
        if let Some((_, lock)) = &self.recovery {
            self.save(
                GENERATION,
                &serde_json::json!({"settings":self.settings.canonicalize()?,"cycle":payload}),
            )?;
            lock.sync_all()?;
        }
        Ok(())
    }
    fn save(&self, name: &str, value: &Value) -> Result<(), Error> {
        let mut tmp = NamedTempFile::new_in(self.state_dir())?;
        serde_json::to_writer(&mut tmp, value)?;
        tmp.flush()?;
        tmp.as_file().sync_all()?;
        tmp.persist(self.state_dir().join(name))?;
        Ok(())
    }
    fn consume(&self, name: &str) -> io::Result<Option<Value>> {
        let data = self.read_checkpoint(name);
        if !matches!(data, Ok(None)) {
            fs::remove_file(self.state_dir().join(name))?;
        }
        data
    }
    fn read_checkpoint(&self, name: &str) -> io::Result<Option<Value>> {
        let path = self.state_dir().join(name);
        if let Ok(metadata) = path.symlink_metadata()
            && !metadata.is_file()
        {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let file = match File::open(&path) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            other => other?,
        };
        let mut buf = Vec::new();
        file.take((8 << 20) + 1).read_to_end(&mut buf)?;
        if buf.len() > 8 << 20 {
            return Err(io::ErrorKind::InvalidData.into());
        }
        serde_json::from_slice(&buf).map(Some).map_err(Into::into)
    }
    pub fn restore(
        &self,
        cycle: &Cycle,
        fixture: Fixture,
        services: &mut Services,
        restore_map: impl FnOnce(Value) -> bool,
    ) -> Vec<&'static str> {
        let mut warnings = Vec::new();
        let mut events = None;
        if cycle.generation() > 0 {
            match self.consume(MAP) {
                Ok(None) => {}
                Ok(Some(data)) => {
                    if !restore_map(data) {
                        warnings.push("Failed to restore ValetudoMap.")
                    }
                }
                Err(_) => warnings.push("Failed to restore ValetudoMap."),
            }
            match self.consume(EVENTS) {
                Ok(None) => {}
                Ok(Some(data)) if data.is_array() => events = Some(data),
                _ => warnings.push("Failed to restore ValetudoEvents."),
            }
        }
        services.restore_cycle(cycle, fixture.phoenix, events.as_ref());
        warnings
    }
}

impl Server {
    pub async fn memory_guard(&self, embedded: bool) -> String {
        if !embedded {
            return std::future::pending().await;
        }
        let diagnostics = self.services.lock().await.diagnostics();
        let mut timer = tokio::time::interval(Duration::from_millis(250));
        timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        timer.tick().await;
        loop {
            timer.tick().await;
            let (rss, total) = diagnostics.memory();
            if let Some(description) = memory_excess(rss, total) {
                self.streams.record("error", &description);
                return description;
            }
        }
    }
    pub async fn checkpoint(
        &self,
        root: &Sandbox,
        cycle: &Cycle,
        reason: Rebirth,
    ) -> Result<Cycle, Error> {
        let (payload, events) = {
            let services = self.services.lock().await;
            (
                cycle
                    .prepare(reason, services.time_ms())
                    .inspect_err(|message| self.streams.record("error", message))?,
                services.event_snapshot(),
            )
        };
        let saved = match &self.backend {
            #[cfg(feature = "simulator")]
            Backend::Simulator(sim) => {
                let map = sim.lock().await.robot.0.map_checkpoint();
                root.save(MAP, &map)
            }
            Backend::Live(robot) => root.save(MAP, &robot.snapshot().map),
        };
        if root.supervised() {
            saved?;
            root.save(EVENTS, &events)?;
            // Publish the marker last so partial checkpoints cannot be resumed.
            root.commit_cycle(&payload)?;
            return Ok(Cycle::resume(&payload)?);
        }
        if saved.is_err() {
            self.streams.warn("Failed to persist ValetudoMap.")
        }
        if root.save(EVENTS, &events).is_err() {
            self.streams.warn("Failed to persist ValetudoEvents.")
        }
        self.streams.log("Operation Phoenix initiated");
        Ok(Cycle::resume(&payload)?)
    }
}

// File-backed process controls exist only inside the private fixture directory.
// The adapter accepts no user-specified control path or process identifier.
struct FixtureControls<'a> {
    root: &'a Sandbox,
    fixture: Fixture,
}

impl FixtureControls<'_> {
    fn path(&self, control: Control) -> PathBuf {
        self.root.path().join(match control {
            Control::OomScoreAdj => "oom_score_adj",
            Control::Priority => "priority",
        })
    }
}

impl ProcessControls for FixtureControls<'_> {
    fn read(&self, control: Control) -> io::Result<i32> {
        match fs::read_to_string(self.path(control)) {
            Ok(value) => value
                .trim()
                .parse()
                .map_err(|_| io::ErrorKind::InvalidData.into()),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(match control {
                Control::OomScoreAdj => self.fixture.oom_score_adj,
                Control::Priority => self.fixture.priority,
            }
            .unwrap_or_default()),
            Err(e) => Err(e),
        }
    }
    fn write(&self, control: Control, value: i32) -> io::Result<()> {
        let mut file = NamedTempFile::new_in(self.root.path())?;
        writeln!(file, "{value}")?;
        file.persist(self.path(control))?;
        Ok(())
    }
}

impl Application {
    pub fn resource_settings(&self, fixture: Fixture) {
        let controls = FixtureControls {
            root: &self.sandbox,
            fixture,
        };
        for control in [Control::OomScoreAdj, Control::Priority] {
            match configure(&controls, control) {
                Ok((old, new)) => self.server.streams.log(&format!(
                    "Fixture {control:?} is {new}. Previous value: {old}"
                )),
                Err(_) => self
                    .server
                    .streams
                    .warn(&format!("Error while setting fixture {control:?}")),
            }
        }
    }

    pub async fn serve(
        mut self,
        assets: PathBuf,
        stop: impl Future<Output = ()>,
    ) -> Result<(), Error> {
        tokio::pin!(stop);
        loop {
            let port = self.listener.local_addr()?.port();
            let fixture = self.fixture;
            let root = self.sandbox.clone();
            let Some(cycle) = self.generation(assets.clone(), &mut stop).await? else {
                return Ok(());
            };
            let fixture = fixture.ok_or("Restart requires embedded fixture")?;
            let services = root.services()?;
            self = Self::bind_services(services, Some(port), Some(fixture), root, cycle).await?;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(unix)]
    #[test]
    fn supervised_recovery_survives_reopen_and_consumes_only_once() {
        use std::os::unix::fs::PermissionsExt;
        let folder = tempfile::tempdir().unwrap();
        let dir = folder.path();
        fs::set_permissions(dir, fs::Permissions::from_mode(0o700)).unwrap();
        let settings = dir.join("config.json");
        fs::write(&settings, b"{}").unwrap();
        let mut first = Sandbox::new(&settings).unwrap();
        assert_eq!(first.resume(dir).unwrap().generation(), 0);
        let mut second = Sandbox::new(&settings).unwrap();
        assert!(second.resume(dir).is_err());
        let payload = Cycle::default()
            .prepare(
                Rebirth::Memory {
                    description: "test".into(),
                },
                100,
            )
            .unwrap();
        first.save(MAP, &serde_json::json!({"id":7})).unwrap();
        first.save(EVENTS, &serde_json::json!([])).unwrap();
        first.commit_cycle(&payload).unwrap();
        let inherited = first.recovery.as_ref().unwrap().1.try_clone().unwrap();
        drop(first);
        let other = dir.join("other.json");
        fs::write(&other, b"{}").unwrap();
        assert!(Sandbox::new(&other).unwrap().resume(dir).is_err());
        assert!(dir.join(GENERATION).is_file());
        assert_eq!(second.resume(dir).unwrap().generation(), 1);
        drop(inherited);
        assert_eq!(second.consume(MAP).unwrap().unwrap()["id"], 7);
        assert!(second.consume(MAP).unwrap().is_none());
        drop(second);
        let mut third = Sandbox::new(&settings).unwrap();
        assert_eq!(third.resume(dir).unwrap().generation(), 0);
    }
    #[test]
    fn control_adapter_keeps_higher_oom_score_and_tunes_priority_independently() {
        let dir = tempfile::tempdir().unwrap();
        let root = Sandbox::new(&dir.path().join("config.json")).unwrap();
        let controls = FixtureControls {
            root: &root,
            fixture: Fixture {
                oom_score_adj: Some(800),
                priority: Some(-1),
                ..Fixture::default()
            },
        };
        assert_eq!(
            configure(&controls, Control::OomScoreAdj).unwrap(),
            (800, 800)
        );
        assert!(!root.path().join("oom_score_adj").exists());
        controls.write(Control::OomScoreAdj, 0).unwrap();
        assert_eq!(
            configure(&controls, Control::OomScoreAdj).unwrap(),
            (0, 666)
        );
        assert_eq!(controls.read(Control::OomScoreAdj).unwrap(), 666);
        fs::write(root.path().join("oom_score_adj"), b"bad").unwrap();
        assert!(configure(&controls, Control::OomScoreAdj).is_err());
        assert_eq!(configure(&controls, Control::Priority).unwrap(), (-1, 10));
        assert_eq!(controls.read(Control::Priority).unwrap(), 10);
    }

    #[test]
    #[cfg(feature = "simulator")]
    fn interrupted_recovery_trace() {
        use serde_json::json;
        let mut trace = Vec::new();
        for (bad_map, bad_events) in [(true, false), (false, true), (true, true), (false, false)] {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("config.json");
            let mut services = Services::new(&path).unwrap();
            let root = Sandbox::new(&path).unwrap();
            let mut sim = crate::Simulation::new();
            let mut map = sim.robot.0.map_checkpoint();
            map["position"] = json!([1230, 1240]);
            if bad_map {
                fs::write(root.path().join(MAP), b"{").unwrap();
            } else {
                root.save(MAP, &map).unwrap();
            }
            if bad_events {
                fs::write(root.path().join(EVENTS), b"[").unwrap();
            } else {
                let saved = [
                    ("DustBinFullValetudoEvent", "later"),
                    ("PendingMapChangeValetudoEvent", "pending_map_change"),
                    ("DustBinFullValetudoEvent", "earlier"),
                ]
                .map(|(class, id)| {
                    json!({
                        "__class": class, "id": id,
                        "timestamp": "2026-01-01T00:00:00.000Z",
                        "processed": id != "later"
                    })
                });
                root.save(EVENTS, &json!(saved)).unwrap();
            }
            let payload = Cycle::default()
                .prepare(
                    Rebirth::Memory {
                        description: "fixture".into(),
                    },
                    100,
                )
                .unwrap();
            let cycle = Cycle::resume(&payload).unwrap();
            let warnings = root.restore(&cycle, Fixture::default(), &mut services, |data| {
                sim.robot.0.restore_map(data)
            });
            assert_eq!(
                warnings.len(),
                usize::from(bad_map) + usize::from(bad_events)
            );
            let snapshot = |svc: &Services| {
                svc.event_snapshot()
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|e| {
                        let id = e["id"]
                            .as_str()
                            .filter(|id| matches!(*id, "later" | "earlier" | "pending_map_change"));
                        json!([e["__class"], e["processed"], e["generation"], id])
                    })
                    .collect::<Vec<_>>()
            };
            let restored = snapshot(&services);
            assert_eq!(restored.len(), if bad_events { 5 } else { 7 });
            assert_eq!(restored[0][0], "ValetudoRuntimeErrorValetudoEvent");
            assert_eq!(restored.last().unwrap()[0], "DustBinFullValetudoEvent");
            if !bad_events {
                services.mark_processed("later");
                services.mark_processed("later");
                assert_eq!(restored[1][3], "later");
                assert_eq!(snapshot(&services)[1][1], true);
                assert_eq!(restored[2][3], "earlier");
                assert_eq!(restored[4][3], "pending_map_change");
                assert_eq!(restored[4][1], true);
            }
            assert!(root.consume(MAP).unwrap().is_none());
            assert!(root.consume(EVENTS).unwrap().is_none());
            let position = sim.robot.0.map_checkpoint()["position"]
                .as_array()
                .unwrap()
                .iter()
                .map(|n| n.as_f64().unwrap() as i64)
                .collect::<Vec<_>>();
            assert_eq!(
                position,
                if bad_map {
                    vec![1050, 1050]
                } else {
                    vec![1230, 1240]
                }
            );
            trace.push(json!({"badMap":bad_map,"badEvents":bad_events,"restored":restored,
                "after":snapshot(&services),"position":position,"consumed":!root.path().join(MAP).exists()&&!root.path().join(EVENTS).exists()}));
        }
        if std::env::var_os("VALETUDO_TRACE_OUTPUT").is_some() {
            println!("RECOVERY {}", json!(trace));
        }
    }

    #[test]
    #[cfg(feature = "simulator")]
    fn recovery_files_are_independent_and_consumed_on_error() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.json");
        let mut services = Services::new(&path).unwrap();
        let root = Sandbox::new(&path).unwrap();
        fs::write(root.path().join(MAP), b"corrupt").unwrap();
        let events = serde_json::json!([{"__class":"DustBinFullValetudoEvent","id":"kept","processed":true}]);
        root.save(EVENTS, &events).unwrap();
        let payload = Cycle::default()
            .prepare(
                Rebirth::Memory {
                    description: "excess".into(),
                },
                100,
            )
            .unwrap();
        let cycle = Cycle::resume(&payload).unwrap();
        let mut sim = crate::Simulation::new();
        let warnings = root.restore(&cycle, Fixture::default(), &mut services, |data| {
            sim.robot.0.restore_map(data)
        });
        assert_eq!(warnings, ["Failed to restore ValetudoMap."]);
        let events = services.event_snapshot();
        assert_eq!(events[0]["description"], "excess");
        assert_eq!(events[1]["id"], "kept");
        assert_eq!(events[1]["processed"], true);
        assert!(!root.path().join(MAP).exists());
        assert!(!root.path().join(EVENTS).exists());
    }
}

// Configure the main thread before Tokio creates its workers. On Linux each
// worker inherits the creating thread's nice value.
struct Process<'a> {
    oom: &'a Path,
}

impl ProcessControls for Process<'_> {
    fn read(&self, control: Control) -> io::Result<i32> {
        match control {
            Control::OomScoreAdj => fs::read_to_string(self.oom)?
                .trim()
                .parse()
                .map_err(|_| io::ErrorKind::InvalidData.into()),
            Control::Priority => Ok(rustix::process::getpriority_process(None)?),
        }
    }
    fn write(&self, control: Control, value: i32) -> io::Result<()> {
        match control {
            Control::OomScoreAdj => fs::OpenOptions::new()
                .write(true)
                .truncate(true)
                .open(self.oom)?
                .write_all(value.to_string().as_bytes()),
            Control::Priority => Ok(rustix::process::setpriority_process(None, value)?),
        }
    }
}

pub(super) fn process_settings() -> Result<(), Error> {
    if std::env::var("VALETUDO_PROCESS_LIMITS").as_deref() != Ok("1") {
        return Ok(());
    }
    if !cfg!(target_os = "linux")
        || std::env::var_os("VALETUDO_DEVICE_PATH").is_none()
        || std::env::var_os("VALETUDO_CONFIG_PATH").is_none()
        || std::env::var_os("VALETUDO_SERVICE_FIXTURE").is_some()
    {
        return Err("Process limits require Linux device mode".into());
    }
    let host = Process {
        oom: Path::new("/proc/self/oom_score_adj"),
    };
    for control in [Control::OomScoreAdj, Control::Priority] {
        if let Err(error) = configure(&host, control) {
            eprintln!("Could not configure {control:?}: {error}");
        }
    }
    Ok(())
}

#[test]
fn process_limits_only_raise_the_oom_adjustment() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("oom");
    let host = Process { oom: &path };
    assert!(configure(&host, Control::OomScoreAdj).is_err());
    assert!(!path.exists());
    for (value, expected) in [(-100, 666), (800, 800)] {
        fs::write(&path, format!("{value}\n")).unwrap();
        assert_eq!(
            configure(&host, Control::OomScoreAdj).unwrap(),
            (value, expected)
        );
        assert_eq!(host.read(Control::OomScoreAdj).unwrap(), expected);
    }
}

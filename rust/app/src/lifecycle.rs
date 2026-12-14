//! Disposable simulator boundary. The only update destination and recovery
//! files belong to this run. Neither exec, reboot nor process tuning is exposed.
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

const MAP: &str = "valetudo_phnx_map.json";
const EVENTS: &str = "valetudo_phnx_events.json";

pub(super) struct Sandbox {
    pub settings: PathBuf,
    pub device: Option<std::sync::Arc<crate::device::Device>>,
    folder: TempDir,
    pub log: File,
}

impl Sandbox {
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
            device: None,
            folder,
            log,
        })
    }
    pub fn services(&self) -> Result<Services, Error> {
        match &self.device {
            Some(device) => Services::open_vendor_fixture(&self.settings, &device.info()),
            #[cfg(feature = "simulator")]
            None => Services::open_embedded_mock(&self.settings),
            #[cfg(not(feature = "simulator"))]
            None => Err("Vendor fixtures require a device snapshot".into()),
        }
    }

    pub fn path(&self) -> &Path {
        self.folder.path()
    }
    fn save(&self, name: &str, value: &Value) -> Result<(), Error> {
        let mut tmp = NamedTempFile::new_in(self.path())?;
        serde_json::to_writer(&mut tmp, value)?;
        tmp.flush()?;
        tmp.as_file().sync_all()?;
        tmp.persist(self.path().join(name))?;
        Ok(())
    }
    fn consume(&self, name: &str) -> io::Result<Option<Value>> {
        let path = self.path().join(name);
        let file = match File::open(&path) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            other => other?,
        };
        fs::remove_file(path)?;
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

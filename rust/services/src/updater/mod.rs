//! Release selection and checksum verification over supplied data. No host installation.
mod catalog;
mod storage;
mod worker;
pub use worker::{Check, Job, Operation, Provider, Staged};

use crate::{Response, Services, now, status};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
pub use storage::Storage;
use uuid::Uuid;

/// Runtime conditions and provider payloads for one offline update check.
#[derive(Debug)]
pub struct CheckInput {
    /// Latest docked status from the robot.
    pub docked: bool,
    /// Node platform architecture (arm or arm64).
    pub architecture: String,
    /// Whether the robot uses a low-memory build.
    pub low_memory: bool,
    /// Measured writable space.
    pub storage: Storage,
    /// GitHub release list or nightly branch response.
    pub overview: Value,
    /// Release assets, unused for nightly builds.
    pub assets: Value,
    /// Release-specific checksum manifest.
    pub manifest: Value,
}

#[derive(Debug)]
pub struct Failure(&'static str, String);
impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.1)
    }
}
impl std::error::Error for Failure {}

struct Transfer {
    hash: Sha256,
    bytes: u64,
    length: Option<u64>,
}

pub(super) struct Updater {
    pub state: Value,
    current: String,
    nightly: bool,
    transfer: Option<Transfer>,
    cleanup: Option<i64>,
    active: Option<Uuid>,
    job: Option<Job>,
    staged: Option<Staged>,
}

fn state(class: &str) -> Value {
    json!({"__class":format!("ValetudoUpdater{class}State"),"metaData":{},"timestamp":now(),"busy":false})
}

impl Updater {
    pub fn new(config: &Value, version: &Value) -> Self {
        let nightly = config["updateProvider"]["type"] == "github_nightly";
        let current = version[if nightly { "commit" } else { "release" }]
            .as_str()
            .unwrap_or("unknown")
            .to_owned();
        let mut updater = Self {
            state: state("Disabled"),
            current,
            nightly,
            transfer: None,
            cleanup: None,
            active: None,
            job: None,
            staged: None,
        };
        if config["enabled"] == true {
            updater.idle();
        }
        updater
    }

    fn idle(&mut self) {
        self.state = state("Idle");
        self.state["currentVersion"] = json!(self.current);
        self.clear_work();
    }

    fn clear_work(&mut self) {
        self.cleanup = None;
        self.transfer = None;
        self.staged = None;
        self.job = None;
        self.active = None;
    }

    pub fn tick(&mut self, seconds: i64) {
        if self.cleanup.is_some_and(|time| seconds >= time) {
            self.idle();
        }
    }

    fn fail(&mut self, Failure(kind, message): Failure) {
        self.state = state("Error");
        self.state["type"] = json!(kind);
        self.state["message"] = json!(message);
        self.clear_work();
    }

    fn check_context(&self, embedded: bool) -> Check {
        Check {
            nightly: self.nightly,
            current: self.current.clone(),
            embedded,
        }
    }
    fn progress(&mut self, bytes: u64, total: u64) {
        let percent = (u128::from(bytes) * 100 + u128::from(total / 2)) / u128::from(total);
        self.state["metaData"]["progress"] = json!(u8::try_from(percent.min(100)).unwrap_or(100));
    }
    fn downloading(&mut self) {
        let mut result = state("Downloading");
        result["busy"] = json!(true);
        for field in [
            "version",
            "releaseTimestamp",
            "downloadUrl",
            "expectedHash",
            "downloadPath",
        ] {
            result[field] = self.state[field].clone();
        }
        self.state = result;
    }

    fn pending(&self) -> Value {
        let mut result = state("ApplyPending");
        for field in ["version", "releaseTimestamp", "downloadPath"] {
            result[field] = self.state[field].clone();
        }
        result
    }
    fn permitted(&self, action: &str) -> Result<(), &'static str> {
        if self.state["busy"] == true {
            return Err("Updater is busy");
        }
        let class = self.state["__class"].as_str().unwrap_or_default();
        match action {
            "check"
                if !matches!(
                    class,
                    "ValetudoUpdaterIdleState"
                        | "ValetudoUpdaterErrorState"
                        | "ValetudoUpdaterNoUpdateRequiredState"
                ) =>
            {
                Err("Updates can only be started when the updaters state is idle or error")
            }
            "download" if class != "ValetudoUpdaterApprovalPendingState" => {
                Err("Downloads can only be started when there's pending approval")
            }
            "apply" if class != "ValetudoUpdaterApplyPendingState" => {
                Err("Can only apply if there's finalization pending")
            }
            "check" | "download" | "apply" => Ok(()),
            _ => Err("Invalid action"),
        }
    }
}

impl Services {
    /// Discard pending work and keep the updater disabled for this service lifetime.
    /// Provider changes and settings resets cannot restore a rejected release source.
    pub fn stop_updater(&mut self) {
        self.updater_stopped = true;
        self.updater.clear_work();
        self.updater.state = state("Disabled");
    }

    /// Evaluate supplied release and storage data without making requests or writing files.
    ///
    /// # Errors
    /// Returns the state-transition error or the failure recorded in the updater state.
    pub fn check_update(&mut self, input: &CheckInput, force: bool) -> Result<(), String> {
        self.updater.permitted("check")?;
        match self
            .updater
            .check_context(self.config.settings["embedded"] == true)
            .evaluate(input, force)
        {
            Ok(state) => {
                self.updater.state = state;
                Ok(())
            }
            Err(failure) => {
                let message = failure.1.clone();
                self.updater.fail(failure);
                Err(message)
            }
        }
    }

    /// Start checksum verification after approval. The embedding adapter owns the bytes.
    ///
    /// # Errors
    /// Returns an error unless an update is awaiting approval.
    pub fn begin_download(&mut self, length: Option<u64>) -> Result<(), &'static str> {
        self.updater.permitted("download")?;
        self.updater.downloading();
        self.updater.transfer = Some(Transfer {
            hash: Sha256::new(),
            bytes: 0,
            length,
        });
        Ok(())
    }

    /// Update the digest and progress with an incoming data chunk.
    ///
    /// # Errors
    /// Returns an error if no transfer is in progress.
    pub fn download_chunk(&mut self, chunk: &[u8]) -> Result<(), &'static str> {
        let transfer = self
            .updater
            .transfer
            .as_mut()
            .ok_or("No download in progress")?;
        transfer.hash.update(chunk);
        transfer.bytes = transfer
            .bytes
            .saturating_add(u64::try_from(chunk.len()).unwrap_or(u64::MAX));
        if let Some(total) = transfer.length.filter(|&n| n > 0) {
            let bytes = transfer.bytes;
            self.updater.progress(bytes, total);
        }
        Ok(())
    }

    /// Verify the digest and start the ten-minute confirmation window. No installation occurs.
    ///
    /// # Errors
    /// Returns an error for a missing transfer or a mismatched checksum.
    pub fn finish_download(&mut self, unix_seconds: i64) -> Result<(), String> {
        let transfer = self
            .updater
            .transfer
            .take()
            .ok_or("No download in progress")?;
        let actual = format!("{:x}", transfer.hash.finalize());
        let expected = self.updater.state["expectedHash"]
            .as_str()
            .unwrap_or_default();
        if expected != actual {
            let message = format!("Expected Checksum: {expected}. Actual: {actual}");
            self.updater
                .fail(Failure("invalid_checksum", message.clone()));
            return Err(message);
        }
        let result = self.updater.pending();
        self.updater.state = result;
        self.updater.cleanup = Some(unix_seconds.saturating_add(600));
        Ok(())
    }
}

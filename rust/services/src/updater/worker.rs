//! The host owns transport and scheduling. A fresh token fences each operation
//! so reconfiguration invalidates an in-flight fetch or staged file.
use super::{CheckInput, Failure, Response, Services, catalog, state, status};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::io::{self, Read, Seek, Write};
use tempfile::NamedTempFile;
use uuid::Uuid;

const RELEASES: &str = "https://api.github.com/repos/Hypfer/Valetudo/releases";
const BRANCH: &str = "https://api.github.com/repos/Hypfer/valetudo-nightly-builds/branches/master";
const MANIFEST: &str = "valetudo_release_manifest.json";

/// GitHub-shaped release metadata transport used for simulator fixtures.
pub trait Provider {
    fn json(&self, url: &str) -> impl Future<Output = Option<Value>> + Send;
}

pub struct Check {
    pub(super) nightly: bool,
    pub(super) current: String,
    pub embedded: bool,
}

impl Check {
    /// Check a native release pinned by the local administrator. The host owns
    /// the source and destination, which are never accepted from request JSON.
    ///
    /// # Errors
    /// Rejects non-embedded or undocked robots.
    pub fn pinned(
        &self,
        docked: bool,
        version: &str,
        sha256: &str,
        force: bool,
    ) -> Result<Value, Failure> {
        self.check_robot(docked)?;
        if !force && version == self.current {
            let mut result = state("NoUpdateRequired");
            result["currentVersion"] = json!(self.current);
            return Ok(result);
        }
        let mut result = state("ApprovalPending");
        result["version"] = json!(version);
        result["releaseTimestamp"] = result["timestamp"].clone();
        result["changelog"] = json!("Operator-pinned native Valetudo release");
        result["downloadUrl"] = json!("valetudo://pinned");
        result["expectedHash"] = json!(sha256);
        result["downloadPath"] = json!(format!("/tmp/{}", Uuid::new_v4()));
        Ok(result)
    }

    pub(super) fn evaluate(&self, input: &CheckInput, force: bool) -> Result<Value, Failure> {
        self.resolve(input, self.validate(input)?, self.select(input, force)?)
    }

    /// Survey before using the transport. Nightly branch metadata survives a
    /// missing optional manifest, but downloads require a fresh manifest.
    ///
    /// # Errors
    /// Returns the original updater error type and message for the state route.
    pub async fn fetch(
        &self,
        mut input: CheckInput,
        force: bool,
        provider: &impl Provider,
    ) -> Result<Value, Failure> {
        let storage = self.validate(&input)?;
        input.overview = provider
            .json(if self.nightly { BRANCH } else { RELEASES })
            .await
            .ok_or_else(Failure::releases)?;
        let nightly_manifest = format!("{}{MANIFEST}", catalog::NIGHTLY_URL);
        if self.nightly {
            catalog::nightly(&input.overview, &Value::Null).ok_or_else(Failure::releases)?;
            input.manifest = provider.json(&nightly_manifest).await.unwrap_or_default();
        }
        let selection = self.select(&input, force)?;
        if selection.1 {
            let version = selection.0["version"].as_str().unwrap_or_default();
            let failure = || {
                Failure(
                    "download_failed",
                    format!("Error while fetching release binaries for {version}"),
                )
            };
            let url = if self.nightly {
                nightly_manifest
            } else {
                let release = selection.0["metaData"]["githubReleaseUrl"]
                    .as_str()
                    .ok_or_else(failure)?;
                let mut details = provider.json(release).await.ok_or_else(failure)?;
                input.assets = details.get_mut("assets").ok_or_else(failure)?.take();
                catalog::binary_url(&input.assets, false, MANIFEST).ok_or_else(failure)?
            };
            input.manifest = provider.json(&url).await.ok_or_else(failure)?;
        }
        self.resolve(&input, storage, selection)
    }
    fn validate(&self, input: &CheckInput) -> Result<(bool, &'static str), Failure> {
        self.check_robot(input.docked)?;
        input.storage.survey()
    }

    fn check_robot(&self, docked: bool) -> Result<(), Failure> {
        if !self.embedded {
            return Err(Failure(
                "not_embedded",
                "Updating is only possible in embedded mode".into(),
            ));
        }
        if !docked {
            return Err(Failure(
                "not_docked",
                "Updating is only possible while the robot is docked".into(),
            ));
        }
        Ok(())
    }
    fn select(&self, input: &CheckInput, force: bool) -> Result<(Value, bool), Failure> {
        let releases = if self.nightly {
            catalog::nightly(&input.overview, &input.manifest)
        } else {
            catalog::overview(&input.overview)
        }
        .ok_or_else(Failure::releases)?;
        let (release, required) = catalog::select(&releases, &self.current, force)
            .ok_or_else(|| Failure("no_release", "No release found".into()))?;
        Ok((release.clone(), required))
    }
    fn resolve(
        &self,
        input: &CheckInput,
        (compressed, dir): (bool, &str),
        (release, required): (Value, bool),
    ) -> Result<Value, Failure> {
        if !required {
            let mut result = state("NoUpdateRequired");
            result["currentVersion"] = json!(self.current);
            if release["changelog"].as_str().is_some_and(|s| !s.is_empty()) {
                result["changelog"] = release["changelog"].clone();
            }
            return Ok(result);
        }
        let version = release["version"].as_str().unwrap_or_default();
        if (!self.nightly && input.manifest["version"] != version)
            || !input.manifest["sha256sums"].is_object()
        {
            return Err(Failure(
                "download_failed",
                format!("Error while fetching release binaries for {version}"),
            ));
        }
        let arch = match input.architecture.as_str() {
            "arm" => "armv7",
            "arm64" => "aarch64",
            _ => "undefined",
        };
        let mut binary = format!("valetudo-{arch}");
        if input.low_memory {
            binary.push_str("-lowmem");
        }
        if compressed {
            binary.push_str(".upx");
        }
        let url = catalog::binary_url(&input.assets, self.nightly, &binary)
            .filter(|_| !self.nightly || input.manifest["sha256sums"].get(&binary).is_some())
            .ok_or_else(|| {
                Failure(
                    "no_matching_binary",
                    format!("Release {version} doesn't feature a {binary} binary."),
                )
            })?;
        let mut result = state("ApprovalPending");
        for field in ["version", "releaseTimestamp", "changelog"] {
            result[field] = release[field].clone();
        }
        result["downloadUrl"] = json!(url);
        result["expectedHash"] = json!(
            input.manifest["sha256sums"][&binary]
                .as_str()
                .unwrap_or_default()
        );
        result["downloadPath"] = json!(format!("{dir}/{}", Uuid::new_v4()));
        Ok(result)
    }
}

impl Failure {
    #[must_use]
    pub fn kind(&self) -> &'static str {
        self.0
    }
    #[must_use]
    pub fn download() -> Self {
        Self(
            "download_failed",
            "Error while downloading release binary".into(),
        )
    }
    #[must_use]
    pub fn poll() -> Self {
        Self("unknown", "Error while polling the robots state".into())
    }
    #[must_use]
    pub fn apply() -> Self {
        Self("unknown", "Error while applying downloaded update".into())
    }
    #[must_use]
    pub fn releases() -> Self {
        Self("download_failed", "Error while fetching releases".into())
    }
}

pub struct Job {
    pub id: Uuid,
    pub operation: Operation,
}
pub enum Operation {
    Check {
        context: Check,
        force: bool,
    },
    Download {
        url: String,
        expected: String,
        path: std::path::PathBuf,
    },
    Apply {
        file: Staged,
        version: String,
    },
}

/// Holds the original descriptor until expiry, cancellation or replacement.
pub struct Staged {
    file: NamedTempFile,
    hash: String,
    length: u64,
}

fn digest(reader: &mut impl Read, output: &mut impl Write) -> io::Result<String> {
    let mut hash = Sha256::new();
    let mut buffer = [0; 16384];
    loop {
        let n = reader.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        hash.update(&buffer[..n]);
        output.write_all(&buffer[..n])?;
    }
    Ok(format!("{:x}", hash.finalize()))
}

impl Staged {
    /// # Errors
    /// Rejects unreadable or corrupted staged data.
    pub fn verify(mut file: NamedTempFile, expected: &str) -> Result<Self, Failure> {
        let read_error = |_| {
            Failure(
                "unknown",
                "Error while calculating downloaded binary checksum".into(),
            )
        };
        file.as_file().sync_all().map_err(read_error)?;
        file.rewind().map_err(read_error)?;
        let length = file.as_file().metadata().map_err(read_error)?.len();
        let hash = digest(
            &mut Read::by_ref(&mut file).take(length.saturating_add(1)),
            &mut io::sink(),
        )
        .map_err(read_error)?;
        if hash != expected {
            return Err(Failure(
                "invalid_checksum",
                format!("Expected Checksum: {expected}. Actual: {hash}"),
            ));
        }
        Ok(Self { file, hash, length })
    }
    /// Recheck an operator pin before preparing an executable.
    ///
    /// # Errors
    /// Rejects a mismatched pin, changed staging file or failed write.
    pub fn copy_pinned_to(self, output: &mut NamedTempFile, pin: &str) -> Result<(), Failure> {
        if self.hash != pin {
            return Err(Failure(
                "invalid_checksum",
                "Update does not match the configured release".into(),
            ));
        }
        self.copy_to(output)
    }

    /// Copy to a host-owned temporary destination, leaving publication to the host.
    ///
    /// # Errors
    /// Refuses a modified source or a failed write before atomic replacement.
    pub fn copy_to(mut self, output: &mut NamedTempFile) -> Result<(), Failure> {
        self.file.rewind().map_err(|_| Failure::apply())?;
        // Re-read at most one byte beyond the verified size. A growing
        // staging file cannot fill the destination volume during approval.
        let mut source = self.file.take(self.length.saturating_add(1));
        output.as_file().set_len(0).map_err(|_| Failure::apply())?;
        output.rewind().map_err(|_| Failure::apply())?;
        let hash = digest(&mut source, output).map_err(|_| Failure::apply())?;
        if hash != self.hash {
            return Err(Failure(
                "invalid_checksum",
                format!("Expected Checksum: {}. Actual: {hash}", self.hash),
            ));
        }
        output.as_file().sync_all().map_err(|_| Failure::apply())
    }
}

impl Services {
    /// Accept an HTTP action for the asynchronous host worker.
    pub fn queue_update(&mut self, body: &Value) -> Response {
        let action = body["action"].as_str().unwrap_or_default();
        if body.get("force").is_some_and(|v| !v.is_boolean()) {
            return status(400);
        }
        if let Err(msg) = self.updater.permitted(action) {
            return (400, json!(msg));
        }
        let operation = match action {
            "check" => Operation::Check {
                context: self
                    .updater
                    .check_context(self.config()["embedded"] == true),
                force: body["force"] == true,
            },
            "download" => {
                let s = &self.updater.state;
                let operation = Operation::Download {
                    url: s["downloadUrl"].as_str().unwrap_or_default().into(),
                    expected: s["expectedHash"].as_str().unwrap_or_default().into(),
                    path: s["downloadPath"].as_str().unwrap_or_default().into(),
                };
                self.updater.downloading();
                operation
            }
            "apply" => {
                let Some(file) = self.updater.staged.take() else {
                    // The checksum-only API leaves bytes with its caller.
                    return (501, json!("No staged file descriptor"));
                };
                self.updater.cleanup = None;
                Operation::Apply {
                    file,
                    version: self.updater.state["version"]
                        .as_str()
                        .unwrap_or_default()
                        .into(),
                }
            }
            _ => return status(400),
        };
        let id = Uuid::new_v4();
        self.updater.active = Some(id);
        self.updater.job = Some(Job { id, operation });
        self.updater.state["busy"] = json!(true);
        self.notify(crate::Change::Updater);
        status(200)
    }
    pub fn take_update(&mut self) -> Option<Job> {
        self.updater.job.take()
    }
    #[must_use]
    pub fn update_active(&self, id: Uuid) -> bool {
        self.updater.active == Some(id)
    }
    pub fn fail_update(&mut self, id: Uuid, err: Failure) {
        if self.update_active(id) {
            self.updater.fail(err);
        }
    }
    pub fn complete_check(&mut self, id: Uuid, state: Value) {
        if self.update_active(id) {
            self.updater.state = state;
            self.updater.active = None;
        }
    }
    pub fn download_progress(&mut self, id: Uuid, bytes: u64, length: Option<u64>) {
        if self.update_active(id)
            && let Some(total) = length.filter(|n| *n > 0)
        {
            self.updater.progress(bytes, total);
        }
    }
    pub fn staged_download(&mut self, id: Uuid, staged: Staged) {
        if !self.update_active(id) {
            return;
        }
        let mut next = self.updater.pending();
        next["downloadPath"] = json!(staged.file.path());
        #[cfg(unix)]
        {
            use std::os::fd::AsRawFd;
            next["downloadPathFd"] = json!(staged.file.as_raw_fd());
        }
        self.updater.state = next;
        self.updater.staged = Some(staged);
        self.updater.transfer = None;
        self.updater.active = None;
    }
    /// The async host uses a monotonic ten-minute deadline.
    pub fn expire_staged(&mut self) -> bool {
        if self.updater.staged.is_none() {
            return false;
        }
        self.updater.idle();
        true
    }
}

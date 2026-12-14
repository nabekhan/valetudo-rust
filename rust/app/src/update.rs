//! A fixture can supply GitHub-shaped responses at a single loopback address.
//! Neither the authority in a response nor a redirect controls the connection.
mod install;
use crate::{Sandbox, Server, host::Fixture};
use axum::http::{Request, Uri};
use http_body_util::{BodyExt, Empty, Limited};
use hyper::{body::Bytes, client::conn::http1};
use hyper_util::rt::TokioIo;
pub(super) use install::Install;
use serde_json::Value;
use std::{net::SocketAddrV4, path::Path, time::Duration};
use tempfile::{NamedTempFile, TempPath};
use tokio::{
    io::AsyncWriteExt,
    net::TcpStream,
    task::JoinSet,
    time::{Instant, timeout, timeout_at},
};
use uuid::Uuid;
use valetudo_services::updater::{CheckInput, Failure, Job, Operation, Provider, Staged, Storage};

struct Mirror(Option<SocketAddrV4>);
struct Reply {
    body: axum::body::Body,
    length: Option<u64>,
    // Dropping the response or cancelling a job also stops its connection.
    _connection: JoinSet<Result<(), hyper::Error>>,
}

impl Mirror {
    async fn get(&self, url: &str) -> Option<Reply> {
        let peer = self.0.filter(|p| p.ip().is_loopback())?;
        let uri = url.parse::<Uri>().ok()?;
        if uri.scheme_str() != Some("https")
            || !matches!(
                uri.authority()?.as_str(),
                "api.github.com" | "github.com" | "raw.githubusercontent.com"
            )
        {
            return None;
        }
        let socket = TcpStream::connect(peer).await.ok()?;
        get_stream(&uri, socket).await
    }
}

async fn get_stream(
    uri: &Uri,
    socket: impl tokio::io::AsyncRead + tokio::io::AsyncWrite + Send + Unpin + 'static,
) -> Option<Reply> {
    let request = Request::get(uri.path_and_query()?.as_str())
        .header("host", uri.authority()?.as_str())
        .header("connection", "close")
        .body(Empty::<Bytes>::new())
        .ok()?;
    let (mut sender, connection) = http1::handshake(TokioIo::new(socket)).await.ok()?;
    let mut tasks = JoinSet::new();
    tasks.spawn(connection);
    let response = sender.send_request(request).await.ok()?;
    if response.status() != axum::http::StatusCode::OK {
        return None;
    }
    let length = response
        .headers()
        .get("content-length")
        .and_then(|v| v.to_str().ok()?.parse().ok());
    Some(Reply {
        body: axum::body::Body::new(response.into_body()),
        length,
        _connection: tasks,
    })
}

impl Provider for Mirror {
    async fn json(&self, url: &str) -> Option<Value> {
        timeout(Duration::from_secs(15), async {
            let reply = self.get(url).await?;
            let bytes = Limited::new(reply.body, 4 << 20)
                .collect()
                .await
                .ok()?
                .to_bytes();
            serde_json::from_slice(&bytes).ok()
        })
        .await
        .ok()?
    }
}

impl Fixture {
    fn storage(self) -> Storage {
        let capacity = self.capacity.unwrap_or(512 << 20);
        Storage {
            capacity,
            available: self.available.unwrap_or(capacity),
            temporary: self.temporary.unwrap_or(64 << 20),
            shared: self.shared.unwrap_or(64 << 20),
            writable: self.writable.unwrap_or(true),
        }
    }
}

enum Outcome {
    Checked,
    Downloaded,
    Applied(String),
}
impl Server {
    async fn download(
        &self,
        id: Uuid,
        mut reply: Reply,
        path: &Path,
        expected: String,
        limit: u64,
    ) -> Result<Staged, Failure> {
        if reply.length.is_some_and(|n| n > limit) {
            return Err(Failure::download());
        }
        let mut options = std::fs::File::options();
        options.read(true).write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let file = options.open(path).map_err(|_| Failure::download())?;
        let file = NamedTempFile::from_parts(
            file,
            TempPath::try_from_path(path).map_err(|_| Failure::download())?,
        );
        let mut writer = tokio::fs::File::from_std(
            file.as_file()
                .try_clone()
                .map_err(|_| Failure::download())?,
        );
        let mut bytes = 0;
        while let Some(frame) = reply.body.frame().await {
            let Ok(data) = frame.map_err(|_| Failure::download())?.into_data() else {
                continue;
            };
            bytes += data.len() as u64;
            if bytes > limit {
                return Err(Failure::download());
            }
            for chunk in data.chunks(16384) {
                writer
                    .write_all(chunk)
                    .await
                    .map_err(|_| Failure::download())?;
            }
            self.services
                .lock()
                .await
                .download_progress(id, bytes, reply.length);
        }
        writer.flush().await.map_err(|_| Failure::download())?;
        drop(writer);
        if bytes == 0 || reply.length.is_some_and(|n| n != bytes) {
            return Err(Failure::download());
        }
        tokio::task::spawn_blocking(move || Staged::verify(file, &expected))
            .await
            .map_err(|_| Failure::download())?
    }

    async fn update_docked(&self) -> Result<bool, Failure> {
        let Some((200, attrs)) = self
            .request("GET", "/api/v2/robot/state/attributes", &Value::Null)
            .await
        else {
            return Err(Failure::poll());
        };
        Ok(attrs
            .as_array()
            .and_then(|items| {
                items
                    .iter()
                    .find(|item| item["__class"] == "StatusStateAttribute")
            })
            .is_some_and(|status| status["value"] == "docked"))
    }

    async fn execute_update(
        &self,
        job: Job,
        fixture: Fixture,
        sandbox: &Sandbox,
    ) -> Result<Outcome, Failure> {
        let root = sandbox.path();
        let id = job.id;
        let mirror = Mirror(fixture.update_peer);
        match job.operation {
            Operation::Check { context, force } => {
                let mut docked = false;
                if context.embedded {
                    docked = self.update_docked().await?;
                }
                let total = match fixture.total_memory {
                    Some(bytes) => bytes,
                    None if context.embedded => self.services.lock().await.diagnostics().memory().1,
                    None => 0,
                };
                let input = CheckInput {
                    docked,
                    architecture: fixture.arch().into(),
                    low_memory: total != 0 && total < 300 << 20,
                    storage: fixture.storage(),
                    overview: Value::Null,
                    manifest: Value::Null,
                    assets: Value::Null,
                };
                let mut next = if let Some(policy) = &sandbox.install {
                    context.pinned(docked, &policy.version, &policy.sha256, force)?
                } else {
                    context.fetch(input, force, &mirror).await?
                };
                if let Some(location) = next["downloadPath"].as_str() {
                    let folder = if location.starts_with("/dev/shm/") {
                        "shm"
                    } else {
                        "tmp"
                    };
                    let name = location
                        .rsplit('/')
                        .next()
                        .and_then(|s| Uuid::parse_str(s).ok())
                        .ok_or_else(Failure::download)?;
                    next["downloadPath"] =
                        serde_json::json!(root.join(folder).join(name.to_string()));
                }
                self.services.lock().await.complete_check(id, next);
                Ok(Outcome::Checked)
            }
            Operation::Download {
                url,
                expected,
                path,
            } => {
                let shared = path.parent() == Some(root.join("shm").as_path());
                if !shared && path.parent() != Some(root.join("tmp").as_path()) {
                    return Err(Failure::download());
                }
                let storage = fixture.storage();
                let space = if shared {
                    storage.shared
                } else {
                    storage.temporary
                };
                let staged = timeout(Duration::from_secs(120), async {
                    let (reply, limit) = if let Some(policy) = &sandbox.install {
                        if expected != policy.sha256 || url != "valetudo://pinned" {
                            return Err(Failure::download());
                        }
                        (policy.fetch().await, install::LIMIT)
                    } else {
                        (
                            mirror.get(&url).await,
                            space.min(storage.available).min(40 << 20),
                        )
                    };
                    let reply = reply.ok_or_else(Failure::download)?;
                    self.download(id, reply, &path, expected, limit).await
                })
                .await
                .map_err(|_| Failure::download())??;
                self.services.lock().await.staged_download(id, staged);
                Ok(Outcome::Downloaded)
            }
            Operation::Apply { file, version } => {
                if let Some(policy) = &sandbox.install {
                    if version != policy.version || !self.update_docked().await? {
                        return Err(Failure::apply());
                    }
                    let prepare = policy.clone();
                    let replacement = tokio::task::spawn_blocking(move || prepare.prepare(file))
                        .await
                        .map_err(|_| Failure::apply())??;
                    let services = self.services.lock().await;
                    if !services.update_active(id) {
                        return Err(Failure::apply());
                    }
                    policy.publish(replacement).map_err(|_| Failure::apply())?;
                    return Ok(Outcome::Applied(version));
                }
                let mut destination = NamedTempFile::new_in(root).map_err(|_| Failure::apply())?;
                let replacement = tokio::task::spawn_blocking(move || {
                    file.copy_to(&mut destination)?;
                    Ok::<_, Failure>(destination)
                })
                .await
                .map_err(|_| Failure::apply())??;
                // Only the final atomic rename is serialized with reconfiguration.
                // The fixture never grants execute permission or runs the payload.
                let services = self.services.lock().await;
                if !services.update_active(id) {
                    return Err(Failure::apply());
                }
                replacement
                    .persist(root.join("valetudo"))
                    .map_err(|_| Failure::apply())?;
                drop(services);
                #[cfg(unix)]
                if std::fs::File::open(root)
                    .and_then(|dir| dir.sync_all())
                    .is_err()
                {
                    self.streams
                        .warn("Updater: Failed to sync the fixture directory");
                }
                Ok(Outcome::Applied(version))
            }
        }
    }

    /// Completion requests a lifecycle transition. Dropping this future cancels
    /// the active transfer. Only the worker owns the monotonic confirmation timer.
    pub async fn run_updates(&self, fixture: Fixture, sandbox: &Sandbox) -> String {
        let mut expiry = None;
        loop {
            let notified = self.signals.updater.notified();
            if let Some(deadline) = expiry.take() {
                if timeout_at(deadline, notified).await.is_err() {
                    if self.services.lock().await.expire_staged() {
                        self.streams.warn("Updater: User confirmation timeout.");
                    }
                    continue;
                }
            } else {
                notified.await;
            }
            'jobs: loop {
                let Some(job) = self.services.lock().await.take_update() else {
                    break;
                };
                let id = job.id;
                let operation = self.execute_update(job, fixture, sandbox);
                tokio::pin!(operation);
                let result = loop {
                    tokio::select! {
                        _ = self.signals.updater.notified() => {
                            // A configuration change and its following check can wake
                            // us twice. Only cancel the job that actually went stale.
                            if !self.services.lock().await.update_active(id) {
                                continue 'jobs;
                            }
                        }
                        outcome = &mut operation => break outcome,
                    }
                };
                match result {
                    Ok(Outcome::Checked) => self.streams.log("Updater: Check completed"),
                    Ok(Outcome::Downloaded) => {
                        expiry = Some(Instant::now() + Duration::from_secs(600));
                        self.streams.log("Updater: Download verified");
                    }
                    Ok(Outcome::Applied(version)) => return version,
                    Err(err) => {
                        self.streams.warn(&format!("Updater: {}", err.kind()));
                        self.services.lock().await.fail_update(id, err);
                    }
                }
                break;
            }
        }
    }
}

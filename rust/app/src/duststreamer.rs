//! Opt-in helper for a supplied device fixture. Only a fixed sibling of this
//! executable can run. Neither the HTTP API nor settings supply a command.
use std::{io, path::PathBuf, process::Stdio, sync::Mutex, time::Duration};
use tokio::{
    io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, BufReader},
    process::{Child, Command},
    runtime::Handle,
    sync::mpsc,
    task::JoinHandle,
};

pub(super) struct Supervisor {
    path: PathBuf,
    runtime: Handle,
    worker: Mutex<Option<JoinHandle<()>>>,
}

impl Supervisor {
    pub fn new() -> Result<Self, crate::Error> {
        Ok(Self {
            path: std::env::current_exe()?.with_file_name("duststreamer"),
            runtime: Handle::try_current()?,
            worker: Mutex::new(None),
        })
    }

    pub fn installed(&self) -> bool {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            self.path
                .symlink_metadata()
                .is_ok_and(|stat| stat.is_file() && stat.permissions().mode() & 0o111 != 0)
        }
        #[cfg(not(unix))]
        {
            false
        }
    }

    pub fn start(&self, args: &[&str], port: u16, playback: mpsc::Sender<()>) {
        let mut command = Command::new(&self.path);
        command
            .env_clear()
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        for &[key, value] in args.as_chunks::<2>().0 {
            command.arg(key);
            match key {
                "--host" => command.arg("127.0.0.1"),
                "--port-ts" => command.arg(port.to_string()),
                _ => command.arg(value),
            };
        }
        // The session runs on a short-lived driver runtime. Reap children
        // on the application runtime even when that session has shut down.
        let mut worker = self.worker.lock().unwrap_or_else(|e| e.into_inner());
        let previous = worker.take();
        *worker = Some(self.runtime.spawn(async move {
            if let Some(previous) = previous {
                let _ = previous.await;
            }
            if playback.is_closed() {
                return;
            }
            let Ok(mut child) = command.spawn() else {
                eprintln!("Could not spawn duststreamer");
                return;
            };
            let stdout = child.stdout.take().expect("piped helper stdout");
            tokio::select! {
                _ = child.wait() => return,
                _ = playback.closed() => {},
                _ = read_status(stdout, &playback) => {},
            }
            terminate(&mut child).await;
        }));
    }

    pub async fn finish(&self) -> Result<(), crate::Error> {
        let worker = self.worker.lock().unwrap_or_else(|e| e.into_inner()).take();
        if let Some(worker) = worker {
            worker.await?;
        }
        Ok(())
    }
}

// The helper may split a status line between writes. Bound memory even if
// a broken helper never sends a newline. Closing stdout alone is not exit.
async fn read_status(
    stdout: impl AsyncRead + Unpin,
    playback: &mpsc::Sender<()>,
) -> io::Result<()> {
    let mut reader = BufReader::new(stdout);
    let mut line = Vec::new();
    let mut playing = false;
    loop {
        line.clear();
        let count = (&mut reader)
            .take(65536)
            .read_until(b'\n', &mut line)
            .await?;
        if count == 0 {
            return std::future::pending().await;
        }
        if !line.ends_with(b"\n") {
            if count == 65536 {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "oversize helper output",
                ));
            }
            continue;
        }
        let status = String::from_utf8_lossy(&line);
        let status = status.trim();
        if status.starts_with("ERROR:") {
            return Ok(());
        }
        if status == "PLAYING" && !playing {
            if playback.send(()).await.is_err() {
                return Ok(());
            }
            playing = true;
        }
    }
}

async fn terminate(child: &mut Child) {
    #[cfg(unix)]
    {
        use rustix::process::{Pid, Signal, kill_process};
        // We are the only waiter. The PID cannot be reused until wait reaps it.
        if let Some(pid) = child
            .id()
            .and_then(|id| i32::try_from(id).ok())
            .and_then(Pid::from_raw)
            && kill_process(pid, Signal::TERM).is_ok()
            && let Ok(Ok(_)) = tokio::time::timeout(Duration::from_secs(5), child.wait()).await
        {
            return;
        }
    }
    let _ = child.kill().await;
}

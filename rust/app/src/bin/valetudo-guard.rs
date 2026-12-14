//! Stable supervisor entry point. Only a pending update needs a monitor.
use std::{
    env,
    fs::File,
    io,
    os::unix::process::CommandExt,
    path::PathBuf,
    process::{Command, ExitCode},
    time::Duration,
};
use tokio::{
    net::UnixDatagram,
    signal::unix::{SignalKind, signal},
};
use valetudo::Trial;

fn main() -> io::Result<ExitCode> {
    let target = PathBuf::from(
        env::args_os()
            .nth(1)
            .ok_or_else(|| io::Error::other("Expected an absolute path to Valetudo"))?,
    );
    if !target.is_absolute() || target.canonicalize()? != target || target == env::current_exe()? {
        return Err(io::Error::other("Expected a canonical service executable"));
    }
    let mut command = Command::new(&target);
    command
        .env("VALETUDO_GUARDED_TARGET", &target)
        .env_remove("VALETUDO_READY_SOCKET");
    let Some(trial) = Trial::pending(&target)? else {
        return Err(command.exec());
    };
    let lock = File::open(valetudo::sibling(&target, ".pending"))?;
    lock.try_lock()?;
    if trial.intact(&target)? {
        let result = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?
            .block_on(monitor(&target, &trial))?;
        if let Some(status) = result {
            return Ok(status);
        }
    }
    trial.finish(&target, false)?;
    eprintln!("Valetudo failed startup. Restored the previous executable.");
    Err(command
        .env_remove("VALETUDO_RUST_UPDATE")
        .env_remove("VALETUDO_READY_SOCKET")
        .exec())
}

async fn monitor(target: &std::path::Path, trial: &Trial) -> io::Result<Option<ExitCode>> {
    let mut term = signal(SignalKind::terminate())?;
    let mut interrupt = signal(SignalKind::interrupt())?;
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("ready");
    let socket = UnixDatagram::bind(&path)?;
    let mut child = match tokio::process::Command::new(target)
        .env("VALETUDO_GUARDED_TARGET", target)
        .env("VALETUDO_READY_SOCKET", &path)
        .kill_on_drop(true)
        .spawn()
    {
        Ok(child) => child,
        Err(_) => return Ok(None),
    };
    let ready = async {
        let mut message = [0; 16];
        let n = socket.recv(&mut message).await?;
        if &message[..n] != b"ready" {
            return Err(io::Error::other("Invalid startup notification"));
        }
        tokio::time::sleep(Duration::from_secs(5)).await;
        Ok(())
    };
    let mut confirmed = false;
    let mut stopping = false;
    let health = tokio::time::timeout(Duration::from_secs(60), ready);
    tokio::pin!(health);
    loop {
        tokio::select! {
            biased;
            _=term.recv(),if !stopping=>{},
            _=interrupt.recv(),if !stopping=>{},
            result=child.wait()=>{
                let status=result?;
                if confirmed || stopping{return Ok(Some(if status.success(){ExitCode::SUCCESS}else{ExitCode::FAILURE}))}
                return Ok(None)
            }
            result=&mut health,if !confirmed && !stopping=>{
                if !matches!(result,Ok(Ok(()))){
                    child.kill().await?;
                    return Ok(None)
                }
                trial.finish(target,true)?;
                confirmed=true;
                continue
            }
        }
        stopping = true;
        if let Some(pid) = child
            .id()
            .and_then(|id| rustix::process::Pid::from_raw(id as i32))
        {
            rustix::process::kill_process(pid, rustix::process::Signal::TERM)?;
        }
    }
}

#[cfg(test)]
#[tokio::test(start_paused = true)]
async fn unresponsive_candidate_is_reaped() {
    use sha2::{Digest, Sha256};
    use std::{fs, os::unix::fs::PermissionsExt};
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("valetudo");
    let candidate = dir.path().join("new");
    let code = b"#!/bin/sh\nexec /bin/sleep 120\n";
    fs::write(&target, b"original").unwrap();
    fs::write(&candidate, code).unwrap();
    for path in [&target, &candidate] {
        fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
    }
    let trial = Trial::stage(&target, &candidate, &format!("{:x}", Sha256::digest(code))).unwrap();
    fs::hard_link(&target, valetudo::sibling(&target, ".previous")).unwrap();
    fs::rename(candidate, &target).unwrap();
    assert!(monitor(&target, &trial).await.unwrap().is_none());
    trial.finish(&target, false).unwrap();
    assert_eq!(fs::read(target).unwrap(), b"original");
}

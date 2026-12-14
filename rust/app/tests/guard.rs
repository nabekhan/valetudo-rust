#![cfg(feature = "simulator")]
use sha2::{Digest, Sha256};
use std::{
    fs,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::Command,
    time::{Duration, Instant},
};
use valetudo::{Trial, sibling};

fn file(path: &Path, bytes: &[u8]) {
    fs::write(path, bytes).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
}
fn prepare(dir: &Path, bytes: &[u8]) -> PathBuf {
    let target = dir.canonicalize().unwrap().join("service");
    let next = dir.join("candidate");
    file(&target, b"#!/bin/sh\nexit 17\n");
    file(&next, bytes);
    Trial::stage(&target, &next, &format!("{:x}", Sha256::digest(bytes))).unwrap();
    fs::hard_link(&target, sibling(&target, ".previous")).unwrap();
    fs::rename(next, &target).unwrap();
    target
}
fn guard(target: &Path) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_valetudo-guard"));
    cmd.arg(target).env_clear().env("PORT", "0");
    cmd
}
#[test]
fn rollback_after_early_exit_or_exec_failure() {
    for body in [
        b"#!/bin/sh\nexit 1\n".as_slice(),
        b"#!/no/such/interpreter\n",
    ] {
        let dir = tempfile::tempdir().unwrap();
        let target = prepare(dir.path(), body);
        assert_eq!(guard(&target).status().unwrap().code(), Some(17));
        assert!(!sibling(&target, ".pending").exists());
        assert!(!sibling(&target, ".previous").exists());
        assert_eq!(guard(&target).status().unwrap().code(), Some(17));
    }
}
#[test]
fn never_restore_unverified_files() {
    let dir = tempfile::tempdir().unwrap();
    let target = prepare(dir.path(), b"#!/bin/sh\nexit 9\n");
    file(&sibling(&target, ".previous"), b"#!/bin/sh\nexit 13\n");
    assert!(Trial::pending(&target).is_err());
    assert!(sibling(&target, ".pending").exists());
}
#[test]
fn interrupted_before_publish_keeps_old_program() {
    let dir = tempfile::tempdir().unwrap();
    let target = prepare(dir.path(), b"#!/bin/sh\nexit 9\n");
    let previous = sibling(&target, ".previous");
    fs::rename(&previous, &target).unwrap();
    fs::hard_link(&target, &previous).unwrap();
    assert!(Trial::pending(&target).unwrap().is_none());
    assert!(!previous.exists());
    assert_eq!(guard(&target).status().unwrap().code(), Some(17));
}
#[test]
fn real_http_startup_confirms_trial() {
    let dir = tempfile::tempdir().unwrap();
    let target = prepare(
        dir.path(),
        &fs::read(env!("CARGO_BIN_EXE_valetudo")).unwrap(),
    );
    let assets = dir.path().join("assets");
    fs::create_dir(&assets).unwrap();
    fs::write(assets.join("index.html"), "trial").unwrap();
    let mut child = guard(&target)
        .env("VALETUDO_ASSETS", assets)
        .spawn()
        .unwrap();
    let start = Instant::now();
    while sibling(&target, ".previous").exists() {
        assert!(child.try_wait().unwrap().is_none());
        if start.elapsed() > Duration::from_secs(50) {
            let _ = child.kill();
            panic!("health check timed out");
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    assert!(!sibling(&target, ".pending").exists());
    rustix::process::kill_process(
        rustix::process::Pid::from_raw(child.id() as i32).unwrap(),
        rustix::process::Signal::TERM,
    )
    .unwrap();
    assert!(child.wait().unwrap().success());
}

#[test]
fn corrupt_trial_never_executes_and_restores_verified_previous() {
    let dir = tempfile::tempdir().unwrap();
    let target = prepare(dir.path(), b"#!/bin/sh\nexit 9\n");
    file(&target, b"#!/bin/sh\nexit 13\n");
    assert_eq!(guard(&target).status().unwrap().code(), Some(17));
    assert!(!sibling(&target, ".pending").exists());
    assert_eq!(guard(&target).status().unwrap().code(), Some(17));
}

#[test]
fn unlaunchable_trial_restores_only_an_executable_backup() {
    for damaged_backup in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let target = prepare(dir.path(), b"#!/bin/sh\nexit 9\n");
        fs::set_permissions(&target, fs::Permissions::from_mode(0o600)).unwrap();
        let prev = sibling(&target, ".previous");
        if damaged_backup {
            fs::set_permissions(&prev, fs::Permissions::from_mode(0o600)).unwrap();
            assert!(!guard(&target).status().unwrap().success());
            assert!(sibling(&target, ".pending").exists());
        } else {
            assert_eq!(guard(&target).status().unwrap().code(), Some(17));
            assert!(!sibling(&target, ".pending").exists());
        }
    }
}

#[test]
fn unrelated_replacement_is_neither_executed_nor_overwritten() {
    let dir = tempfile::tempdir().unwrap();
    let target = prepare(dir.path(), b"#!/bin/sh\nexit 9\n");
    let unrelated = dir.path().join("unrelated");
    file(&unrelated, b"#!/bin/sh\nexit 13\n");
    fs::rename(unrelated, &target).unwrap();
    assert_eq!(guard(&target).status().unwrap().code(), Some(1));
    assert!(sibling(&target, ".pending").exists());
    assert_eq!(fs::read(&target).unwrap(), b"#!/bin/sh\nexit 13\n");
}

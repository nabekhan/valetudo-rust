use super::*;
use updater::{Failure, Job, Staged};

const HASH: &str = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";

fn sample(service: &mut Services, rows: &mut Vec<Value>) {
    let (status, mut state) = service.call("GET", "updater/state", Value::Null);
    assert_eq!(status, 200);
    assert!(DateTime::parse_from_rfc3339(state["timestamp"].as_str().unwrap()).is_ok());
    state.as_object_mut().unwrap().remove("timestamp");
    if let Some(fd) = state.get_mut("downloadPathFd") {
        assert!(fd.as_u64().is_some());
        *fd = json!("open");
        assert_eq!(
            std::fs::metadata(state["downloadPath"].as_str().unwrap())
                .unwrap()
                .len(),
            0
        );
        state["downloadPath"] = json!("stage");
    }
    rows.push(state);
}

fn queue(service: &mut Services, rows: &mut Vec<Value>, action: &str) -> Job {
    assert_eq!(service.queue_update(&json!({"action":action})).0, 200);
    sample(service, rows);
    service.take_update().unwrap()
}

#[test]
fn updater_job_lifecycle() {
    let (dir, mut service) = new_services();
    let mut rows = vec![];
    sample(&mut service, &mut rows);
    for action in ["download", "apply"] {
        let (code, msg) = service.queue_update(&json!({"action":action}));
        assert_eq!(code, 400);
        rows.push(msg);
    }
    let check = queue(&mut service, &mut rows, "check");
    service.fail_update(check.id, Failure::releases());
    sample(&mut service, &mut rows);
    for outcome in ["download", "expire", "apply"] {
        let job = queue(&mut service, &mut rows, "check");
        service.complete_check(job.id,json!({"__class":"ValetudoUpdaterApprovalPendingState","metaData":{},"timestamp":now(),"busy":false,
            "version":"next","releaseTimestamp":"2026-02-01T00:00:00.000Z","downloadUrl":"fixture","downloadPath":"stage","expectedHash":HASH,"changelog":"notes"}));
        sample(&mut service, &mut rows);
        let download = queue(&mut service, &mut rows, "download");
        service.download_progress(download.id, 1, Some(2));
        sample(&mut service, &mut rows);
        if outcome == "download" {
            service.fail_update(download.id, Failure::download());
            sample(&mut service, &mut rows);
            continue;
        }
        let file = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
        let path = file.path().to_owned();
        service.staged_download(download.id, Staged::verify(file, HASH).unwrap());
        sample(&mut service, &mut rows);
        if outcome == "expire" {
            assert!(service.expire_staged());
        } else {
            let job = queue(&mut service, &mut rows, "apply");
            service.fail_update(job.id, Failure::apply());
            drop(job);
        }
        assert!(!path.exists());
        sample(&mut service, &mut rows);
    }
    for enabled in [false, true] {
        service.config.settings["updater"]["enabled"] = json!(enabled);
        assert_eq!(
            service
                .call("PUT", "updater/config", json!({"updateProvider":"github"}))
                .0,
            200
        );
        sample(&mut service, &mut rows);
    }
    if std::env::var_os("VALETUDO_TRACE_OUTPUT").is_some() {
        println!("UPDATER {}", Value::Array(rows));
    }
}

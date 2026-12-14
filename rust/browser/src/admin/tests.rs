use super::*;
use serde_json::{Value, json};

#[test]
fn log_groups_continuations_before_searching_and_ignores_the_timestamp() {
    let data = "orphan\n[2026-12-10T12:34:56.123Z] [WARN] A\n  at X\n[2026-12-10T12:35:01.001Z] [INFO] <script>\n";
    assert!(starts_record(data.split('\n').nth(1).unwrap()));
    let output = log_html(data, "AT x");
    assert!(output.contains("A\n  at X"));
    assert!(!output.contains("orphan"));
    assert_eq!(output, log_html(data, "WaRn"));
    assert!(log_html(data, "2026").is_empty());
    let info = log_html(data, "info");
    assert!(info.contains("&lt;script&gt;\n"));
    assert_eq!(log_html(data, "").matches("class=logline").count(), 2);
}

#[test]
fn log_preserves_nonstandard_simulator_output_without_markup() {
    assert_eq!(
        log_html("unstructured\n<b>raw</b>", "raw"),
        "&lt;b&gt;raw&lt;/b&gt;"
    );
    let data = "[2025-01-01T00:00:00.000Z] [TRACE] abc\n[🧹] [WARN] unrelated";
    assert_eq!(log_html(data, "").matches("class=logline").count(), 1);
}

#[test]
fn updater_permits_only_the_current_non_busy_action() {
    for (name, action) in [
        ("Idle", Some("check")),
        ("Error", Some("check")),
        ("NoUpdateRequired", Some("check")),
        ("ApprovalPending", Some("download")),
        ("ApplyPending", Some("apply")),
        ("Downloading", None),
        ("Disabled", None),
        ("Unknown", None),
    ] {
        let mut state = json!({"__class":format!("ValetudoUpdater{name}State"),"busy":false});
        assert_eq!(updater::command(&state), action);
        state["busy"] = json!(true);
        assert_eq!(updater::command(&state), None);
    }
}

#[test]
fn updater_progress_and_warning_follow_state() {
    let mut data = json!({"__class":"ValetudoUpdaterDownloadingState","busy":true,"version":"<1>"});
    let html = updater::render(&data);
    assert!(html.contains("&lt;1&gt;"));
    assert!(html.contains("<progress") && !html.contains("value="));
    data["metaData"] = json!({"progress":0});
    assert!(updater::render(&data).contains("value=\"0\""));
    data["__class"] = json!("ValetudoUpdaterApplyPendingState");
    let busy = updater::render(&data);
    assert!(busy.contains("currently busy") && busy.contains("disabled"));
    assert!(!busy.contains("troubleshooting"));
    data["busy"] = json!(false);
    assert!(updater::render(&data).contains("troubleshooting"));
}

#[test]
fn changelog_has_gfm_tables_links_tasks_and_no_active_content() {
    let data = json!({"__class":"ValetudoUpdaterApprovalPendingState","version":"v1",
        "changelog":"# Release\n\n**Fix** ~~obsolete~~ [docs](https://example.invalid)\n\n- [x] Done\n\n| A | B |\n|---|---|\n| a | b |\n\n<br>\n\n<script>alert(0)</script>\n\n[x](javascript:bad)\n\n<img onerror=bad>"});
    let html = updater::render(&data);
    for part in [
        "<details open",
        "<h1>Release",
        "<strong>Fix",
        "<del>obsolete",
        "https://example.invalid",
        "checkbox",
        "<table>",
        "<br>",
    ] {
        assert!(html.contains(part), "{part}: {html}");
    }
    assert!(
        !html.contains("<script")
            && !html.contains("javascript:")
            && !html.contains("<img onerror")
    );
}

#[test]
fn diagnostic_memory_labels_show_peak_but_bar_uses_increment() {
    let host = json!({"uptime":90061,"mem":{"total":104857600,"free":41943040,"valetudo_current":10485760,"valetudo_max":15728640},
        "cpus":[{"usage":{"user":24.5,"nice":0,"sys":1,"irq":2,"idle":72.5}},{"usage":{"user":2,"idle":98}}]});
    let html = diagnostics::host(&host);
    for part in [
        "1d 01h 01m 01s",
        "50.00 MiB",
        "40.00 MiB",
        "10.00 MiB",
        "15.00 MiB",
        "width:5%",
        "24.5 %",
    ] {
        assert!(html.contains(part), "{part}: {html}");
    }
    assert_eq!(html.matches("idle").count(), 1);
    assert!(!html.contains("72.5 %"));
    assert!(!diagnostics::host(&json!({"mem":{"total":0}})).contains("NaN"));
}

#[test]
fn diagnostics_escape_values_and_keep_runtime_details_in_dialogs() {
    let runtime = json!({"uptime":4,"uid":0,"argv":["one","two"],"execPath":"<node>","execArgv":["--a","--b"],
        "versions":{"lib":"v1"},"env":{"Z":"<last>","A":"first"},"phoenix":{"canReincarnate":true,"generation":0}});
    let card = diagnostics::runtime(&runtime);
    assert!(
        card.contains("0d 00h 00m 04s") && card.contains("Possible") && card.contains("one two")
    );
    assert!(!card.contains("first"));
    let env = diagnostics::environment(&runtime);
    assert!(env.find("first").unwrap() < env.find("&lt;last&gt;").unwrap());
    let node = diagnostics::node(&runtime);
    assert!(node.contains("--a --b") && node.contains("&lt;node&gt;") && node.contains("v1"));
    assert!(diagnostics::robot(&Value::Null, &json!({"firmwareVersion":"abc"})).contains("abc"));
    assert!(diagnostics::valetudo(&json!({"commit":"123"}), &Value::Null).contains("123"));
}

#[test]
fn backup_whitelists_public_fields_and_rejects_partial_replies() {
    let name = json!({"friendlyName":"Example","extra":"private"});
    let provider = json!({"updateProvider":"github_nightly","token":"private"});
    let ntp = json!({"enabled":false,"server":"example.invalid","port":123,"interval":5400000,"timeout":5000});
    let network = json!({"enabled":true,"diagnostics":"private"});
    assert_eq!(
        backup(&name, &provider, &ntp, &network).unwrap(),
        json!({
            "customizations":{"friendlyName":"Example"},
            "updater":{"updateProvider":"github_nightly"},
            "ntpClient":ntp,"networkAdvertisement":{"enabled":true}
        })
    );
    assert!(backup(&name, &provider, &Value::Null, &network).is_none());
    assert!(
        backup(
            &name,
            &provider,
            &ntp,
            &json!({"enabled":{"extra":"private"}})
        )
        .is_none()
    );
}

#[test]
fn merge_keeps_log_history_without_replaying_the_snapshot_tail() {
    let events = vec!["first".into(), "second".into(), "third".into()];
    for snapshot in [
        "history",
        "history\nfirst\n",
        "history\nfirst\nsecond",
        "history\nfirst\nsecond\nthird\n",
    ] {
        assert_eq!(
            merge_log(snapshot, &events),
            "history\nfirst\nsecond\nthird"
        );
    }
    assert_eq!(
        merge_log("prefixfirst", &events),
        "prefixfirst\nfirst\nsecond\nthird"
    );
    assert_eq!(merge_log("", &events), "first\nsecond\nthird");
}

#[test]
fn portable_cpu_sampler_shows_aggregate_busy_time() {
    let html = diagnostics::host(&json!({"cpus":[{"usage":{"busy":13.25,"idle":86.75}}]}));
    assert!(html.contains("13.25 %") && html.contains("busy") && !html.contains("86.75 %"));
}

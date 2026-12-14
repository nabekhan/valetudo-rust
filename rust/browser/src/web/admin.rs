//! Live admin routes. Keep each request tied to its original mount.
use super::{api, close, confirm, dialog, disable, el, icon, modal};
use crate::admin::{diagnostics, updater};
use serde_json::{Value, json};
use std::cell::Cell;
use wasm_bindgen_futures::spawn_local;
use web_sys::Element;

const HOST: &str = "/system/host/info";
const RUNTIME: &str = "/system/runtime/info";
const STATE: &str = "/updater/state";
const LOADING: &str = "<div class='skeleton admin-loading' role=progressbar></div>";

thread_local! {
    static EXECUTING:Cell<bool>=const {Cell::new(false)};
}

fn refresh_button(id: &str) -> String {
    format!(
        "<button class=round id=refresh-{id} title=Refresh aria-label=Refresh data-action=admin-refresh-{id}>{}</button>",
        icon("Refresh")
    )
}

pub(super) fn system_page() -> String {
    let mut html = String::from("<div class=diagnostics>");
    for (id, title, reload) in [
        ("robot", "Robot", false),
        ("valetudo", "Valetudo", false),
        ("host", "System Host Information", true),
        ("runtime", "Runtime Information", true),
    ] {
        let button = if reload {
            refresh_button(id)
        } else {
            String::new()
        };
        html.push_str(&format!(
            "<section><h2>{title}{button}</h2><hr><div id=info-{id}>{LOADING}</div></section>"
        ));
    }
    html.push_str("</div>");
    html
}

pub(super) fn updater_page() -> String {
    format!(
        "<h2>{}Updater<button class=round aria-label=Help title=Help data-action=updater-help>{}</button>{}</h2><div id=updater-state aria-live=polite>{LOADING}</div>",
        icon("SystemUpdateAlt"),
        icon("Help"),
        refresh_button("updater")
    )
}

pub(super) fn mount(path: &str) {
    match path {
        "/valetudo/system_information" => {
            spawn_local(pair(
                "info-robot",
                "/robot",
                "/robot/properties",
                diagnostics::robot,
            ));
            spawn_local(pair(
                "info-valetudo",
                api::VERSION,
                api::INFO,
                diagnostics::valetudo,
            ));
            spawn_local(load(HOST, false));
            spawn_local(load(RUNTIME, false));
        }
        "/valetudo/updater" => spawn_local(load(STATE, false)),
        _ => {}
    }
}

async fn pair(id: &str, a: &str, b: &str, render: fn(&Value, &Value) -> String) {
    let Some(host) = el(id) else { return };
    let (first, second) = futures_util::join!(api::get(a), api::get(b));
    if host.is_connected() {
        host.set_inner_html(&render(
            first.as_deref().unwrap_or(&Value::Null),
            second.as_deref().unwrap_or(&Value::Null),
        ));
    }
}

pub(super) fn poll(force: bool) {
    if el("info-host").is_some() {
        spawn_local(load(HOST, force));
        if !force {
            spawn_local(load(RUNTIME, false));
        }
    } else if el("updater-state").is_some() && !EXECUTING.get() {
        spawn_local(load(STATE, force));
    }
}

async fn load(path: &str, force: bool) {
    let (id, button) = match path {
        HOST => ("info-host", "refresh-host"),
        RUNTIME => ("info-runtime", "refresh-runtime"),
        STATE => ("updater-state", "refresh-updater"),
        _ => return,
    };
    let Some(host) = el(id) else { return };
    disable(button, true);
    let previous = api::cached(path);
    let result = if force {
        api::refresh(path).await
    } else {
        api::get(path).await
    };
    if !host.is_connected() {
        return;
    }
    disable(button, false);
    if path == STATE {
        // Leave a reader's accordion open/closed across identical polls.
        if previous.as_ref() == result.as_ref().ok() && host.has_attribute("data-loaded") {
            return;
        }
        draw_update(&host, &result);
    } else {
        let data = result
            .as_deref()
            .ok()
            .or(previous.as_deref())
            .unwrap_or(&Value::Null);
        if path == HOST {
            host.set_inner_html(&diagnostics::host(data))
        } else {
            host.set_inner_html(&diagnostics::runtime(data));
            if dialog("modal").is_some_and(|d| d.open())
                && let Some(body) = el("runtime-detail")
            {
                let html = if body.has_attribute("data-node") {
                    diagnostics::node(data)
                } else {
                    diagnostics::environment(data)
                };
                body.set_inner_html(&html);
            }
        }
    }
}

fn draw_update(host: &Element, result: &api::Reply) {
    if let Ok(state) = result {
        host.set_inner_html(&updater::render(state));
        let _ = host.set_attribute("data-loaded", "");
        if EXECUTING.get() {
            disable("update-command", true)
        }
    } else {
        let _ = host.remove_attribute("data-loaded");
        host.set_inner_html("<p class=error>Error loading Updater state</p>");
    }
    if let Some(prompt) = el("update-prompt")
        && !result
            .as_ref()
            .is_ok_and(|state| matches_prompt(&prompt, state))
    {
        close("modal");
    }
}

fn matches_prompt(prompt: &Element, state: &Value) -> bool {
    prompt.get_attribute("data-command").as_deref() == updater::command(state)
        && prompt.get_attribute("data-version").as_deref() == Some(super::text(&state["version"]))
}

fn runtime_dialog(node: bool) {
    let Some(data) = api::cached(RUNTIME) else {
        return;
    };
    let (title, kind, html) = if node {
        ("Node information", " data-node", diagnostics::node(&data))
    } else {
        ("Environment", "", diagnostics::environment(&data))
    };
    modal(
        title,
        &format!("<div id=runtime-detail{kind}>{html}</div>"),
        "<button data-action=cancel autofocus>Close</button>",
    );
}

pub(super) async fn action(action: &str) -> Result<(), String> {
    match action {
        "admin-refresh-host" => load(HOST, true).await,
        "admin-refresh-runtime" => load(RUNTIME, true).await,
        "admin-refresh-updater" => load(STATE, true).await,
        "admin-node" | "admin-env" => runtime_dialog(action == "admin-node"),
        "admin-download" | "admin-apply" | "admin-check" | "admin-accept" => update(action).await?,
        _ => {}
    }
    Ok(())
}

async fn update(action: &str) -> Result<(), String> {
    let Some(state) = api::cached(STATE) else {
        return Ok(());
    };
    let Some(command) = updater::command(&state) else {
        return Ok(());
    };
    if EXECUTING.get() || el("updater-state").is_none() {
        return Ok(());
    }
    if action == "admin-accept" {
        if !dialog("modal").is_some_and(|d| d.open())
            || !el("update-prompt").is_some_and(|p| matches_prompt(&p, &state))
        {
            return Ok(());
        }
        close("modal");
    } else if action.strip_prefix("admin-") != Some(command) {
        return Ok(());
    } else if command != "check" {
        let (title, body) = if command == "download" {
            (
                "Download Update?",
                "Do you want to download the displayed Valetudo update?<br>Please make sure to fully read the provided changelog as it may contain breaking changes as well as other relevant information.",
            )
        } else {
            (
                "Apply Update?",
                "Do you want to apply the downloaded update? The robot may reboot during this procedure.",
            )
        };
        confirm(
            title,
            &format!("<div id=update-prompt data-command={command}>{body}</div>"),
            "admin-accept",
        );
        if let Some(prompt) = el("update-prompt") {
            let _ = prompt.set_attribute("data-version", super::text(&state["version"]));
        }
        return Ok(());
    }
    EXECUTING.set(true);
    disable("update-command", true);
    let result = api::put("/updater", json!({"action":command})).await;
    if result.is_ok() {
        let state = api::after_command(STATE).await;
        EXECUTING.set(false);
        if let Some(host) = el("updater-state") {
            draw_update(&host, &state)
        }
    } else {
        EXECUTING.set(false);
        if api::cached(STATE).is_some_and(|state| updater::command(&state).is_some()) {
            disable("update-command", false)
        }
    }
    result.map_err(|e| format!("An error occurred while sending command to Updater:\n{e}"))
}

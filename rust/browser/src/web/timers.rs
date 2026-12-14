//! Timer cards and command lifecycle. Keep the editor mounted across list refreshes.
mod editor;
pub use editor::{cancel, change, input};

use super::{api, close, el, esc, icon, modal};
use crate::schedule::Timer;
use futures_util::future::join;
use js_sys::Date;
use serde::Deserialize;
use serde_json::{Value, json};
use std::fmt::Write;
use wasm_bindgen_futures::spawn_local;
use web_sys::Element;

const PROPERTIES: &str = "/timers/properties";
const DAYS: [(u8, &str); 7] = [
    (1, "Monday"),
    (2, "Tuesday"),
    (3, "Wednesday"),
    (4, "Thursday"),
    (5, "Friday"),
    (6, "Saturday"),
    (0, "Sunday"),
];
const LOAD_ERROR: &str = "Error loading timers";

fn action_label(kind: &str) -> &'static str {
    match kind {
        "full_cleanup" => "Full cleanup",
        "segment_cleanup" => "Segment cleanup",
        _ => "",
    }
}
fn offset() -> i32 {
    Date::new_0().get_timezone_offset() as i32
}
fn checked(on: bool) -> &'static str {
    if on { "checked" } else { "" }
}
fn card(mut timer: Timer) -> String {
    let utc = timer.time();
    timer.shift(-offset());
    let local = timer.time();
    let label = esc(timer
        .label
        .as_deref()
        .filter(|v| !v.is_empty())
        .unwrap_or("Timer"));
    let id = esc(&timer.id);
    let mut html = format!(
        r#"<article class="timer-card" data-timer="{id}"><div class=timer-tools><label title="{id}" class="check grow"><input type=checkbox disabled {}>{label}</label>"#,
        checked(timer.enabled)
    );
    for (cmd, description, symbol) in [
        ("delete", "Delete timer", "Delete"),
        ("edit", "Edit timer", "Edit"),
        ("execute", "Execute timer", "PlayArrow"),
    ] {
        let _ = write!(
            html,
            r#"<button class=round data-action="timer-{cmd}" title="{description}" aria-label="{description}">{}</button>"#,
            icon(symbol)
        );
    }
    html.push_str("</div><hr><div class=timer-week>");
    for (day, name) in DAYS {
        let _ = write!(
            html,
            r#"<span title="{name}" data-selected="{}">{}</span>"#,
            timer.dow.contains(&day),
            name[..3].to_uppercase()
        );
    }
    let _ = write!(
        html,
        "</div><div class=timer-clock><time>{local}</time> <small>{utc} UTC</small></div><div>{}</div>",
        action_label(&timer.action.kind)
    );
    let count = timer.pre_actions.as_ref().map_or(0, Vec::len);
    if count > 0 {
        let _ = write!(
            html,
            "<div>{count} Pre-Action{}</div>",
            if count == 1 { "" } else { "s" }
        );
    }
    html.push_str("</article>");
    html
}

fn cards(data: &Value) -> Result<String, String> {
    let timers = data.as_array().ok_or(LOAD_ERROR)?;
    if timers.is_empty() {
        return Ok("<p>You currently don't have any timers configured in Valetudo.</p>".into());
    }
    timers
        .iter()
        .map(|t| {
            Timer::deserialize(t)
                .map(card)
                .map_err(|_| LOAD_ERROR.to_owned())
        })
        .collect()
}

pub async fn page() -> Result<String, String> {
    let (data, props) = join(api::get(api::TIMERS), api::get(PROPERTIES)).await;
    let properties = props.map_err(|_| LOAD_ERROR)?;
    if !properties["supportedActions"].is_array() || !properties["supportedPreActions"].is_array() {
        return Err(LOAD_ERROR.into());
    }
    let cards = cards(data.map_err(|_| LOAD_ERROR)?.as_ref())?;
    Ok(format!(
        r#"<div class=timer-bar><button class=round title="Help" aria-label="Help" data-action=timer-help>{}</button></div>
        <div id=timer-cards>{cards}</div>
        <footer><button class=round data-action=timer-add title="Add new timer" aria-label=add>{}</button></footer>
        <dialog id=timer-editor aria-labelledby=timer-title></dialog>"#,
        icon("Help"),
        icon("Add")
    ))
}

fn repaint(host: &Element, reply: api::Reply) -> Result<(), String> {
    let data = reply?;
    if host.is_connected() {
        host.set_inner_html(&cards(&data)?)
    }
    Ok(())
}
pub fn visible() {
    if let Some(host) = el("timer-cards") {
        spawn_local(async move {
            if repaint(&host, api::get(api::TIMERS).await).is_err() && host.is_connected() {
                host.set_inner_html("<p class=error>Error loading timers</p><button data-action=retry>Retry</button>");
            }
        });
        editor::refresh_segments();
    }
}
fn selected(target: &Element) -> Result<Timer, String> {
    let id = target
        .closest("[data-timer]")
        .ok()
        .flatten()
        .and_then(|e| e.get_attribute("data-timer"))
        .ok_or("Missing timer ID")?;
    let data = api::cached(api::TIMERS).ok_or(LOAD_ERROR)?;
    let timer = data
        .as_array()
        .and_then(|ts| ts.iter().find(|t| t["id"] == id))
        .ok_or("Timer unavailable")?;
    Timer::deserialize(timer).map_err(|_| LOAD_ERROR.into())
}
fn confirm(timer: &Timer, execute: bool) {
    let label = timer
        .label
        .as_deref()
        .filter(|s| !s.is_empty())
        .map_or_else(
            || "this timer".into(),
            |s| format!("&quot;{}&quot;", esc(s)),
        );
    let (title, question, action) = if execute {
        (
            "Execute timer?",
            format!("Do you really want to execute {label} right now?"),
            "execute",
        )
    } else {
        (
            "Delete timer?",
            format!("Do you really want to delete {label}?"),
            "delete",
        )
    };
    modal(
        title,
        &question,
        &format!(
            r#"<button data-action=cancel>No</button><button data-timer="{}" data-action="timer-{action}-confirm" autofocus>Yes</button>"#,
            esc(&timer.id)
        ),
    );
}
fn path(id: &str) -> Result<String, String> {
    if matches!(id, "" | "." | "..") {
        return Err("Invalid timer ID".into());
    }
    Ok(format!(
        "/timers/{}",
        String::from(js_sys::encode_uri_component(id))
    ))
}
async fn mutate(action: &str, target: &Element) -> api::Reply {
    match action {
        "timer-save" => {
            let mut timer = editor::take()?;
            timer.shift(offset());
            let body = json!(timer);
            if timer.id.is_empty() {
                return api::create_timer(&body).await;
            }
            api::put(&path(&timer.id)?, body).await?;
        }
        "timer-delete-confirm" | "timer-execute-confirm" => {
            let timer = selected(target)?;
            close("modal");
            let path = path(&timer.id)?;
            if action == "timer-delete-confirm" {
                return api::delete_timer(&path).await;
            }
            api::put(&format!("{path}/action"), json!({"action":"execute_now"})).await?;
        }
        _ => return Err("Unknown timer action".into()),
    }
    api::readback(api::TIMERS).await
}
pub async fn action(action: &str, target: &Element) -> Result<(), String> {
    match action {
        "timer-help" => modal(
            "Timers",
            include_str!("copy/Timers.html"),
            "<button data-action=cancel autofocus>OK</button>",
        ),
        "timer-add" => editor::open(Timer::default())?,
        "timer-edit" => {
            let mut timer = selected(target)?;
            timer.shift(-offset());
            editor::open(timer)?;
        }
        "timer-cancel" => cancel(),
        "timer-delete" | "timer-execute" => confirm(&selected(target)?, action == "timer-execute"),
        "timer-include" | "timer-remove" => editor::segment(target, action == "timer-include")?,
        _ => {
            // A user may leave and return while execute-now waits for presets.
            // Only paint the timer list that is mounted when the snapshot arrives.
            let result = mutate(action, target).await.and_then(|snapshot| {
                if let Some(host) = el("timer-cards") {
                    host.set_inner_html(&cards(&snapshot)?);
                }
                Ok(())
            });
            result.map_err(|e| format!("An error occurred while updating Timer settings: {e}"))?;
        }
    }
    Ok(())
}

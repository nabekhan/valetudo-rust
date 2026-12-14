//! The dashboard keeps its input elements mounted while attribute snapshots change.
mod dock;
mod presets;

use super::{
    api, canvas, close, confirm, disable, document, el, field, icon, live, set_html, supported,
    text,
};
use crate::{
    controls::{basic_enabled, statistic},
    shell::Stream,
};
use gloo_timers::callback::Interval;
use serde_json::{Value, json};
use std::{cell::RefCell, fmt::Write};
use wasm_bindgen_futures::spawn_local;
use web_sys::Element;

const COMMANDS: [(&str, &str); 4] = [
    ("start", "PlayArrow"),
    ("pause", "Pause"),
    ("stop", "Stop"),
    ("home", "Home"),
];
const STATISTICS: &str = "/robot/capabilities/CurrentStatisticsCapability";
const ATTRS: &str = "/robot/state/attributes";
const LOADING: &str = "<div class=skeleton role=progressbar></div>";

thread_local! {
    static POLL: RefCell<Option<Interval>>=const {RefCell::new(None)};
}

fn attrs<'a>(data: &'a Value, class: &'static str) -> impl Iterator<Item = &'a Value> {
    data.as_array()
        .into_iter()
        .flatten()
        .filter(move |a| a["__class"] == class)
}

fn status(data: &Value) -> (&str, bool) {
    let status = attrs(data, "StatusStateAttribute").next();
    (
        status.and_then(|s| s["value"].as_str()).unwrap_or("error"),
        status.is_some_and(|s| s["flag"] == "resumable"),
    )
}

fn card(id: &str, title: &str, image: &str) -> String {
    format!(
        r#"<section id="{id}-card" class="control-card"><h2>{}{title}<span class="spinner"></span></h2><div id="{id}">{LOADING}</div></section>"#,
        icon(image)
    )
}

pub fn html() -> String {
    let mut cards = String::new();
    if supported("BasicControl") {
        let _ = write!(
            cards,
            r#"<fieldset id="commands" class="commands">{LOADING}</fieldset>"#
        );
    }
    cards.push_str(&card("stats", "Robot", "RobotMonochrome"));
    cards.push_str(&presets::html());
    if dock::supported_here() {
        cards.push_str(&card("dock", "Dock", "Villa"))
    }
    cards.push_str("<div id=attachment-slot></div>");
    if supported("CurrentStatistics") {
        cards.push_str(&card("current-stats", "Current Statistics", "Equalizer"))
    }
    format!(
        r#"{}<section class="controls" id="controls">{cards}</section>
        <button id="mobile" aria-controls="controls" aria-label="Controls" aria-expanded="false" data-action="mobile">
        <img src="valetudo_logo_with_name.svg" width="200" height="36" alt="Valetudo">{}{}</button>"#,
        live::MAP,
        icon("ExpandLess"),
        icon("ExpandMore")
    )
}

pub(super) fn mobile() -> bool {
    super::current().path == "/"
        && super::window()
            .match_media("(max-width: 749.98px)")
            .ok()
            .flatten()
            .is_some_and(|query| query.matches())
}

pub fn mount() {
    spawn_local(async {
        let Some(host) = el("controls") else { return };
        let robot = api::get("/robot").await;
        if !host.is_connected() {
            return;
        }
        if robot.is_ok_and(|v| {
            v["modelDetails"]["supportedAttachments"]
                .as_array()
                .is_some_and(|a| !a.is_empty())
        }) {
            set_html(
                "attachment-slot",
                &card("attachments", "Attachments", "Extension"),
            );
        }
        let _ = host.set_attribute("data-info-ready", "");
        repaint();
    });
    presets::mount();
    if supported("CurrentStatistics") {
        spawn_local(statistics(false));
        POLL.replace(Some(Interval::new(30_000, || {
            if !document().hidden() {
                spawn_local(statistics(true))
            }
        })));
    }
}

pub fn unmount() {
    POLL.take();
    dock::unmount();
    presets::unmount();
}

pub fn visible() {
    if el("current-stats").is_some() {
        spawn_local(statistics(false))
    }
}

async fn statistics(force: bool) {
    let Some(host) = el("current-stats") else {
        return;
    };
    let reply = if force {
        api::refresh(STATISTICS).await
    } else {
        api::get(STATISTICS).await
    };
    if !host.is_connected() {
        return;
    }
    let Some(points) = reply.as_deref().ok().and_then(Value::as_array) else {
        host.set_inner_html("<span class=error>Error loading current statistics</span>");
        return;
    };
    let mut html = String::new();
    for point in points {
        if let Some((label, value)) = point["value"]
            .as_f64()
            .and_then(|v| statistic(text(&point["type"]), v))
        {
            let _ = write!(html, "<div><strong>{label}</strong>{value}</div>");
        }
    }
    host.set_inner_html(&html);
}

pub fn failed() {
    if let Some(host) = el("controls") {
        let _ = host.set_attribute("data-load-error", "");
        set_html(
            "commands",
            "<span class=error>Error loading basic controls</span>",
        );
        set_html(
            "stats",
            "<span class=error>Error loading robot state</span>",
        );
        set_html(
            "dock",
            "<span class=error>Error loading dock controls</span>",
        );
        set_html(
            "attachments",
            "<span class=error>Error loading attachment state</span>",
        );
        presets::update(&Value::Null);
    }
}

fn repaint() {
    if let Some(data) = api::cached(ATTRS) {
        update(&data)
    } else if el("controls").is_some_and(|host| host.has_attribute("data-load-error")) {
        failed()
    }
}

pub fn update(data: &Value) {
    let Some(host) = el("controls") else { return };
    let _ = host.remove_attribute("data-load-error");
    let (state, resume) = status(data);
    let flag = attrs(data, "StatusStateAttribute")
        .next()
        .map_or("", |a| text(&a["flag"]));
    let mut stats = format!("<div><span id=status>{}</span>", super::esc(state));
    if !matches!(flag, "" | "none") {
        let _ = write!(stats, " – {}", super::esc(flag));
    }
    stats.push_str("</div><div class=batteries>");
    let batteries: Vec<_> = attrs(data, "BatteryStateAttribute").collect();
    for (i, battery) in batteries.iter().enumerate() {
        let level = battery["level"].as_f64().unwrap_or_default();
        let color = if level > 60. {
            "green"
        } else if level > 20. {
            "yellow"
        } else {
            "red"
        };
        let suffix = if batteries.len() > 1 {
            format!(" {}", i + 1)
        } else {
            String::new()
        };
        let _ = write!(
            stats,
            "<div style='color:var(--{color})'>Battery{suffix}: {}%<progress max=100 value='{level}' aria-label='Battery{suffix}'></progress></div>",
            level.round()
        );
    }
    stats.push_str("</div>");
    set_html("stats", &stats);
    if let Some(group) = el("commands") {
        let busy = group.has_attribute("disabled");
        if el("basic-start").is_none() {
            let mut buttons = String::new();
            for (action, image) in COMMANDS {
                let _ = write!(
                    buttons,
                    r#"<button id="basic-{action}" class=outlined data-action="{action}">{}</button>"#,
                    icon(image)
                );
            }
            group.set_inner_html(&buttons);
        }
        let labels = [
            if resume { "Resume" } else { "Start" },
            "Pause",
            "Stop",
            "Dock",
        ];
        for (((action, _), label), enabled) in COMMANDS
            .into_iter()
            .zip(labels)
            .zip(basic_enabled(state, resume))
        {
            if let Some(button) = el(&format!("basic-{action}")) {
                let _ = button.set_attribute("title", label);
                let _ = button.set_attribute("aria-label", label);
                let _ = button.toggle_attribute_with_force("disabled", busy || !enabled);
            }
        }
    }
    presets::update(data);
    if host.has_attribute("data-info-ready") {
        dock::update(data)
    }
    if el("attachments").is_some() {
        let mut buttons = String::new();
        for a in attrs(data, "AttachmentStateAttribute") {
            let _ = write!(
                buttons,
                "<button disabled aria-pressed='{}'>{}</button>",
                a["attached"] == true,
                field(&a["type"])
            );
        }
        if buttons.is_empty() {
            buttons.push_str("<small>No attachments found</small>")
        }
        set_html("attachments", &buttons);
    }
}

async fn send(cap: &str, suffix: &str, body: Value, refresh: bool) -> Result<(), String> {
    let path = format!("/robot/capabilities/{cap}Capability{suffix}");
    let result = async {
        api::put(&path, body).await?;
        if refresh {
            let data = api::after_command(ATTRS).await?;
            live::update(Stream::Attributes, &data);
        }
        Ok::<_, String>(())
    }
    .await;
    result.map_err(|e| format!("An error occurred while sending command to {cap}Capability:\n{e}"))
}

async fn basic(action: &str) -> Result<(), String> {
    let Some(group) = el("commands") else {
        return Ok(());
    };
    if group.has_attribute("disabled") || !supported("BasicControl") {
        return Ok(());
    }
    let action = if action == "full-cleanup" {
        close("modal");
        "start"
    } else {
        action
    };
    let Some(data) = api::cached(ATTRS) else {
        return Ok(());
    };
    let (state, resume) = status(&data);
    if !COMMANDS
        .into_iter()
        .map(|(action, _)| action)
        .zip(basic_enabled(state, resume))
        .any(|(key, enabled)| key == action && enabled)
    {
        return Ok(());
    }
    disable("commands", true);
    repaint();
    let result = send("BasicControl", "", json!({"action":action}), true).await;
    if group.is_connected() {
        disable("commands", false);
        repaint();
    }
    result
}

pub async fn action(action: &str, target: &Element) -> Result<(), String> {
    match action {
        "locate" if supported("Locate") => {
            send("Locate", "", json!({"action":"locate"}), false).await?
        }
        "start" if supported("BasicControl") && canvas::pending_action() => confirm(
            "Are you sure you want to start a full cleanup?",
            "You currently have a pending MapAction.<br><br><strong>Hint:</strong><br>You might instead be looking for the button on the bottom right of the map.",
            "full-cleanup",
        ),
        "start" | "full-cleanup" | "pause" | "stop" | "home" => basic(action).await?,
        "dock-command" => dock::command(target).await?,
        "components" => dock::toggle(),
        "preset-toggle" => presets::toggle(target),
        "preset-mark" => presets::mark(target),
        _ => {}
    }
    Ok(())
}
pub use presets::slide;

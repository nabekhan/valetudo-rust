//! Notification badge, popover, polling and acknowledgments.
use super::{api, dialog, esc, field, icon, set_html, set_text, text};
use serde_json::{Value, json};
use std::cell::Cell;
use web_sys::Element;
thread_local! {
    static FAILED:Cell<bool>=const{Cell::new(false)};
    static FETCHING:Cell<usize>=const{Cell::new(0)};
}

pub async fn refresh(force: bool) {
    FETCHING.set(FETCHING.get() + 1);
    loading();
    let data = if force {
        api::refresh(api::EVENTS).await
    } else {
        api::get(api::EVENTS).await
    };
    FETCHING.set(FETCHING.get() - 1);
    update(data.is_err());
}
pub async fn after_reset() {
    update(api::after_command(api::EVENTS).await.is_err());
}

fn loading() {
    let busy = FETCHING.get() > 0;
    super::disable("events-refresh", busy);
    if busy {
        set_html(
            "events-refresh",
            "<span class=spinner role=progressbar></span>",
        )
    } else {
        set_html("events-refresh", &icon("Refresh"))
    }
}
fn update(failed: bool) {
    FAILED.set(failed);
    badge();
    if dialog("events").is_some_and(|e| e.open()) {
        render()
    }
}
pub fn badge() {
    let data = api::cached(api::EVENTS);
    let n = data
        .as_deref()
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|v| v["processed"] != true)
        .count();
    set_text(
        "badge",
        &if FAILED.get() {
            "!".into()
        } else if n > 99 {
            "99+".into()
        } else if n > 0 {
            n.to_string()
        } else {
            String::new()
        },
    );
}

fn timestamp(value: &Value) -> String {
    let date = match value {
        Value::Number(n) => js_sys::Date::new(&n.as_f64().unwrap_or(f64::NAN).into()),
        Value::String(s) => js_sys::Date::new(&s.into()),
        _ => return String::new(),
    };
    if !date.get_time().is_finite() {
        return String::new();
    }
    let stamp = format!(
        "{}-{:02}-{:02} {:02}:{:02}:{:02}",
        date.get_full_year(),
        date.get_month() + 1,
        date.get_date(),
        date.get_hours(),
        date.get_minutes(),
        date.get_seconds()
    );
    let seconds = ((js_sys::Date::now() - date.get_time()) / 1000.).floor() as i64;
    let relative = crate::schedule::relative(seconds, &stamp);
    format!(r#"<small title="{stamp}">{relative}</small>"#)
}

fn event_row(event: &Value) -> String {
    let class = text(&event["__class"]);
    let mut buttons: &[(&str, &str, &str)] = &[("ok", "Dismiss", "info")];
    let mut color = "";
    let message = match class {
        "PendingMapChangeValetudoEvent" => {
            buttons = &[("yes", "Yes", "success"), ("no", "No", "danger")];
            "A map change is pending. Do you want to accept the new map?".into()
        }
        "ConsumableDepletedValetudoEvent" => {
            let kind = text(&event["type"]);
            let sub = text(&event["subType"]);
            if kind.is_empty() || sub.is_empty() {
                return "<div class='event-error error'>Consumable without type/subType depleted</div>".into();
            }
            buttons = &[("reset", "Reset", "warning")];
            format!(
                "The consumable <em>{}</em> is depleted",
                esc(&crate::device::supply_name(kind, sub))
            )
        }
        "ErrorStateValetudoEvent" => {
            buttons = &[("ok", "Dismiss", "danger")];
            color = "error";
            let message = text(&event["message"]);
            format!(
                "An error occurred: {}",
                if message.is_empty() {
                    "Unknown error".into()
                } else {
                    esc(message)
                }
            )
        }
        "DustBinFullValetudoEvent" => "The dust bin is full. Please empty it.".into(),
        "MopAttachmentReminderValetudoEvent" => "The mop is still attached to the robot.".into(),
        "MissingResourceValetudoEvent" => {
            buttons = &[("ok", "Dismiss", "warning")];
            field(&event["message"])
        }
        "ValetudoUpdatedValetudoEvent" => format!(
            "Valetudo was successfully updated from '{}' to '{}'.",
            esc(event["previousVersion"].as_str().unwrap_or("unknown")),
            esc(event["newVersion"].as_str().unwrap_or("unknown"))
        ),
        "ValetudoRuntimeErrorValetudoEvent" => {
            buttons = &[("ok", "Dismiss", "danger")];
            color = "error";
            let description = text(&event["description"]);
            let reason = if description.is_empty() {
                format!(
                    "Reason: {}",
                    esc(event["reason"].as_str().unwrap_or("undefined"))
                )
            } else {
                esc(description)
            };
            format!(
                "Valetudo ran into a problem and reincarnated itself. This should never happen.<br><br>{reason}"
            )
        }
        other => {
            return format!(
                "<div class='event-error error'>Unknown event type: ${}</div>",
                esc(other)
            );
        }
    };
    let processed = event["processed"] == true;
    let id = field(&event["id"]);
    let disabled = if processed { "disabled" } else { "" };
    let controls = buttons
        .iter()
        .map(|(action, label, style)| {
            format!(
                r#"<button class="{style}" data-action="interact" data-id="{id}"
                data-response="{action}" {disabled}>{label}</button>"#
            )
        })
        .collect::<String>();
    let style = if processed { "processed" } else { color };
    format!(
        r#"<div class=row><div class=grow>{}<span class="{style}">{message}</span></div><div class=event-actions>{controls}</div></div>"#,
        timestamp(&event["timestamp"])
    )
}

pub fn render() {
    let data = api::cached(api::EVENTS);
    let rows = data
        .as_deref()
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .map(event_row)
        .collect::<String>();
    if super::el("event-rows").is_none() {
        set_html(
            "events",
            r#"<h2>Events<button class=round id=events-refresh title="Refresh"
                aria-label=Refresh data-action=events-refresh></button></h2>
            <hr><section id=event-rows></section><hr>
            <footer><button data-action=events-close>Close</button></footer>
            <div class=alerts role=status></div>"#,
        );
    }
    loading();
    let scroll = super::el("event-rows").map_or(0, |e| e.scroll_top());
    set_html(
        "event-rows",
        if rows.is_empty() { "No events" } else { &rows },
    );
    if let Some(host) = super::el("event-rows") {
        host.set_scroll_top(scroll)
    }
}

pub async fn interact(target: &Element) -> Result<(), String> {
    let id = target
        .get_attribute("data-id")
        .filter(|id| !matches!(id.as_str(), "" | "." | ".."))
        .ok_or("Missing event ID")?;
    let response = target
        .get_attribute("data-response")
        .ok_or("Missing response")?;
    let id = String::from(js_sys::encode_uri_component(&id));
    let error = |reason: String| {
        format!("An error occurred while updating Valetudo Events settings: {reason}")
    };
    api::put(
        &format!("/events/{id}/interact"),
        json!({"interaction":response}),
    )
    .await
    .map_err(error)?;
    if response == "reset" {
        super::device::consumable_reset()
    }
    api::readback(api::EVENTS).await.map_err(error)?;
    update(false);
    Ok(())
}

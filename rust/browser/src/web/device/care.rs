use super::{MAPS, SUPPLIES, properties, state};
use crate::{
    device::Supply,
    web::{esc, field, icon, modal, row, text},
};
use serde_json::Value;
use std::{cell::RefCell, collections::HashSet};
use web_sys::Element;

thread_local! {
    static RESETTING: RefCell<HashSet<String>> = RefCell::default();
}

// A reset belongs to the matching consumable. Another row can be reset
// while the first is pending, and either response may repaint the list.
pub async fn reset(part: Supply) -> Result<(), String> {
    if !RESETTING.with_borrow_mut(|parts| parts.insert(part.path.clone())) {
        return Ok(());
    }
    repaint_supplies();
    let path = super::path(SUPPLIES);
    let result = async {
        super::api::put(
            &format!("{path}/{}", part.path),
            serde_json::json!({"action":"reset"}),
        )
        .await?;
        wasm_bindgen_futures::spawn_local(crate::web::notices::after_reset());
        super::api::readback(&path).await?;
        Ok(())
    }
    .await;
    RESETTING.with_borrow_mut(|parts| parts.remove(&part.path));
    repaint_supplies();
    result.map_err(|reason: String| {
        format!(
            "An error occurred while sending command to ConsumableMonitoringCapability:\n{reason}"
        )
    })
}

fn repaint_supplies() {
    if let (Some(host), Some(data)) = (super::fieldset(SUPPLIES), state(SUPPLIES)) {
        super::paint(SUPPLIES, &host, Ok(data));
    }
}

fn supplies(props: &Value, readings: &Value) -> Result<Vec<Supply>, String> {
    let list = props["availableConsumables"]
        .as_array()
        .ok_or("Invalid consumable properties")?;
    list.iter()
        .map(|item| Supply::new(item, readings).ok_or_else(|| "Invalid consumable".into()))
        .collect()
}

pub fn consumables(data: &Value, props: &Value) -> Result<String, String> {
    let mut html = String::new();
    for part in supplies(props, data)? {
        let mut subtitle = String::new();
        if let Some(percent) = part.percent {
            subtitle = format!(
                "<progress aria-label='{} remaining' max=100 value={percent}></progress>",
                esc(&part.name)
            );
        }
        subtitle.push_str(&part.label);
        let style = if part.depleted { "warning" } else { "" };
        let pending = RESETTING.with_borrow(|parts| parts.contains(&part.path));
        let (busy, content) = if pending {
            (
                "disabled aria-busy=true",
                "<span class=spinner role=progressbar></span>",
            )
        } else {
            ("", "Reset")
        };
        let name = esc(&part.name);
        html.push_str(&format!(
            "<div class=row><div class=grow>{name}<small>{subtitle}</small></div><button class='outlined {style}' data-action=device-reset data-part='{}' aria-label='Reset {name}' {busy}>{content}</button></div>",
            part.path
        ));
    }
    Ok(html)
}

pub fn part(target: &Element) -> Result<Supply, String> {
    let key = target
        .get_attribute("data-part")
        .ok_or("Missing consumable")?;
    let props = properties(SUPPLIES).ok_or("Missing consumable properties")?;
    let data = state(SUPPLIES).ok_or("Missing consumable state")?;
    supplies(&props, &data)?
        .into_iter()
        .find(|p| p.path == key)
        .ok_or_else(|| "Unknown consumable".into())
}

pub fn confirm_reset(target: &Element) -> Result<(), String> {
    let part = part(target)?;
    modal(
        "Reset consumable?",
        &format!(
            "Do you really want to reset the {} consumable?",
            esc(&part.name)
        ),
        &format!(
            "<button autofocus data-action=device-reset-confirm data-part='{}'>Yes</button><button data-action=cancel>No</button>",
            part.path
        ),
    );
    Ok(())
}

fn snapshot_attributes(id: &str, time: &str) -> String {
    let id = String::from(js_sys::encode_uri_component(id));
    let time = String::from(js_sys::encode_uri_component(time));
    format!(r#"data-snapshot="{id}" data-timestamp="{time}""#)
}
pub fn snapshots(data: &Value) -> Result<String, String> {
    let list = data.as_array().ok_or("Invalid map snapshots")?;
    if list.is_empty() {
        return Ok("<p>No saved maps.</p>".into());
    }
    let mut html = String::new();
    for snapshot in list {
        let id = text(&snapshot["id"]);
        if id.trim().is_empty() {
            return Err("Missing saved map ID".into());
        }
        let title = format!("Map {}", esc(id));
        let timestamp = field(&snapshot["timestamp"]);
        let attrs = snapshot_attributes(id, text(&snapshot["timestamp"]));
        let button =
            format!("<button class=outlined data-action=device-restore {attrs}>Restore</button>");
        html.push_str(&row("Map", &title, &timestamp, &button));
    }
    Ok(html)
}

pub fn snapshot(target: &Element) -> Result<(String, String), String> {
    let data = state(MAPS).ok_or("Missing saved maps")?;
    let decode = |key: &str| {
        target
            .get_attribute(key)
            .and_then(|s| js_sys::decode_uri_component(&s).ok())
            .map(String::from)
            .ok_or("Invalid saved map")
    };
    let id = decode("data-snapshot")?;
    let timestamp = decode("data-timestamp")?;
    if id.trim().is_empty()
        || !data.as_array().is_some_and(|maps| {
            maps.iter()
                .any(|m| m["id"] == id && text(&m["timestamp"]) == timestamp)
        })
    {
        return Err("Saved map unavailable. Refresh the list.".into());
    }
    Ok((id, timestamp))
}

pub fn confirm_restore(target: &Element) -> Result<(), String> {
    let (id, time) = snapshot(target)?;
    let attrs = snapshot_attributes(&id, &time);
    let (id, time) = (esc(&id), esc(&time));
    modal(
        "Restore saved map?",
        &format!("Replace the current map with map {id} {time}? Unsaved changes may be lost."),
        &format!(
            "<button data-action=device-restore-confirm {attrs}>Restore</button><button autofocus data-action=cancel>Cancel</button>"
        ),
    );
    Ok(())
}

pub fn reload(cap: &str) -> String {
    format!(
        "<button class=round data-action=device-refresh data-panel={cap} aria-label=Refresh>{}</button>",
        icon("Refresh")
    )
}

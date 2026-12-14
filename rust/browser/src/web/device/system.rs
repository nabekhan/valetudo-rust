use super::{DND, SPEAKER, VOICE, panel};
use crate::{
    device::Clock,
    web::{checked, disable, esc, field, icon, input, set_text, supported, text, value},
};
use js_sys::Date;
use serde_json::{Value, json};
use web_sys::Url;

pub fn html() -> String {
    let mut cards = String::new();
    for (cap, title) in [
        (SPEAKER, "Speaker"),
        (VOICE, "Voice packs"),
        (DND, "Do not disturb"),
    ] {
        if !supported(cap) || (cap == SPEAKER && !supported("SpeakerTest")) {
            continue;
        }
        let help = if cap == SPEAKER {
            String::new()
        } else {
            super::help_button(cap)
        };
        cards.push_str(&format!(
            "<section class=device-card><h2>{title}{help}</h2>{}</section>",
            panel(cap)
        ));
    }
    if cards.is_empty() {
        return "<p>This robot does not support system options.</p>".into();
    }
    format!("<div class=device-system>{cards}</div>")
}

pub fn speaker(data: &Value) -> Result<String, String> {
    let level = data["volume"]
        .as_f64()
        .filter(|v| (0.0..=100.0).contains(v))
        .ok_or("Error loading speaker state.")?;
    Ok(format!(
        r#"<div class="speaker-level">{}<input type=range min=0 max=100 step=1 id=volume aria-label="Speaker volume" value="{level}">{}<output id=level for=volume>{level}</output></div>
        <button class=outlined data-action=device-sound>Test sound volume</button>"#,
        icon("VolumeDown"),
        icon("VolumeUp")
    ))
}

pub fn working(data: &Value) -> bool {
    matches!(
        text(&data["operationStatus"]["type"]),
        "downloading" | "installing"
    )
}

pub fn voice(data: &Value) -> Result<String, String> {
    let status = &data["operationStatus"];
    let mut message = String::new();
    match text(&status["type"]) {
        "error" => message
            .push_str("<p class=error>Error installing voice pack. Check the log for details.</p>"),
        state @ ("installing" | "downloading") => {
            let label = if state == "installing" {
                "Installing..."
            } else {
                "Downloading..."
            };
            let progress = status["progress"]
                .as_f64()
                .filter(|p| *p > 0.)
                .map(|p| format!("value={}", p.min(100.)))
                .unwrap_or_default();
            message.push_str(&format!("<div role=status>{label}<progress aria-label='{label}' max=100 {progress}></progress></div>"));
        }
        "idle" => {}
        _ => return Err("Error loading voice pack management state.".into()),
    }
    let disabled = if working(data) { "disabled" } else { "" };
    Ok(format!(
        r#"<p>Current language: {}</p>{message}
        <label>URL<input type=url id=voice-url placeholder="https://" value="{}" required {disabled}></label>
        <label>Language code<input id=voice-language placeholder="VA" value="{}" {disabled}></label>
        <label>Hash<input id=voice-hash value="{}" {disabled}></label>
        <button class=outlined data-action=device-voice {disabled}>Set voice pack</button>"#,
        field(&data["currentLanguage"]),
        esc(&value("voice-url")),
        esc(&value("voice-language")),
        esc(&value("voice-hash"))
    ))
}

pub fn download(data: &Value) -> Result<Value, String> {
    if working(data) {
        return Err("A voice pack operation is in progress.".into());
    }
    let url = value("voice-url");
    let url = url.trim();
    if !Url::new(url).is_ok_and(|u| {
        matches!(u.protocol().as_str(), "http:" | "https:") && !u.hostname().is_empty()
    }) {
        return Err("Enter an HTTP or HTTPS voice pack URL.".into());
    }
    // Firmware-specific language codes and hashes are opaque and can be optional.
    Ok(
        json!({"action":"download","url":url,"language":value("voice-language"),"hash":value("voice-hash")}),
    )
}

fn local_time(utc: Clock) -> String {
    let date = Date::new_0();
    date.set_utc_hours(utc.hour);
    date.set_utc_minutes(utc.minute);
    format!("{:02}:{:02}", date.get_hours(), date.get_minutes())
}

fn utc_input(id: &str, original: &Value) -> Option<Clock> {
    let current = value(id);
    // Preserve the original UTC value on an untouched field, including when
    // the same local hour occurs twice on the day the clocks go back.
    if let Some(utc) = Clock::read(original)
        && input(id)?.get_attribute("value").as_deref() == Some(&current)
    {
        return Some(utc);
    }
    let local = Clock::parse(&current)?;
    let now = Date::new_0();
    let date = Date::new_with_year_month_day_hr_min(
        now.get_full_year(),
        now.get_month() as i32,
        now.get_date() as i32,
        local.hour as i32,
        local.minute as i32,
    );
    Clock::new(date.get_utc_hours(), date.get_utc_minutes())
}

pub fn dnd(data: &Value) -> Result<String, String> {
    let (Some(enabled), Some(start), Some(end)) = (
        data["enabled"].as_bool(),
        Clock::read(&data["start"]),
        Clock::read(&data["end"]),
    ) else {
        return Err("Error loading DND configuration.".into());
    };
    let disabled = if enabled { "" } else { "disabled" };
    Ok(format!(
        r#"<label class=check><input id=dnd-enabled type=checkbox {}>Enabled</label>
        <div class=fields>
         <label>Start time<input type=time id=dnd-start required value="{}" {disabled}></label>
         <label>End time<input type=time id=dnd-end required value="{}" {disabled}></label>
        </div>
        <small id=dnd-utc>UTC: {start} — {end}</small>
        <button id=dnd-apply class=outlined data-action=device-dnd>Apply</button>"#,
        if enabled { "checked" } else { "" },
        local_time(start),
        local_time(end)
    ))
}

pub fn configuration(data: &Value) -> Result<Value, String> {
    let mut body = data.clone();
    body["enabled"] = checked("dnd-enabled").into();
    for key in ["start", "end"] {
        let t = utc_input(&format!("dnd-{key}"), &data[key])
            .ok_or("Enter valid start and end times.")?;
        body[key] = t.json();
    }
    Ok(body)
}

pub fn edit(id: &str) {
    match id {
        "volume" => set_text("level", &value(id)),
        "dnd-enabled" | "dnd-start" | "dnd-end" => {
            let disabled = !checked("dnd-enabled");
            disable("dnd-start", disabled);
            disable("dnd-end", disabled);
            let Some(data) = super::state(DND) else {
                return;
            };
            let start = utc_input("dnd-start", &data["start"]);
            let end = utc_input("dnd-end", &data["end"]);
            disable("dnd-apply", start.is_none() || end.is_none());
            let format =
                |t: Option<Clock>| t.map(|c| c.to_string()).unwrap_or_else(|| "??:??".into());
            set_text(
                "dnd-utc",
                &format!("UTC: {} — {}", format(start), format(end)),
            );
        }
        _ => {}
    }
}

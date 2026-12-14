//! Own one local draft until Save or Cancel. Fetch controls independently so
//! a slow preset endpoint never replaces fields the user is already editing.
use super::{DAYS, PROPERTIES, action_label, checked};
use crate::{
    controls::{friendly, presets},
    schedule::{Action, Timer},
    web::{api, close, disable, el, esc, icon, set_html, set_text, show, text, window},
};
use futures_util::future::join;
use js_sys::{Date, Intl::DateTimeFormat};
use serde_json::{Value, json};
use std::{cell::RefCell, fmt::Write};
use wasm_bindgen::JsCast;
use wasm_bindgen_futures::spawn_local;
use web_sys::{Element, HtmlInputElement, HtmlSelectElement};

thread_local! {
    static DRAFT:RefCell<Option<Timer>>=const{RefCell::new(None)};
}
const EDITOR: &str = "timer-editor";
const SEGMENTS: &str = "/robot/capabilities/MapSegmentationCapability";
const LOADING: &str = "<div class=spinner role=progressbar></div>";

fn zone() -> String {
    let options =
        DateTimeFormat::new(&js_sys::Array::new(), &js_sys::Object::new()).resolved_options();
    js_sys::Reflect::get(&options, &"timeZone".into())
        .ok()
        .and_then(|value| value.as_string())
        .unwrap_or_default()
}

fn preview(timer: &Timer) -> String {
    // TimerEditDialog previews today's date at the chosen wall time. The
    // actual save uses the current offset, including on DST change days.
    let today = Date::new_0();
    let date = Date::new_with_year_month_day_hr_min(
        today.get_full_year(),
        today.get_month() as i32,
        today.get_date() as i32,
        timer.hour.into(),
        timer.minute.into(),
    );
    format!(
        "UTC: {:02}:{:02}",
        date.get_utc_hours(),
        date.get_utc_minutes()
    )
}

fn option(value: &str, label: &str, selected: bool) -> String {
    format!(
        r#"<option value="{}" {}>{}</option>"#,
        esc(value),
        if selected { "selected" } else { "" },
        esc(label)
    )
}

fn control(kind: &str) -> Option<(&'static str, &'static str)> {
    match kind {
        "fan_speed_control" => Some(("FanSpeedControlCapability", "Set Fan to")),
        "water_usage_control" => Some(("WaterUsageControlCapability", "Set Water to")),
        "operation_mode_control" => Some(("OperationModeControlCapability", "Set Mode to")),
        _ => None,
    }
}
fn preset_path(cap: &str) -> String {
    format!("{}/{cap}/presets", api::CAPS)
}

async fn render_preset(host: Element, kind: String) {
    let Some((cap, label)) = control(&kind) else {
        return;
    };
    let data = api::get(&preset_path(cap)).await;
    if !host.is_connected() {
        return;
    }
    let Ok(data) = data else {
        host.set_inner_html(&format!("<span class=error>Error loading {cap}</span>"));
        return;
    };
    DRAFT.with_borrow(|draft| {
        let Some(timer) = draft else { return };
        let active = timer.pre_actions.iter().flatten().find(|a| a.kind == kind);
        let selected = active.map_or("", |a| text(&a.params["value"]));
        let mut options = String::from(r#"<option value="" disabled hidden></option>"#);
        for value in presets(&data) {
            options.push_str(&option(value, friendly(value), value == selected));
        }
        let enabled = checked(active.is_some());
        let html = format!(
            r#"<label class=check><input type=checkbox id="enable-{kind}"
                data-preset="{kind}" {enabled}>{label}</label>
            <label>Preset<select id="preset-{kind}" data-preset="{kind}"
                aria-label="{label}">{options}</select></label>"#
        );
        host.set_inner_html(&html);
        // A native select may auto-select its first enabled value.
        if let Some(menu) = menu(&format!("preset-{kind}")) {
            menu.set_value(selected);
        }
    });
}

fn update_preset(timer: &mut Timer, kind: &str) {
    let Some((cap, _)) = control(kind) else {
        return;
    };
    let Some(data) = api::cached(&preset_path(cap)) else {
        return;
    };
    let selected = select(&format!("preset-{kind}"));
    let enabled = crate::web::checked(&format!("enable-{kind}"));
    let valid = presets(&data).contains(&selected.as_str());
    timer.preset(kind, (enabled && valid).then_some(&selected));
}

pub fn open(timer: Timer) -> Result<(), String> {
    let props = api::cached(PROPERTIES).ok_or("Missing timer properties")?;
    let heading = if timer.id.is_empty() {
        "Add timer"
    } else {
        "Edit timer"
    };
    let mut html = format!(
        r#"<h2 id=timer-title>{heading}</h2><section>
        <fieldset><legend>General</legend><label class=check><input id=timer-enabled type=checkbox {}>Enabled</label>
        <label>Custom Label<input id=timer-label maxlength=24></label></fieldset>
        <fieldset><legend>Schedule</legend><div class=timer-days>"#,
        checked(timer.enabled),
    );
    for (day, name) in DAYS {
        let _ = write!(
            html,
            r#"<label class=check><input id="timer-day-{day}" type=checkbox data-day="{day}" aria-label="{name}" {}><span>{name}</span></label>"#,
            checked(timer.dow.contains(&day))
        );
    }
    let _ = write!(
        html,
        r#"</div><label>Select time ({})<input id=timer-time type=time value="{}"></label><small id=timer-utc>{}</small></fieldset>"#,
        esc(&zone()),
        timer.time(),
        preview(&timer)
    );
    let pre_actions: Vec<_> = props["supportedPreActions"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .filter(|name| control(name).is_some())
        .collect();
    if !pre_actions.is_empty() {
        html.push_str("<fieldset><legend>Pre-Actions</legend>");
        for kind in &pre_actions {
            let _ = write!(
                html,
                r#"<div class=timer-preset id="control-{kind}">{LOADING}</div>"#
            );
        }
        html.push_str("</fieldset>");
    }
    html.push_str(r#"<fieldset><legend>Action</legend><label>Action<select id=timer-action>"#);
    let actions = props["supportedActions"]
        .as_array()
        .ok_or("Missing timer actions")?;
    if !actions.iter().any(|v| v == &timer.action.kind) {
        html.push_str("<option value='' disabled selected hidden></option>");
    }
    for name in actions.iter().filter_map(Value::as_str) {
        html.push_str(&option(name, action_label(name), name == timer.action.kind));
    }
    html.push_str(r#"</select></label><div id=timer-params></div></fieldset></section>
        <footer><button data-action=timer-cancel>Cancel</button><button id=timer-save data-action=timer-save autofocus>Save</button></footer><div class=alerts role=status></div>"#);
    set_html(EDITOR, &html);
    if let Some(label) = crate::web::input("timer-label") {
        label.set_value(timer.label.as_deref().unwrap_or_default());
    }
    if let Some(action) = menu("timer-action") {
        action.set_value(&timer.action.kind);
    }
    DRAFT.replace(Some(timer));
    for kind in pre_actions {
        if let Some(host) = el(&format!("control-{kind}")) {
            spawn_local(render_preset(host, kind.into()));
        }
    }
    action_controls();
    show(EDITOR);
    Ok(())
}

pub fn cancel() {
    DRAFT.take();
    close(EDITOR);
    set_html(EDITOR, "");
}

pub fn take() -> Result<Timer, String> {
    let timer = DRAFT
        .with_borrow_mut(|draft| {
            if draft.as_ref().is_some_and(|t| t.action.valid()) {
                draft.take()
            } else {
                None
            }
        })
        .ok_or("Invalid timer action")?;
    cancel();
    Ok(timer)
}

pub fn input(e: &Element) {
    let Some(field) = e.dyn_ref::<HtmlInputElement>() else {
        return;
    };
    DRAFT.with_borrow_mut(|draft| {
        let Some(timer) = draft else { return };
        match e.id().as_str() {
            "timer-label" => {
                timer.set_label(&field.value());
                let label = timer.label.as_deref().unwrap_or_default();
                if label != field.value() {
                    field.set_value(label)
                }
            }
            "timer-time" => {
                timer.set_time(&field.value());
                if field.value().is_empty() {
                    field.set_value(&timer.time())
                }
                set_text("timer-utc", &preview(timer));
            }
            _ => {}
        }
    });
}

fn menu(id: &str) -> Option<HtmlSelectElement> {
    el(id)?.dyn_into().ok()
}

fn select(id: &str) -> String {
    menu(id).map(|s| s.value()).unwrap_or_default()
}

pub fn change(e: &Element) {
    let id = e.id();
    if matches!(id.as_str(), "timer-time" | "timer-label") {
        return input(e);
    }
    DRAFT.with_borrow_mut(|draft| {
        let Some(timer) = draft else { return };
        if let Some(kind) = e.get_attribute("data-preset") {
            update_preset(timer, &kind);
        } else if let Some(day) = e.get_attribute("data-day").and_then(|v| v.parse().ok())
            && let Some(field) = e.dyn_ref::<HtmlInputElement>()
        {
            let narrow = window()
                .match_media("(max-width: 899.95px)")
                .ok()
                .flatten()
                .is_some_and(|media| media.matches());
            timer.weekday(day, field.checked(), narrow);
            field.set_checked(timer.dow.contains(&day));
        } else {
            match id.as_str() {
                "timer-enabled" => timer.enabled = crate::web::checked(&id),
                "timer-action" => timer.action = Action::new(&select(&id)),
                "timer-order" => {
                    timer.action.params["custom_order"] = json!(crate::web::checked(&id))
                }
                "timer-iterations" => {
                    if let Ok(count) = select(&id).parse::<u32>() {
                        timer.action.params["iterations"] = json!(count);
                    }
                }
                _ => {}
            }
        }
        disable("timer-save", !timer.action.valid());
    });
    if id == "timer-action" {
        action_controls()
    }
}

fn action_controls() {
    const UNKNOWN: &str = "<p class=error>The currently configured action does not exist. Please select a different action.</p>";
    DRAFT.with_borrow(|draft| {
        let Some(timer) = draft else { return };
        disable("timer-save", !timer.action.valid());
        let html = match timer.action.kind.as_str() {
            "full_cleanup" => String::new(),
            "segment_cleanup" => format!("<div id=timer-segments>{LOADING}</div>"),
            _ => UNKNOWN.to_owned(),
        };
        set_html("timer-params", &html);
    });
    refresh_segments();
}

pub fn refresh_segments() {
    let Some(host) = el("timer-segments") else {
        return;
    };
    spawn_local(async move {
        let path = format!("{SEGMENTS}/properties");
        let (props, segments) = join(api::get(&path), api::get(SEGMENTS)).await;
        if !host.is_connected() {
            return;
        }
        if let (Ok(props), Ok(segments)) = (props, segments)
            && let Some(items) = segments.as_array()
            && let Some(options) = iteration_options(&props)
        {
            let order = if props["customOrderSupport"] == true {
                "<label class=check><input type=checkbox id=timer-order>Use custom order</label>"
            } else {
                ""
            };
            host.set_inner_html(&format!("<label>Iterations<select id=timer-iterations>{options}</select></label>{order}<div id=timer-lists></div>"));
            DRAFT.with_borrow(|draft| {
                if let Some(timer) = draft {
                    if let Some(order) = crate::web::input("timer-order") {
                        order.set_checked(timer.action.params["custom_order"] == true)
                    }
                    lists(&timer.action, items);
                }
            });
        } else {
            host.set_inner_html("<p class=error>Error loading MapSegmentationCapability</p>");
        }
    });
}

fn iteration_options(props: &Value) -> Option<String> {
    let range = &props["iterationCount"];
    let min = range["min"].as_u64()?;
    let max = range["max"].as_u64()?;
    // Bound DOM allocation for corrupt capability responses.
    if max.checked_sub(min)? > 10_000 {
        return None;
    }
    let current = DRAFT
        .with_borrow(|draft| draft.as_ref()?.action.params["iterations"].as_u64())
        .filter(|n| *n > 0)
        .unwrap_or(1);
    let mut options = String::new();
    for i in min..=max {
        let plural = if i == 1 { "" } else { "s" };
        options.push_str(&option(
            &i.to_string(),
            &format!("{i} Iteration{plural}"),
            i == current,
        ));
    }
    Some(options)
}

fn item(id: &str, name: &str, selected: bool) -> String {
    let (command, label, symbol) = if selected {
        ("remove", "remove", "Remove")
    } else {
        ("include", "add", "Add")
    };
    let title = if name.is_empty() {
        format!("Unnamed segment: {}", esc(id))
    } else {
        esc(name)
    };
    format!(
        r#"<li><span class=grow>{title}</span><button class=round aria-label="{label}" data-action="timer-{command}" data-segment="{}">{}</button></li>"#,
        esc(id),
        icon(symbol)
    )
}
fn lists(action: &Action, items: &[Value]) {
    let ids = action.params["segment_ids"]
        .as_array()
        .map_or(&[][..], Vec::as_slice);
    let mut html = String::from("<h3>Available segments</h3><ul id=timer-available>");
    for segment in items.iter().filter(|s| !ids.contains(&s["id"])) {
        html.push_str(&item(text(&segment["id"]), text(&segment["name"]), false));
    }
    html.push_str("</ul><h3>Selected segments</h3><ul id=timer-selected>");
    for id in ids {
        let name = items
            .iter()
            .find(|s| s["id"] == *id)
            .map_or("", |s| text(&s["name"]));
        html.push_str(&item(text(id), name, true));
    }
    html.push_str("</ul>");
    set_html("timer-lists", &html);
}
pub fn segment(target: &Element, include: bool) -> Result<(), String> {
    let id = target
        .get_attribute("data-segment")
        .ok_or("Missing segment ID")?;
    let data = api::cached(SEGMENTS).ok_or("Missing segments")?;
    let items = data.as_array().ok_or("Invalid segments")?;
    DRAFT.with_borrow_mut(|draft| {
        if let Some(timer) = draft {
            timer.action.segment(&id, include);
            lists(&timer.action, items);
            disable("timer-save", !timer.action.valid());
        }
    });
    Ok(())
}

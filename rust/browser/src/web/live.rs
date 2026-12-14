//! Mount the live query set once per route and redraw only the affected elements.
use super::{api, canvas, current, dashboard, el, field, icon, settings, text, toast};
use crate::shell::{Page, Stream};
use serde_json::{Value, json};
use wasm_bindgen::JsCast;
use wasm_bindgen_futures::spawn_local;

fn streams(path: &str) -> &'static [Stream] {
    match path {
        "/" => &[Stream::Attributes, Stream::Map],
        "/valetudo/log" => &[Stream::Log],
        "/options/map_management" | "/options/map_management/spectator" => &[Stream::Map],
        path if path.starts_with("/options/map_management/") => &[Stream::Attributes, Stream::Map],
        _ => &[],
    }
}
pub fn mount(page: &Page) {
    canvas::unmount();
    api::subscribe(streams(page.path));
    dashboard::unmount();
    super::manual::unmount();
    super::video::unmount();
    super::device::unmount();
    refetch();
}
pub fn refetch() {
    for &kind in streams(current().path) {
        refetch_stream(kind);
    }
}

fn refetch_stream(kind: Stream) {
    spawn_local(async move {
        if kind == Stream::Log
            && let Some(data) = api::refreshing(kind.path())
        {
            update(kind, &data);
        }
        let data = api::get(kind.path()).await;
        if streams(current().path).contains(&kind) {
            match data {
                Ok(v) => update(kind, &v),
                Err(_) if kind == Stream::Map => canvas::status("Error loading map data"),
                Err(_) if kind == Stream::Attributes && current().path == "/" => {
                    dashboard::failed()
                }
                Err(_) if kind == Stream::Attributes && api::cached(kind.path()).is_none() => {
                    canvas::status("No robot status")
                }
                Err(_) if kind == Stream::Log => log_error("content", true),
                Err(e) => toast(&e),
            }
        }
    });
}

// MobileControls remounts ControlsBody when the sheet or theme changes.
// Recheck the same stale queries without replacing focused inputs.
pub fn sheet_changed() {
    if dashboard::mobile() {
        refetch_stream(Stream::Attributes);
        dashboard::visible();
    }
}

pub fn repaint() {
    for &kind in streams(current().path) {
        if let Some(data) = api::cached(kind.path()) {
            update(kind, &data)
        }
    }
}
pub fn update(kind: Stream, data: &Value) {
    match kind {
        Stream::Map => {
            super::disable("map-export", data.is_null());
            canvas::refresh();
            if current().path == "/options/map_management/spectator" {
                if data.is_null() {
                    super::video::unmount();
                    if let Some(viewer) = el("camera-viewer") {
                        viewer.set_inner_html("");
                        let _ = viewer.set_attribute("hidden", "");
                    }
                } else {
                    super::video::mount_viewer()
                }
            }
        }
        Stream::Log => log_view(data, None),
        Stream::Attributes => {
            dashboard::update(data);
            canvas::status_ready();
            canvas::update_controls();
        }
    }
}
pub const MAP: &str = r#"<div class="map"><canvas id="map" aria-busy="true" aria-label="Robot map"></canvas><div class="spinner" role="progressbar"></div><small role="status" id="map-error"></small><button class="outlined" id="map-retry" data-action="map-retry">Retry</button><div id="map-panel"></div></div>"#;
pub async fn action(action: &str) -> Result<(), String> {
    match action {
        "map-retry" => {
            api::invalidate(Stream::Map.path());
            refetch();
        }
        "coverage-help" => super::modal(
            "Robot Coverage Map",
            "By rendering the path with a much thicker stroke, this live map view allows you to easily spot areas that weren't reached by the robot.",
            r#"<button data-action="cancel" autofocus>OK</button>"#,
        ),
        "mobile" => {
            if let (Some(button), Some(host)) = (el("mobile"), el("page")) {
                let open = button.get_attribute("aria-expanded").as_deref() != Some("true");
                let _ = button.set_attribute("aria-expanded", if open { "true" } else { "false" });
                let _ = host.class_list().toggle_with_force("expanded", open);
                sheet_changed();
                if !open {
                    canvas::resize();
                }
            }
        }
        "refresh-status" => {
            if let Some(path) = settings::endpoint() {
                settings::update_status(path).await
            }
        }
        "refresh-log" => {
            spawn_local(load_level(true));
            if let Some(host) = el("log") {
                let result = api::refresh(Stream::Log.path()).await;
                if host.is_connected() {
                    match result {
                        Ok(data) => update(Stream::Log, &data),
                        Err(_) => log_error("content", true),
                    }
                }
            }
        }
        _ => {}
    }
    Ok(())
}

/// Preserve scroll position and text selection in older rows. A filter
/// can match the continuation of a previously invisible message, so rebuild
/// from history for filtered views and replacement snapshots.
pub(super) fn log_view(data: &Value, event: Option<&str>) {
    let Some(log) = el("log") else { return };
    log_error("content", false);
    let top = log.scroll_top();
    let at_end = top.abs() + log.client_height() >= log.scroll_height() - 1;
    let filter = super::value("log-filter");
    if !filter.is_empty() || !event.is_some_and(|line| append_line(&log, line)) {
        log.set_inner_html(&crate::admin::log_html(text(data), &filter));
    }
    log.set_scroll_top(if at_end { log.scroll_height() } else { top });
}

fn append_line(log: &web_sys::Element, line: &str) -> bool {
    let Some(content) = log
        .last_element_child()
        .and_then(|row| row.query_selector(".content").ok().flatten())
    else {
        return false;
    };
    let last = content.text_content().unwrap_or_default();
    let trimmed = last.trim_end();
    if trimmed.is_empty() || line.contains('\n') {
        return false;
    }
    if crate::admin::starts_record(line) {
        if last != trimmed {
            content.set_text_content(Some(trimmed))
        }
        log.insert_adjacent_html("beforeend", &crate::admin::log_html(line, ""))
            .is_ok()
    } else {
        content.set_text_content(Some(&format!("{trimmed}\n{line}")));
        true
    }
}

const LEVEL: &str = "/valetudo/log/level";
fn log_error(source: &str, failed: bool) {
    if let Some(host) = el("log-error") {
        let _ = host.toggle_attribute_with_force(&format!("data-{source}"), failed);
        let error = host.has_attribute("data-content") || host.has_attribute("data-level");
        host.set_text_content(Some(if error { "Error loading log" } else { "" }));
        if let Some(log) = el("log") {
            let _ = log.toggle_attribute_with_force("hidden", error);
        }
    }
}
pub fn log_page() -> String {
    spawn_local(load_level(false));
    format!(
        r#"<div class="fields log-tools"><label>{}<input aria-label="filter" id="log-filter" placeholder="Filter…"></label>
        <label>Current Level<select id="log-level" disabled></select></label>
        <button class="round" data-action="refresh-log" aria-label="Refresh" title="Refresh">{}</button></div>
        <div id=log-error class=error role=alert></div><div id=log role=log tabindex=0></div>"#,
        icon("FilterAlt"),
        icon("Refresh")
    )
}

fn show_level(select: &web_sys::HtmlSelectElement, data: &Value) {
    let options = data["presets"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|v| format!("<option>{}</option>", field(v)))
        .collect::<String>();
    select.set_inner_html(&options);
    select.set_value(data["current"].as_str().unwrap_or("info"));
    select.set_disabled(false);
}

async fn load_level(force: bool) {
    let Some(select) =
        el("log-level").and_then(|e| e.dyn_into::<web_sys::HtmlSelectElement>().ok())
    else {
        return;
    };
    let data = if force {
        api::refresh(LEVEL).await
    } else {
        api::get(LEVEL).await
    };
    if select.is_connected() {
        log_error("level", data.is_err());
        if let Ok(data) = data {
            show_level(&select, &data)
        }
    }
}

pub async fn set_level() {
    let Some(select) =
        el("log-level").and_then(|e| e.dyn_into::<web_sys::HtmlSelectElement>().ok())
    else {
        return;
    };
    let previous = api::cached(LEVEL);
    select.set_disabled(true);
    let result = async {
        api::put(LEVEL, json!({"level":select.value()})).await?;
        api::readback(LEVEL).await
    }
    .await;
    if let Err(e) = &result {
        toast(&format!(
            "An error occurred while updating Log level settings: {e}"
        ))
    }
    if select.is_connected() {
        if let Some(data) = result.ok().or(previous) {
            show_level(&select, &data)
        } else {
            log_error("level", true)
        }
    }
}

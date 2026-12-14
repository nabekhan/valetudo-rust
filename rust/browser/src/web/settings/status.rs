//! Status refreshes replace only the live region, leaving the form intact.
use crate::{
    connectivity,
    web::{api, disable, el, esc, field, icon, setup, text},
};
use serde_json::Value;
use web_sys::Element;
pub(super) fn path(config: &str) -> &'static str {
    match config {
        api::MQTT => "/mqtt/status",
        api::NTP => "/ntpclient/status",
        _ => api::WIFI,
    }
}
pub async fn refresh_stale(config: &str) {
    if let Some(host) = el("connection") {
        let result = api::get(path(config)).await;
        if host.is_connected() {
            draw(&host, config, &result)
        }
    }
}
pub async fn update_status(path: &str) {
    let Some(host) = el("connection") else { return };
    let button = el("refresh-status");
    disable("refresh-status", true);
    let data = api::refresh(self::path(path)).await;
    if let Some(button) = button {
        let _ = button.remove_attribute("disabled");
    }
    if host.is_connected() {
        draw(&host, path, &data)
    }
}
pub(super) fn draw(host: &Element, path: &str, data: &api::Reply) {
    let Ok(data) = data else {
        host.set_inner_html(match path {
            api::NTP => "<p class=error>Error loading NTPClient state</p>",
            api::WIFI => "<p class=error>Error loading Wi-Fi status</p>",
            _ => "<p class=error>Error loading MQTT status</p>",
        });
        return;
    };
    if path == api::WIFI {
        setup::observe_wifi(data)
    }
    let state = &data["state"];
    let details = &data["details"];
    let mut notes = Vec::new();
    let (symbol, label) = match text(state) {
        "disconnected" => ("LinkOff", "Disconnected"),
        "ready" => ("Link", "Connected"),
        "init" => ("Sync", "Connecting/Reconfiguring"),
        "lost" | "alert" => ("Warning", "Connection error"),
        "not_connected" => ("SignalWifiOff", "Not connected"),
        "connected" => {
            if let Some(signal) = details["signal"].as_f64() {
                notes.push(format!("{signal} dBm"))
            }
            if let Some(ips) = details["ips"].as_array() {
                notes.extend(ips.iter().map(field))
            }
            (
                connectivity::signal_icon(Some(
                    details["signal"].as_f64().unwrap_or(-55.).floor() as i64
                )),
                details["ssid"].as_str().unwrap_or("Unknown SSID"),
            )
        }
        _ => match text(&state["__class"]) {
            "ValetudoNTPClientDisabledState" => ("SyncDisabled", "Time sync disabled"),
            "ValetudoNTPClientEnabledState" => ("Sync", "Time sync enabled"),
            "ValetudoNTPClientSyncedState" => {
                if let Some(offset) = state["offset"].as_f64() {
                    notes.push(format!("Offset: {offset} ms"))
                }
                ("SyncLock", "Time sync successful")
            }
            "ValetudoNTPClientErrorState" => {
                notes.push(format!(
                    "<span class=error>{}</span>",
                    field(&state["message"])
                ));
                ("SyncProblem", text(&state["type"]))
            }
            _ => ("Wifi", "Unknown"),
        },
    };
    if path == api::NTP {
        notes.push(format!("Current robot time: {}", field(&data["robotTime"])))
    }
    let label = if symbol == "SyncProblem" {
        format!("<span class=error>Error: {}</span>", esc(label))
    } else {
        esc(label)
    };
    let mut html = format!(
        "<div class=connection-state>{}<div>{label}</div><small>{}</small></div>",
        icon(symbol),
        notes.join("<br>")
    );
    if path == api::MQTT && data["stats"].is_object() {
        let stats = &data["stats"];
        let messages = &stats["messages"];
        let connection = &stats["connection"];
        let count = |value: &Value| value.as_u64().unwrap_or_default().to_string();
        let bytes = |v: &Value| connectivity::traffic(v.as_u64().unwrap_or_default());
        html.push_str("<div class=metrics>");
        for (title, entries) in [
            (
                "Message Statistics",
                [
                    ("Messages Sent", count(&messages["count"]["sent"])),
                    ("Bytes Sent", bytes(&messages["bytes"]["sent"])),
                    ("Messages Received", count(&messages["count"]["received"])),
                    ("Bytes Received", bytes(&messages["bytes"]["received"])),
                ],
            ),
            (
                "Connection Statistics",
                [
                    ("Connects", count(&connection["connects"])),
                    ("Disconnects", count(&connection["disconnects"])),
                    ("Reconnects", count(&connection["reconnects"])),
                    ("Errors", count(&connection["errors"])),
                ],
            ),
        ] {
            html.push_str(&format!("<section><h2>{title}</h2><hr>"));
            for (label, value) in entries {
                html.push_str(&format!("<div><small>{label}</small>{value}</div>"));
            }
            html.push_str("</section>");
        }
        html.push_str("</div>");
    }
    host.set_inner_html(&html);
}

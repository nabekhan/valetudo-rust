//! RouterChoice, provisioning and first-map onboarding.
use super::{
    GATE, HIDDEN, api, checked, close, confirm, disable, el, esc, field, icon, input, main_app,
    row, set_html, show, supported, text, toast, value,
};
use crate::{
    connectivity::signal_icon,
    shell::{Stream, networks, wifi_body},
};
use serde_json::json;
use std::cell::Cell;
use wasm_bindgen_futures::spawn_local;
use web_sys::Element;

thread_local! {static LIMIT:Cell<usize>=const{Cell::new(5)};}

pub fn provision() {
    LIMIT.set(5);
    set_html(
        "root",
        &format!(
            r#"<article class="paper provision" id="provision">
        <img src="valetudo_logo_with_name.svg" alt="Valetudo">
        <p>Please join the robot to your Wi-Fi network to start using Valetudo</p>
        <hr><div class="facts" id="facts"><div class=spinner></div></div><hr>
        <div id="networks"></div>{}</article><dialog id="modal"></dialog>"#,
            wifi_form("Apply")
        ),
    );
    spawn_local(async {
        let (robot, version) = futures_util::join!(api::get("/robot"), api::get(api::VERSION));
        if let (Ok(robot), Ok(version)) = (robot, version) {
            let html = [
                ("Valetudo", &version["release"]),
                ("Manufacturer", &robot["manufacturer"]),
                ("Model", &robot["modelName"]),
            ]
            .iter()
            .map(|(k, v)| format!("<div><small>{k}</small>{}</div>", field(v)))
            .collect::<String>();
            set_html("facts", &html);
        } else {
            set_html("facts", "<span class=error>No robot information</span>")
        }
    });
    if supported("WifiScan") {
        spawn_local(scan())
    }
    spawn_local(refresh_gate());
}
async fn refresh_gate() {
    if let Ok(status) = api::refresh(api::WIFI).await {
        observe_wifi(&status)
    }
}
pub fn observe_wifi(status: &serde_json::Value) {
    if !api::cached(api::INFO).is_some_and(|v| v["embedded"] == true) {
        return;
    }
    let needed = GATE.with_borrow_mut(|g| g.provision(text(&status["state"])));
    if !needed && el("provision").is_some() {
        main_app()
    } else if needed && el("content").is_some() {
        api::subscribe(&[]);
        provision()
    }
}
pub fn password(label: &str) -> String {
    format!(
        r#"<label>{label}<span class="password"><input type=password id=password autocomplete=new-password><button class="round" data-action="visibility" aria-label="toggle password visibility">{}</button></span></label>"#,
        icon("Visibility")
    )
}
pub fn wifi_form(button: &str) -> String {
    format!(
        r#"<div class="wifi-form"><label>SSID/Wi-Fi name<input id="ssid" autocomplete="off"></label>{}<footer><button disabled id="apply" class=outlined data-action="apply">{button}</button></footer></div>"#,
        password("PSK/Password")
    )
}
async fn scan() {
    render_scan(true);
    if let Err(e) = api::refresh(api::SCAN).await {
        toast(&e)
    }
    render_scan(false);
}
fn render_scan(scanning: bool) {
    let mut html = String::new();
    if let Some(data) = api::cached(api::SCAN) {
        let rows = networks(&data);
        let limit = LIMIT.get();
        for (index, (ssid, signal)) in rows.iter().take(limit).enumerate() {
            let strength = signal_icon(*signal);
            let dbm = signal.map_or_else(|| "unknown".into(), |v| v.to_string());
            let name = esc(ssid);
            html.push_str(&format!(r#"<button class="row" data-action="select-network" data-index="{index}">{}<span>{name}<small>{dbm} dBm</small></span></button>"#,icon(strength)));
        }
        if rows.is_empty() {
            html.push_str(
                "<small>No Wi-Fi networks found or background network scan still active</small>",
            )
        }
        if rows.len() > limit {
            html.push_str("<button class=row data-action=more>See more results</button>")
        }
    }
    html.push_str(&format!(
        "<button class=row data-action=scan {}>{}{}</button><hr>",
        if scanning { "disabled" } else { "" },
        icon("Refresh"),
        if scanning {
            "Scanning..."
        } else {
            "Press to scan for Wi-Fi networks"
        }
    ));
    set_html("networks", &html);
}
pub fn validate_wifi() {
    disable(
        "apply",
        value("ssid").is_empty()
            || value("password").is_empty()
            || el("apply").is_some_and(|button| button.has_attribute("aria-busy")),
    )
}

pub fn map_controls(welcome: bool) -> String {
    let mut html = String::new();
    if supported("PersistentMapControl") {
        let id = if welcome {
            "persistent"
        } else {
            "map-persistent"
        };
        html.push_str(&row(
            "Save",
            "Persistent maps",
            "Store a persistent map",
            &format!(
                "<input type=checkbox role=switch aria-label='Persistent maps' id={id} disabled>"
            ),
        ));
        spawn_local(async {
            match api::get(api::PERSIST).await {
                Ok(data) => {
                    for i in [input("persistent"), input("map-persistent")]
                        .into_iter()
                        .flatten()
                    {
                        i.set_checked(data["enabled"] == true);
                        i.set_disabled(false);
                    }
                }
                Err(e) => toast(&e),
            }
        });
    }
    if supported("MappingPass") {
        html.push_str(&row(
            "Layers",
            "Mapping Pass",
            "Create a new map",
            "<button class=outlined data-action=mapping>Go</button>",
        ));
    } else if welcome && supported("BasicControl") {
        html.push_str(&row(
            "Layers",
            "Full Cleanup",
            "Create a new map",
            "<button class=outlined data-action=cleanup>Go</button>",
        ));
    }
    if !welcome && supported("MapReset") {
        html.push_str(&row(
            "LayersClear",
            "Map Reset",
            "Delete the current map",
            "<button class='outlined error' data-action=reset>Go</button>",
        ));
    }
    html
}
pub fn welcome() {
    set_html(
        "welcome",
        &format!(
            r#"<h2>Welcome to Valetudo</h2>
    <section>
    <p>It looks like it might be the first time that you're using Valetudo on this robot.</p>
    <p>The first step is usually to let the robot create a new map of your home. Depending on your firmware, the map will allow you to clean specific rooms, add virtual walls and more.</p>
    <p>There are some variations in the map creation process based on the model of robot. For example, some robots might require you to enable map persistence first, whereas others might offer a dedicated Mapping Pass.</p>
    For the initial mapping, please ensure that:
    <ul><li>the robot is docked</li><li>all relevant doors are open</li><li>there are no loose cables lying around</li><li>all areas you don't want it to go are blocked off</li></ul>
    With that done, here's what you'll need to let your robot create a new map:
    {}
    <p>While watching your robot zip around, you might want to <a href="https://github.com/sponsors/Hypfer" target="_blank" rel="noopener">consider donating</a>. If you'd rather decide later, the donation link can also be found hiding unobtrusively at the bottom of the sidebar menu.</p>
    Now, please enjoy your cloud-free robot :)
    </section><footer><button data-action="hide">Hide</button><button data-action="dismiss">Do not show again</button></footer><div class=alerts role=status></div>"#,
            map_controls(true)
        ),
    );
    show("welcome");
}
pub fn toggle_persistence(id: &str) {
    if checked(id) {
        spawn_local(async {
            if let Err(e) = persist(true).await {
                toast(&e)
            }
        });
    } else {
        if let Some(i) = input(id) {
            i.set_checked(true)
        }
        confirm(
            "Disable persistent maps?",
            "Do you really want to disable persistent maps?<br>This will delete the currently stored map.",
            "disable-persistent",
        );
    }
}
async fn persist(enable: bool) -> Result<(), String> {
    disable("persistent", true);
    disable("map-persistent", true);
    let result = api::save(
        api::PERSIST,
        json!({"action":if enable{"enable"}else{"disable"}}),
    )
    .await;
    for i in [input("persistent"), input("map-persistent")]
        .into_iter()
        .flatten()
    {
        i.set_checked(result.as_ref().map_or(!enable, |v| v["enabled"] == true));
        i.set_disabled(false);
    }
    result.map(|_| ())
}
fn lock_success() {
    if let Some(modal) = el("modal") {
        let _ = modal.set_attribute("data-wifi-success", "");
    }
}
pub async fn action(action: &str, target: &Element) -> Result<(), String> {
    match action {
        "scan" => scan().await,
        "more" => {
            LIMIT.set(LIMIT.get() + 5);
            render_scan(false)
        }
        "select-network" => {
            if let Some(i) = input("ssid")
                && let Some(data) = api::cached(api::SCAN)
                && let Some(index) = target
                    .get_attribute("data-index")
                    .and_then(|s| s.parse::<usize>().ok())
                && let Some((name, _)) = networks(&data).get(index)
            {
                i.set_value(name);
                validate_wifi()
            }
        }
        "apply" if el("provision").is_none() => {
            validate_wifi();
            confirm(
                "Apply new Wi-Fi configuration?",
                "Are you sure you want to apply the new Wifi settings?<br><br><strong>Hint:</strong><br>You can always revert back to the integrated Wifi Hotspot. Check the documentation supplied with your robot for instructions on how to do so.",
                "wifi-confirm",
            )
        }
        "apply" | "wifi-confirm" => {
            let (ssid, password) = (value("ssid"), value("password"));
            if ssid.is_empty() || password.is_empty() {
                return Err("SSID and password required".into());
            }
            close("modal");
            let apply = el("apply").ok_or("Wi-Fi settings closed")?;
            let _ = apply.set_attribute("aria-busy", "true");
            disable("apply", true);
            let saved = api::put(api::WIFI, wifi_body(&ssid, &password)).await;
            let _ = apply.remove_attribute("aria-busy");
            if !apply.is_connected() {
                return Ok(());
            }
            validate_wifi();
            saved.map_err(|e| {
                format!(
                    "An error occurred while sending command to WifiConfigurationCapability:\n{e}"
                )
            })?;
            if let Some(p) = input("password") {
                p.set_value("")
            }
            validate_wifi();
            if action == "wifi-confirm" {
                super::modal(
                    "New Wifi configuration is applying",
                    "After pressing OK the page will refresh. However, you will most likely need to change the URL since the robot will connect to a new Wifi.",
                    "<button data-action=reload autofocus>OK</button>",
                );
                lock_success();
                spawn_local(super::settings::update_status(api::WIFI));
                return Ok(());
            }
            set_html(
                "modal",
                "<h2>Wi-Fi configuration is applying</h2><section>If you've entered your Wi-Fi credentials correctly, the robot should now join your network.<br>You can now close this page.</section>",
            );
            show("modal");
            lock_success();
            spawn_local(refresh_gate());
        }
        "hide" => {
            HIDDEN.set(true);
            close("welcome")
        }
        "dismiss" => {
            api::put("/valetudo/action", json!({"action":"dismissWelcomeDialog"})).await?;
            if api::refresh(api::INFO).await?["welcomeDialogDismissed"] == true {
                close("welcome")
            }
        }
        "mapping" => confirm(
            "Start mapping pass?",
            "Do you really want to start a mapping pass?",
            "start-mapping",
        ),
        "cleanup" => confirm(
            "Start full cleanup?",
            "The robot needs to return to the dock on its own to save the newly created map. Do not interfere with the cleanup or else it won't be saved.",
            "start-cleanup",
        ),
        "reset" => confirm(
            "Reset map?",
            "Do you really want to reset the map?",
            "reset-confirm",
        ),
        "disable-persistent" => {
            close("modal");
            persist(false).await?
        }
        "start-mapping" | "start-cleanup" | "reset-confirm" => {
            close("modal");
            let (cap, command, trigger) = match action {
                "start-mapping" => ("MappingPass", "start_mapping", "mapping"),
                "start-cleanup" => ("BasicControl", "start", "cleanup"),
                _ => ("MapReset", "reset", "reset"),
            };
            // The confirmation dialog closes before the request completes.
            // Keep its originating row disabled during the write.
            let source = super::document()
                .query_selector(&format!(
                    "#page [data-action={trigger}], #welcome[open] [data-action={trigger}]"
                ))
                .ok()
                .flatten();
            if let Some(button) = &source {
                let _ = button.set_attribute("disabled", "");
            }
            let result = api::put(
                &format!("/robot/capabilities/{cap}Capability"),
                json!({"action":command}),
            )
            .await;
            if let Some(button) = source {
                let _ = button.remove_attribute("disabled");
            }
            result?;
            if cap == "BasicControl" {
                let data = api::after_command(Stream::Attributes.path()).await?;
                super::live::update(Stream::Attributes, &data);
            }
        }
        _ => {}
    }
    Ok(())
}

//! ValetudoOptions' April 1 joke. All activation state is browser-local.
//! The only requests are for the bundled mesh and tracker music.
mod overlay;
use super::{close, disable, el, input, modal, row, set_html, set_text, value, window};
use gloo_timers::future::TimeoutFuture;
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};
use wasm_bindgen::JsCast;
use wasm_bindgen_futures::JsFuture;
use web_sys::Response;

const STORAGE: &str = "aprilfools-valetudo-activation";
const KEYS: [&str; 3] = [
    "00000-00000-00000-00000-00000",
    "FCKGW-RHQQ2-YXRKT-8TG6W-2B7Q8",
    "J3QQ4-H7H2V-2HCH4-M3HK8-6M8VW",
];
thread_local! {
    static ACTIVE:Cell<bool>=Cell::new({
        let date=js_sys::Date::new_0();
        date.get_month()==3 && date.get_date()==1
    });
    static LICENSE:Cell<bool>=Cell::new(window().local_storage().ok().flatten()
        .and_then(|s|s.get_item(STORAGE).ok().flatten()).as_deref()==Some("true"));
    static ASSETS:RefCell<Option<Rc<overlay::Assets>>>=const {RefCell::new(None)};
}
pub fn seasonal() -> bool {
    ACTIVE.get()
}
pub fn enable() {
    ACTIVE.set(true)
}
pub fn item() -> String {
    if !seasonal() {
        return String::new();
    }
    format!("<div id=activation>{}</div><br>", activation_row())
}
fn activation_row() -> String {
    let (symbol, detail, label) = if LICENSE.get() {
        (
            "VerifiedUser",
            "Activated with a digital license",
            "Details",
        )
    } else {
        ("GppBad", "Valetudo is not activated", "Activate")
    };
    let control = format!("<button class=outlined data-action=activation-open>{label}</button>");
    row(symbol, "Valetudo Activation", detail, &control)
}
fn open() {
    if LICENSE.get() {
        modal(
            "Valetudo Genuine Advantage",
            "<h3>Licensed Product</h3><p>Valetudo is activated with a digital license.</p><aside><small>LICENSE TYPE</small>Unlimited Company License<hr><small>REGISTERED TO</small>Hackerman</aside>",
            "<button data-action=cancel>Close</button><button data-action=activation-play>View Keygen again</button>",
        );
    } else {
        modal(
            "Activation Required",
            r#"<strong>Your Evaluation License for Valetudo has expired.</strong>
        <p>Continued use of this software requires a valid <strong>Valetudo</strong> subscription.</p>
        <aside><strong>&gt; Cloud Activation</strong>
        <p>Automatically fetch a license from the Valetudo Licensing Server.<br>Requires an active internet connection.</p>
        <div id=cloud-state role=status><button class=outlined data-action=activation-cloud>Activate Valetudo now</button></div></aside>
        <small>— OR —</small>
        <label>Enter License Key<input id=license-key autocomplete=off placeholder="XXXXX-XXXXX-XXXXX-XXXXX-XXXXX" aria-describedby=key-note></label>
        <small id=key-note>If you have a license key, enter it here.</small>"#,
            "<button data-action=cancel>Cancel</button><button id=activate data-action=activation-manual disabled>Activate</button>",
        );
    }
}
pub fn edit() {
    disable("activate", value("license-key").encode_utf16().count() < 5);
    if let Some(field) = input("license-key") {
        let _ = field.remove_attribute("aria-invalid");
    }
    set_text("key-note", "If you have a license key, enter it here.");
}
fn complete() {
    overlay::stop();
    close("modal");
    LICENSE.set(true);
    if let Ok(Some(storage)) = window().local_storage() {
        let _ = storage.set_item(STORAGE, "true");
    }
    if let Some(old) = el("activation") {
        old.set_inner_html(&activation_row())
    }
}
async fn fetch_asset(path: &str) -> Result<Vec<u8>, String> {
    let failure = |_| format!("Could not load {path}");
    let res = JsFuture::from(window().fetch_with_str(path))
        .await
        .map_err(failure)?
        .dyn_into::<Response>()
        .map_err(failure)?;
    if !res.ok() {
        return Err(format!("HTTP {} requesting {path}", res.status()));
    }
    let bytes = JsFuture::from(res.array_buffer().map_err(failure)?)
        .await
        .map_err(failure)?;
    Ok(js_sys::Uint8Array::new(&bytes).to_vec())
}
async fn assets() -> Result<Rc<overlay::Assets>, String> {
    if let Some(loaded) = ASSETS.with_borrow(Clone::clone) {
        return Ok(loaded);
    }
    let (mesh, music) = futures_util::join!(
        fetch_asset("./files/robot.json"),
        fetch_asset("./files/keygen.xm")
    );
    let loaded = Rc::new(overlay::Assets::parse(&mesh?, music?)?);
    ASSETS.replace(Some(loaded.clone()));
    Ok(loaded)
}
pub fn stop() {
    overlay::stop();
    ASSETS.replace(None);
}
pub async fn action(action: &str) -> Result<(), String> {
    match action {
        "activation-open" => open(),
        "activation-manual" => {
            if KEYS.contains(&value("license-key").trim().to_ascii_uppercase().as_str()) {
                complete()
            } else {
                if let Some(field) = input("license-key") {
                    let _ = field.set_attribute("aria-invalid", "true");
                }
                set_text("key-note", "Error: Invalid checksum or revoked key.");
            }
        }
        "activation-cloud" => {
            let Some(box_el) = el("cloud-state") else {
                return Ok(());
            };
            box_el.set_inner_html(
                "<progress></progress><br>Handshaking with licensing.valetudo.cloud...",
            );
            let _ = assets().await;
            TimeoutFuture::new(2500).await;
            if box_el.is_connected() {
                box_el.set_inner_html("<strong class=error>CONNECTION TIMED OUT (Error 000)</strong><p>The licensing server is unreachable.</p><button class=outlined data-action=activation-play>Activate by Phone</button>");
            }
        }
        "activation-play" => {
            let panel = super::document()
                .query_selector("#modal section")
                .ok()
                .flatten();
            let assets = assets().await?;
            if panel.is_some_and(|e| e.is_connected())
                && super::dialog("modal").is_some_and(|d| d.open())
            {
                close("modal");
                set_html("modal", "");
                overlay::start(assets, LICENSE.get())?;
            }
        }
        "activation-mute" => overlay::mute(),
        "activation-exit" => complete(),
        _ => {}
    }
    Ok(())
}

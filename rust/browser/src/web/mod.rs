//! WebAssembly host. The document owns one shell for its entire lifetime.
mod activation;
mod admin;
mod api;
mod canvas;
mod chat;
mod dashboard;
mod device;
mod download;
mod live;
mod manual;
mod maps;
mod notices;
mod pages;
mod settings;
mod setup;
mod timers;
mod video;

use crate::markup::{esc, icon};
use crate::shell::{Capabilities, PAGES, Page, WifiGate, resolve, route};
use gloo_events::EventListener;
use gloo_timers::{
    callback::{Interval, Timeout},
    future::TimeoutFuture,
};
use serde_json::Value;
use std::cell::{Cell, RefCell};
use wasm_bindgen::{JsCast, prelude::wasm_bindgen};
use wasm_bindgen_futures::{JsFuture, spawn_local};
use web_sys::{Document, Element, HtmlDialogElement, HtmlInputElement, Window};

thread_local! {
    static CAPS:RefCell<Capabilities>=RefCell::default();
    static GATE:RefCell<WifiGate>=RefCell::default();
    static DARK:Cell<bool>=const{Cell::new(false)};
    static PAGE:Cell<&'static Page>=const{Cell::new(&PAGES[0])};
    static HIDDEN:Cell<bool>=const{Cell::new(false)};
}
fn window() -> Window {
    web_sys::window().expect("Valetudo runs in a browser window")
}
fn document() -> Document {
    window().document().expect("browser document")
}
fn el(id: &str) -> Option<Element> {
    document().get_element_by_id(id)
}
fn input(id: &str) -> Option<HtmlInputElement> {
    el(id)?.dyn_into().ok()
}
fn value(id: &str) -> String {
    input(id).map(|e| e.value()).unwrap_or_default()
}
fn checked(id: &str) -> bool {
    input(id).is_some_and(|e| e.checked())
}
fn set_html(id: &str, html: &str) {
    if let Some(e) = el(id) {
        e.set_inner_html(html)
    }
}
fn set_text(id: &str, text: &str) {
    if let Some(e) = el(id) {
        e.set_text_content(Some(text))
    }
}
fn disable(id: &str, disabled: bool) {
    if let Some(e) = el(id) {
        let _ = e.toggle_attribute_with_force("disabled", disabled);
    }
}
fn text(v: &Value) -> &str {
    v.as_str().unwrap_or_default()
}
fn field(v: &Value) -> String {
    esc(text(v))
}
fn supported(name: &str) -> bool {
    CAPS.with_borrow(|c| c.contains(&format!("{name}Capability")))
}
fn camera() -> Option<bool> {
    api::cached(api::CAMERA)?.get("enabled")?.as_bool()
}
fn visible(page: &Page) -> bool {
    CAPS.with_borrow(|caps| page.visible(caps, camera()))
}
fn current() -> &'static Page {
    PAGE.get()
}
fn is_dark() -> bool {
    DARK.get()
}
fn palette(dark: bool) {
    DARK.set(dark);
    if let Some(doc) = document().document_element() {
        let _ = doc.set_attribute("data-theme", if dark { "dark" } else { "light" });
    }
}
fn toast(message: &str) {
    toast_for(message, 5000, None);
}
fn toast_for(message: &str, milliseconds: u32, id: Option<&str>) {
    let Some(host) = document()
        .query_selector("dialog[open] .alerts")
        .ok()
        .flatten()
        .or_else(|| el("snacks"))
    else {
        return;
    };
    if host.child_element_count() >= 3
        && let Some(first) = host.first_element_child()
    {
        first.remove()
    }
    if let Ok(item) = document().create_element("div") {
        if let Some(id) = id {
            item.set_id(id);
        }
        item.set_text_content(Some(message));
        let _ = host.append_child(&item);
        Timeout::new(milliseconds, move || item.remove()).forget();
    }
}
fn dialog(id: &str) -> Option<HtmlDialogElement> {
    el(id)?.dyn_into().ok()
}
fn show(id: &str) {
    if let Some(d) = dialog(id) {
        let _ = d.show_modal();
    }
}
fn close(id: &str) {
    if let Some(d) = dialog(id) {
        let _ = d.remove_attribute("data-wifi-success");
        d.close();
    }
}
fn modal(title: &str, body: &str, buttons: &str) {
    set_html(
        "modal",
        &format!(
            "<h2>{title}</h2><section>{body}</section><footer>{buttons}</footer><div class=alerts role=status></div>"
        ),
    );
    show("modal");
}
fn confirm(title: &str, body: &str, action: &str) {
    modal(
        title,
        body,
        &format!(
            r#"<button data-action="{action}" autofocus>Yes</button><button data-action="cancel">No</button>"#
        ),
    );
}
fn row(icon_name: &str, title: &str, subtitle: &str, control: &str) -> String {
    format!(
        r#"<div class="row"><span class="avatar">{}</span><div class="grow">{title}<small>{subtitle}</small></div>{control}</div>"#,
        icon(icon_name)
    )
}
fn link(page: &Page, subtitle: &str) -> String {
    format!(
        r##"<a class="row" href="#{}"><span class="avatar">{}</span><div class="grow">{}<small>{subtitle}</small></div>{}</a>"##,
        page.path,
        icon(page.icon),
        if page.path == "/options/map_management/annotations" {
            "Map Annotation Management"
        } else {
            page.title
        },
        icon("ArrowForwardIos")
    )
}
fn heading(title: &str, subtitle: &str) -> String {
    format!("<div class=heading>{title}<small>{subtitle}</small></div>")
}
fn drawer() {
    let mut html = String::new();
    let mut group = "";
    for page in PAGES.iter().filter(|p| p.parent().is_none() && visible(p)) {
        if group != page.group {
            group = page.group;
            if group != "Home" {
                html.push_str(&format!("<h3>{group}</h3>"))
            }
        }
        let label = page.title.strip_suffix(" Options").unwrap_or(page.title);
        let active = if page.path == current().path {
            "aria-current=page"
        } else {
            ""
        };
        html.push_str(&format!(
            r##"<a data-action="navigate" href="#{}" {active}>{}{label}</a>"##,
            page.path,
            icon(page.icon)
        ));
    }
    html.push_str(&format!(r#"<hr><label>{}Dark mode<input id="dark" type="checkbox" role="switch" {}></label><h3>Links</h3>"#,icon("DarkMode"),if is_dark(){"checked"}else{""}));
    for (image, title, url) in [
        ("SwaggerUI", "Swagger UI", "./swagger/"),
        ("MenuBook", "Docs", "https://valetudo.cloud"),
        (
            "GitHub",
            "Hypfer/Valetudo",
            "https://github.com/Hypfer/Valetudo",
        ),
        (
            "ValetudoHeartMonochrome",
            "Donate",
            "https://github.com/sponsors/Hypfer",
        ),
    ] {
        html.push_str(&format!(
            r#"<a target="_blank" rel="noopener" href="{url}">{}{title}</a>"#,
            icon(image)
        ));
        if title == "Swagger UI" {
            html.push_str("<hr>")
        }
    }
    set_html("nav", &html);
}

fn navigate() {
    if el("content").is_none() {
        return;
    }
    activation::stop();
    chat::stop();
    timers::cancel();
    close("drawer");
    close("events");
    close("modal");
    set_html("modal", "");
    let hash = window().location().hash().unwrap_or_default();
    let page = CAPS.with_borrow(|c| resolve(&hash, c, camera()));
    if !hash.is_empty()
        && hash
            .trim_start_matches('#')
            .split(['?', '#'])
            .next()
            .unwrap_or_default()
            .trim_end_matches('/')
            != page.path.trim_end_matches('/')
    {
        let _ = window().location().replace(&format!("#{}", page.path));
        return;
    }
    api::leave_page();
    PAGE.set(page);
    document().set_title(&page.document_title());
    let left = if let Some(parent) = page.parent() {
        format!(
            r##"<a class="round" aria-label="back" href="#{parent}">{}</a>"##,
            icon("ArrowBack")
        )
    } else {
        format!(
            r#"<button class="round" title="Menu" aria-label="menu" data-action="menu">{}</button>"#,
            icon("Menu")
        )
    };
    set_html(
        "bar",
        &format!(
            r#"{left}<h1>{}</h1><button class="round" aria-label="Events" title="Events and Notifications" data-action="events">{}<span id="badge"></span></button>"#,
            page.title,
            icon("Notifications")
        ),
    );
    notices::badge();
    drawer();
    set_html(
        "content",
        "<article id=page class=paper><div class=spinner role=progressbar></div></article>",
    );
    if let Some(content) = el("content") {
        content.set_scroll_top(0);
    }
    if let Some(host) = el("page") {
        live::mount(page);
        spawn_local(async move {
            if !host.is_connected() {
                return;
            }
            if let Err(message) = pages::render(page, &host).await
                && host.is_connected()
            {
                host.set_inner_html(&format!(
                    "<p class=error>{}</p><button data-action=retry>Retry</button>",
                    esc(&message)
                ));
            }
        });
    }
}

fn main_app() {
    if el("content").is_some() {
        return;
    }
    set_html(
        "root",
        r#"<header id="bar"></header><main id="content"></main>
        <dialog id="drawer" aria-label="Menu"><nav id="nav"></nav></dialog>
        <dialog id="events" aria-label="Events"></dialog>
        <dialog id="welcome" aria-label="Welcome to Valetudo"></dialog>
        <dialog id="modal"></dialog>"#,
    );
    navigate();
    spawn_local(notices::refresh(false));
    if supported("Duststreaming") {
        spawn_local(async {
            if api::get(api::CAMERA).await.is_ok() {
                drawer();
                if current().path == "/options/map_management"
                    || (matches!(
                        current().path,
                        "/robot/camera" | "/options/map_management/spectator"
                    ) && camera() == Some(false))
                {
                    navigate()
                }
            }
        });
    }
    if !HIDDEN.get() && api::cached(api::INFO).is_some_and(|v| v["welcomeDialogDismissed"] != true)
    {
        setup::welcome()
    }
}
async fn bootstrap() -> Result<(), String> {
    let caps = api::get(api::CAPS).await?;
    let capabilities: Capabilities =
        serde_json::from_value((*caps).clone()).map_err(|_| "Invalid capabilities")?;
    CAPS.replace(capabilities);
    let info = api::get(api::INFO).await?;
    if !info.is_object() {
        return Err("Invalid Valetudo information".into());
    }
    if supported("WifiConfiguration") && info["embedded"] == true {
        let wifi = api::get(api::WIFI).await?;
        if GATE.with_borrow_mut(|g| g.provision(text(&wifi["state"]))) {
            setup::provision();
            return Ok(());
        }
    }
    main_app();
    Ok(())
}

async fn hints() {
    let mut deck = [
        "Known to the State of California",
        "Node Graph out of Date. Rebuilding...",
        "Compiling Shaders (2,845 / 3,492)...",
        "Move your mouse as randomly as possible",
        "!ban 2y",
        "> You know, in Metal Gear Solid 2 they predicted all this",
        "Calibrating Voight-Kampff Empathy Matrix...",
        "Remember: Turn off your robot before 2038-01-19T03:14:07Z",
        "Reducing sinusoidal repleneration...",
    ];
    TimeoutFuture::new(500).await;
    loop {
        let last = deck[deck.len() - 1];
        for n in (1..deck.len()).rev() {
            deck.swap(n, (js_sys::Math::random() * (n + 1) as f64) as usize)
        }
        if deck[0] == last {
            deck.swap(0, 1)
        }
        for hint in deck {
            if el("hint").is_none() {
                return;
            }
            set_text("hint", hint);
            TimeoutFuture::new(3000).await;
        }
    }
}
async fn click(action: &str, target: &Element) -> Result<(), String> {
    match action {
        _ if action.starts_with("activation-") => activation::action(action).await?,
        _ if action.starts_with("timer-") => timers::action(action, target).await?,
        "video-size" => video::cycle(target),
        _ if action.starts_with("device-") => device::action(action, target).await?,
        "input-mode" => manual::mode(target),
        "close-konami" => {
            if let Some(item) = el("konami") {
                item.remove()
            }
        }
        "send" => chat::send().await,
        "movie-close" => chat::movie::close(),
        "peent" => chat::peent(target),
        "reload" => {
            let _ = window().location().reload();
        }
        "retry" => navigate(),
        "menu" => show("drawer"),
        "navigate" => close("drawer"),
        "events" => {
            notices::render();
            show("events");
        }
        "events-close" => close("events"),
        "events-refresh" => notices::refresh(true).await,
        "interact" => notices::interact(target).await?,
        _ if action.starts_with("admin-") => admin::action(action).await?,
        "updater-help" => modal(
            "Updater",
            include_str!("copy/updater.html"),
            "<button data-action=cancel autofocus>OK</button>",
        ),
        "cancel" => close("modal"),
        "visibility" => {
            if let Some(p) = input("password") {
                let reveal = p.type_() == "password";
                p.set_type(if reveal { "text" } else { "password" });
                target.set_inner_html(&icon(if reveal {
                    "VisibilityOff"
                } else {
                    "Visibility"
                }));
            }
        }
        "hide" | "dismiss" | "scan" | "more" | "select-network" | "apply" | "wifi-confirm"
        | "mapping" | "cleanup" | "start-mapping" | "start-cleanup" | "disable-persistent"
        | "reset" | "reset-confirm" => setup::action(action, target).await?,
        "save" | "restore" | "restore-confirm" | "edit-name" | "save-name" | "camera"
        | "camera-enable" | "camera-disable" | "instructions" => settings::action(action).await?,
        "start" | "full-cleanup" | "stop" | "pause" | "home" | "locate" | "preset-toggle"
        | "preset-mark" | "dock-command" | "components" => {
            dashboard::action(action, target).await?
        }
        "settings-backup" => settings::backup(target).await?,
        "map-export" => maps::download()?,
        "map-info" => maps::help("management"),
        "map-utilities" => maps::help("utilities"),
        _ if action.starts_with("edit-") => canvas::action(action, target).await?,
        _ => live::action(action).await?,
    }
    Ok(())
}
fn install_listeners() {
    let doc = document();
    EventListener::new(&window(), "hashchange", |_| navigate()).forget();
    EventListener::new(&doc, "visibilitychange", |_| {
        if !document().hidden() {
            live::refetch();
            admin::poll(false);
            dashboard::visible();
            device::visible();
            timers::visible();
            if let Some(path @ (api::MQTT | api::NTP)) = settings::endpoint() {
                spawn_local(settings::refresh_stale(path));
            }
            if el("bar").is_some() {
                spawn_local(notices::refresh(false))
            }
        }
    })
    .forget();
    Interval::new(5000, || {
        if el("content").is_some() && !document().hidden() {
            if let Some(path @ (api::NTP | api::MQTT)) = settings::endpoint() {
                spawn_local(settings::update_status(path));
            } else {
                admin::poll(true);
            }
        }
    })
    .forget();
    Interval::new(30000, || {
        if el("content").is_some() && !document().hidden() {
            spawn_local(notices::refresh(true))
        }
    })
    .forget();
    EventListener::new_with_options(
        &doc,
        "cancel",
        gloo_events::EventListenerOptions {
            phase: gloo_events::EventListenerPhase::Capture,
            passive: false,
        },
        |event| {
            if event
                .target()
                .and_then(|t| t.dyn_into::<Element>().ok())
                .is_some_and(|e| {
                    e.has_attribute("data-wifi-success")
                        || matches!(e.id().as_str(), "timer-editor" | "welcome")
                })
            {
                event.prevent_default()
            }
        },
    )
    .forget();
    // Match the password adornment in provisioning, Wi-Fi, MQTT and auth.
    // Keep the caret in the field when the pointer presses the eye icon.
    EventListener::new_with_options(
        &doc,
        "mousedown",
        gloo_events::EventListenerOptions::enable_prevent_default(),
        |event| {
            if event
                .target()
                .and_then(|node| node.dyn_into::<Element>().ok())
                .and_then(|element| element.closest("[data-action=visibility]").ok().flatten())
                .is_some()
            {
                event.prevent_default();
            }
        },
    )
    .forget();
    EventListener::new(&doc, "click", |event| {
        let Some(element) = event.target().and_then(|v| v.dyn_into::<Element>().ok()) else {
            return;
        };
        if element.id() == "nav" || element.matches("#nav > hr").unwrap_or(false) {
            close("drawer");
            return;
        }
        if matches!(element.id().as_str(), "drawer" | "events" | "modal")
            && !element.has_attribute("data-wifi-success")
            && let Some(mouse) = event.dyn_ref::<web_sys::MouseEvent>()
        {
            let rect = element.get_bounding_client_rect();
            let (x, y) = (mouse.client_x() as f64, mouse.client_y() as f64);
            if x < rect.left() || x > rect.right() || y < rect.top() || y > rect.bottom() {
                close(&element.id());
            }
        }
        let Ok(Some(target)) = element.closest("[data-action]") else {
            return;
        };
        let Some(action) = target.get_attribute("data-action") else {
            return;
        };
        if target.has_attribute("disabled") {
            return;
        }
        spawn_local(async move {
            if !target.is_connected() || target.has_attribute("disabled") {
                return;
            }
            // Dashboard commands own their disabled state across SSE updates.
            // Synchronous toggles must retain keyboard focus.
            let button = target.tag_name() == "BUTTON"
                && !matches!(action.as_str(), "visibility" | "mobile" | "send" | "peent")
                && target
                    .closest("#controls, .mode-buttons")
                    .ok()
                    .flatten()
                    .is_none();
            if button {
                let _ = target.set_attribute("disabled", "");
            }
            if let Err(error) = click(&action, &target).await {
                toast(&error)
            }
            let unlock = match action.as_str() {
                "save" => target.has_attribute("data-dirty"),
                "apply" => false,
                _ => button,
            };
            if unlock {
                let _ = target.remove_attribute("disabled");
            }
        });
    })
    .forget();
    EventListener::new(&window(), "keydown", |event| {
        // Keep keyboard traversal and activation available inside the dialog.
        if let Some(key) = event.dyn_ref::<web_sys::KeyboardEvent>()
            && (key.key() == "Escape"
                || (!key.ctrl_key()
                    && !key.alt_key()
                    && !key.meta_key()
                    && key.key().len() == 1
                    && key.key() != " "))
            && let Some(element) = key.target().and_then(|v| v.dyn_into::<Element>().ok())
            && element.closest("#nav").ok().flatten().is_some()
        {
            close("drawer");
        }
        if event
            .dyn_ref::<web_sys::KeyboardEvent>()
            .is_some_and(|k| k.key() == "Escape")
        {
            chat::movie::close();
            video::escape();
        }
    })
    .forget();
    EventListener::new_with_options(
        &doc,
        "keydown",
        gloo_events::EventListenerOptions::enable_prevent_default(),
        |event| {
            if let Some(k) = event.dyn_ref::<web_sys::KeyboardEvent>()
                && k.key() == "Enter"
                && !k.shift_key()
                && k.target()
                    .and_then(|t| t.dyn_into::<Element>().ok())
                    .is_some_and(|e| e.id() == "prompt")
                && let Some(button) =
                    el("send").and_then(|e| e.dyn_into::<web_sys::HtmlElement>().ok())
            {
                k.prevent_default();
                button.click();
            }
        },
    )
    .forget();
    EventListener::new(&doc, "input", |event| {
        if let Some(e) = event.target().and_then(|e| e.dyn_into::<Element>().ok()) {
            if e.closest("#timer-editor").ok().flatten().is_some() {
                timers::input(&e);
                return;
            }
            if e.closest(".device-panel").ok().flatten().is_some() {
                device::edit(&e.id());
                return;
            }
            if e.id() == "prompt" {
                chat::edit();
                return;
            }
            if e.id() == "license-key" {
                activation::edit();
                return;
            }
            if e.id() == "log-filter" {
                live::repaint()
            }
            if e.has_attribute("data-setting") {
                dashboard::slide(&e, false)
            } else {
                settings::edit(&e)
            }
        }
    })
    .forget();
    EventListener::new(&doc, "change", |event| {
        let Some(e) = event.target().and_then(|e| e.dyn_into::<Element>().ok()) else {
            return;
        };
        if e.closest("#timer-editor").ok().flatten().is_some() {
            timers::change(&e);
            return;
        }
        if e.has_attribute("data-setting") {
            dashboard::slide(&e, true);
            return;
        }
        if e.closest(".device-panel").ok().flatten().is_some() {
            device::change(&e);
            return;
        }
        match e.id().as_str() {
            "dark" => {
                palette(checked("dark"));
                if let Ok(Some(storage)) = window().local_storage() {
                    let _ = storage.set_item(
                        "palette-mode",
                        if is_dark() { r#""dark""# } else { r#""light""# },
                    );
                }
                live::repaint();
                live::sheet_changed();
            }
            id @ ("persistent" | "map-persistent") => setup::toggle_persistence(id),
            "manual-toggle" => manual::toggle(),
            "channel" => spawn_local(settings::channel()),
            "log-level" => spawn_local(live::set_level()),
            _ => {}
        }
    })
    .forget();
}
#[wasm_bindgen(start)]
pub fn start() {
    if web_sys::window().is_none() {
        canvas::worker::start();
        return;
    }
    let saved = window()
        .local_storage()
        .ok()
        .flatten()
        .and_then(|s| s.get_item("palette-mode").ok().flatten())
        .and_then(|s| serde_json::from_str::<String>(&s).ok());
    let dark = match saved.as_deref() {
        Some("dark") => true,
        Some("light") => false,
        _ => window()
            .match_media("(prefers-color-scheme: dark)")
            .ok()
            .flatten()
            .is_some_and(|q| q.matches()),
    };
    palette(dark);
    install_listeners();
    spawn_local(hints());
    spawn_local(async {
        if js_sys::Reflect::has(&document(), &"fonts".into()).unwrap_or(false) {
            let fonts = document().fonts();
            let loads = js_sys::Array::new();
            for face in [
                "400 1em 'IBM Plex Sans'",
                "300 1em 'IBM Plex Sans'",
                "500 1em 'IBM Plex Sans'",
                "700 1em 'IBM Plex Sans'",
                "200 1em 'JetBrains Mono'",
            ] {
                loads.push(&fonts.load(face));
            }
            let _ = JsFuture::from(js_sys::Promise::all(&loads)).await;
        }
        if let Err(error) = bootstrap().await {
            web_sys::console::error_1(&error.into());
            set_html(
                "root",
                r#"<section class="splash"><img src="valetudo_sad.svg" alt="Valetudo"><p>Something went wrong.</p><button data-action="reload">Reload</button></section>"#,
            );
        }
    });
}

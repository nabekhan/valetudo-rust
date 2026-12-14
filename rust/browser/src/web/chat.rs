//! Local conversation, reset and interactive messages on the assistant page.
pub(super) mod movie;
mod sound;

use super::{disable, document, el, icon, set_html, set_text};
use crate::eliza::{Bot, bird};
use gloo_timers::future::TimeoutFuture;
use js_sys::Math::random;
use std::cell::RefCell;
use wasm_bindgen::JsCast;
use wasm_bindgen_futures::spawn_local;
use web_sys::{Element, HtmlTextAreaElement};

thread_local! {
    static BOT:RefCell<Bot>=RefCell::new(Bot::new(random));
}

pub fn stop() {
    sound::stop();
    movie::close();
}
pub fn peent(target: &Element) {
    sound::play();
    let _ = target.class_list().remove_1("peent");
    let _ = target.get_bounding_client_rect();
    let _ = target.class_list().add_1("peent");
}
fn message(text: &str, class: &str) {
    let Some(host) = el("chat") else { return };
    let Ok(p) = document().create_element("p") else {
        return;
    };
    p.set_class_name(class);
    if bird(text) {
        p.set_inner_html(concat!(
            "<button class=bird aria-label=Peent data-action=peent>",
            include_str!("chat/bird.svg.inc"),
            "</button>"
        ));
    } else {
        p.set_text_content(Some(text));
    }
    let Ok(row) = document().create_element("div") else {
        return;
    };
    row.set_class_name("chat-line");
    let image = if class == "user" {
        "AccountCircle"
    } else {
        "SmartToy"
    };
    row.set_inner_html(&format!("<span class=avatar>{}</span>", icon(image)));
    let _ = row.append_child(&p);
    let _ = host.append_child(&row);
    if let Some(button) = p.first_element_child() {
        peent(&button);
    }
    host.set_scroll_top(host.scroll_height());
}

fn prompt() -> Option<HtmlTextAreaElement> {
    el("prompt")?.dyn_into().ok()
}
pub fn edit() {
    if let Some(input) = prompt() {
        let _ = input.set_attribute("rows", "1");
        let rows = (input.scroll_height() + 23) / 24;
        input.set_rows(rows.clamp(1, 4) as u32);
        let loading = el("thinking").is_some_and(|e| !e.has_attribute("hidden"));
        disable(
            "send",
            !input.disabled() && (loading || input.value().trim().is_empty()),
        );
    }
}
fn loading(active: bool) {
    if active {
        set_text(
            "thinking-label",
            if el("chat").is_some_and(|host| host.child_element_count() == 0) {
                "Initializing..."
            } else {
                "Thinking..."
            },
        );
    }
    if let Some(spinner) = el("thinking") {
        let _ = spinner.toggle_attribute_with_force("hidden", !active);
    }
    edit();
}
pub fn mount() -> String {
    spawn_local(start(800));
    format!(
        r#"<h2>{}AI Assistant</h2><section class=assistant><div id=chat aria-live=polite></div>
    <div id=thinking class=chat-line role=status><span class=avatar>{}</span><span id=thinking-label>Initializing...</span><span class=spinner role=progressbar></span></div>
    <footer><textarea rows=1 id=prompt aria-label="Message" placeholder="Tell me about your problems..."></textarea>
    <button id=send class=round disabled data-action=send></button></footer></section>"#,
        icon("SmartToy"),
        icon("SmartToy")
    )
}

fn send_button(label: &str, image: &str) {
    set_html("send", &format!("{}<span>{label}</span>", icon(image)));
}

async fn start(delay: u32) {
    let Some(input) = prompt() else { return };
    BOT.with_borrow_mut(Bot::reset);
    sound::stop();
    set_html("chat", "");
    send_button("Send", "Send");
    input.set_disabled(false);
    input.set_placeholder("Tell me about your problems...");
    input.set_value("");
    loading(true);
    TimeoutFuture::new(delay).await;
    if input.is_connected() {
        BOT.with_borrow(|bot| message(bot.initial(), "ai"));
        loading(false);
        let _ = input.focus();
    }
}
pub async fn send() {
    let Some(input) = prompt() else { return };
    if input.disabled() {
        return start(1000).await;
    }
    let question = input.value();
    let question = question.trim();
    if question.is_empty() {
        return;
    }
    input.set_value("");
    if question.eq_ignore_ascii_case("aprilfools") || question.eq_ignore_ascii_case("movienight") {
        if question.eq_ignore_ascii_case("aprilfools") {
            super::activation::enable();
        } else {
            movie::start();
        }
        edit();
        let _ = input.blur();
        return;
    }
    loading(true);
    let _ = input.focus();
    let filtered = BOT.with_borrow(|bot| bot.filter(question));
    message(&filtered, "user");
    let (reply, finished) = if bird(&filtered) {
        TimeoutFuture::new(200 + (400. * random()) as u32).await;
        ("woodcock".to_owned(), false)
    } else {
        BOT.with_borrow_mut(|bot| {
            let (answer, finished) = bot.reply(question);
            (bot.filter(&answer), finished)
        })
    };
    TimeoutFuture::new(400 + (800. * random()) as u32).await;
    if !input.is_connected() {
        return;
    }
    message(&reply, "ai");
    if finished {
        send_button("Reset", "Replay");
        input.set_disabled(true);
        input.set_placeholder("Session ended. Start a new one?");
    } else {
        let _ = input.focus();
    }
    loading(false);
}

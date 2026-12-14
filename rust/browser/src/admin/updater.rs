//! Updater state and action projection from API v2.
use crate::markup::{esc, icon};
use pulldown_cmark::{Event, Options, Parser, Tag, TagEnd, TextMergeStream, html};
use serde_json::Value;

#[derive(Clone, Copy, PartialEq)]
enum Phase {
    Idle,
    Error,
    Disabled,
    Current,
    Approval,
    Downloading,
    Apply,
    Unknown,
}

impl Phase {
    fn from_state(state: &Value) -> Self {
        match state["__class"].as_str().unwrap_or_default() {
            "ValetudoUpdaterIdleState" => Self::Idle,
            "ValetudoUpdaterErrorState" => Self::Error,
            "ValetudoUpdaterDisabledState" => Self::Disabled,
            "ValetudoUpdaterNoUpdateRequiredState" => Self::Current,
            "ValetudoUpdaterApprovalPendingState" => Self::Approval,
            "ValetudoUpdaterDownloadingState" => Self::Downloading,
            "ValetudoUpdaterApplyPendingState" => Self::Apply,
            _ => Self::Unknown,
        }
    }
    fn action(self) -> Option<(&'static str, &'static str)> {
        match self {
            Self::Idle | Self::Error | Self::Current => Some(("check", "Check for Updates")),
            Self::Approval => Some(("download", "Download Update")),
            Self::Apply => Some(("apply", "Apply Update")),
            _ => None,
        }
    }
}

pub(crate) fn command(state: &Value) -> Option<&'static str> {
    if state["busy"] == true {
        return None;
    }
    Phase::from_state(state).action().map(|(name, _)| name)
}

fn safe_url(url: &str) -> bool {
    // As in ReactMarkdown, allow relative URLs and known link schemes.
    let prefix = url.split(['/', '?', '#']).next().unwrap_or_default();
    match prefix.split_once(':') {
        None => true,
        Some((scheme, _)) => matches!(
            scheme.to_ascii_lowercase().as_str(),
            "http" | "https" | "mailto" | "irc" | "ircs" | "xmpp"
        ),
    }
}

// A single HTML block may contain both tags and ordinary text. Only
// re-emit complete, attribute-free formatting tags.
fn formatting(raw: &str) -> String {
    let mut out = String::new();
    for part in raw.split_inclusive('>') {
        if let Some(index) = part.rfind('<') {
            let tag = &part[index..];
            if matches!(
                tag,
                "<br>"
                    | "<br/>"
                    | "<br />"
                    | "<hr>"
                    | "<hr/>"
                    | "<hr />"
                    | "<details>"
                    | "</details>"
                    | "<summary>"
                    | "</summary>"
                    | "<b>"
                    | "</b>"
                    | "<strong>"
                    | "</strong>"
                    | "<em>"
                    | "</em>"
                    | "<i>"
                    | "</i>"
                    | "<kbd>"
                    | "</kbd>"
                    | "<code>"
                    | "</code>"
                    | "<sup>"
                    | "</sup>"
                    | "<sub>"
                    | "</sub>"
                    | "<p>"
                    | "</p>"
            ) {
                out.push_str(&esc(&part[..index]));
                out.push_str(tag);
                continue;
            }
        }
        out.push_str(&esc(part));
    }
    out
}

fn autolinks(text: &str) -> String {
    use std::{fmt::Write, sync::LazyLock};
    static LINKS: LazyLock<regex_lite::Regex> = LazyLock::new(|| {
        regex_lite::Regex::new(
            r"(?i)(?:https?://|www\.)[a-z0-9][^\s<>]*|[a-z0-9._+-]+@[a-z0-9-]+(?:\.[a-z0-9-]+)+",
        )
        .unwrap()
    });
    let mut out = String::new();
    let mut last = 0;
    for m in LINKS.find_iter(text) {
        if text[..m.start()].ends_with(|c: char| c.is_alphanumeric() || c == '_') {
            continue;
        }
        let mut label = m.as_str();
        let mut extra = label
            .matches(')')
            .count()
            .saturating_sub(label.matches('(').count());
        loop {
            label = label.trim_end_matches(['.', ',', ':', ';', '!', '?', '*', '_', '~']);
            if extra == 0 || !label.ends_with(')') {
                break;
            }
            extra -= 1;
            label = &label[..label.len() - 1];
        }
        let prefix = if label
            .get(..4)
            .is_some_and(|p| p.eq_ignore_ascii_case("www."))
        {
            "http://"
        } else if label.contains("://") {
            ""
        } else {
            "mailto:"
        };
        out.push_str(&esc(&text[last..m.start()]));
        let escaped = esc(label);
        write!(out, r#"<a href="{prefix}{escaped}">{escaped}</a>"#).unwrap();
        last = m.start() + label.len();
    }
    out.push_str(&esc(&text[last..]));
    out
}

fn markdown(text: &str) -> String {
    let options = Options::ENABLE_TABLES
        | Options::ENABLE_STRIKETHROUGH
        | Options::ENABLE_TASKLISTS
        | Options::ENABLE_GFM;
    let mut literal = 0usize;
    let events = TextMergeStream::new(Parser::new_ext(text, options)).map(|mut event| {
        match &mut event {
            Event::Start(Tag::Link { dest_url, .. } | Tag::Image { dest_url, .. }) => {
                literal += 1;
                if !safe_url(dest_url) {
                    *dest_url = "".into();
                }
            }
            Event::Start(Tag::CodeBlock(_)) => literal += 1,
            Event::End(TagEnd::Link | TagEnd::Image | TagEnd::CodeBlock) => literal -= 1,
            Event::Text(t) if literal == 0 => return Event::InlineHtml(autolinks(t).into()),
            Event::Html(raw) | Event::InlineHtml(raw) => {
                return Event::InlineHtml(formatting(raw).into());
            }
            _ => {}
        }
        event
    });
    let mut out = String::new();
    html::push_html(&mut out, events);
    out
}

fn changelog(version: &str, notes: &str, open: bool) -> String {
    let expanded = if open { " open" } else { "" };
    format!(
        r#"<details{expanded} class=changelog><summary>Changelog for Valetudo {version}</summary><div>{}</div></details>"#,
        markdown(notes)
    )
}

pub(crate) fn render(state: &Value) -> String {
    let phase = Phase::from_state(state);
    let busy = state["busy"] == true;
    let field = |key: &str| esc(state[key].as_str().unwrap_or_default());
    let version = field("version");
    let current = field("currentVersion");
    let notes = state["changelog"].as_str().unwrap_or_default();
    let (symbol, body) = if busy && phase != Phase::Downloading {
        ("HourglassTop", "The Updater is currently busy".into())
    } else {
        match phase {
            Phase::Idle => (
                "Info",
                format!(
                    "You are currently running Valetudo {current}.<br>There may be newer versions of Valetudo available."
                ),
            ),
            Phase::Error => (
                "Warning",
                format!("<span class=error>{}</span>", field("message")),
            ),
            Phase::Disabled => (
                "UpdateDisabled",
                "The Updater was disabled in the Valetudo config.".into(),
            ),
            Phase::Current => {
                let mut body = format!(
                    "<p>You are already running the latest version of Valetudo ({current})</p>"
                );
                if !notes.is_empty() {
                    body.push_str(&changelog(&current, notes, false));
                }
                ("CheckCircle", body)
            }
            Phase::Approval => ("PendingActions", changelog(&version, notes, true)),
            Phase::Downloading => {
                let value = state["metaData"]["progress"]
                    .as_f64()
                    .map(|p| format!(" value=\"{p}\""))
                    .unwrap_or_default();
                (
                    "Download",
                    format!(
                        "The Updater is currently downloading version<br><code>{version}</code><progress aria-label=\"Download progress\" max=100{value}></progress>"
                    ),
                )
            }
            Phase::Apply => (
                "RestartAlt",
                format!(
                    "Successfully downloaded {version}<p class=error>Please keep in mind that each update can require troubleshooting post-update.<br>Make sure that you've thoroughly read the changelog to be aware of possible breaking changes.</p>"
                ),
            ),
            Phase::Unknown => (
                "Warning",
                "<span class=error>Error loading Updater state</span>".into(),
            ),
        }
    };
    let mut output = format!(
        "<div class=update-description>{}<div>{body}</div></div><hr>",
        icon(symbol)
    );
    if let Some((name, label)) = phase.action() {
        let disabled = if busy { " disabled" } else { "" };
        output.push_str(&format!("<footer><button class=outlined id=update-command data-action=admin-{name}{disabled}>{label}</button></footer>"));
    }
    output
}

//! Updater state and action projection from API v2.
use crate::markup::{esc, icon};
use pulldown_cmark::{Event, Options, Parser, Tag, html};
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

fn markdown(text: &str) -> String {
    let options = Options::ENABLE_TABLES
        | Options::ENABLE_STRIKETHROUGH
        | Options::ENABLE_TASKLISTS
        | Options::ENABLE_GFM;
    let events = Parser::new_ext(text, options).map(|mut event| {
        match &mut event {
            Event::Start(Tag::Link { dest_url, .. } | Tag::Image { dest_url, .. })
                if !safe_url(dest_url) =>
            {
                *dest_url = "".into();
            }
            // Release text comes from the server. Keep simple formatting but
            // never insert arbitrary HTML attributes into the delegated UI.
            Event::Html(raw) | Event::InlineHtml(raw)
                if !matches!(
                    raw.trim(),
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
                ) =>
            {
                return Event::Text(raw.clone());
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

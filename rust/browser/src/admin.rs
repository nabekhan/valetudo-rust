//! HTML shared by the browser and offline admin view tests.
use crate::markup::esc;
use serde_json::Value;
use std::fmt::Write;
pub(crate) mod diagnostics;
#[cfg(test)]
mod tests;
pub(crate) mod updater;

struct LogLine<'a> {
    timestamp: &'a str,
    level: String,
    content: String,
}

fn parse_header(line: &str) -> Option<LogLine<'_>> {
    let (timestamp, rest) = line.strip_prefix('[')?.split_once("] [")?;
    const ISO: &[u8] = b"0000-00-00T00:00:00.000Z";
    if timestamp.len() != ISO.len()
        || !timestamp.bytes().zip(ISO).all(|(byte, &pattern)| {
            if pattern == b'0' {
                byte.is_ascii_digit()
            } else {
                byte == pattern
            }
        })
    {
        return None;
    }
    let (level, content) = rest.split_once("] ")?;
    if level.is_empty() || !level.bytes().all(|b| b.is_ascii_uppercase()) {
        return None;
    }
    Some(LogLine {
        timestamp,
        level: level.to_ascii_lowercase(),
        content: content.into(),
    })
}

pub(crate) fn starts_record(line: &str) -> bool {
    parse_header(line).is_some()
}

pub(crate) fn log_html(snapshot: &str, filter: &str) -> String {
    let filter = filter.to_lowercase();
    let mut lines: Vec<LogLine<'_>> = Vec::new();
    for line in snapshot.split('\n') {
        if let Some(entry) = parse_header(line) {
            lines.push(entry);
        } else if let Some(previous) = lines.last_mut() {
            previous.content.push('\n');
            previous.content.push_str(line);
        }
    }
    // A simulator or older server can supply plain text without any headers.
    if lines.is_empty() {
        return if filter.is_empty() {
            esc(snapshot)
        } else {
            snapshot
                .lines()
                .filter(|line| line.to_lowercase().contains(&filter))
                .map(esc)
                .collect::<Vec<_>>()
                .join("\n")
        };
    }
    let mut output = String::new();
    for line in lines {
        if !line.level.contains(&filter) && !line.content.to_lowercase().contains(&filter) {
            continue;
        }
        // parse_header accepts only ASCII letters and ISO timestamp digits/punctuation.
        write!(output,r#"<div class=logline><div class=metadata><span class=timestamp>{} </span><span class="loglevel {}">{}</span></div><span class=content>{}</span></div>"#,line.timestamp,line.level,line.level,esc(&line.content)).unwrap();
    }
    output
}

/// Project only settings the four admin editors can round-trip. Never put
/// whole configuration responses or newly introduced fields in a download.
pub(crate) fn backup(name: &Value, channel: &Value, ntp: &Value, network: &Value) -> Option<Value> {
    Some(serde_json::json!({
        "customizations":{"friendlyName":name["friendlyName"].as_str()?},
        "updater":{"updateProvider":channel["updateProvider"].as_str()?},
        "ntpClient":{
            "enabled":ntp["enabled"].as_bool()?,
            "server":ntp["server"].as_str()?,
            "port":ntp["port"].as_u64()?,
            "interval":ntp["interval"].as_u64()?,
            "timeout":ntp["timeout"].as_u64()?
        },
        "networkAdvertisement":{"enabled":network["enabled"].as_bool()?}
    }))
}

/// Log events append to a snapshot. A slow GET can already include some
/// initial events, so compare complete lines at the join, not substrings.
pub(crate) fn merge_log(snapshot: &str, events: &[String]) -> String {
    let snapshot = snapshot.trim();
    let tail = snapshot.rsplit('\n').take(events.len()).collect::<Vec<_>>();
    let overlap = (1..=tail.len())
        .rev()
        .find(|&length| {
            tail[..length]
                .iter()
                .rev()
                .copied()
                .eq(events[..length].iter().map(String::as_str))
        })
        .unwrap_or(0);
    let mut merged = snapshot.to_owned();
    for event in &events[overlap..] {
        merged.truncate(merged.trim_end().len());
        if !merged.is_empty() {
            merged.push('\n');
        }
        merged.push_str(event);
    }
    crate::shell::limit_log(&mut merged);
    merged
}

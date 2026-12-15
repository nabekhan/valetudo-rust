use crate::{
    Action, Response, capability,
    config::{Configuration, TIMER, Validation},
    status,
};
use chrono::{DateTime, Datelike, Timelike};
use serde_json::{Value, json};
use std::collections::VecDeque;
use uuid::Uuid;

#[derive(Default)]
pub(super) struct Scheduler {
    next: Option<i64>,
    next_poll: Option<i64>,
    ready: Vec<TimerJob>,
    waiting: VecDeque<(i64, Action)>,
}

/// One timer execution. The host must finish all presets successfully
/// and wait five seconds after the last one before sending the cleanup.
#[derive(Debug)]
pub struct TimerJob {
    /// Identifier from the stored timer definition, for execution diagnostics.
    pub id: String,
    pub presets: Vec<Action>,
    /// Empty room selections fail at cleanup time, after preset side effects.
    pub cleanup: Option<Action>,
}

/// A matched timer may be skipped before any preset runs. Preserve these
/// outcomes in evaluation order for the host logger.
#[derive(Debug)]
pub enum TimerRun {
    Ready(TimerJob),
    Unsupported { id: String, reason: String },
    Invalid { id: String },
}

impl TimerRun {
    #[must_use]
    pub fn id(&self) -> &str {
        match self {
            Self::Ready(job) => &job.id,
            Self::Unsupported { id, .. } | Self::Invalid { id } => id,
        }
    }

    pub(super) fn job(self) -> Result<Option<TimerJob>, u16> {
        match self {
            Self::Ready(job) => Ok(Some(job)),
            Self::Unsupported { .. } => Ok(None),
            Self::Invalid { .. } => Err(500),
        }
    }

    fn unsupported(id: String, kind: &str, definition: &Value) -> Self {
        // Only the type is diagnostic. Never include arbitrary parameter data.
        let name = match definition.get("type") {
            None => "undefined".into(),
            Some(Value::String(name)) => name.escape_debug().to_string(),
            Some(Value::Object(_)) => "[object Object]".into(),
            Some(Value::Array(_)) => "[array]".into(),
            Some(value) => value.to_string(),
        };
        Self::Unsupported {
            id,
            reason: format!("Couldn't find timer {kind} for type: {name}"),
        }
    }
}

// ValetudoTimer sorts with (a, b) => a - b. The HTTP router can pass
// numeric strings, null and booleans through. Only coerce the sort key.
fn weekday_number(day: &Value) -> Option<f64> {
    match day {
        Value::Null => Some(0.0),
        Value::Bool(value) => Some(f64::from(*value)),
        Value::String(text) => {
            let text = text
                .trim_matches(|c: char| (c.is_whitespace() && c != '\u{85}') || c == '\u{feff}');
            if text.is_empty() {
                return Some(0.0);
            }
            let radix = match text.get(..2) {
                Some("0x" | "0X") => 16,
                Some("0b" | "0B") => 2,
                Some("0o" | "0O") => 8,
                _ => {
                    return match text {
                        "Infinity" | "+Infinity" => Some(f64::INFINITY),
                        "-Infinity" => Some(f64::NEG_INFINITY),
                        _ if text
                            .bytes()
                            .any(|b| b.is_ascii_alphabetic() && !matches!(b, b'e' | b'E')) =>
                        {
                            None
                        }
                        _ => text.parse().ok(),
                    };
                }
            };
            let digits = &text[2..];
            if digits.is_empty() {
                return None;
            }
            // Retain at least two bits beyond the 53-bit significand before
            // dropping digits. A nonzero tail breaks a tie when casting once.
            let mut leading = 0_u64;
            let mut shift = 0;
            for c in digits.chars() {
                let digit = u64::from(c.to_digit(radix)?);
                if leading < 1 << 54 {
                    leading = leading * u64::from(radix) + digit;
                } else {
                    leading |= u64::from(digit != 0);
                    shift = (shift + radix.ilog2()).min(1024);
                }
            }
            Some(leading as f64 * 2_f64.powi(shift as i32))
        }
        Value::Array(items) if items.is_empty() => Some(0.0),
        Value::Array(items) if items.len() == 1 && !items[0].is_boolean() => {
            weekday_number(&items[0])
        }
        _ => day.as_f64(),
    }
}

// JavaScript tries to convert each compared value to a primitive. A JSON
// object shadowing toString cannot do that. Arrays stringify their elements,
// but ordinary objects do not visit their properties during conversion.
fn weekday_conversion_fails(value: &Value) -> bool {
    match value {
        Value::Object(map) => map.contains_key("toString"),
        Value::Array(items) => items.iter().any(weekday_conversion_fails),
        _ => false,
    }
}

fn sort_weekdays(days: &mut [Value]) {
    // A non-number compares equal to every neighbour in JS. This is not a
    // total order, so never pass that comparator to Rust's slice sort.
    // For short arrays the pinned engine extends its first ordered run by
    // binary insertion. Bound the quadratic path for oversized HTTP input.
    if days.len() < 64 && days.iter().any(|day| weekday_number(day).is_none()) {
        let less = |a: &Value, b: &Value| {
            weekday_number(a)
                .zip(weekday_number(b))
                .is_some_and(|(x, y)| x < y)
        };
        let descending = days.len() > 1 && less(&days[1], &days[0]);
        let run = 1 + days
            .windows(2)
            .take_while(|p| less(&p[1], &p[0]) == descending)
            .count();
        if descending {
            days[..run].reverse();
        }
        for i in run..days.len() {
            let mut lo = 0;
            let mut hi = i;
            while lo < hi {
                let mid = (lo + hi) / 2;
                if less(&days[i], &days[mid]) {
                    hi = mid;
                } else {
                    lo = mid + 1;
                }
            }
            days[lo..=i].rotate_right(1);
        }
    } else {
        for run in days.split_mut(|day| weekday_number(day).is_none()) {
            run.sort_by(|a, b| {
                weekday_number(a)
                    .partial_cmp(&weekday_number(b))
                    .unwrap_or(std::cmp::Ordering::Equal)
            });
        }
    }
}

fn timer_from_body(id: &str, body: &Value, validation: Validation) -> Result<Value, u16> {
    if validation == Validation::Schema && !TIMER.is_valid(body) {
        return Err(400);
    }
    let mut days = body["dow"].as_array().ok_or(400u16)?.clone();
    if !body["hour"].is_number()
        || !body["minute"].is_number()
        || !body["action"]["type"].is_string()
    {
        return Err(400);
    }
    let mut params = json!({});
    let kind = &body["action"]["type"];
    if kind == "segment_cleanup" {
        let p = &body["action"]["params"];
        if p.is_null() {
            return Err(500);
        }
        if validation == Validation::Schema && !p["segment_ids"].is_array() {
            return Err(400);
        }
        for key in ["segment_ids", "iterations", "custom_order"] {
            if let Some(value) = p.get(key) {
                params[key] = value.clone();
            }
        }
    }
    let mut presets = vec![];
    for preset in body["pre_actions"].as_array().into_iter().flatten() {
        if preset.is_null() {
            return Err(500);
        }
        if matches!(
            preset["type"].as_str(),
            Some("fan_speed_control" | "water_usage_control" | "operation_mode_control")
        ) {
            if preset["params"].is_null() {
                return Err(500);
            }
            let mut args = json!({});
            if let Some(value) = preset["params"].get("value") {
                args["value"] = value.clone();
            }
            presets.push(json!({"type":preset["type"],"params":args}));
        }
    }
    if kind != "full_cleanup" && kind != "segment_cleanup" {
        return Err(400);
    }
    if days.len() > 1 && days.iter().any(weekday_conversion_fails) {
        return Err(500);
    }
    sort_weekdays(&mut days);
    let mut result = json!({"__class":"ValetudoTimer","metaData":{},"id":id,"enabled":body["enabled"]==true,"dow":days,"hour":body["hour"],"minute":body["minute"],"action":{"type":kind,"params":params},"pre_actions":presets});
    if let Some(label) = body["label"].as_str().filter(|s| !s.is_empty()) {
        let units = label.encode_utf16().take(24).collect::<Vec<_>>();
        result["label"] = json!(String::from_utf16_lossy(&units));
    }
    Ok(result)
}

impl Scheduler {
    pub fn request(
        &mut self,
        method: &str,
        path: &[&str],
        body: &Value,
        config: &mut Configuration,
        profile: &valetudo_robot::registry::ModelProfile,
        validation: Validation,
    ) -> Option<Response> {
        let timers = &config.settings["timers"];
        let id = match (method, path) {
            ("GET", []) => return Some((200, timers.clone())),
            ("GET", ["properties"]) => {
                let supported = |pairs: &[(&'static str, &str)]| {
                    pairs
                        .iter()
                        .filter_map(|&(action, cap)| {
                            profile
                                .capability(config.settings["embedded"] == true, cap)
                                .map(|_| action)
                        })
                        .collect::<Vec<_>>()
                };
                let actions = supported(&[
                    ("full_cleanup", "BasicControlCapability"),
                    ("segment_cleanup", "MapSegmentationCapability"),
                ]);
                let presets = supported(&[
                    ("fan_speed_control", "FanSpeedControlCapability"),
                    ("water_usage_control", "WaterUsageControlCapability"),
                    ("operation_mode_control", "OperationModeControlCapability"),
                ]);
                return Some((
                    200,
                    json!({"supportedActions":actions,"supportedPreActions":presets}),
                ));
            }
            ("POST", []) => Uuid::new_v4().to_string(),
            ("GET" | "PUT" | "DELETE", [id]) | ("PUT", [id, "action"]) => {
                let Some(timer) = timers.get(*id) else {
                    return Some(status(404));
                };
                if method == "GET" {
                    return Some((200, timer.clone()));
                }
                if path.len() == 2 {
                    if body["action"] != "execute_now" {
                        return Some(status(400));
                    }
                    return Some(status(if self.execute(timer).is_some() {
                        200
                    } else {
                        500
                    }));
                }
                (*id).to_owned()
            }
            _ => return None,
        };
        let mut updated = config.settings.clone();
        let map = updated["timers"].as_object_mut()?;
        if method == "DELETE" {
            map.shift_remove(&id);
        } else {
            let timer = match timer_from_body(&id, body, validation) {
                Ok(timer) => timer,
                Err(code) => return Some(status(code)),
            };
            map.insert(id, timer);
        }
        Some(config.commit(updated, validation))
    }

    fn execute(&mut self, timer: &Value) -> Option<()> {
        let Some(job) = Self::plan(timer).job().ok()? else {
            return Some(());
        };
        let valid =
            job.cleanup.is_some() && job.presets.iter().all(|(_, body)| body["name"].is_string());
        self.ready.push(job);
        valid.then_some(())
    }

    // Unknown types are skipped without executing any presets. Missing
    // definitions instead fail while the JS scheduler constructs the job.
    pub fn plan(timer: &Value) -> TimerRun {
        let id = timer["id"].as_str().unwrap_or("undefined").to_owned();
        if timer["action"].is_null() {
            return TimerRun::Invalid { id };
        }
        let action = match timer["action"]["type"].as_str().unwrap_or_default() {
            "full_cleanup" => Some(capability(
                "BasicControlCapability",
                json!({"action":"start"}),
            )),
            "segment_cleanup" => {
                let params = &timer["action"]["params"];
                let ids = params["segment_ids"]
                    .as_array()
                    .filter(|ids| !ids.is_empty());
                // JS numbers have no separate integral representation. Drivers
                // read iteration counts as integers, including JSON like 2.0.
                let iterations = match params["iterations"].as_f64() {
                    Some(n) if n.fract() == 0.0 && n.abs() <= f64::from(i32::MAX) => {
                        json!(n as i32)
                    }
                    _ if params["iterations"].is_null() => json!(1),
                    _ => params["iterations"].clone(),
                };
                ids.map(|ids| capability(
                    "MapSegmentationCapability",
                    json!({"action":"start_segment_action","segment_ids":ids,"iterations":iterations,"customOrder":params["custom_order"]==true}),
                ))
            }
            _ => return TimerRun::unsupported(id, "action", &timer["action"]),
        };
        let mut presets = Vec::new();
        if let Some(list) = timer["pre_actions"].as_array() {
            for pre in list {
                if pre.is_null() {
                    return TimerRun::Invalid { id };
                }
                let path = match pre["type"].as_str().unwrap_or_default() {
                    "fan_speed_control" => "FanSpeedControlCapability/preset",
                    "water_usage_control" => "WaterUsageControlCapability/preset",
                    "operation_mode_control" => "OperationModeControlCapability/preset",
                    _ => return TimerRun::unsupported(id, "pre_action", pre),
                };
                // JS constructs every preset before execution, but checks a
                // missing value only when that individual preset runs.
                if pre["params"].is_null() {
                    return TimerRun::Invalid { id };
                }
                presets.push(capability(path, json!({"name":pre["params"]["value"]})));
            }
        }
        TimerRun::Ready(TimerJob {
            id,
            presets,
            cleanup: action,
        })
    }

    // The JS interval samples wall time only once a minute. The cursor may land
    // between the last sample and this one when the interval drifts.
    pub fn evaluate(&mut self, now_ms: i64, timers: &Value) -> Vec<TimerRun> {
        let mut runs: Vec<_> = self.ready.drain(..).map(TimerRun::Ready).collect();
        const MINUTE: i64 = 60_000;
        let mut cursor = self
            .next
            .filter(|&next| next <= now_ms && next >= now_ms.saturating_sub(60 * MINUTE))
            .unwrap_or_else(|| now_ms.saturating_sub(MINUTE));
        // Object.values enumerates array-index keys first, followed by the
        // remaining keys in insertion order. Modern UUIDs stay in that order.
        let mut entries: Vec<_> = timers.as_object().into_iter().flatten().collect();
        entries.sort_by_key(|(key, _)| {
            key.parse::<u32>()
                .ok()
                .filter(|n| n.to_string() == **key)
                .unwrap_or(u32::MAX)
        });
        while cursor < now_ms {
            if let Some(time) = DateTime::from_timestamp_millis(cursor) {
                let day = f64::from(time.weekday().num_days_from_sunday());
                for &(_, timer) in &entries {
                    if timer["enabled"] == true
                        && timer["hour"].as_f64() == Some(f64::from(time.hour()))
                        && timer["minute"].as_f64() == Some(f64::from(time.minute()))
                        && timer["dow"]
                            .as_array()
                            .is_some_and(|days| days.iter().any(|d| d.as_f64() == Some(day)))
                    {
                        runs.push(Self::plan(timer));
                    }
                }
            }
            cursor = cursor.saturating_add(MINUTE);
        }
        self.next = Some(cursor);
        runs
    }

    pub fn jobs(&mut self, now: i64, timers: &Value) -> Vec<TimerJob> {
        let deadline = *self.next_poll.get_or_insert_with(|| now.saturating_add(60));
        if now < deadline && now >= deadline.saturating_sub(60) {
            return std::mem::take(&mut self.ready);
        }
        self.next_poll = Some(now.saturating_add(60));
        self.evaluate(now.saturating_mul(1000), timers)
            .into_iter()
            .filter_map(|run| run.job().ok().flatten())
            .collect()
    }

    pub fn tick(&mut self, now: i64, timers: &Value) -> Vec<Action> {
        let mut ready = Vec::new();
        'jobs: for job in self.jobs(now, timers) {
            let delay = !job.presets.is_empty();
            for preset in job.presets {
                if !preset.1["name"].is_string() {
                    continue 'jobs;
                }
                ready.push(preset);
            }
            if let Some(cleanup) = job.cleanup {
                if delay {
                    self.waiting.push_back((now.saturating_add(5), cleanup));
                } else {
                    ready.push(cleanup);
                }
            }
        }
        while let Some((_, action)) = self.waiting.pop_front_if(|(due, _)| *due <= now) {
            ready.push(action);
        }
        ready
    }
}

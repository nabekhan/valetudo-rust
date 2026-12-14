//! Device capability contracts shared by Wasm and native tests.
mod awards;
#[cfg(test)]
mod tests;

pub use awards::awards;
use serde_json::{Value, json};
use std::fmt;

#[derive(Debug)]
pub struct Choice {
    pub field: &'static str,
    property: &'static str,
    order: &'static [&'static str],
}

pub fn choice(cap: &str) -> Option<Choice> {
    let (field, property, order): (_, _, &[_]) = match cap {
        "CarpetSensorModeControl" => (
            "mode",
            "supportedModes",
            &["lift", "avoid", "detach", "off"],
        ),
        "CleanRouteControl" => (
            "route",
            "supportedRoutes",
            &["quick", "normal", "intensive", "deep"],
        ),
        "AutoEmptyDockAutoEmptyIntervalControl" => (
            "interval",
            "supportedIntervals",
            &["frequent", "normal", "infrequent", "off"],
        ),
        "AutoEmptyDockAutoEmptyDurationControl" => (
            "duration",
            "supportedDurations",
            &["auto", "short", "medium", "long"],
        ),
        "MopDockMopWashTemperatureControl" => (
            "temperature",
            "supportedTemperatures",
            &["cold", "warm", "hot", "scalding", "boiling"],
        ),
        "MopDockMopDryingTimeControl" => (
            "duration",
            "supportedDurations",
            &["2h", "3h", "4h", "5h", "quiet", "cold"],
        ),
        _ => return None,
    };
    Some(Choice {
        field,
        property,
        order,
    })
}
impl Choice {
    pub fn options<'a>(&self, props: &'a Value) -> Vec<&'a str> {
        let mut options: Vec<_> = props[self.property]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .filter(|s| !s.is_empty())
            .collect();
        options.sort_by_key(|v| self.order.iter().position(|x| x == v).unwrap_or(usize::MAX));
        options
    }
    pub fn label(&self, v: &str) -> String {
        match v {
            "off" if self.field == "mode" => "None".into(),
            "lift" => "Lift Mop".into(),
            "avoid" => "Avoid Carpet".into(),
            "detach" => "Detach Mop".into(),
            "2h" | "3h" | "4h" | "5h" => format!("{} Hours", &v[..1]),
            _ => {
                let mut chars = v.chars();
                match chars.next() {
                    Some(c) => format!("{}{}", c.to_uppercase(), chars.as_str()),
                    None => String::new(),
                }
            }
        }
    }
    pub fn extra(&self, props: &Value) -> String {
        let options = self.options(props);
        if self.field == "duration" && options.contains(&"cold") {
            return " \"Cold\" disables the heater and compensates with far longer runtimes."
                .into();
        }
        let mut suffix = String::new();
        if self.field == "route" {
            for (key, singular, plural) in [
                (
                    "mopOnly",
                    "only applies when mopping.",
                    "only apply when mopping.",
                ),
                ("oneTime", "is one-time only.", "are one-time only."),
            ] {
                let Some(values) = props[key].as_array().filter(|v| !v.is_empty()) else {
                    continue;
                };
                let names = values
                    .iter()
                    .map(|v| {
                        let label = v
                            .as_str()
                            .filter(|s| options.contains(s))
                            .map(|s| self.label(s))
                            .unwrap_or_else(|| "unknown".into());
                        format!("\"{label}\"")
                    })
                    .collect::<Vec<_>>();
                suffix.push_str(&format!(
                    " {} {}",
                    names.join(", "),
                    if names.len() > 1 { plural } else { singular }
                ));
            }
        }
        suffix
    }
    pub fn command(&self, props: &Value, value: &str) -> Option<Value> {
        self.options(props)
            .contains(&value)
            .then(|| json!({(self.field):value}))
    }
}

pub fn quirk_command(quirks: &Value, id: &str, value: &str) -> Option<Value> {
    let quirk = quirks.as_array()?.iter().find(|q| q["id"] == id)?;
    (!id.is_empty() && !value.is_empty() && quirk["options"].as_array()?.iter().any(|v| v == value))
        .then(|| json!({"id":id,"value":value}))
}

pub fn volume(raw: &str) -> Option<Value> {
    let value = raw.parse::<u8>().ok()?;
    (value <= 100).then(|| json!({"action":"set_volume","value":value}))
}

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub struct Clock {
    pub hour: u32,
    pub minute: u32,
}
impl Clock {
    pub fn new(hour: u32, minute: u32) -> Option<Self> {
        (hour < 24 && minute < 60).then_some(Self { hour, minute })
    }
    pub fn parse(s: &str) -> Option<Self> {
        let (h, m) = s.split_once(':')?;
        if h.len() != 2 || m.len() != 2 || !h.bytes().chain(m.bytes()).all(|b| b.is_ascii_digit()) {
            return None;
        }
        Self::new(h.parse().ok()?, m.parse().ok()?)
    }
    pub fn read(v: &Value) -> Option<Self> {
        Self::new(
            v["hour"].as_u64()?.try_into().ok()?,
            v["minute"].as_u64()?.try_into().ok()?,
        )
    }
    pub fn json(self) -> Value {
        json!({"hour":self.hour,"minute":self.minute})
    }
}
impl fmt::Display for Clock {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:02}:{:02}", self.hour, self.minute)
    }
}

pub fn supply_name(kind: &str, sub: &str) -> String {
    let component = match kind {
        "brush" => "Brush",
        "filter" => "Filter",
        "cleaning" => "Cleaning",
        "mop" => "Mop",
        "detergent" => "Detergent",
        "bin" => "Bin",
        _ => "",
    };
    let position = match sub {
        "main" => "Main",
        "secondary" => "Secondary",
        "side_right" => "Right",
        "side_left" => "Left",
        "dock" => "Dock",
        "sensor" => "Sensor",
        "wheel" => "Wheel",
        _ => "",
    };
    if component.is_empty() && position.is_empty() {
        format!("Unknown consumable: {kind}, {sub}")
    } else {
        format!("{position} {component}").trim().to_owned()
    }
}

#[derive(Debug)]
pub struct Supply {
    pub name: String,
    pub path: String,
    pub label: String,
    pub percent: Option<u8>,
    pub depleted: bool,
}
impl Supply {
    pub fn new(meta: &Value, readings: &Value) -> Option<Self> {
        let kind = meta["type"].as_str()?;
        let sub = match &meta["subType"] {
            Value::Null => "",
            v => v.as_str()?,
        };
        // IDs become URL path components. Only allow capability tokens.
        if kind.is_empty()
            || !kind
                .bytes()
                .chain(sub.bytes())
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
        {
            return None;
        }
        let mut part = Self {
            name: supply_name(kind, sub),
            path: if sub.is_empty() {
                kind.into()
            } else {
                format!("{kind}/{sub}")
            },
            label: String::new(),
            percent: None,
            depleted: false,
        };
        let Some(reading) = readings
            .as_array()?
            .iter()
            .find(|r| r["type"] == kind && r["subType"] == meta["subType"])
            .map(|r| &r["remaining"])
        else {
            return Some(part);
        };
        let Some(v) = reading["value"].as_f64() else {
            return Some(part);
        };
        part.depleted = v <= 0.;
        part.label = if part.depleted {
            "Depleted".into()
        } else if reading["unit"] == "minutes" {
            format!(
                "Remaining: {}d {:02}h {:02}m",
                (v / 1440.).floor(),
                (v % 1440. / 60.).floor(),
                (v % 60.).floor()
            )
        } else {
            format!("Remaining: {v} %")
        };
        let maximum = if meta["unit"] == "percent" {
            Some(100.)
        } else {
            meta["maxValue"].as_f64()
        };
        part.percent = maximum
            .filter(|max| *max > 0.)
            .map(|max| (v / max * 100.).round().clamp(0., 100.) as u8);
        Some(part)
    }
}

#[derive(Debug)]
pub struct Award {
    pub value: f64,
    pub title: &'static str,
    pub description: &'static str,
}
pub fn latest(kind: &str, value: f64) -> Option<&'static Award> {
    awards(kind).iter().find(|award| value >= award.value)
}

//! Weekly schedules use Sunday = 0 and UTC on the wire. Edits are in local time.
use serde::{
    Deserialize, Deserializer, Serialize,
    de::{IgnoredAny, MapAccess, Visitor},
};
use serde_json::{Map, Value, json};
use std::fmt;

#[cfg(test)]
mod tests;

/// Read timer objects in response order before the shared cache sorts JSON keys.
pub fn decode_cards(input: &str) -> serde_json::Result<Value> {
    struct Cards;
    impl<'de> Visitor<'de> for Cards {
        type Value = Value;
        fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("a timer dictionary")
        }
        fn visit_map<A: MapAccess<'de>>(self, mut entries: A) -> Result<Value, A::Error> {
            let mut cards = Vec::new();
            while let Some((_, timer)) = entries.next_entry::<IgnoredAny, Value>()? {
                cards.push(timer);
            }
            Ok(Value::Array(cards))
        }
    }
    let mut decoder = serde_json::Deserializer::from_str(input);
    let cards = decoder.deserialize_map(Cards)?;
    decoder.end()?;
    Ok(cards)
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Timer {
    pub id: String,
    pub enabled: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    pub dow: Vec<u8>,
    pub hour: u8,
    pub minute: u8,
    pub action: Action,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pre_actions: Option<Vec<Action>>,
    #[serde(flatten)]
    extra: Map<String, Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Action {
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(default, skip_serializing_if = "Value::is_null")]
    pub params: Value,
    #[serde(flatten)]
    extra: Map<String, Value>,
}

impl Action {
    pub fn new(kind: &str) -> Self {
        Self {
            kind: kind.into(),
            params: json!({}),
            extra: Map::new(),
        }
    }
    pub fn valid(&self) -> bool {
        match self.kind.as_str() {
            "full_cleanup" => true,
            "segment_cleanup" => {
                // The original tests the truthiness of iterations ?? (1 > 0).
                let iterations = self.params["iterations"].as_f64().unwrap_or(1.);
                iterations != 0.
                    && self.params["segment_ids"]
                        .as_array()
                        .is_some_and(|ids| !ids.is_empty())
            }
            _ => false,
        }
    }
    pub fn segment(&mut self, id: &str, include: bool) {
        if !self.params.is_object() && !self.params.is_null() {
            return;
        }
        if self.params["segment_ids"].is_null() {
            self.params["segment_ids"] = json!([]);
        }
        if let Some(ids) = self.params["segment_ids"].as_array_mut() {
            match (include, ids.iter().position(|v| v == id)) {
                (true, None) => ids.push(json!(id)),
                (false, Some(index)) => {
                    ids.remove(index);
                }
                _ => {}
            }
        }
    }
}

impl Default for Timer {
    fn default() -> Self {
        Self {
            id: String::new(),
            enabled: true,
            label: None,
            dow: vec![1, 2, 3, 4, 5],
            hour: 6,
            minute: 0,
            action: Action::new("full_cleanup"),
            pre_actions: None,
            extra: Map::new(),
        }
    }
}
impl Timer {
    pub fn shift(&mut self, minutes: i32) {
        let total = i32::from(self.hour) * 60 + i32::from(self.minute) + minutes;
        let delta = total.div_euclid(1440);
        for day in &mut self.dow {
            *day = (i32::from(*day) + delta).rem_euclid(7) as u8;
        }
        self.hour = (total.rem_euclid(1440) / 60) as u8;
        self.minute = total.rem_euclid(60) as u8;
    }
    pub fn time(&self) -> String {
        format!("{:02}:{:02}", self.hour, self.minute)
    }
    pub fn set_time(&mut self, value: &str) {
        if let Some((h, m)) = value.split_once(':')
            && let (Ok(hour @ 0..=23), Ok(minute @ 0..=59)) = (h.parse(), m.parse())
        {
            self.hour = hour;
            self.minute = minute;
        }
    }
    pub fn set_label(&mut self, value: &str) {
        let mut units = 0;
        self.label = (!value.is_empty()).then(|| {
            value
                .chars()
                .take_while(|c| {
                    units += c.len_utf16();
                    units <= 24
                })
                .collect()
        });
    }
    pub fn weekday(&mut self, day: u8, selected: bool, narrow: bool) {
        match (selected, self.dow.iter().position(|d| *d == day)) {
            (true, None) => self.dow.push(day),
            (false, Some(i)) if narrow || self.dow.len() > 1 => {
                self.dow.remove(i);
            }
            _ => {}
        }
    }
    pub fn preset(&mut self, kind: &str, selection: Option<&str>) {
        let actions = self.pre_actions.get_or_insert_default();
        actions.retain(|action| action.kind != kind);
        if let Some(value) = selection {
            actions.push(Action {
                params: json!({"value":value}),
                ..Action::new(kind)
            });
        }
    }
}

pub fn relative(seconds: i64, absolute: &str) -> String {
    let (count, unit) = match seconds {
        ..0 => return "In the future".into(),
        0..60 => return "Just now".into(),
        60..3600 => (seconds / 60, "minute"),
        3600..86400 => (seconds / 3600, "hour"),
        _ => return absolute.into(),
    };
    let plural = if count == 1 { "" } else { "s" };
    format!("{count} {unit}{plural} ago")
}

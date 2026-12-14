//! Phoenix history and events. The host decides whether a restart is possible.
use crate::Services;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::cmp::Reverse;

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct Cycle {
    generation: u64,
    #[serde(default)]
    history: Vec<Entry>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct Entry {
    timestamp: i64,
    reason: String,
    #[serde(default)]
    meta_data: Value,
}

#[derive(Debug)]
pub enum Rebirth {
    Updated { previous: String, new: String },
    Memory { description: String },
}

impl Cycle {
    /// Decode a previous generation's environment payload.
    ///
    /// # Errors
    /// Rejects malformed cycle data so startup can fall back to generation zero.
    pub fn resume(payload: &str) -> Result<Self, serde_json::Error> {
        let mut cycle: Self = serde_json::from_str(payload)?;
        cycle.generation = cycle.generation.saturating_add(1);
        cycle.history.sort_by_key(|e| Reverse(e.timestamp));
        cycle.history.truncate(10);
        Ok(cycle)
    }
    #[must_use]
    pub fn generation(&self) -> u64 {
        self.generation
    }
    /// A fourth restart within one minute must exit the loop.
    ///
    /// # Errors
    /// Returns a crash-loop error before creating recovery files.
    pub fn prepare(&self, reason: Rebirth, now: i64) -> Result<String, &'static str> {
        if self
            .history
            .get(2)
            .is_some_and(|e| e.timestamp >= now.saturating_sub(60_000))
        {
            return Err("Crashloop detected. Exiting...");
        }
        let (reason, meta_data) = match reason {
            Rebirth::Updated { previous, new } => (
                "updated",
                json!({"previousVersion":previous,"newVersion":new}),
            ),
            Rebirth::Memory { description } => ("memory_usage", json!({"description":description})),
        };
        let mut cycle = self.clone();
        cycle.history.insert(
            0,
            Entry {
                timestamp: now,
                reason: reason.into(),
                meta_data,
            },
        );
        cycle.history.truncate(10);
        cycle.history.sort_by_key(|e| Reverse(e.timestamp));
        serde_json::to_string(&cycle).map_err(|_| "Invalid Phoenix cycle")
    }
    fn event(&self) -> Option<Value> {
        let entry = self.history.first()?;
        let meta = &entry.meta_data;
        let generation = self.generation;
        match entry.reason.as_str() {
            "updated" => Some(
                json!({"__class":"ValetudoUpdatedValetudoEvent","generation":generation,
                "previousVersion":meta["previousVersion"].as_str().unwrap_or("Unknown"),
                "newVersion":meta["newVersion"].as_str().unwrap_or("Unknown")}),
            ),
            "memory_usage" => Some(
                json!({"__class":"ValetudoRuntimeErrorValetudoEvent","generation":generation,
                "reason":"memory_usage","description":meta["description"]}),
            ),
            _ => None,
        }
    }
}

impl Services {
    /// Restore events before raising the new generation's event.
    pub fn restore_cycle(&mut self, cycle: &Cycle, enabled: bool, events: Option<&Value>) {
        self.diagnostics.generation = cycle.generation;
        self.diagnostics.can_reincarnate = enabled;
        if cycle.generation == 0 {
            return;
        }
        if let Some(snapshot) = events {
            // Startup may already have raised events. Rehydrate into the same
            // store so those survive and repeated IDs retain their position.
            self.rehydrate_events(snapshot);
        }
        if let Some(event) = cycle.event() {
            self.rehydrate_events(&Value::Array(vec![event]));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn updated() -> Rebirth {
        Rebirth::Updated {
            previous: "old".into(),
            new: "new".into(),
        }
    }
    #[test]
    fn sort_limit_and_inclusive_crash_guard() {
        assert!(Cycle::resume("bad").is_err());
        assert!(Cycle::resume("{}").is_err());
        let mut cycle = Cycle::default();
        for i in 0..12 {
            cycle = Cycle::resume(&cycle.prepare(updated(), i * 61_000).unwrap()).unwrap();
        }
        assert_eq!(cycle.history.len(), 10);
        assert_eq!(cycle.generation(), 12);
        let mut cycle=Cycle::resume(r#"{"generation":2,"history":[{"timestamp":30,"reason":"updated"},{"timestamp":10,"reason":"updated"},{"timestamp":40,"reason":"memory_usage"}]}"#).unwrap();
        assert_eq!(cycle.event().unwrap()["reason"], "memory_usage");
        assert!(cycle.prepare(updated(), 60_010).is_err());
        cycle = Cycle::resume(&cycle.prepare(updated(), 60_011).unwrap()).unwrap();
        assert_eq!(cycle.event().unwrap()["previousVersion"], "old");
        assert_eq!(cycle.generation(), 4);
    }
}

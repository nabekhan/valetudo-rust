use crate::{Action, Response, capability, now, status};
use serde_json::{Value, json};
use std::collections::VecDeque;
use uuid::Uuid;

#[derive(Default)]
pub(super) struct EventStore(VecDeque<Value>);

impl EventStore {
    pub fn mock() -> Self {
        let mut store = Self::default();
        store.rehydrate(&json!([
            {"__class":"ErrorStateValetudoEvent","message":"This is an error message"},
            {"__class":"PendingMapChangeValetudoEvent"},
            {"__class":"MopAttachmentReminderValetudoEvent"},
            {"__class":"DustBinFullValetudoEvent"}
        ]));
        store
    }

    pub fn rehydrate(&mut self, events: &Value) -> bool {
        self.rehydrate_with_clock(events, now)
    }

    pub fn rehydrate_with_clock(&mut self, events: &Value, timestamp: impl Fn() -> String) -> bool {
        let mut changed = false;
        let Some(list) = events.as_array() else {
            return false;
        };
        for event in list.iter().rev() {
            let id = match event["__class"].as_str() {
                Some("PendingMapChangeValetudoEvent") => "pending_map_change".to_owned(),
                Some("MopAttachmentReminderValetudoEvent") => "mop_attachment_reminder".to_owned(),
                Some("ConsumableDepletedValetudoEvent") => {
                    let Some(t) = event["type"].as_str() else {
                        continue;
                    };
                    let s = event["subType"].as_str().unwrap_or("undefined");
                    if ![t, s].iter().all(|p| {
                        !p.is_empty() && p.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
                    }) {
                        continue;
                    }
                    format!("consumable_depleted_{t}_{s}")
                }
                Some(
                    "DustBinFullValetudoEvent"
                    | "DismissibleValetudoEvent"
                    | "ErrorStateValetudoEvent"
                    | "ValetudoUpdatedValetudoEvent"
                    | "MissingResourceValetudoEvent"
                    | "ValetudoRuntimeErrorValetudoEvent",
                ) => event["id"]
                    .as_str()
                    .map_or_else(|| Uuid::new_v4().to_string(), str::to_owned),
                _ => continue,
            };
            changed = true;
            let mut e = json!({
                "__class":event["__class"],
                "metaData":event.get("metaData").cloned().unwrap_or_else(||json!({})),
                "id":id,
                "timestamp":event.get("timestamp").cloned().unwrap_or_else(||json!(timestamp())),
                "processed":event["processed"]==true
            });
            for field in [
                "type",
                "subType",
                "message",
                "reason",
                "generation",
                "description",
                "previousVersion",
                "newVersion",
            ] {
                if let Some(value) = event.get(field).filter(|v| !v.is_null()) {
                    e[field] = value.clone();
                }
            }
            if let Some(existing) = self.0.iter_mut().find(|v| v["id"] == id) {
                *existing = e;
            } else {
                self.0.push_front(e);
                self.0.truncate(50);
            }
        }
        changed
    }

    pub fn mark_processed(&mut self, id: &str) -> bool {
        if let Some(event) = self
            .0
            .iter_mut()
            .find(|v| v["id"] == id && v["processed"] != true)
        {
            event["processed"] = json!(true);
            return true;
        }
        false
    }

    pub fn all(&self) -> Value {
        json!(self.0)
    }

    pub fn interaction(&self, id: &str, body: &Value) -> Result<Option<Action>, Response> {
        let evt = self
            .0
            .iter()
            .find(|v| v["id"] == id)
            .ok_or_else(|| status(404))?;
        let interaction = &body["interaction"];
        if !valetudo_robot::present(interaction) {
            return Err(status(400));
        }
        if evt["processed"] == true {
            return Err((
                500,
                json!("Failed to interact with event: Event is already processed"),
            ));
        }
        let input = interaction.as_str().ok_or_else(invalid_interaction)?;
        match (evt["__class"].as_str(), input) {
            (Some("PendingMapChangeValetudoEvent"), "yes" | "no") => {
                let action = if input == "yes" { "accept" } else { "reject" };
                Ok(Some(capability(
                    "PendingMapChangeHandlingCapability",
                    json!({"action":action}),
                )))
            }
            (Some("ConsumableDepletedValetudoEvent"), "reset") => {
                let kind = evt["type"].as_str().ok_or_else(|| status(500))?;
                let mut path = format!("ConsumableMonitoringCapability/{kind}");
                if let Some(sub) = evt["subType"].as_str() {
                    path.push('/');
                    path.push_str(sub);
                }
                Ok(Some(capability(&path, json!({"action":"reset"}))))
            }
            (Some("ConsumableDepletedValetudoEvent" | "PendingMapChangeValetudoEvent"), _) => {
                Err(invalid_interaction())
            }
            (_, "ok") => Ok(None),
            _ => Err(invalid_interaction()),
        }
    }

    pub fn get(&self, id: &str) -> Response {
        self.0
            .iter()
            .find(|v| v["id"] == id)
            .map_or_else(|| status(404), |event| (200, event.clone()))
    }

    pub fn request(
        &mut self,
        method: &str,
        path: &[&str],
        body: &Value,
        actions: &mut Vec<Action>,
    ) -> Option<Response> {
        match (method, path) {
            ("GET", []) => Some((200, self.all())),
            ("GET", [id]) => Some(self.get(id)),
            ("PUT", [id, "interact"]) => {
                match self.interaction(id, body) {
                    Err(response) => return Some(response),
                    Ok(Some(action)) => actions.push(action),
                    Ok(None) => {}
                }
                self.mark_processed(id);
                Some(self.get(id))
            }
            _ => None,
        }
    }
}

fn invalid_interaction() -> Response {
    (
        500,
        json!("Failed to interact with event: Invalid Interaction"),
    )
}

#[cfg(feature = "dreame")]
use crate::dreame;
#[cfg(feature = "midea")]
use crate::midea;
#[cfg(any(feature = "roborock", feature = "dreame", feature = "viomi"))]
use crate::miio;
#[cfg(feature = "midea")]
use crate::msmart;
#[cfg(feature = "roborock")]
use crate::roborock;
#[cfg(feature = "viomi")]
use crate::viomi;

use serde_json::{Value, json};
use std::sync::Arc;
use uuid::Uuid;

/// Ordered notifications. Attributes and Map also signal a full state change.
/// Raise contains the serialized ValetudoEvent for the application store.
#[derive(Debug, Clone)]
pub enum Update {
    Attributes,
    Map,
    Raise(Value),
    Processed(String),
    #[cfg(any(feature = "roborock", feature = "dreame", feature = "viomi"))]
    Miio(Arc<miio::Event>),
    #[cfg(feature = "midea")]
    MSmart(Arc<msmart::Event>),
    Fault(String),
}

fn raise(class: &str, id: Option<&str>, mut data: Value) -> Update {
    data["__class"] = json!(class);
    data["metaData"] = json!({});
    data["id"] = json!(id.map_or_else(|| Uuid::new_v4().to_string(), str::to_owned));
    data["timestamp"] =
        json!(chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true));
    data["processed"] = json!(false);
    Update::Raise(data)
}
#[cfg(any(feature = "roborock", feature = "dreame"))]
fn pending() -> Update {
    raise(
        "PendingMapChangeValetudoEvent",
        Some("pending_map_change"),
        json!({}),
    )
}
fn error(message: String) -> Update {
    raise("ErrorStateValetudoEvent", None, json!({"message":message}))
}
#[cfg(any(feature = "roborock", feature = "dreame", feature = "viomi"))]
fn depleted(kind: &str, sub_type: &str) -> Update {
    let id = format!("consumable_depleted_{kind}_{sub_type}");
    let mut data = json!({"type":kind});
    if sub_type != "undefined" {
        data["subType"] = json!(sub_type);
    }
    raise("ConsumableDepletedValetudoEvent", Some(&id), data)
}
#[cfg(any(feature = "roborock", feature = "dreame", feature = "viomi"))]
impl From<miio::Event> for Update {
    fn from(event: miio::Event) -> Self {
        Self::Miio(Arc::new(event))
    }
}
#[cfg(feature = "midea")]
impl From<msmart::Event> for Update {
    fn from(event: msmart::Event) -> Self {
        Self::MSmart(Arc::new(event))
    }
}
#[cfg(feature = "roborock")]
impl From<roborock::Update> for Update {
    fn from(value: roborock::Update) -> Self {
        use roborock::Update as U;
        match value {
            U::Attributes => Self::Attributes,
            U::Map => Self::Map,
            U::DustBinFull => raise("DustBinFullValetudoEvent", None, json!({})),
            U::PendingMapChange => pending(),
            U::ErrorState(message) => error(message),
            U::Processed(id) => Self::Processed(id),
            U::ConsumableDepleted { kind, sub_type } => depleted(&kind, &sub_type),
        }
    }
}
#[cfg(feature = "dreame")]
impl From<dreame::Update> for Update {
    fn from(value: dreame::Update) -> Self {
        use dreame::Update as U;
        match value {
            U::Attributes => Self::Attributes,
            U::Map => Self::Map,
            U::PendingMapChange => pending(),
            U::MopAttachmentReminder => raise(
                "MopAttachmentReminderValetudoEvent",
                Some("mop_attachment_reminder"),
                json!({}),
            ),
            U::ErrorState(message) => error(message),
            U::Processed(id) => Self::Processed(id),
            U::ConsumableDepleted { kind, sub_type } => depleted(&kind, &sub_type),
        }
    }
}
#[cfg(feature = "viomi")]
impl From<viomi::Update> for Update {
    fn from(value: viomi::Update) -> Self {
        use viomi::Update as U;
        match value {
            U::Attributes => Self::Attributes,
            U::Map => Self::Map,
            U::ErrorState(message) => error(message),
            U::ConsumableDepleted { kind, sub_type } => depleted(kind, sub_type),
        }
    }
}
#[cfg(feature = "midea")]
impl From<midea::Update> for Update {
    fn from(value: midea::Update) -> Self {
        use midea::Update as U;
        match value {
            U::Attributes => Self::Attributes,
            U::Map => Self::Map,
            U::ErrorState(message) => error(message),
            U::MissingResource { id, message } => raise(
                "MissingResourceValetudoEvent",
                Some(id),
                json!({"message":message}),
            ),
        }
    }
}

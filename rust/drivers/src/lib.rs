//! Native robot sessions.
#![forbid(unsafe_code)]
pub mod camera;
#[cfg(feature = "dreame")]
pub mod dreame;
#[cfg(any(
    feature = "roborock",
    feature = "dreame",
    feature = "viomi",
    feature = "midea"
))]
pub mod live;
#[cfg(any(
    feature = "roborock",
    feature = "dreame",
    feature = "viomi",
    feature = "midea"
))]
mod map;
#[cfg(feature = "midea")]
pub mod midea;
#[cfg(any(feature = "roborock", feature = "dreame", feature = "viomi"))]
pub mod miio;
#[cfg(feature = "midea")]
pub mod msmart;
#[cfg(feature = "roborock")]
pub mod roborock;
#[cfg(feature = "viomi")]
pub mod viomi;
pub mod wifi;

// ValetudoRobot.DEFAULT_MAP is shared by all vendors.
#[cfg(any(
    feature = "roborock",
    feature = "dreame",
    feature = "viomi",
    feature = "midea"
))]
fn default_map() -> serde_json::Value {
    use serde_json::{Value, json};
    use std::sync::LazyLock;
    use uuid::Uuid;
    static DEFAULT: LazyLock<Value> = LazyLock::new(|| {
        let mut map: Value = serde_json::from_str(include_str!("roborock/default_map.json"))
            .expect("bundled default map");
        map["metaData"]["nonce"] = json!(Uuid::new_v4().to_string());
        map
    });
    DEFAULT.clone()
}

#[cfg(all(
    test,
    feature = "roborock",
    feature = "dreame",
    feature = "viomi",
    feature = "midea"
))]
mod model_tests;

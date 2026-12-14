//! Read-only capabilities inherited from the common Valetudo map model.
use serde_json::{Value, json};

pub(super) fn segments(map: &Value) -> Value {
    map["layers"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|layer| layer["type"] == "segment")
        .map(|layer| {
            let meta = &layer["metaData"];
            let mut segment = json!({"__class":"ValetudoMapSegment","metaData":{}});
            if let Some(id) = meta.get("segmentId") {
                segment["id"] = match id {
                    Value::Number(n) => Value::String(n.to_string()),
                    _ => id.clone(),
                };
            }
            for key in ["name", "material"] {
                if let Some(value) = meta.get(key) {
                    segment[key] = value.clone();
                }
            }
            segment
        })
        .collect()
}

pub(super) fn restrictions(map: &Value) -> Value {
    let mut walls = vec![];
    let mut zones = vec![];
    for entity in map["entities"].as_array().into_iter().flatten() {
        let kind = match (entity["__class"].as_str(), entity["type"].as_str()) {
            (Some("LineMapEntity"), Some("virtual_wall")) => None,
            (Some("PolygonMapEntity"), Some("no_go_area")) => Some("regular"),
            (Some("PolygonMapEntity"), Some("no_mop_area")) => Some("mop"),
            _ => continue,
        };
        let coords = &entity["points"];
        let point = |i: usize| json!({"x":coords[i],"y":coords[i+1]});
        let mut points = json!({"pA":point(0),"pB":point(2)});
        if let Some(kind) = kind {
            points["pC"] = point(4);
            points["pD"] = point(6);
            zones.push(json!({"__class":"ValetudoRestrictedZone","metaData":{},"points":points,"type":kind}));
        } else {
            walls.push(json!({"__class":"ValetudoVirtualWall","metaData":{},"points":points}));
        }
    }
    json!({"__class":"ValetudoVirtualRestrictions","metaData":{},"virtualWalls":walls,"restrictedZones":zones})
}

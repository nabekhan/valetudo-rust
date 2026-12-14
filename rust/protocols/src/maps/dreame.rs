//! Dreame I-frames and embedded room-information saved maps.
use super::*;
use regex::Regex;
use std::sync::LazyLock;
use uuid::{Uuid, uuid};

fn coords(x: f64, y: f64) -> [i64; 2] {
    [round((x + 32768.) / 10.), 6554 - round((y + 32768.) / 10.)]
}
fn number(v: &Value) -> Result<f64> {
    v.as_f64()
        .or_else(|| v.as_str()?.parse().ok())
        .filter(|v| v.is_finite() && v.abs() < 1e10)
        .ok_or(Error::Map)
}
fn text(v: &Value) -> String {
    v.as_str()
        .map(str::to_owned)
        .unwrap_or_else(|| v.to_string())
}
fn entries(v: &Value) -> impl Iterator<Item = &Value> {
    v.as_array().into_iter().flatten()
}
fn paths(trace: &str, robot: Option<[i64; 2]>, entities: &mut Vec<Value>) -> Result<()> {
    static OP: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"([SMWL])(-?[0-9]+),(-?[0-9]+)").expect("valid path grammar"));
    let mut path = vec![];
    let (mut x, mut y) = (0., 0.);
    for m in OP.captures_iter(trace) {
        let parse = |s: &str| s.parse::<i32>().map(f64::from).map_err(|_| Error::Map);
        let (dx, dy) = (parse(&m[2])?, parse(&m[3])?);
        if &m[1] == "L" {
            if path.is_empty() {
                return Err(Error::Map);
            }
            x += dx;
            y += dy;
        } else {
            if !path.is_empty() {
                entities.push(entity("path", &path, json!({})));
                path.clear();
            }
            x = dx;
            y = dy;
        }
        path.extend(coords(x, y));
    }
    if !path.is_empty() {
        if let Some(p) = robot {
            path.extend(p)
        }
        entities.push(entity("path", &path, json!({})));
    }
    Ok(())
}
fn shape(kind: &str, a: &Value, meta: Value) -> Result<Value> {
    let [x, y] = coords(number(&a[0])?, number(&a[1])?);
    let [u, v] = coords(number(&a[2])?, number(&a[3])?);
    if matches!(kind, "virtual_wall" | "threshold" | "curtain") {
        return Ok(entity(kind, &[x, y, u, v], meta));
    }
    let (l, r, t, b) = (x.min(u), x.max(u), y.min(v), y.max(v));
    let mut p = [l, t, r, t, r, b, l, b];
    if kind == "ramp" {
        let (s, c) = (-number(&a[4])?).to_radians().sin_cos();
        let (cx, cy) = ((x + u) as f64 / 2., (y + v) as f64 / 2.);
        for pair in p.as_chunks_mut::<2>().0 {
            let (dx, dy) = (pair[0] as f64 - cx, pair[1] as f64 - cy);
            pair[0] = round(dx * c - dy * s + cx);
            pair[1] = round(dx * s + dy * c + cy);
        }
    }
    Ok(entity(kind, &p, meta))
}
fn extras(data: &Value, entities: &mut Vec<Value>) -> Result<()> {
    if data["da"].is_array() {
        entities.push(shape("active_zone", &data["da"], json!({}))?)
    }
    for (key, field, kind) in [
        ("da2", "areas", "active_zone"),
        ("vw", "rect", "no_go_area"),
        ("vw", "mop", "no_mop_area"),
        ("vw", "line", "virtual_wall"),
        ("vws", "vwsl", "threshold"),
        ("vws", "ramp", "ramp"),
        ("ct", "line", "curtain"),
    ] {
        for a in entries(&data[key][field]) {
            entities.push(shape(kind, a, json!({}))?)
        }
    }
    if let Some([p]) = data["pointinfo"]["tpoint"].as_array().map(Vec::as_slice) {
        entities.push(entity(
            "go_to_target",
            &coords(number(&p[0])?, number(&p[1])?),
            json!({}),
        ));
    }
    for p in entries(&data["ai_obstacle"]) {
        if matches!(p[2].as_str(), Some("200" | "204")) {
            continue;
        }
        let kind = text(&p[2]);
        let key = format!("{}_{}_{}", kind, text(&p[0]), text(&p[1]));
        let id = Uuid::new_v5(
            &uuid!("f90e13dc-3728-4267-bd90-43caa3f460e5"),
            key.as_bytes(),
        );
        let mut meta = json!({"label":format!("{} ({}%)",classifier(&kind),round(number(&p[3])?*100.)),"id":id.to_string()});
        if let Some(image) = p.get(5) {
            meta["image"] = image.clone()
        }
        entities.push(entity(
            "obstacle",
            &coords(number(&p[0])?, number(&p[1])?),
            meta,
        ));
    }
    for (id, a) in data["carpet_info"].as_object().into_iter().flatten() {
        entities.push(shape("carpet", a, json!({"id":id}))?)
    }
    for (id, a) in data["carpet_polygon"].as_object().into_iter().flatten() {
        let mut points = vec![];
        for p in a[0].as_array().ok_or(Error::Map)?.as_chunks::<2>().0 {
            points.extend(coords(number(&p[0])?, number(&p[1])?));
        }
        entities.push(entity("carpet", &points, json!({"id":id})));
    }
    Ok(())
}
fn active(data: &Value, id: &str) -> bool {
    entries(&data["sa"]).any(|a| text(&a[0]) == id)
}
fn segment(data: &Value, id: u8, saved: bool) -> Value {
    let id = id.to_string();
    let info = &data["seg_inf"][&id];
    let mut meta =
        json!({"segmentId":id,"active":active(data,&id),"source":if saved{"rism"}else{"regular"}});
    if let Some(name) = info["name"].as_str().filter(|s| !s.is_empty())
        && let Ok(buf) = base64(name.as_bytes())
    {
        meta["name"] = json!(String::from_utf8_lossy(&buf))
    }
    let material = match info["material"].as_i64() {
        Some(0) => "generic",
        Some(1) if info["direction"] == 90 => "wood_vertical",
        Some(1) => "wood_horizontal",
        Some(2) => "tile",
        Some(5) => "carpet_high",
        Some(6) => "carpet_low",
        Some(7) => "carpet",
        _ => return meta,
    };
    meta["material"] = json!(material);
    meta
}
fn merge(current: &mut Value, saved: &mut Value, data: &Value, pixel: i64) -> Result<()> {
    if saved.is_null() {
        return Ok(());
    }
    let entities = current["entities"].as_array_mut().ok_or(Error::Map)?;
    for e in entries(&saved["entities"]) {
        match e["type"].as_str() {
            Some("robot_position" | "charger_location")
                if !entities.iter().any(|a| a["type"] == e["type"]) =>
            {
                entities.push(e.clone())
            }
            Some(
                "no_go_area" | "no_mop_area" | "carpet" | "ramp" | "virtual_wall" | "threshold"
                | "curtain",
            ) => entities.push(e.clone()),
            _ => {}
        }
    }
    let layers = current["layers"].as_array_mut().ok_or(Error::Map)?;
    for mut layer in saved["layers"].as_array_mut().ok_or(Error::Map)?.drain(..) {
        let id = &layer["metaData"]["segmentId"];
        if let Some(existing) = layers
            .iter_mut()
            .find(|l| l["type"] == layer["type"] && l["metaData"]["segmentId"] == *id)
        {
            for k in ["name", "material"] {
                if !layer["metaData"][k].is_null() {
                    existing["metaData"][k] = layer["metaData"][k].take()
                }
            }
        } else {
            if id.as_str().is_some_and(|id| active(data, id)) {
                layer["metaData"]["active"] = json!(true)
            }
            layer["metaData"]["area"] = json!(
                layer["dimensions"]["pixelCount"]
                    .as_i64()
                    .ok_or(Error::Map)?
                    * pixel
                    * pixel
            );
            layers.push(layer);
        }
    }
    let total: i64 = layers
        .iter()
        .filter_map(|l| l["metaData"]["area"].as_i64())
        .sum();
    current["metaData"]["totalLayerArea"] = json!(total);
    if saved["metaData"]["dreamePendingMapChange"] == true {
        current["metaData"]["dreamePendingMapChange"] = json!(true)
    }
    Ok(())
}
/// Accept a raw I-frame or a URL-safe base64 zlib payload.
pub fn parse(bytes: &[u8]) -> Result<Value> {
    if bytes.len() > LIMIT {
        return Err(Error::Length);
    }
    if bytes.starts_with(b"e")
        && (bytes.get(4) != Some(&73)
            || bytes
                .iter()
                .all(|b| b.is_ascii_graphic() || b.is_ascii_whitespace()))
    {
        frame(&inflate(bytes)?, false)
    } else {
        frame(bytes, false)
    }
}
fn frame(bytes: &[u8], saved: bool) -> Result<Value> {
    if bytes.len() < 27 || bytes[4] != b'I' {
        return Ok(Value::Null);
    }
    let field = |i| read(bytes, i).map(i16::from_le_bytes).map(i64::from);
    let mut entities = vec![];
    let position = |i| -> Result<[i64; 2]> { Ok(coords(field(i)? as f64, field(i + 2)? as f64)) };
    for (i, kind) in [(5, "robot_position"), (11, "charger_location")] {
        if field(i)? != 32767 || field(i + 2)? != 32767 {
            entities.push(entity(
                kind,
                &position(i)?,
                json!({"angle":(450-field(i+4)?).rem_euclid(360)}),
            ));
        }
    }
    let pixel = (field(17)? + 5) / 10;
    let (w, h) = (field(19)?, field(21)?);
    if pixel <= 0 || w < 0 || h < 0 {
        return Err(Error::Map);
    }
    let end = 27 + (w * h) as usize;
    if bytes.len() < end {
        return Ok(Value::Null);
    }
    let left = (field(23)? + 32773) / 10;
    let top = (field(25)? + 32773) / 10;
    let mut pixels = Pixels::default();
    for (i, &v) in bytes[27..end].iter().enumerate() {
        let kind = if saved {
            if v & 128 != 0 {
                Layer::Wall
            } else if v & 63 != 0 {
                Layer::Segment(v & 63)
            } else {
                continue;
            }
        } else if (1..62).contains(&(v >> 2)) {
            Layer::Segment(v >> 2)
        } else {
            match v & 3 {
                0 => continue,
                2 => Layer::Wall,
                _ => Layer::Floor,
            }
        };
        pixels.add(
            kind,
            i as i64 % w + round(left as f64 / pixel as f64),
            round((6554 - top) as f64 / pixel as f64) - i as i64 / w,
        );
    }
    let data: Value = serde_json::from_slice(&bytes[end..]).unwrap_or_default();
    let mut meta = json!({});
    if let Ok(id) = text(&data["curid"]).parse::<i64>() {
        meta["vendorMapId"] = json!(id)
    }
    if data["suw"].as_i64().is_some_and(|v| v > 0) {
        meta["dreamePendingMapChange"] = json!(true)
    }
    let mut map = pixels.render([6554; 2], pixel, meta, entities, |id| {
        segment(&data, id, saved)
    });
    if !saved
        && (data["ris"] == 2 || data["iscleanlog"] == true)
        && let Some(encoded) = data["rism"].as_str()
    {
        let mut prior = frame(&inflate(encoded.as_bytes())?, true)?;
        merge(&mut map, &mut prior, &data, pixel)?;
    }
    if entries(&map["layers"]).next().is_none() {
        return Ok(Value::Null);
    }
    let entities = map["entities"].as_array_mut().ok_or(Error::Map)?;
    if let Some(trace) = data["tr"].as_str() {
        paths(trace, (data["l2r"] == 1).then_some(position(5)?), entities)?;
    }
    extras(&data, entities)?;
    Ok(map)
}
fn classifier(id: &str) -> String {
    match id {
        "0" => "Unknown",
        "1" => "Bedside Table",
        "2" => "Wall Air Conditioner",
        "3" => "Chair",
        "4" => "Unknown",
        "5" => "End Table",
        "6" => "TV Monitor",
        "7" => "TV Cabinet",
        "8" => "Dining Table",
        "9" => "Range Hood",
        "10" => "Cupboard",
        "11" => "Gas Water Heater",
        "12" => "Toilet",
        "13" => "Shower Head",
        "14" => "Electric Water Heater",
        "15" => "Refrigerator",
        "16" => "Washer Dryer",
        "32" => "Unknown",
        "40" => "Unknown",
        "41" => "Balcony",
        "42" => "Bathroom",
        "43" => "Bedroom",
        "44" => "Corridor",
        "45" => "Dining Room",
        "46" => "Kitchen",
        "47" => "Living Room",
        "128" => "Pedestal",
        "129" => "Bathroom Scale",
        "130" => "Power Strip",
        "131" => "Unknown",
        "132" => "Toy",
        "133" => "Shoes",
        "134" => "Sock",
        "135" => "Feces",
        "136" => "Trash Can",
        "137" => "Fabric",
        "138" => "Cable",
        "139" => "Stain",
        "140" => "Dock Entrance",
        "141" => "Dock",
        "142" => "Obstacle",
        "143" => "Black Desk Leg",
        "144" => "Roller",
        "145" => "Sweeper",
        "146" => "Cleaning Robot",
        "147" => "Ambiguous Other",
        "148" => "Carpet Segment",
        "149" => "Ground",
        "150" => "Carpet",
        "151" => "Unknown",
        "152" => "Ceramic",
        "157" => "Human",
        "158" => "Pet",
        "159" => "Furniture Leg",
        "160" => "Furniture Leg",
        "161" => "Wheel",
        "162" => "Robot Cleaner",
        "163" => "Cleaner",
        "164" => "Unknown",
        "165" => "Bottle",
        "166" => "Unknown",
        "167" => "Pet Bowl",
        "168" => "Mirror",
        "169" => "Door stop",
        "170" => "Remote control",
        "171" => "Flower pot",
        "173" => "Stain need filter",
        "174" => "Hand gesture unknown",
        "175" => "Hand gesture stop",
        "201" => "Bar Stool",
        "202" => "Solid liquid",
        "203" => "Human body",
        "204" => "Human leg",
        "205" => "Particles area",
        "206" => "Stubborn stain",
        "207" => "Pet house",
        "208" => "Yoga mat",
        _ => return format!("Unknown ID {id}"),
    }
    .into()
}

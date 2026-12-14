//! Read the small subset of Midea's SemanticMapInfo protobuf used for obstacles.
//! Unknown fields are skipped without allocating point clouds or images.
use super::*;
use uuid::{Uuid, uuid};

fn varint(data: &mut &[u8]) -> Result<u64> {
    let mut n = 0;
    for shift in (0..64).step_by(7) {
        let (&byte, remaining) = data.split_first().ok_or(Error::Length)?;
        *data = remaining;
        if shift == 63 && byte > 1 {
            return Err(Error::Map);
        }
        n |= u64::from(byte & 127) << shift;
        if byte & 128 == 0 {
            return Ok(n);
        }
    }
    Err(Error::Map)
}
enum Field<'a> {
    Int(i32),
    Bytes(&'a [u8]),
}
fn fields<'a>(
    mut data: &'a [u8],
    mut visit: impl FnMut(u64, Field<'a>) -> Result<()>,
) -> Result<()> {
    while !data.is_empty() {
        let key = varint(&mut data)?;
        let value = match key & 7 {
            0 => Field::Int(varint(&mut data)? as i32),
            1 | 5 => {
                data = data
                    .get(if key & 7 == 1 { 8.. } else { 4.. })
                    .ok_or(Error::Length)?;
                continue;
            }
            2 => {
                let len = usize::try_from(varint(&mut data)?).map_err(|_| Error::Length)?;
                let (field, rest) = data.split_at_checked(len).ok_or(Error::Length)?;
                data = rest;
                Field::Bytes(field)
            }
            _ => return Err(Error::Map),
        };
        visit(key >> 3, value)?;
    }
    Ok(())
}
pub(super) fn obstacles(map: &Map, data: &[u8]) -> Result<Vec<Value>> {
    let mut obstacles = vec![];
    fields(data, |key, value| {
        if let (1, Field::Bytes(bytes)) = (key, value)
            && let Some(object) = obstacle(map, bytes)?
        {
            obstacles.push(object)
        }
        Ok(())
    })?;
    Ok(obstacles)
}
fn obstacle(map: &Map, bytes: &[u8]) -> Result<Option<Value>> {
    let mut kind = None;
    let mut center = None;
    let mut image = None;
    let mut confidence = None;
    let mut timestamp = "undefined";
    let mut object_hash = None;
    let mut seen_bytes = false;
    fields(bytes, |key, v| {
        match (key, v) {
            (1, Field::Int(id)) => kind = Some(id),
            (3, Field::Bytes(p)) => {
                let (mut x, mut y) = (0, 0);
                fields(p, |k, f| {
                    match (k, f) {
                        (1, Field::Int(i)) => x = i,
                        (2, Field::Int(i)) => y = i,
                        _ => {}
                    }
                    Ok(())
                })?;
                center = Some((x, y));
            }
            (4, Field::Bytes(b)) => {
                if seen_bytes && object_hash.is_none() {
                    object_hash = Some(String::from_utf8_lossy(b).into_owned());
                }
                seen_bytes = true;
            }
            // The JS int64 wrapper stringifies as a plain object in the UUID input.
            (7, Field::Int(_)) => timestamp = "[object Object]",
            (9, Field::Bytes(info)) => fields(info, |k, f| {
                match (k, f) {
                    (1, Field::Int(i)) if i != 0 => confidence = Some(format!("{i}%")),
                    (2, Field::Bytes(b)) => image = Some(String::from_utf8_lossy(b).into_owned()),
                    _ => {}
                }
                Ok(())
            })?,
            _ => {}
        }
        Ok(())
    })?;
    let Some((x, y)) = center else {
        return Ok(None);
    };
    if matches!(kind, Some(10 | 21)) {
        return Ok(None);
    }
    let key = object_hash.unwrap_or_else(|| format!("{timestamp}_{x}_{y}"));
    let id = Uuid::new_v5(
        &uuid!("533c87f6-c6a7-4428-9df9-347f33994348"),
        key.as_bytes(),
    );
    let name = kind
        .map(label)
        .unwrap_or_else(|| "Unknown ID undefined".into());
    let mut meta = json!({"id":id.to_string(),"label":format!("{} ({})",name,confidence.as_deref().unwrap_or("N/A"))});
    if let Some(path) = image {
        meta["image"] = json!(path)
    }
    Ok(Some(entity("obstacle", &map.coordinates(x, y), meta)))
}
fn label(id: i32) -> String {
    match id {
        1 => "Shoes",
        2 => "Trash can",
        3 => "Pet bowl",
        4 => "Weighing scale",
        5 => "Textiles",
        6 => "Entrapping furniture",
        7 => "Electric wire",
        8 => "Charging base",
        9 => "Feces",
        11 => "Liquid Stain",
        12 => "Solid Stain",
        13 => "Mixed Solid and Liquid Stain",
        16 => "Pet",
        17 => "Pet",
        18 => "Pedestal",
        19 => "Fall Hazard",
        20 => "Floor mirror",
        22 => "Stuck Hazard / Base",
        24 => "Power strip",
        25 => "Obstacle",
        30 => "Obstacle",
        31 => "Obstacle",
        32 => "Pet supplies",
        33 => "Obstacle",
        99 => "Unknown Obstacle",
        4001 => "Grain Stain",
        4002 => "Dust Stain",
        4003 => "Liquid Stain",
        4004 => "Mixed Solid and Liquid Stain",
        65534 => "Socks",
        _ => return format!("Unknown ID {id}"),
    }
    .into()
}

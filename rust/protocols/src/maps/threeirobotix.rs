//! 3irobotix map indexing and coordinate transforms.
use super::*;
use flate2::read::ZlibDecoder;
fn float(bytes: &[u8], offset: usize) -> Result<f64> {
    let v = f64::from(f32::from_le_bytes(read(bytes, offset)?));
    if !v.is_finite() || v.abs() > 1e9 {
        return Err(Error::Map);
    }
    Ok(v)
}
fn image_size(bytes: &[u8]) -> Result<(usize, usize, usize)> {
    let width = dword(bytes, 12)? as usize;
    let height = dword(bytes, 16)? as usize;
    let len = width
        .checked_mul(height)
        .filter(|&n| n <= LIMIT)
        .ok_or(Error::Length)?;
    Ok((width, height, 40 + len))
}
fn blocks(bytes: &[u8], flags: u16, id: u32) -> Result<[&[u8]; 16]> {
    let mut blocks: [&[u8]; 16] = [&[]; 16];
    if id == 0 {
        let rest = bytes.get(48..).ok_or(Error::Length)?;
        let (_, _, n) = image_size(rest)?;
        blocks[1] = rest.get(..n).ok_or(Error::Length)?;
        if flags & 4 != 0 {
            blocks[2] = &rest[n..]
        }
    } else {
        let mut rest = bytes.get(4..).ok_or(Error::Length)?;
        for (i, b) in blocks.iter_mut().enumerate() {
            if flags & (1 << i) == 0 || rest.len() < 4 {
                continue;
            }
            let len = rest[4..]
                .windows(4)
                .position(|w| w == id.to_le_bytes())
                .map_or(rest.len(), |n| n + 4);
            (*b, rest) = rest.split_at(len);
        }
    }
    Ok(blocks)
}
fn names(mut data: &[u8]) -> Result<BTreeMap<u8, String>> {
    let mut names = BTreeMap::new();
    if data.is_empty() {
        return Ok(names);
    }
    let offset = 9 + usize::from(*data.get(4).ok_or(Error::Length)?);
    let count = dword(data, offset)?;
    data = &data[offset + 4..];
    if count <= 255 {
        for _ in 0..count {
            let [id, len] = read(data, 0)?;
            let end = 2 + usize::from(len);
            let text = data.get(2..end).ok_or(Error::Length)?;
            names.insert(id, String::from_utf8_lossy(text).into_owned());
            data = data.get(end + 9..).unwrap_or_default();
        }
    }
    Ok(names)
}
/// Accept zlib-compressed data. A temporary map without pixels yields JSON null.
pub fn parse(input: &[u8]) -> Result<Value> {
    let data = decompress(ZlibDecoder::new(input))?;
    match parse_raw(&data) {
        // Upstream POST_PROCESS_BLOCKS ignores an upload without image pixels.
        Err(Error::MissingImage) => Ok(Value::Null),
        result => result,
    }
}
/// Decode an already inflated map, reporting missing advertised blocks
/// to diagnostic callers even when an upload would be ignored.
pub fn parse_raw(data: &[u8]) -> Result<Value> {
    if data.len() > LIMIT {
        return Err(Error::Length);
    }
    if data.len() < 4 {
        return Ok(Value::Null);
    }
    let flags = word(data, 0)?;
    let id = dword(data, 4)?;
    if flags & 3 != 3 {
        return Ok(Value::Null);
    }
    let blocks = blocks(data, flags, id)?;
    let image = blocks[1];
    // The flags can advertise an image before its map ID marker arrives.
    if image.is_empty() {
        return Err(Error::MissingImage);
    }
    let (w, h, len) = image_size(image)?;
    if len != image.len() {
        return Err(Error::Length);
    }
    if w == 0 || h == 0 {
        return Ok(Value::Null);
    }
    let pixel = round(float(image, 36)? * 100.);
    if !(1..=1000).contains(&pixel) {
        return Err(Error::Map);
    }
    let mut pixels = Pixels::default();
    let mut active = [false; 256];
    for (i, &v) in image[40..].iter().enumerate() {
        let kind = match v {
            0 => continue,
            255 => Layer::Wall,
            1 => Layer::Floor,
            _ if id == 0 => Layer::Floor,
            60.. => {
                active[usize::from(v - 50)] = true;
                Layer::Segment(v - 50)
            }
            _ => Layer::Segment(v),
        };
        pixels.add(kind, (i % w) as i64, (h - 1 - i / w) as i64);
    }
    if pixels.0.is_empty() {
        return Ok(Value::Null);
    }
    let names = names(blocks[12])?;
    let size = [w as i64 * pixel, h as i64 * pixel];
    let coords = |bytes: &[u8], offset| -> Result<[i64; 2]> {
        let center = size[0] / 2;
        Ok([
            center + (float(bytes, offset)? * 100.).ceil() as i64,
            size[1] - center - (float(bytes, offset + 4)? * 100.).ceil() as i64,
        ])
    };
    let mut entities = vec![];
    let mut path = vec![];
    let mut angle = None;
    if !blocks[2].is_empty() {
        for i in 0..dword(blocks[2], 8)? as usize {
            path.extend(coords(blocks[2], 13 + 9 * i)?);
        }
        angle = heading(&path).map(|a| (a + 90) % 360);
        if !path.is_empty() {
            entities.push(entity("path", &path, json!({})))
        }
    }
    for (key, kind, offset) in [(7, "robot_position", 9), (3, "charger_location", 4)] {
        let b = blocks[key];
        if !b.is_empty() {
            let mut rotation = json!((float(b, offset + 8)? + 180.) % 360.);
            if key == 7
                && let Some(a) = angle
            {
                rotation = json!(a);
            }
            entities.push(entity(kind, &coords(b, offset)?, json!({"angle":rotation})));
        } else if key == 7 && id == 0 && path.len() >= 2 {
            entities.push(entity(
                kind,
                &path[path.len() - 2..],
                json!({"angle":angle.unwrap_or(0)}),
            ));
        }
    }
    for (key, kind) in [(4, "no_go_area"), (5, "active_zone")] {
        let b = blocks[key];
        if b.is_empty() {
            continue;
        }
        let mut areas = vec![];
        for i in 0..dword(b, 8)? as usize {
            let p = b
                .get(24 + 92 * i..)
                .and_then(|b| b.get(..32))
                .ok_or(Error::Length)?;
            if key == 4 && p[..8] == p[8..16] && p[16..24] == p[24..] {
                entities.push(entity(
                    "virtual_wall",
                    &[coords(p, 0)?, coords(p, 16)?].concat(),
                    json!({}),
                ));
            } else {
                areas.push(entity(
                    kind,
                    &[coords(p, 0)?, coords(p, 8)?, coords(p, 16)?, coords(p, 24)?].concat(),
                    json!({}),
                ));
            }
        }
        entities.extend(areas);
    }
    Ok(
        pixels.render(size, pixel, json!({"vendorMapId":id}), entities, |id| {
            let mut meta = json!({"segmentId":id.to_string(),"active":active[usize::from(id)]});
            if let Some(name) = names.get(&id) {
                meta["name"] = json!(name)
            }
            meta
        }),
    )
}

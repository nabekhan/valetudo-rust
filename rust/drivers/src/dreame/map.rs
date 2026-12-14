use super::*;
use base64::{Engine, engine::general_purpose::STANDARD};

#[derive(Clone, Copy)]
enum Edit {
    Reset,
    Join,
    Split,
    Restrictions,
    Rename,
    Material,
    Choice,
    Annotations,
}

impl Edit {
    fn timeout(self) -> Option<Duration> {
        match self {
            Self::Restrictions | Self::Choice | Self::Annotations => None,
            _ => Some(Duration::from_secs(5)),
        }
    }
    fn description(self) -> &'static str {
        match self {
            Self::Reset => "resetting map",
            Self::Join => "merging segments",
            Self::Split => "splitting segments",
            Self::Restrictions => "saving virtual restrictions",
            Self::Rename => "naming segment",
            Self::Material => "setting segment material",
            Self::Choice => "committing choice",
            Self::Annotations => "saving map annotations",
        }
    }
}

impl Dreame {
    pub fn map_revision(&self) -> u64 {
        self.map_revision
    }
    fn publish(&mut self, map: Value) {
        if map["metaData"]["dreamePendingMapChange"] == true
            && self.map["metaData"]["dreamePendingMapChange"] != true
        {
            self.updates.push(Update::PendingMapChange)
        }
        self.huge |= num(&map["metaData"]["totalLayerArea"]) >= 1_450_000;
        self.map = map;
        self.map_revision = self.map_revision.wrapping_add(1);
        self.updates.push(Update::Map)
    }
    /// FDS carries map frames, multi-map JSON and bzip backups. Only I-frames replace state.
    pub fn upload(&mut self, data: &[u8]) -> Result<bool> {
        if matches!(data.first(), Some(b'{' | b'[')) || data.starts_with(b"BZh") {
            return Ok(false);
        }
        if !data.starts_with(b"e") && data.get(4) != Some(&b'I') {
            return Err(Error::Invalid("Invalid map data"));
        }
        let mut map = valetudo_protocols::maps::dreame::parse(data)?;
        if map.is_null() {
            return Ok(false);
        }
        map["metaData"]["nonce"] = json!(uuid::Uuid::new_v4().to_string());
        self.publish(map);
        Ok(true)
    }
    pub(super) fn schedule_map(&mut self) {
        self.next_poll = Some(Instant::now())
    }
    pub fn next_map_poll(&self) -> Option<Instant> {
        self.next_poll
    }
    fn interval(&mut self) -> Duration {
        if self.device.gen4
            && self.map["metaData"]["defaultMap"] == true
            && self.started.elapsed() < Duration::from_secs(90)
        {
            return Duration::from_secs(5);
        }
        if self.active() {
            self.cooldown = 3
        } else if self.cooldown > 0 {
            self.cooldown -= 1
        } else {
            return Duration::from_secs(60);
        }
        Duration::from_secs(2 << (u8::from(self.low_memory) + u8::from(self.huge)))
    }
    fn map_service(&self) -> u8 {
        if self.first { 23 } else { 6 }
    }
    pub async fn poll_map(&mut self) -> Result<()> {
        let res = self
            .raw_action(
                self.map_service(),
                1,
                json!([{"piid":2,"value":r#"{"frame_type":"I", "force_type": 1, "req_type": 1}"#}]),
                Options {
                    interface: Interface::Cloud,
                    timeout: Some(Duration::from_secs(7)),
                    ..Options::default()
                },
            )
            .await;
        let result = match res {
            Ok(v) => {
                let mut error = None;
                if v["code"] == 0 {
                    for p in items(&v["out"]) {
                        if p["piid"] == 1
                            && let Some(data) = p["value"].as_str().filter(|s| s.len() > 15)
                            && let Err(e) = self.upload(data.as_bytes())
                        {
                            error = Some(e)
                        }
                    }
                }
                error.map_or(Ok(()), Err)
            }
            Err(Error::Transport(miio::Error::Disconnected(_))) => Ok(()),
            Err(Error::Transport(miio::Error::Firmware { ref response, .. }))
                if response["message"] == "user ack timeout" =>
            {
                Ok(())
            }
            Err(e) => Err(e),
        };
        self.next_poll = Some(Instant::now() + self.interval());
        result
    }
    async fn edit(&mut self, payload: Value, operation: Edit) -> Result<Value> {
        let service = self.map_service();
        let options = Options {
            timeout: operation.timeout(),
            ..Options::default()
        };
        let res = self
            .raw_action(
                service,
                2,
                json!([{"piid":4,"value":payload.to_string()}]),
                options,
            )
            .await?;
        let out = &res["out"];
        if res["siid"] == service
            && res["aiid"] == 2
            && out.as_array().is_some_and(|a| a.len() == 1)
            && out[0]["piid"] == 6
        {
            let code = &out[0]["value"];
            match (operation, code.as_i64()) {
                (_, Some(0)) => {}
                (Edit::Join, Some(1)) => {
                    return Err(Error::Invalid(
                        "Segment join failed. Can't join segments that aren't adjacent to each other.",
                    ));
                }
                (Edit::Split, Some(5)) => {
                    return Err(Error::Invalid(
                        "Failed to split segment. Both ends of the cutting line need to be connected with a wall surrounding the chosen segment.",
                    ));
                }
                (Edit::Split, Some(6)) => {
                    return Err(Error::Invalid(
                        "Failed to split segment. At least one of the resulting segments is too small.",
                    ));
                }
                (Edit::Restrictions, Some(10)) => {
                    return Err(Error::Invalid(
                        "Cannot save temporary virtual restrictions. A persistent map exists.",
                    ));
                }
                (Edit::Restrictions, Some(11)) => {
                    return Err(Error::Invalid(
                        "Cannot save virtual restrictions. No persistent map exists. Let the robot do a full clean before saving restrictions.",
                    ));
                }
                _ => {
                    return Err(Error::Rejected(format!(
                        "Got error {} while {}.",
                        text(code),
                        operation.description()
                    )));
                }
            }
            match operation {
                Edit::Reset => self.publish(crate::default_map()),
                Edit::Choice => self
                    .updates
                    .push(Update::Processed("pending_map_change".into())),
                Edit::Annotations => return Ok(Value::Null),
                _ => {}
            }
            self.schedule_map();
        }
        Ok(Value::Null)
    }
    pub(super) async fn map_command(
        &mut self,
        cap: &CapabilityProfile,
        method: &str,
        args: &Value,
    ) -> Result<Value> {
        let (a, b, c) = (&args[0], &args[1], &args[2]);
        let (payload, op) = match (cap.name.as_str(), method) {
            ("MapResetCapability", "reset") => (json!({"cm":{}}), Edit::Reset),
            ("MapSegmentEditCapability", "joinSegments") => {
                (json!({"msr":[id(a)?,id(b)?]}), Edit::Join)
            }
            ("MapSegmentEditCapability", "splitSegment") => {
                let line = line(b, c)?;
                let mut with_id = line.clone();
                with_id.push(json!(id(a)?));
                (json!({"dsr":line,"dsrid":with_id}), Edit::Split)
            }
            ("MapSegmentRenameCapability", "renameSegment") => (
                json!({"nsr":{(text(&a["id"])):{"type":0,"name":STANDARD.encode(string(b)?)}}}),
                Edit::Rename,
            ),
            ("PendingMapChangeHandlingCapability", "hasPendingChange") => {
                return Ok(json!(
                    self.map["metaData"]["dreamePendingMapChange"] == true
                ));
            }
            ("PendingMapChangeHandlingCapability", "acceptChange" | "rejectChange") => {
                (json!({"cw":u8::from(method=="acceptChange")}), Edit::Choice)
            }
            ("MapSegmentMaterialControlCapability", "setMaterial") => {
                let mapid = self.map["metaData"]
                    .get("vendorMapId")
                    .ok_or(Error::Invalid(
                        "Can't set segment material because the map was not parsed yet",
                    ))?;
                let unsupported =
                    || Error::Rejected(format!("Unsupported material '{}'.", text(b)));
                if !items(&cap.properties["supportedMaterials"]).any(|m| m == b) {
                    return Err(unsupported());
                }
                let material = match string(b)? {
                    "generic" => 0,
                    "wood" | "wood_horizontal" | "wood_vertical" => 1,
                    "tile" => 2,
                    "carpet" => 7,
                    "carpet_low" => 6,
                    "carpet_high" => 5,
                    _ => return Err(unsupported()),
                };
                let mut spec = json!({"material":material});
                if b == "wood_horizontal" || b == "wood_vertical" {
                    spec["direction"] = json!(if b == "wood_vertical" { 90 } else { 0 })
                }
                (
                    json!({"nsm":{(text(&a["id"])):spec},"mapid":mapid}),
                    Edit::Material,
                )
            }
            ("CombinedVirtualRestrictionsCapability", "setVirtualRestrictions") => {
                let (mut walls, mut rect, mut mop) = (vec![], vec![], vec![]);
                for w in array(&a["virtualWalls"])? {
                    walls.push(line(&w["points"]["pA"], &w["points"]["pB"])?)
                }
                for z in array(&a["restrictedZones"])? {
                    let list = match string(&z["type"])? {
                        "mop" => &mut mop,
                        "regular" => &mut rect,
                        _ => continue,
                    };
                    list.push(line(&z["points"]["pA"], &z["points"]["pC"])?)
                }
                (
                    json!({"vw":{"rect":rect,"line":walls,"mop":mop}}),
                    Edit::Restrictions,
                )
            }
            ("MapAnnotationsCapability", "setMapAnnotations") => {
                let mut vws = json!({});
                let mut curtains = None;
                for kind in items(&cap.properties["supportedAnnotationTypes"]) {
                    let mut rows = vec![];
                    for a in array(a)?.iter().filter(|a| a["type"] == *kind) {
                        let p = &a["points"];
                        rows.push(if kind == "ramp" {
                            ramp(p)?
                        } else {
                            json!(line(&p[0], &p[1])?)
                        })
                    }
                    match string(kind)? {
                        "threshold" => vws["vwsl"] = json!(rows),
                        "ramp" => vws["ramp"] = json!(rows),
                        "curtain" => curtains = Some(rows),
                        _ => {}
                    }
                }
                self.edit(json!({"vws":vws}), Edit::Annotations).await?;
                if let Some(rows) = curtains {
                    self.edit(json!({"curtain":{"line":rows}}), Edit::Annotations)
                        .await?;
                }
                self.schedule_map();
                return Ok(Value::Null);
            }
            _ => return Err(Error::Unsupported(cap.name.clone(), method.into())),
        };
        self.edit(payload, op).await
    }
}
pub(super) fn id(segment: &Value) -> Result<i64> {
    text(&segment["id"])
        .parse()
        .map_err(|_| Error::Invalid("Invalid segment id"))
}
fn xy(p: &Value) -> Result<(f64, f64)> {
    let n = |k: &str| p[k].as_f64().ok_or(Error::Invalid("Invalid point"));
    Ok((n("x")?, n("y")?))
}
fn convert(x: f64, y: f64) -> (f64, f64) {
    (x * 10. - 32768., -32768. - (y - 6554.) * 10.)
}
pub(super) fn point(p: &Value) -> Result<[Value; 2]> {
    let (x, y) = xy(p)?;
    let (x, y) = convert(x, y);
    Ok([x, y].map(|v| {
        if v.fract() == 0. {
            json!(v as i64)
        } else {
            json!(v)
        }
    }))
}
pub(super) fn line(a: &Value, b: &Value) -> Result<Vec<Value>> {
    Ok([point(a)?, point(b)?].concat())
}
fn ramp(p: &Value) -> Result<Value> {
    let ((x, y), (u, v), (cx, cy), (dx, dy)) = (xy(&p[0])?, xy(&p[1])?, xy(&p[2])?, xy(&p[3])?);
    let angle = (v - y).atan2(u - x).to_degrees();
    let w = (u - x).hypot(v - y);
    let h = (dx - x).hypot(dy - y);
    let (x1, y1) = convert((x + cx - w) / 2., (y + cy - h) / 2.);
    let (x2, y2) = convert((x + cx + w) / 2., (y + cy + h) / 2.);
    let round = |x: f64| (x + 0.5).floor() as i64;
    Ok(json!([
        round(x1),
        round(y2),
        round(x2),
        round(y1),
        round(-angle).rem_euclid(360)
    ]))
}

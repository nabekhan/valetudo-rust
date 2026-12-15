use super::*;
use chrono::{SecondsFormat, Utc};

// Poll order is independent of the order in which a model declares its properties.
const SUPPLIES: [(&str, &str, &str); 9] = [
    ("main_brush", "brush", "main"),
    ("side_brush", "brush", "side_right"),
    ("filter", "filter", "main"),
    ("sensor", "cleaning", "sensor"),
    ("mop", "mop", "all"),
    ("secondary_filter", "filter", "secondary"),
    ("detergent", "detergent", "dock"),
    ("wheel", "cleaning", "wheel"),
    ("roller_mop_fluffer", "brush", "secondary"),
];
fn matches_row(row: &Value, (s, p): Pair) -> bool {
    row["siid"] == s && row["piid"] == p
}
fn number(v: &Value) -> f64 {
    v.as_f64()
        .or_else(|| v.as_str()?.parse().ok())
        .unwrap_or_default()
}
impl Dreame {
    pub(super) async fn consumables(&mut self) -> Result<Value> {
        let props: Vec<_> = SUPPLIES
            .iter()
            .filter_map(|(key, ..)| self.device.consumables.get(*key).copied())
            .collect();
        let rows = self.read_properties(&props).await.unwrap_or_default();
        let mut supplies = vec![];
        for row in rows.iter().filter(|r| self.first || r["code"] == 0) {
            let Some(&(key, kind, sub)) = SUPPLIES.iter().find(|(key, ..)| {
                self.device
                    .consumables
                    .get(*key)
                    .is_some_and(|&pair| matches_row(row, pair))
            }) else {
                continue;
            };
            let n = number(&row["value"]).max(0.);
            let (unit, value) = if key == "detergent" {
                ("percent", n)
            } else {
                ("minutes", (n * 60.).round())
            };
            if value == 0. {
                self.updates.push(Update::ConsumableDepleted {
                    kind: kind.into(),
                    sub_type: sub.into(),
                })
            }
            let value = if value.fract() == 0. {
                json!(value as i64)
            } else {
                json!(value)
            };
            supplies.push(json!({
                "__class":"ValetudoConsumable",
                "metaData":{},
                "type":kind,
                "subType":sub,
                "remaining":{"value":value,"unit":unit}
            }));
        }
        Ok(Value::Array(supplies))
    }
    pub(super) async fn reset_consumable(&mut self, args: &Value) -> Result<Value> {
        let &(s, a) = SUPPLIES
            .iter()
            .find(|(_, kind, sub)| args[0] == *kind && args[1] == *sub)
            .and_then(|(key, ..)| self.device.resets.get(*key))
            .ok_or(Error::Invalid("No such consumable"))?;
        self.action(s, a, json!([])).await?;
        self.updates.push(Update::Processed(format!(
            "consumable_depleted_{}_{}",
            text(&args[0]),
            text(&args[1])
        )));
        Ok(Value::Null)
    }
    pub(super) async fn statistics(&self, total: bool) -> Result<Value> {
        let props: &[Pair] = match (self.first, total) {
            (true, true) => &[(18, 13), (18, 14), (18, 15)],
            (true, false) => &[(18, 2), (18, 3)],
            (false, true) => &[(12, 2), (12, 3), (12, 4)],
            (false, false) => &[(4, 2), (4, 3)],
        };
        let rows = self
            .read_properties(props)
            .await
            .map_err(|_| Error::Invalid("Failed to fetch total statistics"))?;
        let points = rows
            .iter()
            .filter(|r| r["code"] == 0)
            .filter_map(|row| {
                let i = props.iter().position(|&pair| matches_row(row, pair))?;
                let (kind, factor) = match i {
                    0 => ("time", 60.),
                    1 if total => ("count", 1.),
                    _ => ("area", 10000.),
                };
                let n = number(&row["value"]) * factor;
                let value = if kind == "count" {
                    row["value"].clone()
                } else if n.fract() == 0. {
                    json!(n as i64)
                } else {
                    json!(n)
                };
                let timestamp = Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true);
                Some(json!({
                   "__class":"ValetudoDataPoint",
                   "metaData":{},
                   "timestamp":timestamp,
                   "type":kind,
                   "value":value
                }))
            })
            .collect();
        Ok(Value::Array(points))
    }
    pub(super) async fn dnd(&self, method: &str, a: &Value) -> Result<Value> {
        if method == "setDndConfiguration" {
            let time = |v: &Value| -> Result<Value> {
                let hour = v["hour"]
                    .as_u64()
                    .ok_or(Error::Invalid("Error persisting DND settings"))?;
                let minute = v["minute"]
                    .as_u64()
                    .ok_or(Error::Invalid("Error persisting DND settings"))?;
                Ok(json!(format!("{hour:02}:{minute:02}")))
            };
            self.write_properties(&[
                (5, 1, a["enabled"].clone()),
                (5, 2, time(&a["start"])?),
                (5, 3, time(&a["end"])?),
            ])
            .await
            .map_err(|_| Error::Invalid("Error persisting DND settings"))?;
            return Ok(Value::Null);
        }
        let mut result =
            json!({"__class":"ValetudoDNDConfiguration","metaData":{},"start":{},"end":{}});
        for row in self.read_properties(&[(5, 1), (5, 2), (5, 3)]).await? {
            if row["code"] != 0 {
                return Err(Error::Invalid("Error fetching DND settings"));
            }
            match num(&row["piid"]) {
                1 => result["enabled"] = row["value"].clone(),
                p @ (2 | 3) => {
                    let mut parts = row["value"]
                        .as_str()
                        .ok_or(Error::Invalid("time.split is not a function"))?
                        .split(':');
                    let h = parts.next().unwrap_or_default();
                    let m = parts.next().unwrap_or_default();
                    result[if p == 2 { "start" } else { "end" }] =
                        json!({"hour":h.parse::<i32>().ok(),"minute":m.parse::<i32>().ok()})
                }
                _ => {}
            }
        }
        Ok(result)
    }
    pub(super) async fn voice(&self, method: &str, a: &Value) -> Result<Value> {
        match method {
            "getCurrentVoiceLanguage" => {
                let v = if self.first {
                    self.read_property(24, 3).await?
                } else {
                    self.read_property(7, 2).await?
                };
                Ok(if let Some(s) = v.as_str() {
                    json!(s.to_lowercase())
                } else {
                    v
                })
            }
            "downloadVoicePack" => {
                let id = a["language"].as_str().unwrap_or("VA").to_uppercase();
                if self.first {
                    let input = json!([
                        {"piid":3,"value":id},
                        {"piid":4,"value":a["url"]},
                        {"piid":5,"value":a["hash"]},
                        {"piid":6,"value":1}
                    ]);
                    return self.action(24, 2, input).await;
                }
                let mut body = json!({"id":id});
                if let Some(hash) = a["hash"].as_str() {
                    body["md5"] = json!(hash.to_lowercase())
                }
                body["url"] = a["url"].clone();
                body["size"] = json!(1);
                self.write_property(7, 4, json!(body.to_string())).await
            }
            "getVoicePackOperationStatus" => {
                let mut out = json!({"__class":"ValetudoVoicePackOperationStatus","metaData":{},"type":"idle"});
                if !self.first {
                    let raw = self.read_property(7, 3).await?;
                    let parsed: Value = raw
                        .as_str()
                        .and_then(|s| serde_json::from_str(&s.replace('\\', "")).ok())
                        .unwrap_or_default();
                    if !miio::truthy(&parsed) || parsed["state"] == "fail" {
                        out["type"] = json!("error")
                    }
                    if parsed["state"] == "downloading" {
                        out["type"] = json!("downloading");
                        if let Some(progress) = parsed.get("progress") {
                            out["progress"] = progress.clone()
                        }
                    }
                }
                Ok(out)
            }
            _ => Err(Error::Unsupported(
                "VoicePackManagementCapability".into(),
                method.into(),
            )),
        }
    }
}

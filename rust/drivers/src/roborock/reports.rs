use super::*;
use chrono::{SecondsFormat, Utc};

fn point(kind: &str, value: Option<&Value>) -> Value {
    let mut p = json!({
        "__class":"ValetudoDataPoint", "metaData":{},
        "timestamp":Utc::now().to_rfc3339_opts(SecondsFormat::Millis,true),
        "type":kind
    });
    if let Some(v) = value {
        p["value"] = v.clone()
    }
    p
}
fn counter(c: &Value) -> Result<(&'static str, i32)> {
    match (c["type"].as_str(), c["subType"].as_str()) {
        (Some("brush"), Some("main")) => Ok(("main_brush_work_time", 300)),
        (Some("brush"), Some("side_right")) => Ok(("side_brush_work_time", 200)),
        (Some("filter"), Some("main")) => Ok(("filter_work_time", 150)),
        (Some("cleaning"), Some("sensor")) => Ok(("sensor_dirty_time", 30)),
        (Some("brush"), Some("dock")) => Ok(("cleaning_brush_work_times", 300)),
        (Some("filter"), Some("dock")) => Ok(("strainer_work_times", 150)),
        (Some("bin"), Some("dock")) => Ok(("dust_collection_work_times", 60)),
        _ => Err(Error::Invalid("No such consumable")),
    }
}
fn numeric(v: &Value) -> Option<f64> {
    v.as_f64().or_else(|| v.as_str()?.parse().ok())
}
impl Roborock {
    pub(super) async fn statistics(&mut self, current: bool) -> Result<Value> {
        if current {
            self.poll_state().await?;
            return Ok(json!([
                point("time", self.current_time.as_ref()),
                point("area", self.current_area.as_ref())
            ]));
        }
        let s = self.read("get_clean_summary").await?;
        let (time, area, count) = if s.as_array().is_some_and(|a| a.len() == 4) {
            (&s[0], &s[1], &s[2])
        } else if let (Some(t), Some(a), Some(c)) = (
            s.get("clean_time"),
            s.get("clean_area"),
            s.get("clean_count"),
        ) {
            (t, a, c)
        } else {
            return Err(Error::Invalid("Received invalid response"));
        };
        let area = json!(numeric(area).map(|n| (n / 100. + 0.5).floor() as i64));
        Ok(json!([
            point("time", Some(time)),
            point("area", Some(&area)),
            point("count", Some(count))
        ]))
    }
    pub(super) async fn consumables(
        &mut self,
        cap: &CapabilityProfile,
        reset: Option<&Value>,
    ) -> Result<Value> {
        let available = cap.properties["availableConsumables"]
            .as_array()
            .ok_or(Error::Invalid("Missing consumables"))?;
        if let Some(args) = reset {
            let c = available
                .iter()
                .find(|c| c["type"] == args[0] && c["subType"] == args[1])
                .ok_or(Error::Invalid("No such consumable"))?;
            self.call("reset_consumable", json!([counter(c)?.0]))
                .await?;
            self.updates.push(Update::Processed(format!(
                "consumable_depleted_{}_{}",
                js_string(args.get(0)),
                js_string(args.get(1))
            )));
            return Ok(Value::Null);
        }
        let response = self.read("get_consumable").await?;
        let data = first(&response)?;
        let mut result = vec![];
        for c in available {
            let (key, total) = counter(c)?;
            let value = numeric(&data[key]).map(|used| {
                let total = f64::from(total);
                if c["unit"] == "minutes" {
                    (total * 60. - used / 60.).max(0.).round() as i64
                } else {
                    100 - (used / total * 100.).round().clamp(0., 100.) as i64
                }
            });
            if value == Some(0) {
                self.updates.push(Update::ConsumableDepleted {
                    kind: js_string(c.get("type")),
                    sub_type: js_string(c.get("subType")),
                });
            }
            result.push(json!({
                "__class":"ValetudoConsumable", "metaData":{},
                "type":c["type"], "subType":c["subType"],
                "remaining":{"value":value,"unit":c["unit"]}
            }));
        }
        Ok(Value::Array(result))
    }
    pub(super) async fn voice(&self, method: &str, a: &Value) -> Result<Value> {
        match method {
            "getCurrentVoiceLanguage" => {
                let r = self.read("get_current_sound").await?;
                Ok(json!(match integer(&first(&r)?["sid_in_use"]) {
                    Some(1) => "prc",
                    Some(2) => "tw",
                    Some(3) => "en",
                    Some(10000) => "va",
                    _ => "??",
                }))
            }
            "downloadVoicePack" => {
                let mut payload = json!({});
                if a["language"] == "en" {
                    payload = json!({"sid":3,"default":"en"})
                } else {
                    if let Some(url) = a.get("url") {
                        payload["url"] = url.clone()
                    }
                    if let Some(hash) = a.get("hash") {
                        payload["md5"] = hash.clone()
                    }
                    payload["sid"] = json!(10000);
                }
                self.write("dnld_install_sound", payload).await
            }
            "getVoicePackOperationStatus" => {
                let r = self.read("get_sound_progress").await?;
                let s = &r[0];
                let mut out = json!({"__class":"ValetudoVoicePackOperationStatus","metaData":{},"type":"idle"});
                if s["state"] == 1 {
                    out["type"] = json!("downloading");
                    if let Some(p) = s.get("progress") {
                        out["progress"] = p.clone()
                    }
                }
                if miio::truthy(s) && (s["state"] == 4 || s["error"] != 0) {
                    out["type"] = json!("error")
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

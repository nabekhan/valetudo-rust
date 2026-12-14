use super::*;
use futures_util::{StreamExt, stream::FuturesUnordered};

const CONSUMABLES: [(&str, &str, f64); 4] = [
    ("brush", "main", 360.),
    ("brush", "side_right", 180.),
    ("filter", "main", 180.),
    ("mop", "main", 180.),
];
const LIGHT: &str = "977c5972-1f12-4ef1-9622-ce71fd085193";
const OUTLINE: &str = "061b826c-417c-46a0-b6ad-807260cd4f70";

impl Viomi {
    pub const CARPET_CONFIG_PATH: &'static str = "/mnt/UDISK/config/new_user_perference.txt";
    /// Seed the embedded read cache from a host snapshot. A command takes precedence.
    pub fn load_carpet_config(&mut self, contents: &str) {
        if self.embedded
            && self.carpet.is_none()
            && let Some(line) = contents
                .lines()
                .find(|line| line.starts_with("m_carpet_turbo"))
        {
            if line.trim().ends_with("=1") {
                self.carpet = Some(true);
            } else if line.ends_with("=0") {
                self.carpet = Some(false);
            }
        }
    }
    pub(super) async fn carpet_mode(&mut self, method: &str) -> Result<Value> {
        if method == "isEnabled" {
            return self.carpet.map(Value::Bool).ok_or(Error::Invalid(concat!(
                "Carpet turbo state cannot be remembered by Valetudo. ",
                "If you don't remember what you set it to, set it again."
            )));
        }
        let enabled = method == "enable";
        self.carpet = Some(enabled);
        self.send("set_carpetturbo", json!([if enabled { 2 } else { 0 }]))
            .await?;
        Ok(Value::Null)
    }
    pub(super) async fn persistence(&mut self, method: &str) -> Result<Value> {
        if method == "isEnabled" {
            self.poll_state().await?;
            return Ok(json!(self.persistent));
        }
        let enabled = method == "enable";
        self.send("set_remember", json!([u8::from(enabled)]))
            .await?;
        // The capability ignores a negative waitForState result after ten seconds.
        let start = Instant::now();
        loop {
            self.poll_state().await?;
            if self.persistent == Some(enabled) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
            if start.elapsed() >= Duration::from_secs(10) {
                break;
            }
        }
        Ok(Value::Null)
    }
    pub(super) async fn statistics(&mut self) -> Result<Value> {
        self.poll_state().await?;
        let mut points = vec![];
        for (kind, value) in ["time", "area"].into_iter().zip(&self.statistics) {
            let now = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
            let mut point =
                json!({"__class":"ValetudoDataPoint","metaData":{},"type":kind,"timestamp":now});
            if let Some(v) = value {
                point["value"] = v.clone();
            }
            points.push(point);
        }
        Ok(Value::Array(points))
    }
    pub(super) async fn consumables(&mut self) -> Result<Value> {
        let raw = self.send("get_consumables", json!([])).await?;
        let mut items = Vec::new();
        for (i, (kind, sub_type, hours)) in CONSUMABLES.into_iter().enumerate() {
            let remaining =
                numeric(&raw[i]).map(|used| ((hours - used) * 60.).max(0.).round() as i64);
            if remaining == Some(0) {
                self.updates
                    .push(Update::ConsumableDepleted { kind, sub_type });
            }
            items.push(json!({
                "__class":"ValetudoConsumable","metaData":{},
                "type":kind,"subType":sub_type,
                "remaining":{"value":remaining,"unit":"minutes"}
            }));
        }
        Ok(Value::Array(items))
    }
    pub(super) async fn reset_consumable(&self, kind: &Value, sub_type: &Value) -> Result<()> {
        let index = CONSUMABLES
            .iter()
            .position(|(k, s, _)| kind == *k && sub_type == *s)
            .ok_or(Error::Invalid("No such consumable"))?;
        self.send("set_consumables", json!([index + 1, 0])).await?;
        Ok(())
    }
    pub(super) async fn voice(&self, method: &str, a: &Value) -> Result<Value> {
        match method {
            "downloadVoicePack" => {
                if !a.is_object() {
                    return Err(Error::Invalid("Missing voice pack options"));
                }
                let language = a["language"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .unwrap_or("it");
                let hash = a["hash"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .unwrap_or("e981750c29a9ac5fc46f228585fb99b2");
                self.send("download_voice", json!([language, a["url"], hash]))
                    .await?;
                Ok(Value::Null)
            }
            "getCurrentVoiceLanguage"
            | "getVoiceLanguageFields"
            | "getVoicePackOperationStatus" => {
                let response = self.send("get_downloadstatus", json!([])).await?;
                if method == "getVoiceLanguageFields" {
                    return Ok(match response.get("curVoice") {
                        Some(language) => json!({"currentLanguage": language}),
                        None => json!({}),
                    });
                }
                if method == "getCurrentVoiceLanguage" {
                    return Ok(response["curVoice"].clone());
                }
                let mut status = json!({"__class":"ValetudoVoicePackOperationStatus","metaData":{},"type":"idle"});
                if response["targetVoice"] != "" {
                    let installing = response["progress"] == 100
                        || matches!(response["targetVoice"].as_str(), Some("en" | "zh"));
                    status["type"] = json!(if installing {
                        "installing"
                    } else {
                        "downloading"
                    });
                    if let Some(p) = response.get("progress") {
                        status["progress"] = p.clone();
                    }
                }
                Ok(status)
            }
            _ => Err(Error::Unsupported(
                "VoicePackManagementCapability".into(),
                method.into(),
            )),
        }
    }

    pub(super) async fn quirks(&mut self, cap: &CapabilityProfile) -> Result<Value> {
        let client = &self.client;
        let mut reads = cap
            .quirks
            .iter()
            .map(|q| async move {
                let key = if q.id == LIGHT { "light_state" } else { "mode" };
                let result = client
                    .command("get_prop", json!([key]), Options::default())
                    .await;
                (q, result)
            })
            .collect::<FuturesUnordered<_>>();
        let mut values = vec![];
        let deadline = Instant::now() + Duration::from_secs(9);
        // Suppress individual failures so the other quirk remains accessible.
        while let Some((q, result)) = tokio::time::timeout_at(deadline, reads.next())
            .await
            .map_err(|_| Error::Invalid("Timeout while fetching quirks"))?
        {
            let Ok(Value::Array(row)) = result else {
                continue;
            };
            if row.len() != 1 {
                continue;
            }
            let enabled = match (q.id.as_str(), row[0].as_i64()) {
                (LIGHT, Some(1)) | (OUTLINE, Some(2)) => true,
                (LIGHT, Some(0)) | (OUTLINE, Some(0 | 5)) => false,
                _ => continue,
            };
            if q.id == OUTLINE {
                self.outline = enabled;
            }
            values.push(json!({
                "id":q.id,"options":q.options,"title":q.title,
                "description":q.description,"value":if enabled{"on"}else{"off"}
            }));
        }
        Ok(Value::Array(values))
    }
    pub(super) async fn set_quirk(
        &mut self,
        cap: &CapabilityProfile,
        id: &Value,
        value: &Value,
    ) -> Result<Value> {
        let q = cap
            .quirks
            .iter()
            .find(|q| q.id == id.as_str().unwrap_or_default())
            .ok_or_else(|| Error::Rejected(format!("No quirk with ID {}", text(id))))?;
        let on = match value.as_str() {
            Some("on") => true,
            Some("off") => false,
            _ => {
                return Err(Error::Rejected(format!(
                    "Received invalid value {}",
                    text(value)
                )));
            }
        };
        if q.id == OUTLINE {
            self.outline = on;
            self.send("set_mode", json!([if on { 2 } else { 0 }])).await
        } else {
            self.send("set_light", json!([u8::from(on)])).await
        }
    }
}

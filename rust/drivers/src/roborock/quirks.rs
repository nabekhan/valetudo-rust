use super::*;
use tokio::task::JoinSet;
use valetudo_robot::registry::Quirk;

const BUTTON: &str = "57ffd1d3-306e-4451-b89c-934ec917fe7e";
const STATUS: &str = "1daf5179-0689-48a5-8f1b-0a23e11836dc";
const SEGMENT: &str = "3e467ac1-7d14-4e66-b09b-8d0554a3194e";
const FREQUENCY: &str = "c50d98fb-7e29-4d09-a577-70c95ac33239";
const MODE: &str = "b4ca6500-a461-49cb-966a-4726a33ad3df";

async fn serialize(client: Client, q: &Quirk) -> Result<Value> {
    let method = match q.id.as_str() {
        BUTTON => "get_led_status",
        STATUS => "get_flow_led_status",
        MODE => "get_wash_towel_mode",
        FREQUENCY => "get_smart_wash_params",
        SEGMENT => "",
        _ => return Err(Error::Invalid("Unknown quirk")),
    };
    let response = if method.is_empty() {
        Value::Null
    } else {
        client
            .command(method, json!([]), Options::default())
            .await?
    };
    let value = match q.id.as_str() {
        SEGMENT => "select_to_trigger",
        BUTTON | STATUS => match if q.id == BUTTON {
            &response[0]
        } else {
            &response["status"]
        }
        .as_i64()
        {
            Some(1) => "on",
            Some(0) => "off",
            _ => return Err(Error::Invalid("Invalid LED value")),
        },
        MODE => match response["wash_mode"].as_i64() {
            Some(0) => "short",
            Some(1) => "medium",
            Some(2) => "long",
            _ => return Err(Error::Invalid("Invalid wash mode")),
        },
        FREQUENCY => match response["smart_wash"].as_i64() {
            Some(1) => "every_segment",
            Some(0) => match response["wash_interval"].as_i64() {
                Some(..=300) => "every_5_min",
                Some(600) => "every_10_min",
                Some(900) => "every_15_min",
                Some(1200) => "every_20_min",
                Some(1800) => "every_30_min",
                _ => "every_45_min",
            },
            _ => return Err(Error::Invalid("Invalid wash frequency")),
        },
        _ => return Err(Error::Invalid("Unknown quirk")),
    };
    Ok(
        json!({"id":q.id,"title":q.title,"description":q.description,"options":q.options,"value":value}),
    )
}

impl Roborock {
    pub(super) async fn quirks(&self, cap: &'static CapabilityProfile) -> Result<Value> {
        let mut pending = JoinSet::new();
        for q in &cap.quirks {
            pending.spawn(serialize(self.client.clone(), q));
        }
        // Each failed getter is omitted independently. Preserve completion order.
        tokio::time::timeout(Duration::from_secs(9), async {
            let mut values = vec![];
            while let Some(result) = pending.join_next().await {
                if let Ok(value) = result.map_err(|e| Error::Rejected(e.to_string()))? {
                    values.push(value)
                }
            }
            Ok(Value::Array(values))
        })
        .await
        .map_err(|_| Error::Invalid("Timeout while fetching quirks"))?
    }
    pub(super) async fn set_quirk(
        &mut self,
        cap: &CapabilityProfile,
        args: &Value,
    ) -> Result<Value> {
        let id = js_string(args.get(0));
        let q = cap
            .quirks
            .iter()
            .find(|q| q.id == id)
            .ok_or_else(|| Error::Rejected(format!("No quirk with ID {id}")))?;
        let value = js_string(args.get(1));
        if id == SEGMENT {
            if value == "trigger" {
                self.timed("manual_segment_map", json!([]), 10000).await?;
                self.schedule_map();
            }
            return Ok(Value::Null);
        }
        let index = q
            .options
            .iter()
            .position(|o| o == &value)
            .ok_or_else(|| Error::Rejected(format!("Received invalid value {value}")))?;
        let enabled = i32::from(value == "on");
        match id.as_str() {
            BUTTON => self.call("set_led_status", json!([enabled])).await,
            STATUS => {
                self.call("set_flow_led_status", json!({"status":enabled}))
                    .await
            }
            MODE => {
                self.call("set_wash_towel_mode", json!({"wash_mode":index}))
                    .await
            }
            FREQUENCY => {
                let interval = [1200, 300, 600, 900, 1200, 1800, 2700]
                    .get(index)
                    .ok_or(Error::Invalid("Invalid frequency"))?;
                self.call(
                    "set_smart_wash_params",
                    json!({"smart_wash":i32::from(index==0),"wash_interval":interval}),
                )
                .await
            }
            _ => Err(Error::Invalid("Unknown quirk")),
        }
    }
}

use super::*;
use threeirobotix::Geometry;

pub(super) fn segment_id(segment: &Value) -> Result<i64> {
    miio::integer(&segment["id"]).ok_or(Error::Invalid("Invalid segment ID"))
}

impl Viomi {
    /// Accept a compressed FDS upload. A temporary map never displaces a full map.
    pub fn upload(&mut self, bytes: &[u8]) -> Result<bool> {
        Ok(self.accept(threeirobotix::parse(bytes)?))
    }
    /// Accept the already inflated form used by parseMap.
    pub fn parse_map(&mut self, bytes: &[u8]) -> Result<bool> {
        Ok(self.accept(threeirobotix::parse_raw(bytes)?))
    }
    fn vendor_id(&self) -> u64 {
        self.map["metaData"]["vendorMapId"].as_u64().unwrap_or(0)
    }
    fn accept(&mut self, mut map: Value) -> bool {
        if map.is_null() || (map["metaData"]["vendorMapId"] == 0 && self.vendor_id() != 0) {
            return false;
        }
        map["metaData"]["nonce"] = json!(uuid::Uuid::new_v4().to_string());
        self.publish(map);
        true
    }
    fn publish(&mut self, map: Value) {
        self.huge |= map["metaData"]["totalLayerArea"]
            .as_u64()
            .is_some_and(|n| n >= 1_450_000);
        self.map = map;
        self.map_revision = self.map_revision.wrapping_add(1);
        self.updates.push(Update::Map);
    }
    pub fn clear_map(&mut self) {
        self.publish(crate::default_map());
    }

    pub(super) fn schedule_map(&mut self) {
        self.pending_polls = self.pending_polls.saturating_add(1);
        self.next_poll = Some(Instant::now());
    }
    pub fn next_map_poll(&self) -> Option<Instant> {
        self.next_poll
    }
    /// Wait for a session event or a scheduled map request. Pass it to handle.
    pub async fn next_event(
        &self,
        events: &mut tokio::sync::mpsc::Receiver<Event>,
    ) -> Option<Event> {
        if let Some(deadline) = self.next_poll {
            if events.is_closed() && events.is_empty() {
                return None;
            }
            tokio::select! {
                biased;
                _=tokio::time::sleep_until(deadline)=>Some(Event::PollMap),
                event=events.recv()=>event,
            }
        } else {
            events.recv().await
        }
    }
    fn interval(&mut self) -> Duration {
        if self.active() {
            self.cooldown = 3;
        } else if self.cooldown > 0 {
            self.cooldown -= 1;
        } else {
            return Duration::from_secs(60);
        }
        Duration::from_secs(2 << (u8::from(self.low_memory) + u8::from(self.huge)))
    }
    /// A successful request asks firmware to upload to FDS asynchronously.
    pub async fn poll_map(&mut self) -> Result<()> {
        let result = self
            .client
            .command(
                "set_uploadmap",
                json!([2]),
                Options {
                    interface: Interface::Cloud,
                    timeout: Some(Duration::from_secs(2)),
                    ..Options::default()
                },
            )
            .await;
        self.pending_polls = self.pending_polls.saturating_sub(1);
        let delay = if result.is_ok() {
            self.interval()
        } else {
            Duration::from_secs(30)
        };
        let delay = if self.pending_polls > 0 {
            Duration::ZERO
        } else {
            delay
        };
        self.next_poll = Some(Instant::now() + delay);
        result?;
        Ok(())
    }
    pub(super) fn geometry(&self, action: &str) -> Result<Geometry> {
        if self.map["metaData"]["defaultMap"] == true {
            return Err(Error::Rejected(format!(
                "Can't {action} because the map was not parsed yet"
            )));
        }
        let size = &self.map["size"];
        Ok(Geometry::new(
            size["x"].as_f64().ok_or(Error::Invalid("Missing width"))?,
            size["y"].as_f64().ok_or(Error::Invalid("Missing height"))?,
        ))
    }
    pub(super) async fn edit(&mut self, method: &str, args: &Value) -> Result<()> {
        let timeout = Options {
            timeout: Some(Duration::from_secs(5)),
            ..Options::default()
        };
        let id = self.vendor_id();
        let (payload, message) = match method {
            "renameSegment" => {
                self.geometry("rename segment")?;
                self.client
                    .command(
                        "rename_room",
                        json!([id, 1, segment_id(&args[0])?, args[1]]),
                        timeout,
                    )
                    .await?;
                self.schedule_map();
                return Ok(());
            }
            "joinSegments" => {
                self.geometry("join segments")?;
                (
                    json!({
                        "lang":"en","mapId":id,
                        "roomArr":[[segment_id(&args[0])?,segment_id(&args[1])?]],"type":0
                    }),
                    "Segments must be adjacent!",
                )
            }
            "splitSegment" => {
                let geo = self.geometry("split segment")?;
                (
                    json!({
                        "lang":"en","mapId":id,
                        "pointArr":[[1,geo.split_point(&args[1])?,geo.split_point(&args[2])?]],
                        "roomId":segment_id(&args[0])?,"type":1
                    }),
                    "Split segment is too small!",
                )
            }
            _ => return Err(Error::Invalid("Unknown room edit")),
        };
        let response = self.client.command("arrange_room", payload, timeout).await;
        // The original refreshes in finally, even on a transport failure.
        self.schedule_map();
        if response? == json!(["fail"]) {
            return Err(Error::Firmware(message));
        }
        Ok(())
    }
}

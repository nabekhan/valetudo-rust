use super::*;

impl Midea {
    pub fn upload(&mut self, kind: &str, data: &Value) -> Result<()> {
        self.publish_at = None;
        if kind == "map" {
            self.refresh_rooms()
        }
        self.parser.update(kind, data)?;
        self.publish_at = Some(Instant::now() + Duration::from_millis(200));
        Ok(())
    }
    fn publish(&mut self, map: Value) {
        self.huge |= map["metaData"]["totalLayerArea"]
            .as_u64()
            .is_some_and(|n| n >= 1_450_000);
        self.map = map;
        self.revision = self.revision.wrapping_add(1);
        self.updates.push(Update::Map);
    }
    pub(super) fn publish_map(&mut self) {
        self.publish_at = None;
        let mut map = self.parser.current();
        if map["metaData"]["totalLayerArea"].as_u64().unwrap_or(0) > 0 {
            map["metaData"]["nonce"] = json!(uuid::Uuid::new_v4().to_string());
            self.publish(map)
        }
    }
    pub fn clear_map(&mut self) {
        self.publish_at = None;
        self.parser.reset();
        self.publish(crate::default_map())
    }
    pub fn set_rooms(&mut self, rooms: Value) {
        self.parser.rooms = rooms
    }
    pub(super) fn schedule_map(&mut self) {
        self.pending = self.pending.saturating_add(1);
        self.next_poll = Some(Instant::now())
    }
    pub fn next_map_poll(&self) -> Option<Instant> {
        self.next_poll
            .into_iter()
            .chain(self.connection_polls.front().copied())
            .min()
    }

    /// Await the next firmware event, map publication or scheduled poll.
    /// Camera watchdogs are serviced here even while the robot is idle.
    pub async fn next_event(
        &mut self,
        events: &mut tokio::sync::mpsc::Receiver<Event>,
    ) -> Option<Event> {
        loop {
            if events.is_closed() && events.is_empty() {
                return None;
            }
            if let Some(camera) = &mut self.camera {
                camera.tick();
            }
            let poll = self.next_map_poll();
            let camera = self.camera.as_ref().and_then(Camera::deadline);
            let Some(at) = [self.publish_at, poll, camera].into_iter().flatten().min() else {
                return events.recv().await;
            };
            tokio::select! {
                biased;
                _ = tokio::time::sleep_until(at) => {
                    if self.publish_at == Some(at) {return Some(Event::PublishMap)}
                    if poll == Some(at) {return Some(Event::PollMap)}
                }
                event = events.recv() => return event,
                () = Camera::receive(&mut self.camera) => {},
            }
        }
    }

    async fn execute_map_poll(&mut self) -> Result<()> {
        if self.legacy {
            self.legacy_set(0x14, &[4, 1]).await?;
            let frame = self.exchange(3, &[0x35, 8]).await?;
            let [_, _, a, b, c, d, ..] = *Packet::decode(&frame)?.payload else {
                return Err(Error::Invalid("Invalid dock position"));
            };
            self.upload(
                "dockPosition",
                &json!({"x":u16::from_be_bytes([a,b]),"y":u16::from_be_bytes([c,d]),"angle":0}),
            )?;
        } else {
            if self.profile.implementation.starts_with("MideaJ12") {
                self.client
                    .send(
                        json!({"command":"start"}),
                        Options {
                            target: Target::Map,
                            fire_and_forget: true,
                            ..Default::default()
                        },
                    )
                    .await?;
            } else {
                self.exchange(3, &payload(0x22, &[])).await?;
            }
            let dock = self.action(0x24).await?;
            if dock.get("valid").is_some() {
                self.upload("dockPosition", &dock)?
            }
        }
        let zones = self.action(0x27).await?;
        if zones.get("zones").is_some() {
            self.upload("evt_active_zones", &zones)?
        }
        if self.profile.implementation == "MideaJ15MaxUltraValetudoRobot" {
            let segments = self.action(0x30).await?;
            if segments.get("segmentIds").is_some() {
                self.upload("evt_active_segments", &segments)?
            }
        }
        Ok(())
    }
    fn interval(&mut self) -> Duration {
        if self.active() {
            self.cooldown = 3
        } else if self.cooldown > 0 {
            self.cooldown -= 1
        } else {
            return Duration::from_secs(60);
        }
        Duration::from_secs(2 << (u8::from(self.low_memory) + u8::from(self.huge)))
    }
    pub async fn poll_map(&mut self) -> Result<()> {
        if self
            .connection_polls
            .front()
            .is_some_and(|&t| t <= Instant::now())
            && self.connection_polls.front().copied() == self.next_map_poll()
        {
            self.connection_polls.pop_front();
        }
        let result = self.execute_map_poll().await;
        let delay = if result.is_ok() {
            self.interval()
        } else {
            Duration::from_secs(30)
        };
        self.pending = self.pending.saturating_sub(1);
        self.next_poll = Some(
            Instant::now()
                + if self.pending > 0 {
                    Duration::ZERO
                } else {
                    delay
                },
        );
        result
    }
}

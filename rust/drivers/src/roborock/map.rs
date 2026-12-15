use super::*;
use uuid::Uuid;

impl Roborock {
    /// Increments only for published maps and successful resets.
    pub fn map_revision(&self) -> u64 {
        self.map_revision
    }

    fn map_updated(&mut self) {
        self.map_revision = self.map_revision.wrapping_add(1);
        self.updates.push(Update::Map);
    }

    pub(super) fn schedule_map(&mut self) {
        self.next_poll = Some(Instant::now())
    }
    /// The owner should poll at this deadline, replacing any earlier timer.
    pub fn next_map_poll(&self) -> Option<Instant> {
        self.next_poll
    }
    fn interval(&mut self, result: &Value) -> Duration {
        let mut seconds = 60;
        let active = self.active();
        if active {
            self.cooldown = 3
        }
        if active || self.cooldown > 0 {
            if !active {
                self.cooldown -= 1
            }
            seconds = 2 << (u8::from(self.low_memory) + u8::from(self.huge));
        }
        if result == &json!(["retry"]) {
            seconds = if self.map["metaData"]["defaultMap"] == true {
                2
            } else {
                seconds + 1
            };
        }
        Duration::from_secs(seconds)
    }
    async fn fetch_map(&mut self) -> Result<Value> {
        if self.legacy_poll {
            return self.read("get_map_v1").await;
        }
        let mut response = self.read("get_fresh_map_v1").await?;
        if response[0] == "retry" {
            response = self.read("get_map_v1").await?;
        }
        if response == "unknown_method" {
            self.legacy_poll = true;
            response = self.read("get_map_v1").await?;
        }
        Ok(response)
    }
    pub async fn poll_map(&mut self) -> Result<Value> {
        let response = match self.fetch_map().await {
            Err(Error::Transport(miio::Error::Disconnected(_))) => Ok(Value::Null),
            r => r,
        };
        let delay = match &response {
            Ok(v) => self.interval(v),
            Err(_) => Duration::from_secs(30),
        };
        self.next_poll = Some(Instant::now() + delay);
        response
    }
    async fn refresh_names(&mut self) -> Result<()> {
        let reply = self.read("get_room_mapping").await?;
        self.names = reply.as_array().map(|entries| {
            entries
                .iter()
                .filter_map(|r| Some((integer(&r[0])?, r[1].clone())))
                .collect()
        });
        Ok(())
    }
    /// The FDS handler treats every file as a gzipped map, including room_map uploads.
    /// Decode outside the socket executor before updating the selected map.
    pub async fn upload(&mut self, upload: miio::Upload) -> Result<bool> {
        if !upload.data.starts_with(&[0x1f, 0x8b]) {
            return Err(Error::Map(valetudo_protocols::Error::Compression));
        }
        let map = tokio::task::spawn_blocking(move || {
            valetudo_protocols::maps::roborock::parse(&upload.data)
        })
        .await
        .map_err(|e| Error::Rejected(e.to_string()))??;
        self.install_map(map).await
    }
    /// Accept preprocessed RR or a gzip FDS body. Ignore non-map uploads.
    pub async fn parse_map(&mut self, data: &[u8]) -> Result<bool> {
        self.install_map(valetudo_protocols::maps::roborock::parse(data)?)
            .await
    }
    async fn install_map(&mut self, mut map: Value) -> Result<bool> {
        if map.is_null() {
            return Ok(false);
        }
        map["metaData"]["nonce"] = json!(Uuid::new_v4().to_string());
        self.map = map;
        let id = self.map["metaData"]["vendorMapId"].as_u64();
        if id != self.vendor_id {
            self.vendor_id = id;
            if self.capability("MapSegmentRenameCapability").is_some() {
                self.refresh_names().await?
            }
        }
        if let Some(names) = &self.names {
            for layer in self.map["layers"].as_array_mut().into_iter().flatten() {
                if layer["type"] == "segment"
                    && let Some(id) = integer(&layer["metaData"]["segmentId"])
                    && let Some(name) = names.get(&id)
                {
                    layer["metaData"]["name"] = name.clone();
                }
            }
        }
        self.huge |= self.map["metaData"]["totalLayerArea"]
            .as_u64()
            .is_some_and(|n| n >= 1_450_000);
        self.map_updated();
        Ok(true)
    }
    async fn reset(&mut self, multi: bool) -> Result<Value> {
        let result = if multi {
            let mut status = self.map_status.ok_or(Error::Invalid(
                "Unknown map status: undefined. Unable to reset map.",
            ))?;
            if !status.present {
                return Err(Error::Invalid("Map doesn't exist. Nothing to reset."));
            }
            if status.slot == 63 {
                let response = self
                    .timed("manual_segment_map", json!([{"map_flag":-1}]), 10000)
                    .await?;
                if response[0] != 1 {
                    return Err(Error::Invalid(
                        "Map is incomplete and not saved. Attempt to segment map failed.",
                    ));
                }
                self.poll_state().await?;
                status = self.map_status.ok_or(Error::Invalid("Missing map slot"))?;
            }
            self.call("del_map", json!([status.slot])).await?
        } else {
            self.read("reset_map").await?
        };
        if result[0] != "ok" {
            return Err(Error::ResetFailed(js_string(Some(&result))));
        }
        self.map = crate::default_map();
        self.map_updated();
        Ok(Value::Null)
    }
    async fn rename(&mut self, segment: &Value, name: &Value) -> Result<()> {
        let id = segment_id(segment)?;
        if !name
            .as_str()
            .is_some_and(|s| !s.is_empty() && s.encode_utf16().count() <= 23)
        {
            return Err(Error::Invalid("Invalid name. Max length 23"));
        }
        let names = self
            .names
            .as_ref()
            .ok_or(Error::Invalid("Missing segmentNames in memory"))?;
        let mut payload = vec![json!({"miRoomId":name,"robotRoomId":id})];
        for (&other, label) in names {
            if other != id {
                payload.push(json!({"miRoomId":label,"robotRoomId":other}))
            }
        }
        self.timed("name_segment", Value::Array(payload), 2500)
            .await?;
        self.refresh_names().await
    }
    pub(super) async fn map_command(
        &mut self,
        cap: &CapabilityProfile,
        method: &str,
        args: &Value,
    ) -> Result<Value> {
        let a = &args[0];
        let b = &args[1];
        let multi = cap.driver.starts_with("RoborockMultiMap");
        match (cap.name.as_str(), method) {
            ("MapResetCapability", "reset") => return self.reset(multi).await,
            ("PersistentMapControlCapability", "isEnabled") => {
                self.poll_state().await?;
                return Ok(json!(self.lab_status.is_some_and(|s| s.persistent)));
            }
            ("PersistentMapControlCapability", "enable" | "disable") => {
                let enable = method == "enable";
                let flag = i32::from(enable);
                let mut payload = json!(flag);
                if multi {
                    payload = json!({"lab_status":flag});
                    if enable {
                        self.poll_state().await?;
                        if self.lab_status.is_some_and(|s| s.multi)
                            && let Some(status) = self.map_status
                        {
                            payload["reserve_map"] = json!(status.slot)
                        }
                    }
                }
                return self.write("set_lab_status", json!([payload])).await;
            }
            ("MapSnapshotCapability", "getSnapshots") => {
                let rows = self.read("get_recover_maps").await?;
                let snapshots = rows.as_array().ok_or_else(|| {
                    Error::Rejected(format!(
                        "Received invalid response:{}",
                        js_string(Some(&rows))
                    ))
                })?;
                return snapshots.iter().map(snapshot).collect();
            }
            ("MapSnapshotCapability", "restoreSnapshot") => {
                return self.write("recover_map", json!([segment_id(a)?])).await;
            }
            ("GoToLocationCapability", "goTo") => {
                return self
                    .write("app_goto_target", json!(point(&a["coordinates"])?))
                    .await;
            }
            ("ZoneCleaningCapability", "start") => {
                let mut payload = vec![];
                for z in list(&a["zones"])? {
                    let [x, y] = point(&z["points"]["pA"])?;
                    let [u, v] = point(&z["points"]["pC"])?;
                    payload.push(json!([
                        x.min(u),
                        y.min(v),
                        x.max(u),
                        y.max(v),
                        iterations(a)
                    ]));
                }
                return self.write("app_zoned_clean", Value::Array(payload)).await;
            }
            ("MapSegmentationCapability", "executeSegmentAction") => {
                let ids = list(a)?
                    .iter()
                    .map(segment_id)
                    .collect::<Result<Vec<_>>>()?;
                let payload = if cap.driver == "RoborockMapSegmentSimpleCapability" {
                    json!(ids)
                } else {
                    json!([{
                        "segments":ids,
                        "repeat":iterations(b),
                        "clean_order_mode":i32::from(b["customOrder"]==true)
                    }])
                };
                return self.write("app_segment_clean", payload).await;
            }
            ("CombinedVirtualRestrictionsCapability", "setVirtualRestrictions") => {
                self.timed("save_map", restrictions(a)?, 3500).await?;
            }
            ("MapSegmentEditCapability", "joinSegments") => {
                self.timed(
                    "merge_segment",
                    json!([segment_id(a)?, segment_id(b)?]),
                    5000,
                )
                .await?;
            }
            ("MapSegmentEditCapability", "splitSegment") => {
                let [x, y] = point(b)?;
                let [u, v] = point(&args[2])?;
                self.timed("split_segment", json!([segment_id(a)?, x, y, u, v]), 5000)
                    .await?;
            }
            ("MapSegmentRenameCapability", "renameSegment") => self.rename(a, b).await?,
            ("MapSegmentMaterialControlCapability", "setMaterial") => {
                let id = segment_id(a)?;
                let params = match b.as_str() {
                    Some("generic") => json!([id, 0]),
                    Some("tile") => json!([id, 4]),
                    Some("wood") => json!([id, 3]),
                    Some("wood_horizontal") => json!([id, 3, 0]),
                    Some("wood_vertical") => json!([id, 3, 90]),
                    _ => {
                        return Err(Error::Rejected(format!(
                            "Unsupported material '{}'",
                            js_string(Some(b))
                        )));
                    }
                };
                self.timed("set_segment_ground_material", json!([params]), 2500)
                    .await?;
            }
            _ => return Err(Error::Unsupported(cap.name.clone(), method.into())),
        }
        self.schedule_map();
        Ok(Value::Null)
    }
}

fn snapshot(row: &Value) -> Result<Value> {
    // Some firmware returns a string in place of a pair. The original
    // indexes that string just as it indexes the usual array.
    let (id, seconds) = if let Some(text) = row.as_str() {
        let mut chars = text.chars();
        let id = chars.next().ok_or(Error::Invalid(
            "Cannot read properties of undefined (reading 'toString')",
        ))?;
        (
            id.to_string(),
            chars.next().and_then(|c| c.to_digit(10)).map(i64::from),
        )
    } else {
        (js_string(Some(first(row)?)), integer(&row[1]))
    };
    let timestamp = seconds
        .and_then(|n| chrono::DateTime::from_timestamp(n, 0))
        .map(|dt| dt.to_rfc3339_opts(chrono::SecondsFormat::Millis, true));
    Ok(json!({
        "__class":"ValetudoMapSnapshot", "metaData":{},
        "id":id, "timestamp":timestamp
    }))
}

fn iterations(o: &Value) -> i64 {
    integer(&o["iterations"]).unwrap_or(1)
}
fn segment_id(s: &Value) -> Result<i64> {
    integer(&s["id"]).ok_or(Error::Invalid("Invalid segment ID"))
}
fn point(p: &Value) -> Result<[i64; 2]> {
    let coord = |key: &str| p[key].as_f64().ok_or(Error::Invalid("Invalid coordinates"));
    Ok([
        (coord("x")? * 10.).floor() as i64,
        (51200. - coord("y")? * 10.).floor() as i64,
    ])
}
fn list(v: &Value) -> Result<&[Value]> {
    v.as_array()
        .map(Vec::as_slice)
        .ok_or(Error::Invalid("Expected array"))
}
fn restrictions(v: &Value) -> Result<Value> {
    let mut out = vec![];
    let mut count = 0;
    for (key, vertices) in [("virtualWalls", 2), ("restrictedZones", 4)] {
        for shape in list(&v[key])? {
            count += vertices;
            if count > 68 {
                return Err(Error::Invalid("Too many vertices to save"));
            }
            let kind = if vertices == 2 {
                1
            } else {
                match shape["type"].as_str() {
                    Some("regular") => 0,
                    Some("mop") => 2,
                    _ => return Err(Error::Invalid("Invalid zone type")),
                }
            };
            let mut params = vec![kind];
            for k in &["pA", "pB", "pC", "pD"][..vertices] {
                params.extend(point(&shape["points"][*k])?)
            }
            out.push(json!(params));
        }
    }
    Ok(Value::Array(out))
}

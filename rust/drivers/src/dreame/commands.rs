use super::*;
const HEARTBEAT: Duration = Duration::from_millis(700);

fn discrete_movement(input: &Value, speed: i64) -> Result<(i64, i64)> {
    match input.as_str() {
        Some("forward") => Ok((speed, 0)),
        Some("backward") => Ok((-speed, 0)),
        Some("rotate_clockwise") => Ok((0, -45)),
        Some("rotate_counterclockwise") => Ok((0, 45)),
        _ => Err(Error::Invalid("Invalid movementCommand.")),
    }
}

impl Dreame {
    pub fn set_camera_host(&mut self, host: impl CameraHost + 'static) -> Result<()> {
        let args = self
            .device
            .camera
            .as_ref()
            .ok_or(Error::Invalid("Model has no DuststreamingCapability"))?;
        self.camera = Some(Camera::with_args(
            host,
            args.iter().map(String::as_str).collect(),
        ));
        Ok(())
    }
    pub(crate) fn take_independent_camera(&mut self) -> Option<Camera> {
        self.camera.take_if(|camera| camera.independent())
    }
    pub fn camera(&mut self) -> Option<&mut Camera> {
        self.camera.as_mut()
    }
    fn camera_command(&mut self, cap: &CapabilityProfile, method: &str) -> Result<Value> {
        Camera::command(self.camera.as_mut(), cap, method).ok_or_else(|| {
            if method == "selfDestruct" {
                Error::Host(cap.name.clone())
            } else {
                Error::Unsupported(cap.name.clone(), method.into())
            }
        })
    }
    /// Open an obstacle image through an injected provider after validating the firmware path.
    pub fn obstacle_image<T>(
        &self,
        path: &str,
        open: impl FnOnce(&str) -> std::io::Result<T>,
    ) -> Result<Option<T>> {
        if self.capability("ObstacleImagesCapability").is_none() {
            return Err(Error::Invalid("No obstacle images capability"));
        }
        let Some(name) = path
            .strip_prefix("/data/record/")
            .and_then(|s| s.strip_suffix(".jpg"))
        else {
            return Ok(None);
        };
        let name = name.strip_prefix("ai_image/").unwrap_or(name);
        if name.split('_').count() > 2
            || !name
                .split('_')
                .all(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))
        {
            return Ok(None);
        }
        match open(path) {
            Ok(v) => Ok(Some(v)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(Error::Rejected(format!(
                "Unexpected error while trying to read obstacle image: {e}"
            ))),
        }
    }
    /// Wait for transport events, servicing the camera, map timer and manual heartbeat.
    pub async fn next_event(
        &mut self,
        events: &mut tokio::sync::mpsc::Receiver<Event>,
    ) -> Option<Event> {
        loop {
            if events.is_closed() && events.is_empty() {
                return None;
            }
            let now = Instant::now();
            if let Some(c) = self.camera() {
                c.tick()
            }
            if self.keep_alive.is_some_and(|t| t <= now) {
                self.keep_alive = Some(now + HEARTBEAT);
                if self.last_command.is_none_or(|t| t.elapsed() >= HEARTBEAT) {
                    self.remote(0, 0, false).await;
                }
            }
            if self.next_poll.is_some_and(|t| t <= now) {
                return Some(Event::PollMap);
            }
            let Some(next) = [
                self.next_poll,
                self.keep_alive,
                self.camera.as_ref().and_then(Camera::deadline),
            ]
            .into_iter()
            .flatten()
            .min() else {
                return events.recv().await;
            };
            tokio::select! {
                event = events.recv() => return event,
                _ = tokio::time::sleep_until(next) => {},
                () = Camera::receive(&mut self.camera) => {},
            }
        }
    }
    async fn remote(&mut self, velocity: i64, angle: i64, audio: bool) {
        let random = uuid::Uuid::new_v4().as_u128() % 1000;
        let command =
            json!({"spdv":velocity,"spdw":angle,"audio":audio.to_string(),"random":random});
        self.last_command = Some(Instant::now());
        self.notify_property(4, 15, json!(command.to_string()))
            .await;
    }
    pub(super) async fn disable_manual(&mut self) -> Result<Value> {
        if self.first {
            self.action(21, 2, json!([])).await?;
        }
        self.keep_alive = None;
        self.manual = false;
        if !self.first {
            self.action(4, 2, json!([])).await?;
        }
        Ok(Value::Null)
    }
    /// The original Gen2 discrete controller is exported separately. No Gen2 model
    /// registers it. It shares the remote session and heartbeat with vector control.
    pub async fn discrete_manual(&mut self, method: &str, args: &Value) -> Result<Value> {
        let name = if self.first {
            "ManualControlCapability"
        } else {
            "HighResolutionManualControlCapability"
        };
        let cap = self
            .capability(name)
            .ok_or_else(|| Error::Unsupported(name.into(), method.into()))?;
        match method {
            "getProperties" => Ok(
                json!({"supportedMovementCommands":["forward","backward","rotate_clockwise","rotate_counterclockwise"]}),
            ),
            "manualControl" if !self.first => {
                let (velocity, angle) = discrete_movement(&args[0], 250)?;
                self.remote(velocity, angle, false).await;
                Ok(Value::Null)
            }
            _ => self.manual_command(cap, method, &args[0]).await,
        }
    }

    async fn manual_command(
        &mut self,
        cap: &CapabilityProfile,
        method: &str,
        a: &Value,
    ) -> Result<Value> {
        match method {
            "manualControlActive" => return Ok(json!(self.manual)),
            "disableManualControl" => return self.disable_manual().await,
            "enableManualControl" | "manualControl" if self.first => {
                let (velocity, angle) = if method == "enableManualControl" {
                    (0, 0)
                } else {
                    discrete_movement(a, 180)?
                };
                let params = json!([
                    {"piid":1,"value":angle.to_string()},
                    {"piid":2,"value":velocity.to_string()}
                ]);
                self.action(21, 1, params).await?;
                if method == "enableManualControl" {
                    self.manual = true
                }
            }
            "enableManualControl" => {
                if !self.manual {
                    self.remote(0, 0, true).await;
                    self.manual = true;
                    self.keep_alive = Some(Instant::now() + HEARTBEAT)
                }
            }
            "manualControl" => {
                let round = |k: &str, f: f64| {
                    a[k].as_f64()
                        .map(|v| (v * f + 0.5).floor() as i64)
                        .ok_or(Error::Invalid("Invalid movement vector"))
                };
                self.remote(round("velocity", 300.)?, round("angle", -1.)?, false)
                    .await;
            }
            _ => return Err(Error::Unsupported(cap.name.clone(), method.into())),
        }
        Ok(Value::Null)
    }
    pub(super) async fn dock(&self, command: &str) -> Result<Value> {
        self.action(4, 4, json!([{"piid":10,"value":command}]))
            .await
    }
    async fn dock_trigger(&self, cmd: &str) -> Result<Value> {
        let start = cmd.ends_with(",1");
        if start
            && self.status()["value"] == "docked"
            && self
                .attributes
                .iter()
                .any(|a| a["__class"] == "DockStatusStateAttribute" && a["value"] == "pause")
        {
            self.action(4, 2, json!([])).await?;
        }
        self.dock(cmd).await?;
        if !start {
            self.action(4, 2, json!([])).await?;
        }
        Ok(Value::Null)
    }
    async fn cleanup(&self, mode: u8, args: &Value) -> Result<Value> {
        let a = &args[0];
        let raw = |kind: &str| {
            self.attr(kind)["metaData"]
                .get("rawValue")
                .filter(|v| !v.is_null())
                .cloned()
                .unwrap_or(json!(1))
        };
        let fan = raw("fan_speed");
        let water = raw("water_grade");
        let param = match mode {
            18 => {
                let count = args[1]["iterations"].as_u64().unwrap_or(1);
                let mut selects = vec![];
                for (i, s) in array(a)?.iter().enumerate() {
                    selects.push(json!([
                        map::id(s)?,
                        count,
                        fan,
                        water,
                        if self.device.new_order { 1 } else { i + 1 }
                    ]))
                }
                json!({"selects":selects}).to_string()
            }
            19 => {
                let mut areas = vec![];
                let zones = array(&a["zones"])?;
                if self.first && zones.is_empty() {
                    return Err(Error::Invalid("Expected a cleaning zone"));
                }
                for z in zones {
                    let mut coords = map::line(&z["points"]["pA"], &z["points"]["pC"])?;
                    if self.first {
                        return self
                            .start_mode(mode, coords.iter().map(text).collect::<Vec<_>>().join(","))
                            .await;
                    }
                    coords.extend([
                        json!(a["iterations"].as_u64().unwrap_or(1)),
                        fan.clone(),
                        water.clone(),
                    ]);
                    areas.push(coords)
                }
                json!({"areas":areas}).to_string()
            }
            23 => {
                let [x, y] = map::point(&a["coordinates"])?;
                json!({"tpoint":[[x,y,0,0]]}).to_string()
            }
            _ => return Err(Error::Invalid("Invalid cleaning mode")),
        };
        self.start_mode(mode, param).await
    }
    async fn start_mode(&self, mode: u8, param: String) -> Result<Value> {
        let (s, p) = if self.first { (18, 21) } else { (4, 10) };
        self.action(
            s,
            1,
            json!([{"piid":1,"value":mode},{"piid":p,"value":param}]),
        )
        .await
    }
    async fn select(&self, cap: &CapabilityProfile, a: &Value) -> Result<Value> {
        let value = a
            .as_str()
            .and_then(|name| cap.preset_value(name))
            .ok_or(Error::Invalid("Invalid Preset"))?;
        let (s, p) = match cap.name.as_str() {
            "FanSpeedControlCapability" => {
                if self.first {
                    (18, 6)
                } else {
                    (4, 4)
                }
            }
            "OperationModeControlCapability" => return self.write_packed(0, num(value)).await,
            _ if self.first => (18, 20),
            _ if self.packed_water() => return self.write_packed(16, num(value)).await,
            _ if self.device.poll.contains(&(28, 1)) => (28, 1),
            _ => (4, 5),
        };
        self.write_property(s, p, value.clone()).await
    }
    /// Invoke a registered capability using its original method and positional JSON arguments.
    pub async fn execute(&mut self, name: &str, method: &str, args: &Value) -> Result<Value> {
        let unsupported = || Error::Unsupported(name.into(), method.into());
        let cap = self.capability(name).ok_or_else(unsupported)?;
        if !args.is_array() {
            return Err(Error::Invalid("Expected positional arguments"));
        }
        let a = &args[0];
        match (name, method) {
            ("DuststreamingCapability", _) => self.camera_command(cap, method),
            (_, "getProperties") => Ok(cap.properties.clone()),
            ("MapSegmentationCapability", "getSegments") => Ok(crate::map::segments(&self.map)),
            ("CombinedVirtualRestrictionsCapability", "getVirtualRestrictions") => {
                Ok(crate::map::restrictions(&self.map))
            }
            (_, "getPresets") if !cap.presets.is_empty() => Ok(json!(cap.presets)),
            (
                "FanSpeedControlCapability"
                | "WaterUsageControlCapability"
                | "OperationModeControlCapability",
                "selectPreset",
            ) => self.select(cap, a).await,
            ("BasicControlCapability", "start" | "stop" | "pause" | "home") => {
                let (s, id) = match (self.first, method) {
                    (true, "start") => {
                        return self.action(18, 1, json!([{"piid":1,"value":2}])).await;
                    }
                    (true, "home") => (2, 1),
                    (true, _) => (18, 2),
                    (false, "start") => (2, 1),
                    (false, "pause") => (2, 2),
                    (false, "stop") => (4, 2),
                    _ => (3, 1),
                };
                self.action(s, id, json!([])).await
            }
            ("LocateCapability", "locate") => {
                self.action(if self.first { 17 } else { 7 }, 1, json!([]))
                    .await
            }
            ("SpeakerTestCapability", "playTestSound") => {
                if self.first {
                    self.action(17, 3, json!([])).await
                } else {
                    self.action(7, 2, json!([])).await
                }
            }
            ("SpeakerVolumeControlCapability", "getVolume") => {
                self.read_property(if self.first { 24 } else { 7 }, 1).await
            }
            ("SpeakerVolumeControlCapability", "setVolume") => {
                self.write_property(if self.first { 24 } else { 7 }, 1, a.clone())
                    .await
            }
            ("AutoEmptyDockManualTriggerCapability", "triggerAutoEmpty") => {
                self.action(15, 1, json!([])).await
            }
            ("MopDockCleanManualTriggerCapability", "startCleaning") => {
                self.dock_trigger("2,1").await
            }
            ("MopDockCleanManualTriggerCapability", "stopCleaning") => {
                self.dock_trigger("1,0").await
            }
            ("MopDockDryManualTriggerCapability", "startDrying") => self.dock_trigger("3,1").await,
            ("MopDockDryManualTriggerCapability", "stopDrying") => self.dock_trigger("3,0").await,
            ("MappingPassCapability", "startMapping") => {
                if cap.driver == "DreameMopMappingPassCapability"
                    && self.attr("mop")["attached"] != false
                {
                    return Err(Error::Invalid("The mop pads need to be detached"));
                }
                self.action(4, 1, json!([{"piid":1,"value":21}])).await
            }
            ("ZoneCleaningCapability", "start") => self.cleanup(19, args).await,
            ("MapSegmentationCapability", "executeSegmentAction") => self.cleanup(18, args).await,
            ("GoToLocationCapability", "goTo") => self.cleanup(23, args).await,
            ("ManualControlCapability" | "HighResolutionManualControlCapability", _) => {
                self.manual_command(cap, method, a).await
            }
            ("VoicePackManagementCapability", _) => self.voice(method, a).await,
            ("ConsumableMonitoringCapability", "getConsumables") => self.consumables().await,
            ("ConsumableMonitoringCapability", "resetConsumable") => {
                self.reset_consumable(args).await
            }
            ("CurrentStatisticsCapability" | "TotalStatisticsCapability", "getStatistics") => {
                self.statistics(name.starts_with("Total")).await
            }
            ("DoNotDisturbCapability", "getDndConfiguration" | "setDndConfiguration") => {
                self.dnd(method, a).await
            }
            ("QuirksCapability", "getQuirks") => self.quirks(cap).await,
            ("QuirksCapability", "setQuirkValue") => self.set_quirk(cap, args).await,
            ("WifiConfigurationCapability", "getWifiStatus") if !self.embedded => {
                Ok(self.client.standalone_wifi_status().await?)
            }
            ("WifiConfigurationCapability", "setWifiConfiguration") => {
                self.client.set_wifi_configuration(a).await?;
                Ok(Value::Null)
            }
            ("WifiConfigurationCapability", "getWifiStatus") => Ok(self
                .wifi
                .as_ref()
                .ok_or_else(|| Error::Host(name.into()))?
                .status()
                .await),
            ("WifiScanCapability", "scan") => Ok(self
                .wifi
                .as_mut()
                .ok_or_else(|| Error::Host(name.into()))?
                .scan()
                .await),
            (_, "isEnabled" | "enable" | "disable") => self.toggle(cap, method).await,
            (
                "MapResetCapability"
                | "MapSegmentEditCapability"
                | "MapSegmentRenameCapability"
                | "PendingMapChangeHandlingCapability"
                | "MapSegmentMaterialControlCapability"
                | "CombinedVirtualRestrictionsCapability"
                | "MapAnnotationsCapability",
                _,
            ) => self.map_command(cap, method, args).await,
            _ => self.setting(cap, method, a).await,
        }
    }
}

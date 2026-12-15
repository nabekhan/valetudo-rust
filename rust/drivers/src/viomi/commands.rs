use super::*;

impl Viomi {
    fn movement(&self) -> u8 {
        match self
            .attributes
            .iter()
            .find(|a| a["type"] == "operation_mode")
            .and_then(|a| a["value"].as_str())
        {
            Some("vacuum_and_mop") => 1,
            Some("vacuum") if self.outline => 2,
            Some("mop") => 3,
            _ => 0,
        }
    }
    async fn operate(&mut self, operation: Operation, pause: bool) -> Result<()> {
        match &operation {
            Operation::Zone => {
                self.send("set_mode", json!([3, if pause { 3 } else { 1 }]))
                    .await?;
            }
            Operation::Rooms(ids) => {
                let mut params = vec![
                    json!(self.movement()),
                    json!(if pause { 2 } else { 1 }),
                    json!(ids.len()),
                ];
                params.extend(ids.iter().copied().map(Value::from));
                self.send("set_mode_withroom", Value::Array(params)).await?;
            }
        }
        self.last = Some(operation);
        Ok(())
    }
    async fn basic(&mut self, method: &str) -> Result<()> {
        match (method, self.status(), self.last.as_ref()) {
            ("start", _, last) => {
                let op = last.cloned().unwrap_or_else(|| Operation::Rooms(vec![]));
                self.operate(op, false).await?;
            }
            ("pause", status, Some(last)) if status != Some("returning") => {
                self.operate(last.clone(), true).await?;
            }
            ("stop" | "pause", _, _) => {
                match self.status() {
                    Some("returning") => self.send("set_charge", json!([0])).await?,
                    Some("cleaning") => self.send("set_mode", json!([3, 0])).await?,
                    _ => self.send("set_mode", json!([0])).await?,
                };
                self.last = None;
            }
            ("home", Some("docked"), _) => {}
            ("home", _, _) => {
                self.send("set_charge", json!([1])).await?;
                self.last = None;
            }
            _ => return Err(Error::Invalid("Unknown basic control command")),
        }
        Ok(())
    }
    async fn repeat(&self, options: &Value) -> Result<()> {
        if options["iterations"] == 2 {
            self.send("set_repeat", json!([1])).await?;
        }
        Ok(())
    }
    async fn manual(&mut self, method: &str, arg: &Value) -> Result<Value> {
        let active = self.status() == Some("manual_control");
        match method {
            "manualControlActive" => return Ok(json!(active)),
            "manualControl" => {
                let direction = match arg.as_str() {
                    Some("forward") => 1,
                    Some("rotate_counterclockwise") => 2,
                    Some("rotate_clockwise") => 3,
                    Some("backward") => 4,
                    Some("ENTER_EXIT") => 10,
                    _ => return Err(Error::Invalid("Invalid movementCommand")),
                };
                self.send("set_direction", json!([direction])).await?;
            }
            "enableManualControl" | "disableManualControl" => {
                if active != (method == "enableManualControl") {
                    self.send("set_direction", json!([10])).await?;
                    self.poll_state().await?;
                }
            }
            _ => {
                return Err(Error::Unsupported(
                    "ManualControlCapability".into(),
                    method.into(),
                ));
            }
        }
        Ok(Value::Null)
    }

    /// Dispatch the original capability method with an array of positional arguments.
    pub async fn execute(&mut self, name: &str, method: &str, args: &Value) -> Result<Value> {
        let unsupported = || Error::Unsupported(name.into(), method.into());
        let cap = self.capability(name).ok_or_else(unsupported)?;
        if !args.is_array() {
            return Err(Error::Invalid("Expected positional arguments"));
        }
        let a = &args[0];
        match (name, method) {
            (_, "getProperties") => return Ok(cap.properties.clone()),
            (_, "getPresets") if !cap.presets.is_empty() => {
                return Ok(match self.presets.table(name) {
                    Some(table) => table.keys().map(|name| json!(name)).collect(),
                    None => json!(cap.presets),
                });
            }
            (_, "selectPreset") if !cap.presets.is_empty() => {
                let preset = a.as_str().ok_or(Error::Invalid("Invalid Preset"))?;
                let value = match self.presets.table(name) {
                    Some(table) => table.get(preset),
                    None => cap.preset_value(preset),
                }
                .ok_or(Error::Invalid("Invalid Preset"))?;
                // Water and fan share the same setter with disjoint wire values.
                let command = if name == "OperationModeControlCapability" {
                    "set_mop"
                } else {
                    "set_suction"
                };
                self.send(command, json!([value])).await?;
            }
            ("BasicControlCapability", "start" | "stop" | "pause" | "home") => {
                self.basic(method).await?
            }
            ("ManualControlCapability", _) => return self.manual(method, a).await,
            ("MapSegmentationCapability", "getSegments") => {
                return Ok(crate::map::segments(&self.map));
            }
            ("CombinedVirtualRestrictionsCapability", "getVirtualRestrictions") => {
                return Ok(crate::map::restrictions(&self.map));
            }
            ("MapSegmentationCapability", "executeSegmentAction") => {
                let ids = array(a)?
                    .iter()
                    .map(map::segment_id)
                    .collect::<Result<_>>()?;
                if !args[1].is_object() {
                    return Err(Error::Invalid("Missing segment options"));
                }
                self.repeat(&args[1]).await?;
                self.operate(Operation::Rooms(ids), false).await?;
            }
            ("ZoneCleaningCapability", "start") => {
                let payload = self.geometry("start zone cleaning")?.zones(&a["zones"])?;
                self.repeat(a).await?;
                self.send("set_uploadmap", json!([1])).await?;
                self.send("set_zone", payload).await?;
                self.operate(Operation::Zone, false).await?;
            }
            ("CombinedVirtualRestrictionsCapability", "setVirtualRestrictions") => {
                let payload = self.geometry("set virtual restrictions")?.restrictions(a)?;
                self.send("set_wall", payload).await?;
                self.schedule_map();
            }
            ("MapSegmentEditCapability", "joinSegments" | "splitSegment")
            | ("MapSegmentRenameCapability", "renameSegment") => self.edit(method, args).await?,
            ("MapResetCapability", "reset") => {
                self.send("set_resetmap", json!([])).await?;
                self.clear_map();
            }
            ("LocateCapability", "locate") | ("SpeakerTestCapability", "playTestSound") => {
                self.send("set_resetpos", json!([1])).await?;
            }
            ("SpeakerVolumeControlCapability", "getVolume") => {
                let res = self.send("get_prop", json!(["v_state"])).await?;
                let value =
                    numeric(&res[0]).ok_or(Error::Invalid("Invalid volume returned by vacuum"))?;
                return Ok(number(value * 10.));
            }
            ("SpeakerVolumeControlCapability", "setVolume") => {
                let value = numeric(a).ok_or(Error::Invalid("Invalid volume"))?;
                self.send(
                    "set_voice",
                    json!([u8::from(value != 0.), (value / 10. + 0.5).floor() as i64]),
                )
                .await?;
            }
            ("DoNotDisturbCapability", "getDndConfiguration") => {
                let res = self.send("get_notdisturb", json!([])).await?;
                let time = |index: usize| {
                    let mut fields = json!({});
                    if let Some(hour) = res.get(index) {
                        fields["hour"] = hour.clone();
                    }
                    if let Some(minute) = res.get(index + 1) {
                        fields["minute"] = minute.clone();
                    }
                    fields
                };
                return Ok(
                    json!({"__class":"ValetudoDNDConfiguration","metaData":{},"enabled":res[0]==1,
                    "start":time(1),"end":time(3)}),
                );
            }
            ("DoNotDisturbCapability", "setDndConfiguration") => {
                if !a["start"].is_object() || !a["end"].is_object() {
                    return Err(Error::Invalid("Missing DND times"));
                }
                return self
                    .send(
                        "set_notdisturb",
                        json!([
                            u8::from(a["enabled"] == true),
                            a["start"]["hour"],
                            a["start"]["minute"],
                            a["end"]["hour"],
                            a["end"]["minute"]
                        ]),
                    )
                    .await;
            }
            ("CleanRouteControlCapability", "getRoute") => {
                let res = self.send("get_prop", json!(["mop_route"])).await?;
                if !res.as_array().is_some_and(|v| v.len() == 1) {
                    return Err(Error::Rejected(format!(
                        "Received invalid response: {}",
                        wire_text(&res)
                    )));
                }
                return Ok(json!(if res[0] == 1 { "deep" } else { "normal" }));
            }
            ("CleanRouteControlCapability", "setRoute") => {
                self.send("set_moproute", json!([u8::from(a == "deep")]))
                    .await?;
                tokio::time::sleep(Duration::from_secs(6)).await;
            }
            ("VoicePackManagementCapability", _) => return self.voice(method, a).await,
            ("CurrentStatisticsCapability", "getStatistics") => return self.statistics().await,
            ("ConsumableMonitoringCapability", "getConsumables") => {
                return self.consumables().await;
            }
            ("ConsumableMonitoringCapability", "resetConsumable") => {
                self.reset_consumable(a, &args[1]).await?
            }
            ("PersistentMapControlCapability", "isEnabled" | "enable" | "disable") => {
                return self.persistence(method).await;
            }
            ("CarpetModeControlCapability", "isEnabled" | "enable" | "disable") => {
                return self.carpet_mode(method).await;
            }
            ("QuirksCapability", "getQuirks") => return self.quirks(cap).await,
            ("QuirksCapability", "setQuirkValue") => return self.set_quirk(cap, a, &args[1]).await,
            ("WifiConfigurationCapability", "setWifiConfiguration") => {
                self.client.set_wifi_configuration(a).await?
            }
            ("WifiConfigurationCapability", "getWifiStatus") if !self.embedded => {
                return Ok(self.client.standalone_wifi_status().await?);
            }
            ("WifiConfigurationCapability", "getWifiStatus") => {
                return Ok(self
                    .wifi
                    .as_ref()
                    .ok_or(Error::WifiUnavailable)?
                    .status()
                    .await);
            }
            ("WifiScanCapability", "scan") => {
                return Ok(self
                    .wifi
                    .as_mut()
                    .ok_or(Error::WifiUnavailable)?
                    .scan()
                    .await);
            }
            _ => return Err(unsupported()),
        }
        Ok(Value::Null)
    }
}
fn number(v: f64) -> Value {
    if v.fract() == 0. {
        json!(v as i64)
    } else {
        json!(v)
    }
}
fn wire_text(v: &Value) -> String {
    if let Some(values) = v.as_array() {
        values.iter().map(text).collect::<Vec<_>>().join(",")
    } else {
        text(v)
    }
}

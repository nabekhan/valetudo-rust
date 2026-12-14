use super::*;

impl Midea {
    async fn basic(&mut self, method: &str) -> Result<()> {
        let paused = self.status() == Some("paused");
        if self.legacy {
            match method {
                "start" if paused => self.legacy_set(0x1c, &[0]).await?,
                "start" => {
                    self.legacy_set(
                        2,
                        &[
                            0,
                            2,
                            0,
                            8,
                            self.raw("fan_speed", 1),
                            0,
                            self.raw("water_grade", 1),
                            0,
                            0,
                        ],
                    )
                    .await?
                }
                "stop" => self.legacy_set(3, &[]).await?,
                "pause" => self.legacy_set(0x1b, &[]).await?,
                "home" => self.legacy_set(1, &[]).await?,
                _ => return Err(Error::Invalid("Unknown basic control command")),
            }
        } else {
            let mode = match method {
                "start" if paused => 6,
                "start" => 4,
                "stop" => 7,
                "pause" => 5,
                "home" => 1,
                _ => return Err(Error::Invalid("Unknown basic control command")),
            };
            self.set(1, &[mode]).await?;
        }
        self.poll_state().await
    }
    async fn preset_command(&mut self, cap: &CapabilityProfile, a: &Value) -> Result<()> {
        let raw = a
            .as_str()
            .and_then(|p| cap.preset_value(p))
            .ok_or(Error::Invalid("Invalid Preset"))?;
        let (key, code, message) = match cap.name.as_str() {
            "FanSpeedControlCapability" => ("fan_level", 0x50, "Fan speed change failed"),
            "WaterUsageControlCapability" => ("water_level", 0x51, "Water grade change failed"),
            // The original optimistic operation-mode update changes dock status.
            "OperationModeControlCapability" => (
                if self.legacy {
                    "elevator_switch"
                } else {
                    "station_work_status"
                },
                0x58,
                "Operation mode change failed",
            ),
            _ => return Err(Error::Invalid("Invalid Preset")),
        };
        if !self.legacy {
            self.checked_set(code, &[byte(raw)?], message).await?
        } else if code == 0x58 {
            self.legacy_set(0x45, &[u8::from(raw == true)]).await?
        } else {
            let fan = if code == 0x50 {
                byte(raw)?
            } else {
                self.raw("fan_speed", 1)
            };
            let water = if code == 0x51 {
                byte(raw)?
            } else {
                self.raw("water_grade", 1)
            };
            self.legacy_set(4, &[fan, 0, water, 1]).await?;
        }
        self.apply(&json!({(key):raw}));
        Ok(())
    }
    async fn statistics(&mut self) -> Result<Value> {
        self.poll_state().await?;
        let timestamp = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
        let mut points = Vec::with_capacity(2);
        for (kind, value) in ["time", "area"].into_iter().zip(self.statistics) {
            let mut point = json!({
                "__class": "ValetudoDataPoint", "metaData": {},
                "type": kind, "timestamp": timestamp
            });
            if let Some(n) = value {
                point["value"] = json!(n);
            }
            points.push(point);
        }
        Ok(Value::Array(points))
    }

    /// Dispatch a registered capability with the original positional arguments.
    pub async fn execute(&mut self, name: &str, method: &str, args: &Value) -> Result<Value> {
        let cap = self
            .capability(name)
            .ok_or_else(|| Error::Unsupported(name.into(), method.into()))?;
        if !args.is_array() {
            return Err(Error::Invalid("Expected positional arguments"));
        }
        let a = &args[0];
        match (name, method) {
            ("DuststreamingCapability", _) => return self.camera_command(cap, method),
            (_, "getProperties") => return Ok(cap.properties.clone()),
            (_, "getPresets") if !cap.presets.is_empty() => return Ok(json!(cap.presets)),
            (_, "selectPreset") if !cap.presets.is_empty() => self.preset_command(cap, a).await?,
            ("BasicControlCapability", _) => self.basic(method).await?,
            ("CurrentStatisticsCapability", "getStatistics") => return self.statistics().await,
            ("LocateCapability", "locate") => {
                let data = if self.legacy {
                    vec![0x35, 7, 0, 0, 0, 0, 0]
                } else {
                    payload(0x57, &[])
                };
                self.exchange(3, &data).await?;
            }
            ("SpeakerTestCapability", "playTestSound") => {
                if !self.embedded {
                    return Err(Error::Invalid("Only possible when embedded"));
                }
                let _ = self
                    .speaker
                    .as_ref()
                    .ok_or(Error::Host("mp3aplay /oem/sound/2.mp3"))?()
                .await;
            }
            ("SpeakerVolumeControlCapability", "getVolume") => {
                return Ok(self.status_dto().await?["voice_level"].clone());
            }
            ("SpeakerVolumeControlCapability", "setVolume") => {
                let value = byte(a)?;
                if self.legacy {
                    self.legacy_set(10, &[value]).await?
                } else {
                    // Modern firmware typically does not acknowledge this command.
                    self.client
                        .background(&Packet::vacuum(2, &payload(0x93, &[value])))?;
                }
            }
            ("DoNotDisturbCapability", "getDndConfiguration") => {
                let mut dto = self.action(0x90).await?;
                if dto.get("enabled").is_none() {
                    return Err(Error::Invalid(
                        "Failed to parse DND configuration response.",
                    ));
                }
                dto["__class"] = json!("ValetudoDNDConfiguration");
                dto["metaData"] = json!({});
                return Ok(dto);
            }
            ("DoNotDisturbCapability", "setDndConfiguration") => {
                let data = [
                    u8::from(a["enabled"] == true),
                    byte(&a["start"]["hour"])?,
                    byte(&a["start"]["minute"])?,
                    byte(&a["end"]["hour"])?,
                    byte(&a["end"]["minute"])?,
                ];
                if self.legacy {
                    self.legacy_set(6, &data).await?
                } else {
                    self.set(0x92, &data).await?
                }
            }
            ("WifiConfigurationCapability", "getWifiStatus") => {
                return Ok(self
                    .wifi
                    .as_ref()
                    .ok_or(Error::Host("wlan0"))?
                    .status()
                    .await);
            }
            ("WifiScanCapability", "scan") => {
                return Ok(self.wifi.as_mut().ok_or(Error::Host("wlan0"))?.scan().await);
            }
            ("WifiConfigurationCapability", "setWifiConfiguration") => {
                let creds = &a["credentials"];
                let (Some(ssid), Some("wpa2_psk"), Some(password)) = (
                    a["ssid"].as_str(),
                    creds["type"].as_str(),
                    creds["typeSpecificSettings"]["password"].as_str(),
                ) else {
                    return Err(Error::Invalid("Invalid wifiConfig"));
                };
                let address = self
                    .provisioning_address
                    .ok_or(Error::Host("provisioning peer"))?;
                msmart::provision(address, ssid, password).await?
            }
            ("MapSegmentationCapability", "getSegments") => {
                return Ok(crate::map::segments(&self.map));
            }
            ("CombinedVirtualRestrictionsCapability", "getVirtualRestrictions") => {
                return Ok(crate::map::restrictions(&self.map));
            }
            ("MapSegmentationCapability", "executeSegmentAction") => {
                self.clean_segments(a, &args[1]).await?
            }
            ("ZoneCleaningCapability", "start") => self.zones(a).await?,
            ("MappingPassCapability", "startMapping") => self.mapping_pass().await?,
            ("MapResetCapability", "reset") => self.reset_map().await?,
            ("MapSegmentRenameCapability", "renameSegment") => self.rename(a, &args[1]).await?,
            ("CombinedVirtualRestrictionsCapability", "setVirtualRestrictions") => {
                self.set_restrictions(a).await?
            }
            ("MapSegmentEditCapability", "joinSegments" | "splitSegment")
            | ("MapSegmentMaterialControlCapability", "setMaterial") => {
                self.edit(method, args).await?
            }
            ("QuirksCapability", "getQuirks") => return self.quirks(cap).await,
            ("QuirksCapability", "setQuirkValue") => {
                self.set_quirk(cap, &text(a), &text(&args[1])).await?
            }
            _ => return self.setting(cap, method, a).await,
        }
        Ok(Value::Null)
    }
}

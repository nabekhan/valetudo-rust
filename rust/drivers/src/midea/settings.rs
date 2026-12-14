use super::*;

const INVALID: Error = Error::Invalid("Invalid response from robot");
fn switch(driver: &str) -> Option<(&'static str, u8)> {
    Some(match driver {
        "MideaKeyLockCapabilityV2" => ("child_lock_enabled", 1),
        "MideaMopDockMopAutoDryingControlCapability" => ("mop_auto_dry_switch", 0x14),
        "MideaMopExtensionControlCapability" => ("mop_extend_switch", 0x26),
        "MideaMopExtensionFurnitureLegHandlingControlCapability" => {
            ("furniture_legs_cleaning_switch", 0x2f)
        }
        "MideaMopTwistControlCapabilityV1" => ("tail_sweep_clean_switch", 0x16),
        "MideaMopTwistControlCapabilityV2" => ("gap_deep_cleaning_switch", 0x2e),
        "MideaPetObstacleAvoidanceControlCapability" => ("pet_mode_switch", 0x0e),
        "MideaCameraLightControlCapability" => ("camera_led_switch", 0x0b),
        "MideaCollisionAvoidantNavigationControlCapability" => ("edge_deep_vacuum_switch", 0x31),
        "MideaObstacleImagesCapability" => ("obstacle_image_upload_switch", 0x35),
        "MideaObstacleAvoidanceControlCapability" => ("ai_avoidance_switch", 0x2c),
        _ => return None,
    })
}

impl Midea {
    pub(super) async fn carpet(&self) -> Result<(u8, u8)> {
        let dto = self.action(0xab).await?;
        Ok((
            byte(&dto["carpet_behavior"]).map_err(|_| INVALID)?,
            byte(&dto["parameter_bitfield"])?,
        ))
    }
    pub(super) async fn carpet_bit(&self, mask: u8, on: bool) -> Result<()> {
        let (mode, bits) = self.carpet().await?;
        self.set(0x5e, &[mode, if on { bits | mask } else { bits & !mask }])
            .await
    }
    async fn toggle(&self, cap: &CapabilityProfile, method: &str) -> Result<Value> {
        let read = method == "isEnabled";
        let on = method == "enable";
        let b = u8::from(on);
        match cap.driver.as_str() {
            "MideaCarpetModeControlCapabilityV3" => {
                if read {
                    return Ok(json!(self.carpet().await?.1 & 4 != 0));
                }
                self.carpet_bit(4, on).await?;
            }
            "MideaCarpetModeControlCapabilityV1" | "MideaCarpetModeControlCapabilityV2" => {
                if read {
                    return Ok(json!(self.status_dto().await?["carpet_switch"] == 1));
                }
                if self.legacy {
                    self.legacy_set(0x0c, &[b]).await?
                } else {
                    self.set(0x52, &[b]).await?
                }
            }
            "MideaPersistentMapControlCapabilityV1" => {
                if read {
                    let frame = self.exchange(3, &[0x35, 0x10]).await?;
                    return Ok(json!(Packet::decode(&frame)?.payload.get(2) == Some(&1)));
                }
                self.legacy_set(0x12, &[b]).await?
            }
            "MideaKeyLockCapabilityV1" => {
                if read {
                    return Ok(self.status_dto().await?["child_lock_enabled"].clone());
                }
                self.legacy_set(0x32, &[b]).await?
            }
            driver => {
                let Some((field, id)) = switch(driver) else {
                    return Err(Error::Unsupported(cap.name.clone(), method.into()));
                };
                if read {
                    return Ok(self.status_dto().await?[field].clone());
                }
                if id == 0x2c && on && self.status_dto().await?["ai_recognition_switch"] == false {
                    self.set(0x9c, &[0xf, 1]).await?
                }
                self.set(0x9c, &[id, b]).await?
            }
        }
        Ok(Value::Null)
    }
    async fn interval_setting(
        &self,
        cap: &CapabilityProfile,
        method: &str,
        a: &Value,
    ) -> Result<Value> {
        let frequent = !cap.driver.ends_with("V2");
        if method == "getInterval" {
            let dto = self.status_dto().await?;
            return Ok(json!(if dto["dustTimes"] == 0 {
                "off"
            } else if frequent && dto["frequent_auto_empty"] == true {
                "frequent"
            } else if dto["dustTimes"].as_u64().unwrap_or(0) > 1 {
                "infrequent"
            } else {
                "normal"
            }));
        }
        let val = match a.as_str() {
            Some("off") => 0,
            Some("infrequent") => 3,
            Some("frequent") if frequent => 1,
            Some("normal") => 1,
            _ => return Err(Error::Invalid("Invalid interval")),
        };
        let flag = u8::from(a == "frequent");
        if self.legacy {
            self.legacy_set(0x25, &[5, flag]).await?;
            self.legacy_set(0x25, &[2, val]).await?;
        } else {
            if frequent {
                self.set(0x9c, &[0x33, flag]).await?
            }
            self.set(0x56, &[1, val]).await?;
        }
        Ok(Value::Null)
    }
    pub(super) async fn setting(
        &self,
        cap: &CapabilityProfile,
        method: &str,
        a: &Value,
    ) -> Result<Value> {
        let option = a.as_str().unwrap_or_default();
        match (cap.name.as_str(), method) {
            (_, "enable" | "disable" | "isEnabled") => return self.toggle(cap, method).await,
            ("AutoEmptyDockAutoEmptyIntervalControlCapability", "getInterval" | "setInterval") => {
                return self.interval_setting(cap, method, a).await;
            }
            ("AutoEmptyDockManualTriggerCapability", "triggerAutoEmpty") => {
                if self.legacy {
                    self.legacy_set(0x25, &[1]).await?
                } else {
                    self.set(0x5a, &[2, 1]).await?
                }
            }
            ("MopDockCleanManualTriggerCapability", "startCleaning") => {
                self.set(0x5a, &[1, 1]).await?
            }
            ("MopDockCleanManualTriggerCapability", "stopCleaning") => {
                self.set(0x5a, &[0, 0]).await?
            }
            ("MopDockDryManualTriggerCapability", "startDrying" | "stopDrying") => {
                self.set(0x5c, &[u8::from(method == "startDrying")]).await?
            }
            ("AutoEmptyDockAutoEmptyDurationControlCapability", "getDuration") => {
                let raw = &self.status_dto().await?["collect_dust_mode"];
                let unit = if self.legacy { 10 } else { 1 };
                return Ok(json!(match raw.as_u64() {
                    Some(n) if n == unit => "short",
                    Some(n) if n == 2 * unit => "medium",
                    Some(n) if n == 3 * unit => "long",
                    _ =>
                        return Err(Error::Rejected(format!(
                            "Received invalid value {}",
                            text(raw)
                        ))),
                }));
            }
            ("AutoEmptyDockAutoEmptyDurationControlCapability", "setDuration") => {
                let v = match option {
                    "short" => 1,
                    "medium" => 2,
                    "long" => 3,
                    _ => {
                        return Err(Error::Rejected(format!(
                            "Received invalid duration {option}"
                        )));
                    }
                };
                if self.legacy {
                    self.legacy_set(0x25, &[3, v * 10]).await?
                } else {
                    self.set(0xc7, &[v]).await?
                }
            }
            ("MopDockMopDryingTimeControlCapability", "getDuration") => {
                let dto = self.action(0x94).await?;
                if dto.get("time_remaining").is_none() {
                    return Err(INVALID);
                }
                return Ok(json!(match byte(&dto["mode"])? {
                    5 => "2h",
                    6 => "3h",
                    7 => "cold",
                    n => return Err(Error::Rejected(format!("Received invalid value {n}"))),
                }));
            }
            ("MopDockMopDryingTimeControlCapability", "setDuration") => {
                let v = match option {
                    "2h" => 5,
                    "3h" => 6,
                    "cold" => 7,
                    _ => return Err(Error::Rejected(format!("Invalid value: {}", text(a)))),
                };
                self.set(0x9b, &[v]).await?
            }
            ("MopDockMopWashTemperatureControlCapability", "getTemperature") => {
                return Ok(json!(
                    match self.status_dto().await?["hot_water_wash_mode"].as_u64() {
                        Some(1) => "hot",
                        Some(2) => "warm",
                        _ => "cold",
                    }
                ));
            }
            ("MopDockMopWashTemperatureControlCapability", "setTemperature") => {
                let v = match option {
                    "cold" => 0,
                    "hot" => 1,
                    "warm" => 2,
                    _ => return Err(Error::Invalid("Unsupported temperature")),
                };
                self.checked_set(0xc5, &[v], "Failed to set mop wash temperature.")
                    .await?
            }
            ("CleanRouteControlCapability", "getRoute") => {
                return Ok(json!(
                    match self.action(0xaa).await?["route_type"].as_u64() {
                        Some(0) => "quick",
                        Some(1) => "normal",
                        Some(2) => "deep",
                        _ => return Err(INVALID),
                    }
                ));
            }
            ("CleanRouteControlCapability", "setRoute") => {
                let v = match option {
                    "quick" => 0,
                    "normal" => 1,
                    "deep" => 2,
                    _ => {
                        return Err(Error::Rejected(format!(
                            "Invalid clean route value: {option}"
                        )));
                    }
                };
                self.set(0xc9, &[0, v]).await?
            }
            ("CarpetSensorModeControlCapability", "getMode") => {
                if cap.driver.ends_with("V1") {
                    return Ok(json!(
                        if self.status_dto().await?["carpet_evade_switch"] == true {
                            "avoid"
                        } else {
                            "off"
                        }
                    ));
                }
                return Ok(json!(match self.carpet().await?.0 {
                    0 | 3 => "avoid",
                    1 => "off",
                    2 => "lift",
                    n => return Err(Error::Rejected(format!("Received invalid mode {n}"))),
                }));
            }
            ("CarpetSensorModeControlCapability", "setMode") => {
                let invalid = || Error::Rejected(format!("Received invalid mode {option}"));
                if cap.driver.ends_with("V1") {
                    let v = match option {
                        "off" => 0,
                        "avoid" => 1,
                        _ => return Err(invalid()),
                    };
                    self.set(0x9c, &[7, v]).await?
                } else {
                    let (_, bits) = self.carpet().await?;
                    let v = match option {
                        "off" => 1,
                        "lift" => 2,
                        "avoid" => 3,
                        _ => return Err(invalid()),
                    };
                    self.set(0x5e, &[v, bits]).await?
                }
            }
            _ => return Err(Error::Unsupported(cap.name.clone(), method.into())),
        }
        Ok(Value::Null)
    }
}

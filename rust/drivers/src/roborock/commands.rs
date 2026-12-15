use super::*;

impl Roborock {
    /// Invoke a registered Valetudo capability with positional arguments.
    /// Void operations return JSON null. Transport errors retain the native reply.
    pub async fn execute(&mut self, name: &str, method: &str, args: &Value) -> Result<Value> {
        let unsupported = || Error::Unsupported(name.into(), method.into());
        let cap = self.capability(name).ok_or_else(unsupported)?;
        if !args.is_array() {
            return Err(Error::Invalid("Expected positional arguments"));
        }
        let a = &args[0];
        match (name, method) {
            ("DuststreamingCapability", _) => self.camera_command(method, cap),
            (_, "getProperties") => Ok(cap.properties.clone()),
            ("MapSegmentationCapability", "getSegments") => Ok(crate::map::segments(&self.map)),
            ("CombinedVirtualRestrictionsCapability", "getVirtualRestrictions") => {
                Ok(crate::map::restrictions(&self.map))
            }
            ("FanSpeedControlCapability" | "WaterUsageControlCapability", "getPresets") => {
                Ok(json!(cap.presets))
            }
            ("BasicControlCapability", "start" | "stop" | "pause" | "home") => {
                let status = self.status();
                let resume = status["value"] == "paused" && status["flag"] == "resumable";
                let cmd = match method {
                    "start" if resume && status["metaData"]["zoned"] == true => {
                        "resume_zoned_clean"
                    }
                    "start" if resume && status["metaData"]["segment_cleaning"] == true => {
                        "resume_segment_clean"
                    }
                    "start" => "app_start",
                    "stop" => "app_stop",
                    "pause" => "app_pause",
                    _ => "app_charge",
                };
                self.write(cmd, json!([])).await
            }
            ("FanSpeedControlCapability" | "WaterUsageControlCapability", "selectPreset") => {
                let value = a
                    .as_str()
                    .and_then(|p| cap.preset_value(p))
                    .ok_or(Error::Invalid("Invalid Preset"))?;
                let cmd = if name == "FanSpeedControlCapability" {
                    "set_custom_mode"
                } else {
                    "set_water_box_custom_mode"
                };
                self.write(cmd, json!([value])).await
            }
            ("LocateCapability", "locate") => self.write("find_me", json!([])).await,
            ("SpeakerTestCapability", "playTestSound") => {
                self.write("test_sound_volume", json!([])).await
            }
            ("SpeakerVolumeControlCapability", "getVolume") => {
                Ok(self.read("get_sound_volume").await?[0].clone())
            }
            ("SpeakerVolumeControlCapability", "setVolume") => {
                self.write("change_sound_volume", json!([a])).await
            }
            ("VoicePackManagementCapability", _) => self.voice(method, a).await,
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
            ("DoNotDisturbCapability", "getDndConfiguration" | "setDndConfiguration") => {
                self.dnd(method, a).await
            }
            ("TotalStatisticsCapability" | "CurrentStatisticsCapability", "getStatistics") => {
                self.statistics(name == "CurrentStatisticsCapability").await
            }
            ("ConsumableMonitoringCapability", "getConsumables" | "resetConsumable") => {
                self.consumables(cap, (method == "resetConsumable").then_some(args))
                    .await
            }
            ("QuirksCapability", "getQuirks") => self.quirks(cap).await,
            ("QuirksCapability", "setQuirkValue") => self.set_quirk(cap, args).await,
            ("HighResolutionManualControlCapability", _) => {
                let limit = if self.profile().implementation == "RoborockV1ValetudoRobot" {
                    0.29
                } else {
                    1.0
                };
                self.manual
                    .execute(&self.client, method, a, Some(limit))
                    .await
            }
            ("MappingPassCapability", "startMapping") => {
                self.write("app_start_build_map", json!([])).await
            }
            ("AutoEmptyDockManualTriggerCapability", "triggerAutoEmpty") => {
                self.write("app_start_collect_dust", json!([])).await
            }
            ("MopDockCleanManualTriggerCapability", "startCleaning" | "stopCleaning") => {
                self.write(
                    if method == "startCleaning" {
                        "app_start_wash"
                    } else {
                        "app_stop_wash"
                    },
                    json!([]),
                )
                .await
            }
            ("MopDockDryManualTriggerCapability", "startDrying" | "stopDrying") => {
                self.write(
                    "app_set_dryer_status",
                    json!({"status":i32::from(method=="startDrying")}),
                )
                .await
            }
            ("AutoEmptyDockAutoEmptyIntervalControlCapability", "getInterval") => {
                let v = self.read("get_dust_collection_switch_status").await?;
                Ok(json!(if v["status"] == 1 { "normal" } else { "off" }))
            }
            ("AutoEmptyDockAutoEmptyIntervalControlCapability", "setInterval") => {
                self.write(
                    "set_dust_collection_switch_status",
                    json!({"status":i32::from(a=="normal")}),
                )
                .await
            }
            ("AutoEmptyDockAutoEmptyDurationControlCapability", "getDuration") => {
                let r = self.read("get_dust_collection_mode").await?;
                let duration = match numeric_code(&r["mode"]) {
                    Some(0) => "auto",
                    Some(1) => "short",
                    Some(2) => "medium",
                    Some(4) => "long",
                    _ => {
                        return Err(Error::Rejected(format!(
                            "Received invalid value {}",
                            js_string(r.get("mode"))
                        )));
                    }
                };
                Ok(json!(duration))
            }
            ("AutoEmptyDockAutoEmptyDurationControlCapability", "setDuration") => {
                let mode = match a.as_str() {
                    Some("auto") => 0,
                    Some("short") => 1,
                    Some("medium") => 2,
                    Some("long") => 4,
                    _ => {
                        return Err(Error::Rejected(format!(
                            "Invalid value {}",
                            js_string(args.get(0))
                        )));
                    }
                };
                self.call("set_dust_collection_mode", json!({"mode":mode}))
                    .await
            }
            ("MopDockMopDryingTimeControlCapability", "getDuration") => {
                let v = self.read("app_get_dryer_setting").await?;
                if !v.is_null() && v["on"].is_null() {
                    return Err(Error::Rejected(format!(
                        "Cannot read properties of {} (reading 'dry_time')",
                        js_string(v.get("on"))
                    )));
                }
                let duration = &v["on"]["dry_time"];
                let secs = if duration.is_null() {
                    0.
                } else {
                    duration
                        .as_f64()
                        .or_else(|| duration.as_str()?.parse().ok())
                        .unwrap_or(f64::NAN)
                };
                Ok(json!(if secs <= 7200. {
                    "2h"
                } else if secs <= 10800. {
                    "3h"
                } else {
                    "4h"
                }))
            }
            ("MopDockMopDryingTimeControlCapability", "setDuration") => {
                let hours = match a.as_str() {
                    Some("2h") => 2,
                    Some("3h") => 3,
                    Some("4h") => 4,
                    _ => return Err(Error::Invalid("Invalid duration")),
                };
                self.call(
                    "app_set_dryer_setting",
                    json!({"on":{"dry_time":hours*3600}}),
                )
                .await
            }
            ("CleanRouteControlCapability", "getRoute") => {
                Ok(json!(if self.read("get_mop_mode").await?[0] == 301 {
                    "deep"
                } else {
                    "normal"
                }))
            }
            ("CleanRouteControlCapability", "setRoute") => {
                self.write("set_mop_mode", json!([if a == "deep" { 301 } else { 300 }]))
                    .await
            }
            ("CarpetSensorModeControlCapability", "getMode") => {
                let r = self.read("get_carpet_clean_mode").await?;
                Ok(json!(match r[0]["carpet_clean_mode"].as_i64() {
                    Some(0) => "avoid",
                    Some(1 | 3) => "lift",
                    _ => "off",
                }))
            }
            ("CarpetSensorModeControlCapability", "setMode") => {
                let mode = match a.as_str() {
                    Some("off") => 2,
                    Some("avoid") => 0,
                    Some("lift") if self.profile().implementation.starts_with("RoborockS8") => 3,
                    Some("lift") => 1,
                    _ => {
                        return Err(Error::Rejected(format!(
                            "Received invalid mode {}",
                            js_string(args.get(0))
                        )));
                    }
                };
                self.call("set_carpet_clean_mode", json!({"carpet_clean_mode":mode}))
                    .await
            }
            ("PersistentMapControlCapability", _) => self.map_command(cap, method, args).await,
            (_, "isEnabled" | "enable" | "disable") => self.toggle(name, method).await,
            _ => self.map_command(cap, method, args).await,
        }
    }

    async fn toggle(&self, name: &str, method: &str) -> Result<Value> {
        let read = method == "isEnabled";
        let flag = i32::from(method == "enable");
        let (get, set, key) = match name {
            "CarpetModeControlCapability" => {
                let r = self.read("get_carpet_mode").await?;
                let previous = first(&r)?;
                if read {
                    return Ok(previous["enable"].clone());
                }
                let mut params = json!({"enable":flag});
                for k in [
                    "stall_time",
                    "current_low",
                    "current_high",
                    "current_integral",
                ] {
                    if let Some(v) = previous.get(k) {
                        params[k] = v.clone();
                    }
                }
                return self.write("set_carpet_mode", json!([params])).await;
            }
            "ObstacleAvoidanceControlCapability" | "PetObstacleAvoidanceControlCapability" => {
                let r = self.read("get_camera_status").await?;
                let bits = match r.as_array().map(Vec::as_slice) {
                    Some([n]) => integer(n),
                    _ => integer(&r),
                }
                .unwrap_or_default()
                    & 3;
                let mask = if name.starts_with("Pet") { 2 } else { 1 };
                if read {
                    return Ok(json!(bits & mask != 0));
                }
                let new = if flag == 1 { bits | mask } else { bits & !mask };
                return self.write("set_camera_status", json!([new])).await;
            }
            "KeyLockCapability" => (
                "get_child_lock_status",
                "set_child_lock_status",
                "lock_status",
            ),
            "CollisionAvoidantNavigationControlCapability" => (
                "get_collision_avoid_status",
                "set_collision_avoid_status",
                "status",
            ),
            "FloorMaterialDirectionAwareNavigationControlCapability" => (
                "get_clean_follow_ground_material_status",
                "set_clean_follow_ground_material_status",
                "status",
            ),
            "MopDockMopAutoDryingControlCapability" => {
                ("app_get_dryer_setting", "app_set_dryer_setting", "status")
            }
            _ => return Err(Error::Unsupported(name.into(), method.into())),
        };
        if read {
            Ok(json!(self.read(get).await?[key] == 1))
        } else {
            self.write(set, json!({(key):flag})).await
        }
    }

    async fn dnd(&self, method: &str, a: &Value) -> Result<Value> {
        let offset = i64::from(
            self.timezone_offset
                .unwrap_or_else(|| chrono::Local::now().offset().utc_minus_local() / 60),
        );
        if method == "getDndConfiguration" {
            let result = self.read("get_dnd_timer").await?;
            let v = first(&result)?;
            // Missing fields yield NaN in the firmware adapter. The hour
            // is coerced to int32, while JSON serializes the minute as null.
            let time = |k: &str| {
                convert_time(&v[format!("{k}_hour")], &v[format!("{k}_minute")], offset)
                    .unwrap_or_else(|_| json!({"hour":0,"minute":null}))
            };
            Ok(json!({
                "__class":"ValetudoDNDConfiguration", "metaData":{},
                "enabled":v["enabled"]==1,
                "start":time("start"), "end":time("end")
            }))
        } else if a["enabled"] == true {
            let time = |k: &str| convert_time(&a[k]["hour"], &a[k]["minute"], -offset);
            let s = time("start")?;
            let e = time("end")?;
            self.call(
                "set_dnd_timer",
                json!([s["hour"], s["minute"], e["hour"], e["minute"]]),
            )
            .await
        } else {
            self.read("close_dnd_timer").await
        }
    }
}

fn convert_time(hour: &Value, minute: &Value, offset: i64) -> Result<Value> {
    let h = integer(hour).ok_or(Error::Invalid("Invalid hour"))?;
    let m = integer(minute).ok_or(Error::Invalid("Invalid minute"))?;
    let mut minutes = h
        .saturating_mul(60)
        .saturating_add(m)
        .saturating_add(offset);
    // The original preserves exactly 24:00.
    if minutes < 0 {
        minutes += 1440
    } else if minutes > 1440 {
        minutes -= 1440
    }
    Ok(json!({"hour":minutes/60,"minute":minutes%60}))
}

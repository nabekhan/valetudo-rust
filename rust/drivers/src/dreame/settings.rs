use super::*;

fn invalid(kind: &str, v: &Value) -> Error {
    Error::Rejected(format!("Received invalid {kind} {}", text(v)))
}
fn choice(options: &[&str], value: &Value, kind: &str) -> Result<usize> {
    options
        .iter()
        .position(|s| value == *s)
        .ok_or_else(|| invalid(kind, value))
}
impl Dreame {
    pub(super) async fn get_misc(&self, key: &str) -> Result<Value> {
        Ok(misc(&self.read_property(4, 50).await?)[key].clone())
    }
    pub(super) async fn set_misc(&self, key: &str, value: Value) -> Result<Value> {
        self.write_property(4, 50, json!(json!({"k":key,"v":value}).to_string()))
            .await
    }
    async fn binary(&self, (s, p): Pair, method: &str) -> Result<Value> {
        if method == "isEnabled" {
            return Ok(json!(self.read_property(s, p).await? == 1));
        }
        self.write_property(s, p, json!(u8::from(method == "enable")))
            .await
    }
    async fn ai(&self, bit: i64, method: &str) -> Result<Value> {
        let current = num(&self.read_property(4, 22).await?) & 0x16;
        if method == "isEnabled" {
            return Ok(json!(current & bit != 0));
        }
        let value = if method == "enable" {
            current | bit
        } else {
            current & !bit
        };
        self.write_property(4, 22, json!(value)).await
    }
    pub(super) async fn toggle(&self, cap: &CapabilityProfile, method: &str) -> Result<Value> {
        let (key, on, off) = match cap.driver.as_str() {
            "DreameKeyLockCapability" => return self.binary((4, 27), method).await,
            "DreameCarpetModeControlCapability" => return self.binary((4, 12), method).await,
            "DreamePersistentMapControlCapability" => {
                return self
                    .binary(if self.first { (18, 23) } else { (13, 1) }, method)
                    .await;
            }
            "DreameLineLaserObstacleAvoidanceControlCapability" => {
                return self.binary((4, 21), method).await;
            }
            "DreameAICameraObstacleAvoidanceControlCapability" => return self.ai(2, method).await,
            "DreameAICameraLineLaserObstacleAvoidanceControlCapability" => {
                let (laser, camera) =
                    tokio::join!(biased;self.binary((4,21),method),self.ai(2,method));
                let (laser, camera) = (laser?, camera?);
                return Ok(if method == "isEnabled" {
                    json!(laser == true && camera == true)
                } else {
                    Value::Null
                });
            }
            "DreamePetObstacleAvoidanceControlCapability" => return self.ai(16, method).await,
            "DreameObstacleImagesCapability" => return self.ai(4, method).await,
            "DreameCameraLightControlCapability" => ("FillinLight", 1, 0),
            "DreameCollisionAvoidantNavigationControlCapability" => ("LessColl", 1, 0),
            "DreameFloorMaterialDirectionAwareNavigationControlCapability" => {
                ("MaterialDirectionClean", 1, 0)
            }
            "DreameMopDockMopAutoDryingControlCapability" => ("AutoDry", 1, 0),
            "DreameMopExtensionControlCapabilityV1" => ("MopScalable", 2, -2),
            "DreameMopExtensionControlCapabilityV2" => ("MopExtrSwitch", 1, 0),
            "DreameMopExtensionFurnitureLegHandlingControlCapability" => ("MopScalable2", 1, 0),
            "DreameMopTwistControlCapabilityV1" => ("MeticulousTwist", 1, -1),
            "DreameMopTwistControlCapabilityV2" => ("LacuneMopScalable", 1, 0),
            _ => return Err(Error::Unsupported(cap.name.clone(), method.into())),
        };
        if method == "isEnabled" {
            let v = self.get_misc(key).await?;
            return Ok(json!(if off < 0 { num(&v) > 0 } else { v == on }));
        }
        self.set_misc(key, json!(if method == "enable" { on } else { off }))
            .await
    }
    pub(super) async fn setting(
        &self,
        cap: &CapabilityProfile,
        method: &str,
        a: &Value,
    ) -> Result<Value> {
        let v1 = cap.driver.ends_with("V1");
        let supported = |key: &str, v: &str| items(&cap.properties[key]).any(|s| s == v);
        let get = method.starts_with("get");
        match (cap.name.as_str(), method) {
            ("CarpetSensorModeControlCapability", "getMode" | "setMode") => {
                let modes = ["off", "avoid", "lift", "detach"];
                let lift = supported("supportedModes", "lift");
                if get {
                    if self.read_property(4, 33).await? != 1 {
                        return Ok(json!("off"));
                    }
                    if !lift {
                        return Ok(json!("avoid"));
                    }
                    let mode = num(&self.read_property(4, 36).await?) as usize;
                    return Ok(json!(modes.get(mode).unwrap_or(&"off")));
                }
                let mode = choice(&modes, a, "mode")?;
                if !supported("supportedModes", modes[mode]) {
                    return Err(Error::Rejected(format!(
                        "Received unsupported mode {}",
                        text(a)
                    )));
                }
                self.write_property(4, 33, json!(u8::from(mode != 0)))
                    .await?;
                if lift && mode != 0 {
                    self.write_property(4, 36, json!(mode)).await?;
                }
                if mode == 3 {
                    self.write_property(4, 45, json!(1)).await?;
                }
                Ok(Value::Null)
            }
            ("AutoEmptyDockAutoEmptyIntervalControlCapability", "getInterval" | "setInterval") => {
                let intervals = ["off", "normal", "frequent", "infrequent"];
                if get {
                    let enabled = self.read_property(15, 1).await?;
                    if v1 {
                        let interval = self.read_property(15, 2).await?;
                        return Ok(json!(if enabled == 0 {
                            "off"
                        } else if interval == 1 {
                            "normal"
                        } else {
                            "infrequent"
                        }));
                    }
                    return Ok(json!(
                        intervals.get(num(&enabled) as usize).unwrap_or(&"off")
                    ));
                }
                let n = choice(&intervals, a, "interval")?;
                if v1 {
                    if n == 2 {
                        return Err(invalid("interval", a));
                    }
                    self.write_property(15, 1, json!(u8::from(n != 0))).await?;
                    self.write_property(15, 2, json!(if n == 3 { 3 } else { 1 }))
                        .await
                } else {
                    self.write_property(15, 1, json!(n)).await
                }
            }
            ("CleanRouteControlCapability", "getRoute" | "setRoute") => {
                if v1 {
                    if get {
                        return Ok(json!(if self.read_property(4, 29).await? == 1 {
                            "deep"
                        } else {
                            "normal"
                        }));
                    }
                    return self
                        .write_property(4, 29, json!(u8::from(a == "deep")))
                        .await;
                }
                let routes = ["normal", "intensive", "deep", "quick"];
                if get {
                    let v = self.get_misc("CleanRoute").await?;
                    return lookup(&routes, &v, 1, "value");
                }
                self.set_misc("CleanRoute", json!(choice(&routes, a, "value")? + 1))
                    .await
            }
            ("MopDockMopWashTemperatureControlCapability", "getTemperature" | "setTemperature") => {
                let temps: &[&str] = if v1 {
                    &["cold", "hot"]
                } else {
                    &["cold", "warm", "hot", "scalding"]
                };
                if get {
                    if v1 {
                        return lookup(temps, &self.get_misc("HotWash").await?, 0, "HotWash value");
                    }
                    return lookup(temps, &self.read_property(28, 8).await?, 0, "value");
                }
                let n =
                    choice(temps, a, "value").map_err(|_| Error::Invalid("Invalid temperature"))?;
                if v1 {
                    self.set_misc("HotWash", json!(n)).await
                } else {
                    self.write_property(28, 8, json!(n)).await
                }
            }
            ("MopDockMopDryingTimeControlCapability", "getDuration" | "setDuration") => {
                let quiet = supported("supportedDurations", "quiet");
                let times = ["2h", "3h", "4h", "5h"];
                if get {
                    if quiet && self.read_property(28, 27).await? == 1 {
                        return Ok(json!("quiet"));
                    }
                    return lookup(&times, &self.read_property(4, 40).await?, 2, "value");
                }
                if quiet {
                    self.write_property(28, 27, json!(u8::from(a == "quiet")))
                        .await?;
                    if a == "quiet" {
                        return Ok(Value::Null);
                    }
                }
                self.write_property(4, 40, json!(choice(&times, a, "value")? + 2))
                    .await
            }
            _ => Err(Error::Unsupported(cap.name.clone(), method.into())),
        }
    }
}
fn lookup(options: &[&str], v: &Value, offset: u64, kind: &str) -> Result<Value> {
    if v.is_null() {
        return Err(Error::Rejected(format!(
            "Received invalid {kind} undefined"
        )));
    }
    v.as_u64()
        .and_then(|n| n.checked_sub(offset))
        .and_then(|n| options.get(n as usize))
        .map(|s| json!(s))
        .ok_or_else(|| invalid(kind, v))
}

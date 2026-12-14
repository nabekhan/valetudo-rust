use super::*;
use tokio::time::sleep;

fn id(segment: &Value) -> Result<u8> {
    text(&segment["id"])
        .parse()
        .map_err(|_| Error::Invalid("Invalid segment ID"))
}
impl Midea {
    async fn map_ids(&self, message: &'static str) -> Result<(Vec<u8>, u8)> {
        let dto = self.action(0x20).await?;
        let saved = dto["savedMapIds"]
            .as_array()
            .ok_or(Error::Invalid(message))?;
        Ok((
            saved.iter().map(byte).collect::<Result<_>>()?,
            byte(&dto["currentMapId"])?,
        ))
    }
    pub(super) async fn mapping_pass(&self) -> Result<()> {
        let (saved, _) = self.map_ids("Failed to check for existing map.").await?;
        if !saved.is_empty() {
            return Err(Error::Invalid("A map already exists."));
        }
        if self.legacy {
            self.legacy_set(0x20, &[1]).await?;
            self.legacy_set(0x21, &[0, 1]).await
        } else {
            self.set(1, &[10]).await
        }
    }
    pub(super) async fn reset_map(&mut self) -> Result<()> {
        let (mut ids, current) = self.map_ids("Failed to list map ids.").await?;
        if !ids.contains(&current) {
            ids.push(current)
        }
        for id in ids {
            if self.legacy {
                self.legacy_set(0x14, &[2, id]).await?
            } else {
                self.set(0x24, &[2, id]).await?
            }
        }
        if self.legacy {
            self.legacy_set(0x28, &[4, 0]).await?
        } else {
            self.set(0x2d, &[0]).await?
        }
        sleep(Duration::from_secs(4)).await;
        self.clear_map();
        Ok(())
    }
    pub(super) async fn rename(&mut self, segment: &Value, name: &Value) -> Result<()> {
        let (_, current) = self.map_ids("Failed to list map ids.").await?;
        self.rename_room(
            &text(&segment["id"]),
            name.as_str().ok_or(Error::Invalid("Invalid room name"))?,
        )?;
        if self.legacy {
            // Unlike the other legacy commands the reload uses the aa01 prefix.
            // E20 often reloads successfully without replying.
            let data = payload(0x22, &[0x14, 1, current]);
            let _ = self
                .client
                .request(&Packet::vacuum(2, &data), Some(Duration::from_secs(7)))
                .await;
            sleep(Duration::from_secs(2)).await;
        } else {
            self.set(0x24, &[1, current]).await?;
            sleep(Duration::from_secs(1)).await;
        }
        self.schedule_map();
        sleep(Duration::from_millis(if self.legacy { 2500 } else { 1000 })).await;
        Ok(())
    }
    pub(super) async fn clean_segments(&self, segments: &Value, options: &Value) -> Result<()> {
        let list = array(segments)?;
        if list.len() > 10 {
            return Err(Error::Invalid(
                "This robot can only clean a maximum of 10 segments at a time.",
            ));
        }
        let passes = byte(&options["iterations"]).unwrap_or(1);
        let fan = self.raw("fan_speed", 1);
        let water = self.raw("water_grade", 1);
        let mode = self.raw("operation_mode", 0);
        // Firmware reads all ten slots even when the declared count is smaller.
        let stride = if self.legacy { 2 } else { 10 };
        let mut slots = vec![0; 1 + 10 * stride];
        slots[0] = list.len() as u8;
        for (slot, segment) in slots[1..].chunks_exact_mut(stride).zip(list) {
            slot[0] = id(segment)?;
            slot[1] = passes;
            if !self.legacy {
                slot[2] = mode;
                slot[4] = fan;
                slot[5] = water;
            }
        }
        if self.legacy {
            let mut data = vec![0, 2, 0, 10, fan, 0, water];
            data.extend(slots);
            data.push(0);
            self.legacy_set(2, &data).await
        } else {
            self.set(3, &slots).await
        }
    }
    fn point(&self, data: &mut Vec<u8>, p: &Value) -> Result<()> {
        let coord = |v: &Value| {
            v.as_f64()
                .filter(|n| n.is_finite() && n.abs() < i32::MAX as f64)
                // Round at grid precision, including fractional centimeter inputs.
                .map(|n| ((n / 5.0 + 0.5).floor() * 5.0) as i32)
                .ok_or(Error::Invalid("Invalid point"))
        };
        for n in self.parser.to_grid(coord(&p["x"])?, coord(&p["y"])?) {
            data.extend(
                u16::try_from(n)
                    .map_err(|_| Error::Rejected(format!(r#"The value of "value" is out of range. It must be >= 0 and <= 65535. Received {n}"#)))?
                    .to_le_bytes(),
            )
        }
        Ok(())
    }
    fn shapes<'a>(
        &self,
        items: impl Iterator<Item = &'a Value>,
        end: &str,
        typed: bool,
        passes: Option<u8>,
    ) -> Result<Vec<u8>> {
        let mut data = vec![0u8];
        for shape in items {
            data[0] += 1;
            if typed {
                data.push(u8::from(shape["type"] != "regular"))
            }
            data.push(data[0]);
            self.point(&mut data, &shape["points"]["pA"])?;
            self.point(&mut data, &shape["points"][end])?;
            if let Some(n) = passes {
                data.push(n)
            }
        }
        Ok(data)
    }
    pub(super) async fn zones(&self, options: &Value) -> Result<()> {
        let zones = array(&options["zones"])?;
        if zones.len() > 5 {
            return Err(Error::Invalid("Cannot clean more than 5 zones at once."));
        }
        let passes = byte(&options["iterations"]).unwrap_or(1);
        let mut data = self.shapes(zones.iter(), "pC", false, (!self.legacy).then_some(passes))?;
        if self.legacy {
            data.push(passes);
            self.legacy_set(15, &data).await
        } else {
            self.set(5, &data).await
        }
    }
    pub(super) async fn set_restrictions(&mut self, a: &Value) -> Result<()> {
        let walls = array(&a["virtualWalls"])?;
        let zones = array(&a["restrictedZones"])?;
        if walls.len() > 10 {
            return Err(Error::Invalid("Can't store more than 10 virtual walls."));
        }
        let regular = zones.iter().filter(|z| z["type"] == "regular");
        let mop = zones.iter().filter(|z| z["type"] == "mop");
        if regular.clone().count() > 10 {
            return Err(Error::Invalid("Can't store more than 10 no-go zones."));
        }
        if mop.clone().count() > 10 {
            return Err(Error::Invalid("Can't store more than 10 no-mop zones."));
        }
        if zones.len() > 20 {
            return Err(Error::Invalid("Too many restricted zones"));
        }
        let walls = self.shapes(walls.iter(), "pB", false, None)?;
        if self.legacy {
            let normal = self.shapes(regular, "pC", false, None)?;
            let mop = self.shapes(mop, "pC", false, None)?;
            self.legacy_set(0x10, &walls).await?;
            self.legacy_set(0x11, &normal).await?;
            self.legacy_set(0x1d, &mop).await?;
        } else {
            let zones = self.shapes(zones.iter(), "pC", true, None)?;
            self.set(0x20, &walls).await?;
            self.set(0x21, &zones).await?;
        }
        self.schedule_map();
        sleep(Duration::from_secs(4)).await;
        Ok(())
    }
    pub(super) async fn edit(&mut self, method: &str, args: &Value) -> Result<()> {
        let (legacy, modern, data) = match method {
            "joinSegments" => (0x16, 0x26, vec![2, id(&args[0])?, id(&args[1])?]),
            "splitSegment" => {
                let mut data = vec![];
                self.point(&mut data, &args[1])?;
                self.point(&mut data, &args[2])?;
                data.push(id(&args[0])?);
                (0x17, 0x27, data)
            }
            "setMaterial" => {
                let segments = crate::map::segments(&self.map);
                let segments = array(&segments)?;
                let mut data = vec![segments.len() as u8];
                for segment in segments {
                    let material = if segment["id"] == args[0]["id"] {
                        &args[1]
                    } else {
                        &segment["material"]
                    };
                    data.extend([
                        id(segment)?,
                        match material.as_str() {
                            Some("generic") => 0,
                            Some("wood") => 2,
                            Some("tile") => 3,
                            _ => {
                                return Err(Error::Rejected(format!(
                                    "Unhandled material {}",
                                    text(material)
                                )));
                            }
                        },
                    ]);
                }
                (0, 0x31, data)
            }
            _ => return Err(Error::Invalid("Invalid map edit")),
        };
        if self.legacy {
            self.legacy_set(legacy, &data).await?
        } else {
            self.checked_set(
                modern,
                &data,
                if modern == 0x31 {
                    "Set floor type failed."
                } else {
                    "Segment split failed."
                },
            )
            .await?
        }
        self.schedule_map();
        sleep(Duration::from_secs(2)).await;
        Ok(())
    }
}

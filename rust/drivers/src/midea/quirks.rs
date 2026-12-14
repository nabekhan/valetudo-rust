use super::*;
use registry::Quirk;
enum Write {
    Indexed(u8, u8),
    Stairless,
    Carpet(u8),
    Area,
    Water,
    Frequency,
}
struct Setting {
    query: u8,
    field: &'static str,
    write: Write,
}
fn setting(id: &str) -> Result<Setting> {
    use Write::*;
    let (query, field, write) = match id {
        "afa83002-87db-43bb-b8ff-e4b38863a5d3" => (0xaa, "cut_hair_level", Indexed(0xc9, 1)),
        "224b6a0a-1a51-48d7-9d4d-61645399d368" => (0xaa, "cut_hair_super_switch", Indexed(0xc9, 6)),
        "75af01c4-5c24-4cb3-9619-41b46b6ce333" => {
            (0xaa, "ai_grade_avoidance_mode", Indexed(0x9c, 0x15))
        }
        "96a98473-d60c-4ed9-8ef4-b71f023085a0" => (0xaa, "collect_suction_level", Indexed(0xc9, 4)),
        "ef7a7a7f-370b-485d-80fb-704206a9b354" => (1, "stairless_mode_switch", Stairless),
        "4b100fec-08d5-4227-9edf-eb0198d6ea20" => (0xab, "clean_carpet_first", Carpet(1)),
        "d2ad3f99-c1b0-4195-9a98-4f13bdb0f1e8" => (0xab, "deep_carpet_cleaning", Carpet(2)),
        "f3ff1c65-9fe7-4312-b196-83ce91107fe8" => (0xab, "enhanced_carpet_avoidance", Carpet(8)),
        "d4688a29-a6e4-43c2-ab3a-08ddae40655c" => (1, "stain_clean_switch", Indexed(0x9c, 8)),
        "12ec228f-6aae-4ba1-b85a-aa090ae4eb3e" => (0x93, "general_backwash_area", Area),
        "c0ccbdfe-c942-41ac-a770-ad1efdc98f8b" => (0x93, "general_cleaning_mode", Water),
        "8aa6f147-dbcc-44f6-a9f9-2a7f4fb59c7e" => (1, "stationCleanFrequency", Frequency),
        "2fa33876-f5ad-444d-9084-d51eb7be4670" => {
            (1, "threshold_recognition_switch", Indexed(0x9c, 0x3a))
        }
        "17d539ff-51d3-49be-8b9e-29aa1e9c8d39" => (1, "bridge_boost_switch", Indexed(0x9c, 0x1c)),
        _ => return Err(Error::Rejected(format!("No quirk with ID {id}"))),
    };
    Ok(Setting {
        query,
        field,
        write,
    })
}
impl Midea {
    async fn read_quirk(&self, q: &Quirk) -> Result<Value> {
        let s = setting(&q.id)?;
        let dto = self.action(s.query).await?;
        let field = &dto[s.field];
        const INVALID: Error = Error::Invalid("Invalid response from robot");
        let raw = match field {
            Value::Bool(b) => usize::from(*b),
            Value::Null
                if s.query == 1
                    && dto.get("work_status").is_some()
                    && s.field.ends_with("_switch") =>
            {
                0
            }
            _ => usize::from(byte(field).map_err(|_| INVALID)?),
        };
        let index = match s.write {
            Write::Area => match raw {
                5 => 0,
                10 => 1,
                12 | 15 => 2,
                20 => 3,
                25 => 4,
                _ => return Err(INVALID),
            },
            Write::Water if (2..=4).contains(&raw) => raw - 2,
            Write::Water => return Err(INVALID),
            Write::Frequency => [1, 3, 5, 0].iter().position(|&n| n == raw).ok_or(INVALID)?,
            _ => raw,
        };
        let mut result =
            json!({"id":q.id,"title":q.title,"description":q.description,"options":q.options});
        if let Some(v) = q.options.get(index) {
            result["value"] = json!(v)
        }
        Ok(result)
    }
    pub(super) async fn quirks(&self, cap: &CapabilityProfile) -> Result<Value> {
        tokio::time::timeout(Duration::from_secs(9), async {
            let mut all = vec![];
            for q in &cap.quirks {
                if let Ok(v) = self.read_quirk(q).await {
                    all.push(v)
                }
            }
            Value::Array(all)
        })
        .await
        .map_err(|_| Error::Invalid("Timeout while fetching quirks"))
    }
    pub(super) async fn set_quirk(
        &self,
        cap: &CapabilityProfile,
        id: &str,
        value: &str,
    ) -> Result<()> {
        let q = cap
            .quirks
            .iter()
            .find(|q| q.id == id)
            .ok_or_else(|| Error::Rejected(format!("No quirk with ID {id}")))?;
        let s = setting(id)?;
        let index = match s.write {
            Write::Carpet(_) => usize::from(value == "on"),
            _ => q
                .options
                .iter()
                .position(|v| v == value)
                .ok_or_else(|| s.invalid(value))?,
        };
        let v = index as u8;
        match s.write {
            Write::Indexed(code, id) => self.set(code, &[id, v]).await,
            Write::Stairless => self.set(0x63, &[v]).await,
            Write::Area | Write::Water => {
                let dto = self.action(0x93).await?;
                let mut data = [
                    byte(&dto["mode"])?,
                    byte(&dto["general_backwash_area"])?,
                    byte(&dto["general_cleaning_mode"])?,
                    byte(&dto["custom_backwash_area"])?,
                    byte(&dto["custom_cleaning_mode"])?,
                ];
                if matches!(s.write, Write::Area) {
                    data[1] = (v + 1) * 5
                } else {
                    data[2] = v + 2
                }
                self.set(0x59, &data).await
            }
            Write::Frequency => self.set(0x56, &[2, [1, 3, 5, 0][index]]).await,
            Write::Carpet(mask) => self.carpet_bit(mask, v == 1).await,
        }
    }
}

impl Setting {
    fn invalid(&self, value: &str) -> Error {
        let label = match self.field {
            "cut_hair_level" => "hair cutting",
            "cut_hair_super_switch" => "super hair cutting",
            "ai_grade_avoidance_mode" => "obstacle avoidance sensitivity",
            "collect_suction_level" => "quiet auto empty",
            "stain_clean_switch" => "stain cleaning",
            "threshold_recognition_switch" => "threshold recognition",
            "bridge_boost_switch" => "bridge boost",
            "stairless_mode_switch" => return Error::Invalid("Invalid value"),
            "stationCleanFrequency" => return Error::Rejected(format!("Invalid value: {value}")),
            _ => return Error::Rejected(format!("Received invalid value {value}")),
        };
        Error::Rejected(format!("Invalid {label} value: {value}"))
    }
}

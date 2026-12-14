use super::*;
use futures_util::{StreamExt, stream::FuturesUnordered};
use valetudo_robot::registry::Quirk;

#[derive(Clone, Copy)]
enum Access {
    Property(u8, u8),
    Packed(u8),
    Misc(&'static str),
    Trigger(&'static str),
    Test(u8),
    BagDrying,
}
struct Setting {
    access: Access,
    // Vendor codes in the same order as the registry's options.
    codes: &'static [i64],
}
impl Setting {
    fn for_id(id: &str) -> Result<Self> {
        use Access::{BagDrying, Misc, Packed, Property, Test, Trigger};
        let (access, codes): (Access, &[i64]) = match id {
            "f8cb91ab-a47a-445f-b300-0aac0d4937c0" => (Property(4, 28), &[1, 2, 3]),
            "6afbb882-c4c4-4672-b008-887454e6e0d1" => (Packed(0), &[1, 0]),
            "a6709b18-57af-4e11-8b4c-8ae33147ab34" => (Packed(8), &[0, 5, 10, 15, 20, 25]),
            "7f97b603-967f-44f0-9dfb-35bcdc21f433" => (Property(4, 32), &[1, 0]),
            "a2a03d42-c710-45e5-b53a-4bc62778589f" => (Property(4, 37), &[1, 0, 2]),
            "66adac0f-0a16-4049-b6ac-080ef702bb39" => (Property(4, 34), &[1, 0]),
            "ae753798-aa4f-4b35-a60c-91e7e5ae76f3" => (Test(19), &[0, 1]),
            "86094736-d66e-40c3-807c-3f5ef33cbf09" => (Test(20), &[0, 1]),
            "3e1b0851-3a5a-4943-bea6-dea3d7284bff" => (Trigger("7,1"), &[0, 1]),
            "42c7db4b-2cad-4801-a526-44de8944a41f" => (Trigger("5,1"), &[0, 1]),
            "9450a668-88d7-4ff3-9455-a78b485fb33b" => (Misc("CarpetFineClean"), &[1, 0]),
            "2d4ce805-ebf7-4dcf-b919-c5fe4d4f2de3" => (Property(4, 46), &[0, 1, 2]),
            "e560d60c-76de-4ccc-8c01-8ccbcece850e" => (Misc("SbrushExtrSwitch"), &[1, 0]),
            "8f6a7013-794e-40d9-9bbe-8fdeed7c0b9d" => (Misc("ExtrFreq"), &[1, 2, 7]),
            "4a52e16b-3c73-479d-b308-7f0bbdde0884" => (Property(4, 45), &[1, 0]),
            "d23d7e7e-ef74-42a6-8a0a-4163742e437b" => (Property(28, 29), &[1, 0]),
            "3d6cd658-c72a-48d9-ba54-38cf2d26e2f6" => (Property(28, 2), &[0, 1]),
            "a09a213f-703d-4b3e-aafe-af55356f2c45" => (Property(28, 30), &[1, 0]),
            "afa79ff9-2078-4d39-b960-c61c2baa42b1" => (Property(28, 47), &[100, 95, 90, 85, 80]),
            "78d15359-c431-4602-99ed-17fd74a6d91d" => (Property(28, 48), &[1, 0]),
            "9e194ec7-bc25-4187-8163-b796f213c3c3" => (BagDrying, &[1, 0, 2]),
            "a8fcf6a3-80ed-4149-89ef-d81936b8e080" => (Property(28, 38), &[0, 1]),
            "15f0a896-c563-4560-b897-a586bd33a312" => (Property(28, 18), &[1, 0]),
            "017c40b7-dc24-48e8-a6e0-19d66528fa6d" => (Misc("SuctionMax"), &[1, 0]),
            _ => return Err(Error::Rejected(format!("No quirk with ID {id}"))),
        };
        Ok(Self { access, codes })
    }
}
impl Dreame {
    async fn serialize_quirk(&self, q: &Quirk) -> Result<Value> {
        let setting = Setting::for_id(&q.id)?;
        let raw = match setting.access {
            Access::Property(s, p) => self.read_property(s, p).await?,
            Access::Misc(key) => self.get_misc(key).await?,
            Access::Packed(shift) => json!((num(&self.read_property(4, 23).await?) >> shift) & 255),
            Access::BagDrying => self.read_property(27, 18).await?,
            Access::Trigger(_) | Access::Test(_) => json!(0),
        };
        let code = match (setting.access, raw.as_i64()) {
            (Access::Property(4, 37), Some(3)) => {
                self.write_property(4, 37, json!(1)).await?;
                1
            }
            (Access::Property(28, 2) | Access::Misc("CarpetFineClean"), Some(-1)) => 0,
            (Access::Property(28, 47), n) => n.filter(|n| setting.codes.contains(n)).unwrap_or(80),
            (Access::Misc("SuctionMax"), n) => i64::from(n == Some(1)),
            (_, Some(n)) => n,
            _ => return Err(Error::Invalid("Invalid quirk value")),
        };
        let value = setting
            .codes
            .iter()
            .position(|&n| n == code)
            .and_then(|i| q.options.get(i))
            .ok_or(Error::Invalid("Invalid quirk value"))?;
        Ok(
            json!({"id":q.id,"options":q.options,"title":q.title,"description":q.description,"value":value}),
        )
    }
    pub(super) async fn quirks(&self, cap: &CapabilityProfile) -> Result<Value> {
        let mut pending: FuturesUnordered<_> =
            cap.quirks.iter().map(|q| self.serialize_quirk(q)).collect();
        tokio::time::timeout(Duration::from_secs(9), async {
            let mut out = Vec::new();
            while let Some(row) = pending.next().await {
                if let Ok(v) = row {
                    out.push(v)
                }
            }
            Value::Array(out)
        })
        .await
        .map_err(|_| Error::Invalid("Timeout while fetching quirks"))
    }
    pub(super) async fn write_packed(&self, shift: u8, n: i64) -> Result<Value> {
        let raw = num(&self.read_property(4, 23).await?);
        let packed = (raw & 0xffffff & !(255 << shift)) | ((n & 255) << shift);
        self.write_property(4, 23, json!(packed)).await
    }
    pub(super) async fn set_quirk(&self, cap: &CapabilityProfile, args: &Value) -> Result<Value> {
        let id = text(&args[0]);
        let value = &args[1];
        let q = cap
            .quirks
            .iter()
            .find(|q| q.id == id)
            .ok_or_else(|| Error::Rejected(format!("No quirk with ID {id}")))?;
        let setting = Setting::for_id(&id)?;
        if matches!(setting.access, Access::Trigger(_) | Access::Test(_)) && value != "trigger" {
            return Ok(Value::Null);
        }
        let label = match setting.access {
            Access::Property(4, 28) => "sensitivity",
            Access::Property(4, 46) => "intensity",
            _ => "value",
        };
        let &n = q
            .options
            .iter()
            .position(|s| value == s)
            .and_then(|i| setting.codes.get(i))
            .ok_or_else(|| Error::Rejected(format!("Received invalid {label} {}", text(value))))?;
        match setting.access {
            Access::Property(4, 37) if n == 2 => Err(Error::Invalid(
                "This informational message is not a user-selectable option",
            )),
            Access::Property(s, p) => self.write_property(s, p, json!(n)).await,
            Access::Misc(k) => self.set_misc(k, json!(n)).await,
            Access::Packed(shift) => self.write_packed(shift, n).await,
            Access::Test(code) => {
                self.write_property(99, 8, json!(json!({"bittest":[code,0]}).to_string()))
                    .await
            }
            Access::Trigger("5,1") if self.attr("mop")["attached"] != true => {
                Err(Error::Invalid("The mop pads need to be attached"))
            }
            Access::Trigger(command) => self.dock(command).await,
            Access::BagDrying => self.dock(if n == 1 { "14,1" } else { "14,0" }).await,
        }
    }
}

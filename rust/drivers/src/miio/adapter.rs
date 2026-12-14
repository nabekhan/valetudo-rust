use super::Interface;
use serde_json::{Value, json};
use std::{net::SocketAddrV4, sync::LazyLock, time::Instant};
use valetudo_robot::registry::{self, DeviceInfo, Family, ModelProfile};

#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub enum Vendor {
    #[cfg(feature = "roborock")]
    Roborock,
    #[cfg(feature = "dreame")]
    Dreame,
    #[cfg(feature = "viomi")]
    Viomi,
}

impl Vendor {
    pub(super) fn is_roborock(self) -> bool {
        match self {
            #[cfg(feature = "roborock")]
            Self::Roborock => true,
            #[cfg(any(feature = "viomi", feature = "dreame"))]
            _ => false,
        }
    }
}
#[derive(Clone, Copy, Debug)]
pub struct Model {
    profile: &'static ModelProfile,
    vendor: Vendor,
}

impl Model {
    pub fn select(implementation: &str, embedded: bool, info: &DeviceInfo) -> Result<Self, String> {
        Self::from_profile(registry::resolve(implementation, embedded, info)?)
    }
    pub(crate) fn from_profile(profile: &'static ModelProfile) -> Result<Self, String> {
        let vendor = match profile.family() {
            #[cfg(feature = "roborock")]
            Family::Roborock => Vendor::Roborock,
            #[cfg(feature = "dreame")]
            Family::Dreame => Vendor::Dreame,
            #[cfg(feature = "viomi")]
            Family::Viomi => Vendor::Viomi,
            _ => {
                return Err(format!("{} does not use MiIO", profile.implementation));
            }
        };
        Ok(Self { profile, vendor })
    }
    pub fn profile(self) -> &'static ModelProfile {
        self.profile
    }
    pub fn vendor(self) -> Vendor {
        self.vendor
    }
    #[cfg(feature = "roborock")]
    fn roborock_gen4(self) -> bool {
        matches!(
            self.profile.implementation.as_str(),
            "RoborockG10SValetudoRobot"
                | "RoborockQ7MaxValetudoRobot"
                | "RoborockS4MaxValetudoRobot"
                | "RoborockS7ValetudoRobot"
                | "RoborockS7ProUltraValetudoRobot"
                | "RoborockS8ValetudoRobot"
                | "RoborockS8ProUltraValetudoRobot"
        )
    }
}

/// Ordered inputs for the selected vendor's state, map and notification handlers.
#[derive(Debug, PartialEq)]
pub enum Event {
    /// Number of unsolicited events discarded while the consumer was behind.
    Lagged(u64),
    LocalReady,
    CloudConnected,
    CloudDisconnected,
    PollMap,
    PollState,
    /// Roborock and Viomi receive property objects. Dreame receives MiOT arrays.
    State(Value),
    MapData(Value),
    DustBinFull,
    PendingMapChange,
    /// Unhandled requests are offered to extensions without an automatic ACK.
    Unknown(Value),
    InvalidPacket(Interface, valetudo_protocols::Error),
}

pub(super) enum Reply {
    Silent,
    Result(Value),
    #[cfg(feature = "roborock")]
    Error(Value),
}

impl Reply {
    fn ok() -> Self {
        Self::Result(json!("ok"))
    }
}

pub(crate) fn truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(v) => *v,
        Value::Number(n) => n.as_f64() != Some(0.0),
        Value::String(s) => !s.is_empty(),
        _ => true,
    }
}

impl Model {
    pub(super) fn dispatch(
        self,
        msg: &Value,
        address: SocketAddrV4,
        prefix: &str,
        mut emit: impl FnMut(Event),
    ) -> Reply {
        let method = msg["method"].as_str().unwrap_or_default();
        let params = &msg["params"];
        match method {
            "_otc.info" => {
                let list = json!([{"ip":address.ip(),"port":address.port()}]);
                return Reply::Result(
                    json!({"otc_list":list,"otc_test":{"list":list,"interval":1800,"firsttest":1193}}),
                );
            }
            "_async.stat" | "_otc.ncinfo" | "_otc.ncstat" => return Reply::ok(),
            "_sync.gen_tmp_presigned_url"
            | "_sync.gen_presigned_url"
            | "_sync.batch_gen_room_up_url" => {
                return Reply::Result(upload_urls(self.vendor, method, params, prefix));
            }
            _ => {}
        }
        let handled = match self.vendor {
            #[cfg(feature = "roborock")]
            Vendor::Roborock => self.roborock(method, params, msg, &mut emit),
            #[cfg(feature = "dreame")]
            Vendor::Dreame => self.dreame(method, params, &mut emit),
            #[cfg(feature = "viomi")]
            Vendor::Viomi => viomi(method, params, &mut emit),
        };
        handled.unwrap_or_else(|| {
            if msg["result"][0] != "ok" {
                emit(Event::Unknown(msg.clone()));
            }
            Reply::Silent
        })
    }

    #[cfg(feature = "roborock")]
    fn roborock(
        self,
        method: &str,
        params: &Value,
        msg: &Value,
        emit: &mut impl FnMut(Event),
    ) -> Option<Reply> {
        match method {
            "props" => {
                emit(Event::State(params.clone()));
            }
            "event.status" => {
                if params[0].get("state").is_some() {
                    emit(Event::State(params[0].clone()))
                }
            }
            "_sync.getctrycode" => return Some(Reply::Result(json!({"ctry_code":"DE"}))),
            "_sync.getAppData" => {
                return Some(Reply::Error(
                    json!({"code":-6,"message":"not set app data"}),
                ));
            }
            "event.bin_full" => {
                emit(Event::DustBinFull);
            }
            "event.remind_to_save_map" => {
                emit(Event::PendingMapChange);
            }
            "event.segment_map_done" => {
                emit(Event::PollMap);
                emit(Event::PollState);
            }
            "event.back_to_dock"
            | "event.error_code"
            | "event.relocate_failed_back"
            | "event.goto_target_succ"
            | "event.target_not_reachable"
            | "event.consume_material_notify"
            | "event.clean_complete"
            | "event.segment_clean_succ"
            | "event.segment_clean_part_done"
            | "event.zoned_clean_succ"
            | "event.zoned_clean_partial_done"
            | "event.zoned_clean_failed"
            | "event.relocate_fail"
            | "event.fan_power_reduced"
            | "event.low_power_back"
            | "event.start_with_water_box"
            | "event.back_to_origin_fail"
            | "event.back_to_origin_succ" => {}
            "properties_changed" | "event_occured" if self.roborock_gen4() => {
                let args = if method == "event_occured" {
                    &params["arguments"]
                } else {
                    params
                };
                for prop in args.as_array().into_iter().flatten() {
                    let siid = if method == "event_occured" {
                        &params["siid"]
                    } else {
                        &prop["siid"]
                    };
                    let value = &prop["value"];
                    let state = match (siid.as_u64(), prop["piid"].as_u64()) {
                        (Some(2), Some(1)) => json!({"state":value}),
                        (Some(2), Some(2)) | (Some(8), Some(3)) if value != 0 => {
                            json!({"state":12,"error_code":value})
                        }
                        (Some(2), Some(3 | 4)) => json!({"fan_power":value}),
                        (Some(3), Some(1)) => json!({"battery":value}),
                        _ => continue,
                    };
                    emit(Event::State(state))
                }
            }
            _ if msg["id"] == 0 && msg["result"] == "unknown_method" => return Some(Reply::Silent),
            _ => return None,
        }
        Some(Reply::ok())
    }

    #[cfg(feature = "dreame")]
    fn dreame(self, method: &str, params: &Value, emit: &mut impl FnMut(Event)) -> Option<Reply> {
        let first = self.profile.implementation == "Dreame1CValetudoRobot";
        match method {
            "properties_changed" => {
                for p in params.as_array().into_iter().flatten() {
                    match (first, p["siid"].as_u64()) {
                        (false, Some(6)) if p["piid"] == 1 => {
                            emit(Event::MapData(p["value"].clone()))
                        }
                        (true, Some(18 | 2 | 26 | 28 | 27))
                        | (
                            false,
                            Some(
                                2 | 4 | 3 | 9 | 10 | 11 | 16 | 18 | 17 | 20 | 30 | 28 | 27 | 15
                                | 32,
                            ),
                        ) => emit(Event::State(json!([p]))),
                        _ => {}
                    }
                }
            }
            "props" if truthy(&params["ota_state"]) => {}
            "event_occured" => {
                if first && params["siid"] == 18 {
                    let state: Vec<_> = params["arguments"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .map(|a| json!({"siid":18,"piid":a["piid"],"value":a["value"]}))
                        .collect();
                    emit(Event::State(Value::Array(state)))
                }
            }
            "ali_lic"
            | "vendor_lic"
            | "lwt"
            | "_sync.update_vacuum_mapinfo"
            | "ai_file_upload"
            | "dev_auth"
                if !first =>
            {
                return Some(Reply::Silent);
            }
            _ => return None,
        }
        Some(Reply::ok())
    }
}

#[cfg(feature = "viomi")]
fn viomi(method: &str, params: &Value, emit: &mut impl FnMut(Event)) -> Option<Reply> {
    if let Some(key) = method.strip_prefix("prop.") {
        emit(Event::State(json!({(key):params[0]})));
        return Some(Reply::Silent);
    }
    if method.starts_with("event.") || (method == "props" && params.get("ota_state").is_some()) {
        return Some(Reply::ok());
    }

    None
}

// The firmware treats process.hrtime() strings as opaque cache busters.
fn nonce() -> String {
    static START: LazyLock<Instant> = LazyLock::new(Instant::now);
    START.elapsed().as_nanos().to_string()
}

fn upload_urls(vendor: Vendor, method: &str, params: &Value, prefix: &str) -> Value {
    let defaults = [0, 1, 2, 3].map(Value::from);
    let indices = params["indexes"]
        .as_array()
        .map_or(&defaults[..], Vec::as_slice);
    let base = format!("{prefix}/api/miio/fds_upload_handler");
    let batch = method == "_sync.batch_gen_room_up_url";
    let index = |i: &Value| {
        i.as_str()
            .map(str::to_owned)
            .unwrap_or_else(|| i.to_string())
    };
    if vendor.is_roborock() {
        let filename = if batch { "room_map" } else { "map" };
        return Value::Array(
            indices
                .iter()
                .map(|i| json!(format!("{base}/{filename}_{}?{}", index(i), nonce())))
                .collect(),
        );
    }
    let key = params["suffix"].as_str().unwrap_or("urls");
    let expires = super::now_ms() / 1000 + 900;
    let url = format!("{base}?ts={}&suffix={key}&Expires={expires}", nonce());
    let indexed = |i: &Value| format!("{url}&index={}&method={method}", index(i));
    if batch {
        return Value::Array(indices.iter().map(|i| json!(indexed(i))).collect());
    }
    let entry = if method == "_sync.gen_tmp_presigned_url" {
        Value::Array(
            indices
                .iter()
                .map(|i| {
                    json!({
                        "url": indexed(i),
                        "obj_name": format!("{}/{}", nonce(), index(i)),
                        "method": "PUT",
                        "expires_time": expires
                    })
                })
                .collect(),
        )
    } else {
        json!({
            "url": format!("{url}&method={method}"),
            "ok": true,
            "expires_time": expires,
            "obj_name": nonce(),
            "method":"PUT",
            "pwd":"helloworld"
        })
    };
    json!({"ok":true,(key):entry})
}

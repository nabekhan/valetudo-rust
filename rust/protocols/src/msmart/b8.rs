//! B8 status, action, event and dock DTO decoding.
use super::{Error, Packet};
use serde_json::{Value, json};

impl Packet<'_> {
    /// Return the JSON representation of a B8 DTO, "SKIP" for ignored responses, or null for unhandled messages.
    pub fn parse(&self) -> Result<Value, Error> {
        let p = self.payload;
        let (code, data) = match (self.message_type, p) {
            (2, [0x22, ..] | [_, _, 0xc4 | 0x9d | 0x22, ..])
            | (
                4,
                [0x4c | 0x48 | 0x49 | 0x52, ..] | [0xaa, 1, 0x90 | 0xa8 | 0x52 | 0x20 | 0x21, ..],
            ) => return Ok(json!("SKIP")),
            (3, [0x32, 1, ..]) => return legacy(p, true),
            (4, [0x42, ..]) => return legacy(p, false),
            (3, [0x32, 5, data @ ..]) | (4, [0xaa, 1, 0x91, data @ ..]) => (0x90, data),
            (3, [0x32, 8, data @ ..]) => (0x20, data),
            (3, [0x35, 0x12, data @ ..]) | (4, [0xaa, 1, 0x22, data @ ..]) => (0x27, data),
            (4, [0xaa, 1, 0xa3, a, b, i, ..]) => {
                return Ok(json!({"error_type":a,"error_desc":b,"sta_index":i}));
            }
            (10, [0xa3, a, b, ..]) => return Ok(json!({"error_type":a,"error_desc":b})),
            (6, [0x66, 6, count, _, _, a, b, ..]) => {
                return Ok(
                    json!({"dust_collection_count":count,"fluid_1_ok":*a!=0,"fluid_2_ok":*b!=0}),
                );
            }
            (3, [_, _, c, data @ ..]) | (4, [0xaa, 1, c @ (1 | 0xaa), data @ ..]) => (*c, data),
            _ => return Ok(Value::Null),
        };
        let le = |a: &u8, b: &u8| u16::from_le_bytes([*a, *b]);
        Ok(match (code, data) {
            (1, _) => return modern(p),
            (0x20, [_, id, _, _, a, b, ..]) => {
                let bits = le(a, b);
                let ids: Vec<_> = (1..=16).filter(|i| bits & (1 << (i - 1)) != 0).collect();
                json!({"currentMapId":id,"savedMapIds":ids})
            }
            (0x24, [valid, a, b, c, d, e, f, ..]) => {
                json!({"valid":*valid==1,"x":le(a,b),"y":le(c,d),"angle":le(e,f)})
            }
            (0x27, [count, body @ ..]) => {
                let mut zones = vec![];
                for [index, passes, a, b, c, d, e, f, g, h] in body
                    .as_chunks::<10>()
                    .0
                    .get(..usize::from(*count))
                    .ok_or(Error::Length)?
                {
                    zones.push(json!({"index":index,"passes":passes,"pA":{"x":le(a,b),"y":le(c,d)},"pC":{"x":le(e,f),"y":le(g,h)}}));
                }
                json!({"zones":zones})
            }
            (0x30, [count, body @ ..]) => {
                json!({"segmentIds":body.get(..usize::from(*count)).ok_or(Error::Length)?})
            }
            // A complete frame may omit individual schedule fields. Preserve
            // absence in the DTO without relaxing packet length or checksum checks.
            (0x90, [enabled, times @ ..]) => {
                let mut dto = json!({"enabled":*enabled!=0,"start":{},"end":{}});
                for ((side, field), value) in [
                    ("start", "hour"),
                    ("start", "minute"),
                    ("end", "hour"),
                    ("end", "minute"),
                ]
                .into_iter()
                .zip(times)
                {
                    dto[side][field] = json!(value);
                }
                dto
            }
            (0x93, [mode, a, b, c, d, ..]) => {
                json!({"mode":mode,"general_backwash_area":a,"general_cleaning_mode":b,"custom_backwash_area":c,"custom_cleaning_mode":d})
            }
            (0x94, [mode, a, b, ..]) => json!({"mode":mode,"time_remaining":le(b,a)}),
            (0xaa, [route, hair, _, _, suction, show, grade, cut, turbidity, ..]) => {
                json!({"route_type":route,"cut_hair_level":hair,"collect_suction_level":suction,"exhibition_switch":*show!=0,"ai_grade_avoidance_mode":grade,"cut_hair_super_switch":*cut!=0,"turbidity_re_mop_switch":turbidity})
            }
            (0xab, [behavior, b, ..]) => {
                json!({"carpet_behavior":behavior,"parameter_bitfield":b,"clean_carpet_first":b&1!=0,"deep_carpet_cleaning":b&2!=0,"carpet_suction_boost":b&4!=0,"enhanced_carpet_avoidance":b&8!=0})
            }
            (0x20 | 0x24 | 0x27 | 0x30 | 0x90 | 0x93 | 0x94 | 0xaa | 0xab, _) => {
                return Err(Error::Length);
            }
            _ => Value::Null,
        })
    }
}

fn common(p: &[u8], start: usize, packed: usize) -> Result<Value, Error> {
    let high = u16::from(*p.get(packed).ok_or(Error::Length)?);
    let p = &p[start..];
    Ok(json!({
        "work_status":p[0], "function_type":p[1], "control_type":p[2],
        "move_direction":p[3], "work_mode":p[4], "fan_level":p[5],
        "work_area":((high&15)<<8)+u16::from(p[6]),
        "water_level":p[7], "voice_level":p[8], "battery_percent":p[10],
        "work_time":((high>>4)<<8)+u16::from(p[11])
    }))
}
fn legacy(p: &[u8], poll: bool) -> Result<Value, Error> {
    let shift = usize::from(poll) * 2;
    let mut data = common(p, 1 + usize::from(poll), 21 + shift)?;
    let byte = |i: usize| p.get(i + shift).copied().unwrap_or_default();
    data["job_state"] = json!(p[10 + usize::from(poll)]);
    data["carpet_switch"] = json!(p[17 + usize::from(poll)]);
    if !poll {
        data["has_mop"] = json!(p[16] & 1 != 0);
        data["has_vibrate_mop"] = json!(p[16] & 2 != 0);
        data["vibrate_mode"] = json!(if byte(22) > 0 { "careful" } else { "efficient" });
        data["vibrate_switch"] = json!(byte(23) > 0);
    }
    data["elevator_switch"] = json!(byte(26) & 1 != 0);
    data["elevator"] = json!(byte(26) & 2 != 0);
    data["child_lock_enabled"] = json!(byte(34) > 0);
    data["frequent_auto_empty"] = json!(byte(40) == 1);
    for (i, key) in [
        (19, "district_status"),
        (20, "cleaning_type"),
        (27, "dustTimes"),
        (30, "collect_dust_mode"),
    ] {
        if let Some(v) = p.get(i + shift) {
            data[key] = json!(v)
        }
    }
    Ok(data)
}
fn modern(p: &[u8]) -> Result<Value, Error> {
    let mut data = common(p, 3, 22)?;
    for (offset, key) in NUMBERS {
        if let Some(v) = p.get(*offset) {
            data[*key] = json!(v)
        }
    }
    for (offset, mask, key) in SWITCHES {
        if *offset >= 65 && p.len() < 67
            || *offset == 70 && p.len() < 71
            || *offset == 73 && p.len() < 74
        {
            continue;
        }
        data[*key] = json!(p.get(*offset).copied().unwrap_or(0) & mask != 0);
    }
    data["vibrate_mode"] = json!(if p.get(23).copied().unwrap_or(0) > 0 {
        "careful"
    } else {
        "efficient"
    });
    if p.len() >= 67 {
        data["remaining_area"] = json!(u16::from_le_bytes([
            p[66],
            *p.get(67).ok_or(Error::Length)?
        ]));
    }
    Ok(data)
}
const NUMBERS: &[(usize, &str)] = &[
    (16, "error_type"),
    (17, "error_desc"),
    (19, "carpet_switch"),
    (21, "cleaning_type"),
    (26, "electrolyzed_water_status"),
    (28, "dustTimes"),
    (29, "dustedTimes"),
    (30, "chargeDockType"),
    (34, "mopMode"),
    (35, "station_error_code"),
    (36, "station_work_status"),
    (37, "job_state"),
    (38, "whole_process_state"),
    (52, "station_capability_flags"),
    (54, "test_mode_type"),
    (55, "hot_water_wash_mode"),
    (57, "stationCleanFrequency"),
    (58, "beautify_map_grade"),
    (59, "collect_dust_mode"),
    (61, "session_id"),
    (62, "transaction_id"),
];
const SWITCHES: &[(usize, u8, &str)] = &[
    (15, 0b0000_0001, "uv_switch"),
    (15, 0b0000_0010, "wifi_switch"),
    (15, 0b0000_0100, "voice_switch"),
    (15, 0b0100_0000, "command_source"),
    (15, 0b1000_0000, "device_error"),
    (18, 0b0000_0001, "has_mop"),
    (18, 0b0000_0010, "has_vibrate_mop"),
    (24, 255, "vibrate_switch"),
    (25, 255, "electrolyzed_water"),
    (27, 0x01, "dustDragSwitch"),
    (27, 0x02, "dustDragStatus"),
    (33, 0b0000_0100, "fluid_1_ok"),
    (33, 0b0000_1000, "fluid_2_ok"),
    (33, 0b0010_0000, "dustbag_installed"),
    (33, 0b0001_0000, "dustbag_full"),
    (41, 255, "continuous_clean_mode"),
    (43, 255, "clean_sequence_switch"),
    (45, 0b0000_0001, "child_lock_enabled"),
    (45, 0b0000_0010, "child_lock_follows_dnd"),
    (50, 0b0000_0001, "personal_clean_prefer_switch"),
    (50, 0b0000_0010, "station_inject_fluid_switch"),
    (50, 0b0000_0100, "station_inject_soft_fluid_switch"),
    (50, 0b0001_0000, "carpet_evade_switch"),
    (50, 0b0100_0000, "station_first_fast_wash_switch"),
    (50, 0b1000_0000, "pet_mode_switch"),
    (53, 0b0000_0001, "stain_clean_switch"),
    (53, 0b0000_0010, "ai_obstacle_switch"),
    (53, 0b0000_0100, "cross_bridge_switch"),
    (53, 0b0000_1000, "camera_led_switch"),
    (53, 0b0001_0000, "map_3d_switch"),
    (53, 0b0010_0000, "ai_recognition_switch"),
    (56, 0b0000_0001, "station_self_fluid_2_switch"),
    (56, 0b0000_0010, "slam_version_switch"),
    (56, 0b0000_0100, "hot_dry_charge_plate_switch"),
    (56, 0b0000_1000, "telnet_switch"),
    (56, 0b0001_0000, "mop_auto_dry_switch"),
    (56, 0b0010_0000, "ai_grade_avoidance_mode"),
    (56, 0b0100_0000, "tail_sweep_clean_switch"),
    (56, 0b1000_0000, "pound_sign_switch"),
    (63, 0b0000_1000, "bridge_boost_switch"),
    (63, 0b0001_0000, "narrow_zone_recharge_switch"),
    (63, 0b0010_0000, "verification_map_switch"),
    (65, 0b0000_0001, "wake_up_switch"),
    (65, 0b0000_0010, "ai_carpet_avoid_switch"),
    (65, 0b0000_0100, "carpet_evade_adaptive_switch"),
    (65, 0b0000_1000, "stuck_mark_switch"),
    (65, 0b0010_0000, "mop_extend_switch"),
    (65, 0b0100_0000, "zigzag_to_end_switch"),
    (68, 0b0000_1000, "ai_avoidance_switch"),
    (68, 0b0001_0000, "gap_deep_cleaning_switch"),
    (68, 0b0010_0000, "furniture_legs_cleaning_switch"),
    (68, 0b1000_0000, "edge_deep_vacuum_switch"),
    (70, 0b0000_0001, "furniture_identify_switch"),
    (70, 0b0000_0010, "frequent_auto_empty"),
    (70, 0b0000_0100, "fall_detection_switch"),
    (70, 0b0000_1000, "obstacle_image_upload_switch"),
    (70, 0b0100_0000, "threshold_recognition_switch"),
    (70, 0b1000_0000, "curtain_recognition_switch"),
    (73, 0b0000_0001, "adb_switch"),
    (73, 0b0000_0010, "station_v2_switch"),
    (73, 0b0000_0100, "static_stain_recognition_switch"),
    (73, 0b0000_1000, "stairless_mode_switch"),
];

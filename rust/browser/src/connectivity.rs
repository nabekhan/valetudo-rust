//! Forms use the API snapshot as their base. In particular the MQTT redaction
//! marker is a protocol value, not a placeholder for an empty string.
use serde_json::Value;

pub fn host(input: &str) -> &str {
    let bare = input
        .split_once("://")
        .filter(|(s, _)| !s.is_empty() && s.bytes().all(|c| c.is_ascii_alphabetic()))
        .map_or(input, |(_, s)| s);
    bare.split('/').next().unwrap_or_default().trim()
}
pub fn topic_input(input: &str, slashes: bool) -> String {
    input
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-') || (slashes && *c == '/'))
        .collect::<String>()
        .replace("//", "/")
}
pub fn prefix(input: &str) -> &str {
    let bare = input.strip_prefix('/').unwrap_or(input);
    bare.strip_suffix('/').unwrap_or(bare)
}
pub fn select_capability(selected: &mut Value, cap: &Value, on: bool) {
    if let Some(items) = selected.as_array_mut() {
        if !on {
            items.retain(|v| v != cap)
        } else if !items.contains(cap) {
            items.push(cap.clone())
        }
    }
}
/// Browser number controls may be empty. The original uses parseInt on
/// change and sends null for NaN. The server validates numeric bounds.
pub fn scaled_integer(input: &str, scale: i64) -> Value {
    let part = input.split(['.', 'e', 'E']).next().unwrap_or_default();
    if let Ok(n) = part.parse::<i64>()
        && let Some(v) = n.checked_mul(scale)
    {
        return Value::from(v);
    }
    Value::from(part.parse::<f64>().unwrap_or(f64::NAN) * scale as f64)
}
pub fn signal_icon(signal: Option<i64>) -> &'static str {
    match signal {
        None => "Wifi",
        Some(-55..) => "SignalWifi4Bar",
        Some(-66..) => "SignalWifi3Bar",
        Some(-77..) => "SignalWifi2Bar",
        Some(-88..) => "SignalWifi1Bar",
        _ => "SignalWifi0Bar",
    }
}
pub fn traffic(size: u64) -> String {
    for (scale, unit) in [(1 << 30, "GiB"), (1 << 20, "MiB"), (1024, "KiB")] {
        if size >= scale {
            let hundredths = (size as u128 * 100 + u128::from(scale / 2)) / u128::from(scale);
            return format!("{}.{:02} {unit}", hundredths / 100, hundredths % 100);
        }
    }
    format!("{size} bytes")
}
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn host_extraction_matches_input_postprocessor() {
        assert_eq!(
            host("mqtts://broker.invalid:8883/topic"),
            "broker.invalid:8883"
        );
        assert_eq!(host(" [::1] /"), "[::1]");
        assert_eq!(host("a2://example"), "a2:");
    }
    #[test]
    fn mqtt_filters_then_removes_one_outer_separator() {
        assert_eq!(topic_input("/my house//a+b#è/-_/", true), "/myhouse/ab/-_/");
        assert_eq!(topic_input("123/Name._- ", false), "123Name_-");
        assert_eq!(prefix("//one//"), "/one/");
        assert_eq!(prefix("/"), "");
        assert_eq!(prefix(""), "");
    }
    #[test]
    fn hidden_selections_survive_and_new_choices_append() {
        let mut selected = json!(["Z", "unadvertised", "A"]);
        select_capability(&mut selected, &json!("Z"), false);
        select_capability(&mut selected, &json!("Z"), true);
        assert_eq!(selected, json!(["unadvertised", "A", "Z"]));
    }
    #[test]
    fn input_numbers_follow_parse_int_and_json_serialization() {
        assert_eq!(scaled_integer("2.75", 3_600_000), json!(7_200_000));
        assert_eq!(scaled_integer("1e3", 1000), json!(1000));
        assert_eq!(scaled_integer("-4", 1), json!(-4));
        assert_eq!(scaled_integer("", 1), Value::Null);
        assert_eq!(scaled_integer(&"9".repeat(500), 1000), Value::Null);
    }
    #[test]
    fn signal_cutoffs_and_unknown_scan_strength() {
        for (signal, bars) in [
            (-55, 4),
            (-56, 3),
            (-66, 3),
            (-67, 2),
            (-77, 2),
            (-78, 1),
            (-88, 1),
            (-89, 0),
        ] {
            assert_eq!(signal_icon(Some(signal)), format!("SignalWifi{bars}Bar"));
        }
        assert_eq!(signal_icon(None), "Wifi");
    }
    #[test]
    fn traffic_rounds_half_up_like_to_fixed() {
        assert_eq!(traffic(1023), "1023 bytes");
        assert_eq!(traffic(1152), "1.13 KiB");
        assert_eq!(traffic(1048576), "1.00 MiB");
        assert_eq!(traffic(1073741824), "1.00 GiB");
    }
}

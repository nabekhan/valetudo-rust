use serde_json::{Value, json};

/// RoborockValetudoRobot.MAP_ERROR_CODE. Only numeric codes match the switch.
pub fn robot_error(code: Option<&Value>) -> Value {
    let label = super::js_string(code);
    let (kind, level, subsystem, message) = match code.and_then(super::numeric_code) {
        Some(0) => ("unknown", "unknown", "unknown", "No error"),
        Some(1) => ("permanent", "error", "sensors", "LDS jammed"),
        Some(2) => ("permanent", "error", "sensors", "Stuck front bumper"),
        Some(3) => ("transient", "error", "core", "Wheel lost floor contact"),
        Some(4) => (
            "permanent",
            "error",
            "sensors",
            "Cliff sensor dirty or robot on the verge of falling",
        ),
        Some(5) => ("permanent", "error", "motors", "Main brush jammed"),
        Some(6) => ("permanent", "error", "motors", "Side brush jammed"),
        Some(7) => ("permanent", "error", "motors", "Wheel jammed"),
        Some(8) => (
            "transient",
            "warning",
            "navigation",
            "Robot stuck or trapped",
        ),
        Some(9) => ("transient", "warning", "attachments", "Dustbin missing"),
        Some(10) => ("transient", "warning", "attachments", "Filter jammed"),
        Some(11) => ("transient", "info", "sensors", "Magnetic interference"),
        Some(12) => ("transient", "info", "power", "Low battery"),
        Some(13) => ("permanent", "warning", "power", "Charging error"),
        Some(14) => (
            "transient",
            "error",
            "power",
            "Battery temperature out of operating range",
        ),
        Some(15) => ("transient", "warning", "sensors", "Wall sensor dirty"),
        Some(16) => ("transient", "warning", "sensors", "Tilted robot"),
        Some(17) => (
            "permanent",
            "catastrophic",
            "motors",
            "Side brush error. Reboot required",
        ),
        Some(18) => (
            "permanent",
            "catastrophic",
            "motors",
            "Fan error. Reboot required",
        ),
        Some(19) => (
            "transient",
            "warning",
            "power",
            "Charging station without power",
        ),
        Some(21) => ("permanent", "error", "sensors", "LDS bumper jammed"),
        Some(22) => ("permanent", "error", "power", "Charging contacts dirty"),
        Some(23) => ("permanent", "error", "power", "Charging station dirty"),
        Some(24) => (
            "transient",
            "warning",
            "navigation",
            "Stuck inside restricted area",
        ),
        Some(25) => ("permanent", "warning", "sensors", "Camera dirty"),
        Some(26) => ("permanent", "warning", "sensors", "Wall sensor dirty"),
        Some(27) => (
            "transient",
            "catastrophic",
            "attachments",
            "Mop module stuck",
        ),
        Some(29) => (
            "transient",
            "catastrophic",
            "unknown",
            "Animal excrements detected",
        ),
        Some(32) => (
            "permanent",
            "warning",
            "dock",
            "Auto-Empty Dock dustbin or dust bag missing",
        ),
        Some(34) => (
            "permanent",
            "warning",
            "dock",
            "Auto-Empty Dock filter clogged",
        ),
        Some(35) => (
            "permanent",
            "warning",
            "dock",
            "Auto-Empty Dock voltage abnormal",
        ),
        Some(38) => (
            "permanent",
            "warning",
            "dock",
            "Mop Dock Clean Water Tank empty or not installed",
        ),
        Some(39) => (
            "permanent",
            "warning",
            "dock",
            "Mop Dock Wastewater Tank full or not installed",
        ),
        Some(40) => (
            "permanent",
            "warning",
            "dock",
            "Mop Dock Water Filter not installed",
        ),
        Some(41) => (
            "permanent",
            "warning",
            "dock",
            "Mop Dock Clean Water Tank empty",
        ),
        Some(42) => (
            "permanent",
            "warning",
            "dock",
            "Mop Dock Cleaning Brush jammed",
        ),
        Some(44) => (
            "permanent",
            "warning",
            "dock",
            "Mop Dock Water Filter clogged",
        ),
        Some(100) => (
            "permanent",
            "catastrophic",
            "unknown",
            "Unknown hardware fault",
        ),
        Some(101) => ("unknown", "catastrophic", "sensors", "Compass fault"),
        Some(102) => ("unknown", "catastrophic", "sensors", "Right compass fault"),
        Some(103) => (
            "permanent",
            "catastrophic",
            "motors",
            "Main brush short circuit",
        ),
        Some(104) => (
            "permanent",
            "catastrophic",
            "motors",
            "Main brush open circuit",
        ),
        Some(105) => (
            "permanent",
            "catastrophic",
            "motors",
            "Left wheel short circuit",
        ),
        Some(106) => (
            "permanent",
            "catastrophic",
            "motors",
            "Left wheel open circuit",
        ),
        Some(107) => (
            "permanent",
            "catastrophic",
            "motors",
            "Right wheel short circuit",
        ),
        Some(108) => (
            "permanent",
            "catastrophic",
            "motors",
            "Right wheel open circuit",
        ),
        Some(109) => ("permanent", "catastrophic", "motors", "Fan open circuit"),
        Some(110) => (
            "permanent",
            "catastrophic",
            "sensors",
            "Motion tracking sensor initialization error",
        ),
        Some(111) => (
            "permanent",
            "catastrophic",
            "sensors",
            "Inertial measurement unit initialization error",
        ),
        Some(112) => ("permanent", "catastrophic", "power", "Charging uC fault"),
        Some(113) => ("permanent", "catastrophic", "core", "NVRAM fault"),
        Some(114) => ("permanent", "catastrophic", "core", "Wi-Fi module fault 1"),
        Some(115) => ("permanent", "catastrophic", "core", "Wi-Fi module fault 2"),
        Some(116) => ("permanent", "catastrophic", "sensors", "Odometer fault"),
        Some(117) => (
            "permanent",
            "catastrophic",
            "sensors",
            "Left odometer fault",
        ),
        Some(118) => (
            "permanent",
            "catastrophic",
            "sensors",
            "Right odometer fault",
        ),
        Some(119) => ("permanent", "catastrophic", "core", "Speaker fault"),
        Some(120) => (
            "permanent",
            "catastrophic",
            "sensors",
            "Wall sensor initialization error",
        ),
        Some(121) => ("permanent", "catastrophic", "sensors", "Wall sensor fault"),
        Some(122) => ("permanent", "catastrophic", "sensors", "Wall sensor fault"),
        _ => (
            "unknown",
            "unknown",
            "unknown",
            &*format!("Unknown error {label}"),
        ),
    };
    let vendor = if code.is_some_and(Value::is_number) {
        label
    } else {
        format!("unknown ({label})")
    };
    json!({
        "__class":"ValetudoRobotError", "metaData":{},
        "severity":{"kind":kind,"level":level}, "subsystem":subsystem,
        "message":message, "vendorErrorCode":vendor
    })
}

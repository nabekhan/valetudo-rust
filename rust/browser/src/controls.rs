//! Robot interaction rules shared by the dashboard, manual controller and tests.
use serde::Serialize;
use serde_json::Value;

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn basic_button_matrix() {
        for (state, enabled) in [
            ("idle", [true, false, false, true]),
            ("docked", [true, false, false, false]),
            ("paused", [true, false, true, true]),
            ("error", [true, false, true, true]),
            ("returning", [false, true, true, false]),
            ("moving", [false, true, true, false]),
            ("cleaning", [false, true, true, false]),
            ("manual_control", [false, false, true, false]),
        ] {
            assert_eq!(basic_enabled(state, false), enabled);
            assert!(basic_enabled(state, true)[2]);
        }
    }

    #[test]
    fn dock_requires_attachment_only_for_mop_actions() {
        for state in ["idle", "pause"] {
            assert_eq!(
                dock_actions("docked", state, false),
                [None, None, Some("trigger")]
            );
            assert_eq!(
                dock_actions("docked", state, true),
                [Some("start"), Some("start"), Some("trigger")]
            );
            assert_eq!(dock_actions("returning", state, true), [None; 3]);
        }
        assert_eq!(
            dock_actions("docked", "drying", true),
            [None, Some("stop"), None]
        );
        assert_eq!(
            dock_actions("docked", "cleaning", true),
            [Some("stop"), None, None]
        );
        assert_eq!(dock_actions("docked", "emptying", true), [None; 3]);
        assert_eq!(dock_actions("docked", "paused", true), [None; 3]);
    }

    #[test]
    fn preset_order_and_custom_selection() {
        let options = json!([
            "turbo", "high", "min", "custom", "medium", "low", "off", "max"
        ]);
        assert_eq!(
            presets(&options),
            ["off", "min", "low", "medium", "high", "max", "turbo"]
        );
        assert_eq!(
            presets(&json!([
                "mop",
                "vacuum_then_mop",
                "vacuum",
                "vacuum_and_mop"
            ])),
            ["vacuum", "vacuum_and_mop", "vacuum_then_mop", "mop"]
        );
        assert_eq!(friendly("custom"), "Custom");
        assert_eq!(friendly("vacuum_and_mop"), "Vacuum & Mop");
    }

    #[test]
    fn statistics_use_square_metres_and_unbounded_hours() {
        assert_eq!(statistic("area", 1250.).unwrap().1, "000.13 m²");
        assert_eq!(
            statistic("area", 12345.).unwrap(),
            ("Area", "001.23 m²".into())
        );
        assert_eq!(
            statistic("time", 90061.).unwrap(),
            ("Time", "25h 01m 01s".into())
        );
        assert_eq!(statistic("count", 3.).unwrap(), ("Count", "3".into()));
    }

    #[test]
    fn movement_normalization_and_thresholds() {
        let diagonal = Vector::keyboard([true, false, false, true], true);
        assert!((diagonal.velocity - std::f64::consts::FRAC_1_SQRT_2).abs() < 1e-12);
        assert_eq!(diagonal, Vector::stick(1., 1.));
        let standard = Vector::keyboard([true, false, false, true], false);
        assert_eq!(standard, Vector::stick(0., 1.));
        assert_eq!(Vector::keyboard([true; 4], true), Vector::default());
        let allowed = json!(["forward", "rotate_clockwise", "rotate_counterclockwise"]);
        assert_eq!(diagonal.command(&allowed), Some("forward"));
        assert_eq!(
            Vector::stick(0.5, -0.5).command(&allowed),
            Some("rotate_clockwise")
        );
        assert_eq!(Vector::stick(-0.25, 0.3).command(&allowed), None);
        assert_eq!(
            Vector::stick(-0.26, 0.3).command(&allowed),
            Some("rotate_counterclockwise")
        );
        assert_eq!(Vector::default().command(&allowed), None);
    }
}

pub fn basic_enabled(state: &str, resumable: bool) -> [bool; 4] {
    [
        matches!(state, "idle" | "docked" | "paused" | "error"),
        matches!(state, "cleaning" | "returning" | "moving"),
        resumable || !matches!(state, "idle" | "docked"),
        matches!(state, "idle" | "error" | "paused"),
    ]
}

/// Clean, dry and empty in the order displayed by Dock.
pub fn dock_actions(robot: &str, dock: &str, mop: bool) -> [Option<&'static str>; 3] {
    if robot != "docked" {
        return [None; 3];
    }
    let idle = matches!(dock, "idle" | "pause");
    let mop_action = |running| {
        if !mop {
            None
        } else if dock == running {
            Some("stop")
        } else if idle {
            Some("start")
        } else {
            None
        }
    };
    [
        mop_action("cleaning"),
        mop_action("drying"),
        idle.then_some("trigger"),
    ]
}

const LEVELS: [(&str, &str); 11] = [
    ("off", "Off"),
    ("min", "Min"),
    ("low", "Low"),
    ("medium", "Medium"),
    ("high", "High"),
    ("max", "Max"),
    ("turbo", "Turbo"),
    ("vacuum", "Vacuum"),
    ("vacuum_and_mop", "Vacuum & Mop"),
    ("vacuum_then_mop", "Vacuum then Mop"),
    ("mop", "Mop"),
];

pub fn friendly(value: &str) -> &'static str {
    if value == "custom" {
        return "Custom";
    }
    LEVELS
        .iter()
        .find(|(name, _)| *name == value)
        .map_or("", |(_, label)| *label)
}

pub fn presets(data: &Value) -> Vec<&str> {
    let mut values: Vec<_> = data
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .filter(|&s| s != "custom")
        .collect();
    values.sort_by_key(|s| LEVELS.iter().position(|(name, _)| name == s));
    values
}

pub fn statistic(kind: &str, value: f64) -> Option<(&'static str, String)> {
    match kind {
        "area" => {
            let area = value / 10000.;
            // JS toFixed breaks exact half-cent ties upward. Such binary
            // fractions are precisely the odd eighths of a square metre.
            let rounded = if (area * 8.).rem_euclid(2.) == 1. {
                (area * 100.).round() / 100.
            } else {
                area
            };
            Some(("Area", format!("{rounded:06.2} m²")))
        }
        "time" => Some((
            "Time",
            format!(
                "{:02}h {:02}m {:02}s",
                (value / 3600.).floor(),
                (value % 3600. / 60.).floor(),
                value % 60.
            ),
        )),
        "count" => Some(("Count", value.to_string())),
        _ => None,
    }
}

#[derive(Copy, Clone, Debug, Default, PartialEq, Serialize)]
pub struct Vector {
    pub velocity: f64,
    pub angle: f64,
}
impl Vector {
    /// The control plane has radius one, with positive Y pointing forward.
    pub fn stick(x: f64, y: f64) -> Self {
        let scale = (x * x + y * y).sqrt().max(1.);
        Self {
            velocity: y / scale,
            angle: x / scale * 120.,
        }
    }
    pub fn keyboard([w, a, s, d]: [bool; 4], high_res: bool) -> Self {
        let y = f64::from(w) - f64::from(s);
        let x = if high_res || y == 0. {
            f64::from(d) - f64::from(a)
        } else {
            0.
        };
        Self::stick(x, y)
    }
    pub fn command(self, allowed: &Value) -> Option<&'static str> {
        let allowed = allowed.as_array()?;
        [
            (self.velocity > 0.3, "forward"),
            (self.velocity < -0.3, "backward"),
            (self.angle > 30., "rotate_clockwise"),
            (self.angle < -30., "rotate_counterclockwise"),
        ]
        .into_iter()
        .find(|(active, cmd)| *active && allowed.iter().any(|v| v == cmd))
        .map(|(_, cmd)| cmd)
    }
}

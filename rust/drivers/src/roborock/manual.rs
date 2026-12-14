use super::*;

const MOVES: [&str; 4] = [
    "forward",
    "backward",
    "rotate_clockwise",
    "rotate_counterclockwise",
];

/// Shared MiIO remote-control state. The original exports a discrete controller
/// as well, but every current model registers only high-resolution control.
#[derive(Default)]
pub struct ManualControl {
    active: bool,
    sequence: u64,
}

impl ManualControl {
    /// Standalone equivalent of RoborockManualControlCapability. Does not change
    /// any model's registered capabilities.
    pub async fn discrete(
        &mut self,
        robot: &Roborock,
        method: &str,
        args: &Value,
    ) -> Result<Value> {
        if method == "getProperties" {
            return Ok(json!({"supportedMovementCommands":MOVES}));
        }
        self.execute(&robot.client, method, &args[0], None).await
    }
    pub(super) async fn execute(
        &mut self,
        client: &Client,
        method: &str,
        input: &Value,
        limit: Option<f64>,
    ) -> Result<Value> {
        let (method, params) = match method {
            "enableManualControl" | "disableManualControl" => {
                self.sequence = 0;
                self.active = method == "enableManualControl";
                (
                    if self.active {
                        "app_rc_start"
                    } else {
                        "app_rc_end"
                    },
                    json!([]),
                )
            }
            "manualControlActive" => return Ok(json!(self.active)),
            "manualControl" => {
                let (omega, velocity) = if let Some(limit) = limit {
                    let angle = input["angle"]
                        .as_f64()
                        .ok_or(Error::Invalid("Missing angle"))?;
                    let velocity = input["velocity"]
                        .as_f64()
                        .ok_or(Error::Invalid("Missing velocity"))?;
                    (-angle.to_radians(), (velocity / 2.5).clamp(-limit, limit))
                } else {
                    let turn = 60f64.to_radians();
                    match input.as_str() {
                        Some("forward") => (0., 0.29),
                        Some("backward") => (0., -0.29),
                        Some("rotate_clockwise") => (-turn, 0.),
                        Some("rotate_counterclockwise") => (turn, 0.),
                        _ => return Err(Error::Invalid("Invalid movementCommand.")),
                    }
                };
                self.sequence += 1;
                let number = |n: f64| if n == 0. { json!(0) } else { json!(n) };
                (
                    "app_rc_move",
                    json!([{
                    "omega":number(omega),
                    "velocity":number(velocity),
                    "seqnum":self.sequence
                    }]),
                )
            }
            _ => {
                let name = if limit.is_some() {
                    "HighResolutionManualControlCapability"
                } else {
                    "ManualControlCapability"
                };
                return Err(Error::Unsupported(name.into(), method.into()));
            }
        };
        Ok(client.command(method, params, Options::default()).await?)
    }
}

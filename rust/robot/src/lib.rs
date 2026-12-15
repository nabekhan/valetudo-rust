//! Robot API and the non-embedded Valetudo simulator.
mod dispatch;
pub use dispatch::{dispatch, present};
#[cfg(feature = "simulator")]
mod map;
#[cfg(feature = "simulator")]
mod mock;
pub mod registry;

#[cfg(feature = "simulator")]
pub use mock::MockValetudoRobot;
use serde_json::{Value, json};

/// The robot contract used by the API, independent of transport or server runtime.
pub trait ValetudoRobot {
    fn identity(&self) -> Value;
    fn properties(&self) -> Value;
    fn attributes(&self) -> Value;
    fn map(&self) -> Value;
    fn capabilities(&self) -> &[&'static str];
    /// Static declaration for a registered capability, without a firmware request.
    fn capability_profile(&self, _name: &str) -> Option<&'static registry::CapabilityProfile> {
        None
    }
    fn capability_request(
        &mut self,
        method: &str,
        capability: &str,
        resource: &str,
        body: &Value,
    ) -> Option<(u16, Value)>;
    /// Advance local timers or consume cached updates without contacting firmware.
    fn poll(&mut self);
    /// Refresh the device for the two state endpoints that call pollState.
    /// The default serves local state already advanced by poll().
    /// Errors are the complete error text sent by the state route.
    fn poll_state(&mut self) -> Result<(), String> {
        Ok(())
    }
    /// Read both parts of a single state snapshot.
    fn state(&self) -> Value {
        robot_state(self.attributes(), self.map())
    }
    fn map_revision(&self) -> u64;
}

/// Assemble a RobotState without reserializing large compressed map layers.
#[must_use]
pub fn robot_state(attributes: Value, map: Value) -> Value {
    let mut state = json!({"__class": "RobotState", "metaData": {"version": 1}});
    state["attributes"] = attributes;
    state["map"] = map;
    state
}

/// Router for the robot branch of API v2.
#[cfg(not(feature = "simulator"))]
#[derive(Clone, Debug)]
pub struct Robot<R: ?Sized>(pub R);

/// Router for the robot branch of API v2. Defaults to the simulator.
#[cfg(feature = "simulator")]
#[derive(Clone, Debug)]
pub struct Robot<R: ?Sized = MockValetudoRobot>(pub R);

/// Common router type for an application that chooses the robot at startup.
pub type DynRobot = Robot<dyn ValetudoRobot + Send>;

impl<R: ValetudoRobot + Send + 'static> Robot<R> {
    /// Keep the same request and revision API after runtime selection.
    #[must_use]
    pub fn boxed(self) -> Box<DynRobot> {
        Box::new(self)
    }
}

#[cfg(feature = "simulator")]
impl Default for Robot {
    fn default() -> Self {
        Self(MockValetudoRobot::default())
    }
}

#[cfg(feature = "simulator")]
impl Robot {
    /// Supply a Math.random-compatible source in [0, 1) for reproducible Wi-Fi readings.
    #[must_use]
    pub fn with_random_source(random: fn() -> f64) -> Self {
        Self(MockValetudoRobot::with_random_source(random))
    }
}

impl<R: ValetudoRobot + ?Sized> Robot<R> {
    /// Advance pending operations, allowing SSE to avoid constructing unchanged maps.
    pub fn revision(&mut self) -> u64 {
        self.0.poll();
        self.0.map_revision()
    }

    /// Returns None for unregistered routes and JSON null for sendStatus responses.
    pub fn request(&mut self, method: &str, path: &str, body: &Value) -> Option<(u16, Value)> {
        let path = path.strip_prefix("/api/v2/robot")?.trim_end_matches('/');
        self.0.poll();
        if let Some(route) = path.strip_prefix("/capabilities/") {
            let (name, resource) = route.split_once('/').unwrap_or((route, ""));
            let capability = self
                .0
                .capabilities()
                .iter()
                .copied()
                .find(|c| c.eq_ignore_ascii_case(name))?;
            return self
                .0
                .capability_request(method, capability, resource, body);
        }
        if method != "GET" {
            return None;
        }
        if matches!(path, "/state" | "/state/attributes")
            && let Err(error) = self.0.poll_state()
        {
            return Some((500, Value::String(error)));
        }
        let value = match path {
            "" => self.0.identity(),
            "/properties" => self.0.properties(),
            "/state/attributes" => self.0.attributes(),
            "/state/map" => self.0.map(),
            "/state" => self.0.state(),
            "/capabilities" => json!(self.0.capabilities()),
            _ => return None,
        };
        Some((200, value))
    }
}

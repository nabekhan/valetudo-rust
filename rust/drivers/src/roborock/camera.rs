use super::*;
pub use crate::camera::{Camera, CameraHost, S8_ARGS};
impl Roborock {
    pub fn set_camera_host(&mut self, host: impl CameraHost + 'static) -> Result<()> {
        if self.capability("DuststreamingCapability").is_none() {
            return Err(Error::Invalid("Model has no DuststreamingCapability"));
        }
        self.camera = Some(Camera::new(host));
        Ok(())
    }
    pub(crate) fn take_independent_camera(&mut self) -> Option<Camera> {
        self.camera.take_if(|camera| camera.independent())
    }
    pub fn camera(&mut self) -> Option<&mut Camera> {
        self.camera.as_mut()
    }
    pub(super) fn camera_command(
        &mut self,
        method: &str,
        cap: &CapabilityProfile,
    ) -> Result<Value> {
        Camera::command(self.camera.as_mut(), cap, method).ok_or_else(|| {
            if method == "selfDestruct" {
                Error::Host(cap.name.clone())
            } else {
                Error::Unsupported(cap.name.clone(), method.into())
            }
        })
    }
}

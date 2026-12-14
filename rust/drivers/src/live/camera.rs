//! A UDP camera has no dependency on a firmware reply. Keep its socket,
//! subscriber and watchdog waits live even during a forced MiIO handshake.
use super::*;
use crate::camera::Camera;
use bytes::Bytes;

pub(super) const CAPABILITY: &str = "DuststreamingCapability";
type Video = mpsc::Receiver<Bytes>;

pub(super) enum Request {
    Subscribe(oneshot::Sender<Option<Video>>),
    Uninstall(oneshot::Sender<()>),
    Execute {
        profile: &'static registry::CapabilityProfile,
        operation: String,
        reply: Completion,
    },
}

pub(super) fn attach(
    driver: Driver<'_>,
) -> (
    Option<mpsc::Sender<Request>>,
    impl Future<Output = ()> + use<>,
) {
    let source = match driver {
        #[cfg(feature = "roborock")]
        Driver::Roborock(r) => r.take_independent_camera(),
        #[cfg(feature = "dreame")]
        Driver::Dreame(r) => r.take_independent_camera(),
        #[cfg(feature = "midea")]
        Driver::Midea(r) => r.take_independent_camera(),
        #[cfg(feature = "viomi")]
        Driver::Viomi(_) => None,
    };
    let (tx, requests) = mpsc::channel(16);
    (source.is_some().then_some(tx), run(source, requests))
}

async fn run(source: Option<Camera>, mut requests: mpsc::Receiver<Request>) {
    let Some(mut camera) = source else {
        return std::future::pending().await;
    };
    loop {
        camera.tick();
        let deadline = camera.deadline();
        let timer = async {
            if let Some(at) = deadline {
                tokio::time::sleep_until(at).await;
            } else {
                std::future::pending().await
            }
        };
        let request = tokio::select! {
            () = timer => continue,
            () = camera.next_input() => continue,
            request = requests.recv() => request,
        };
        match request {
            Some(Request::Subscribe(reply)) => {
                let _ = reply.send(camera.subscribe().ok());
            }
            Some(Request::Uninstall(reply)) => {
                camera.uninstall();
                let _ = reply.send(());
            }
            Some(Request::Execute {
                profile,
                operation,
                reply,
            }) => {
                let result =
                    Camera::command(Some(&mut camera), profile, &operation).ok_or_else(|| {
                        Error::Selection(format!(
                            "Unsupported capability or operation: {CAPABILITY}.{operation}"
                        ))
                    });
                let _ = reply.send(result);
            }
            None => break,
        }
    }
}

impl<'a> Driver<'a> {
    fn camera(self) -> Option<&'a mut Camera> {
        match self {
            #[cfg(feature = "roborock")]
            Self::Roborock(r) => r.camera(),
            #[cfg(feature = "dreame")]
            Self::Dreame(r) => r.camera(),
            #[cfg(feature = "midea")]
            Self::Midea(r) => r.camera(),
            #[cfg(feature = "viomi")]
            Self::Viomi(_) => None,
        }
    }
}

impl LiveRobot {
    /// Wait for room on the control channel. A burst of new subscribers
    /// must not cause a kill request to be silently lost.
    pub async fn uninstall_camera(&self) -> Result<()> {
        if let Some(tx) = &self.metadata.camera {
            let (reply, response) = oneshot::channel();
            tx.send(Request::Uninstall(reply))
                .await
                .map_err(|_| Error::Closed)?;
            return response.await.map_err(|_| Error::Closed);
        }
        self.with_driver(|driver| {
            if let Some(camera) = driver.camera() {
                camera.uninstall();
            }
        })
        .await
    }

    pub(super) fn camera_command(
        &self,
        tx: &mpsc::Sender<Request>,
        operation: &str,
    ) -> Result<Value> {
        let profile = self
            .capability_profile(CAPABILITY)
            .ok_or_else(|| Error::Selection(CAPABILITY.into()))?;
        let (reply, rx) = sync::sync_channel(1);
        tx.try_send(Request::Execute {
            profile,
            operation: operation.to_owned(),
            reply,
        })
        .map_err(|e| match e {
            mpsc::error::TrySendError::Closed(_) => Error::Closed,
            mpsc::error::TrySendError::Full(_) => Error::Busy,
        })?;
        rx.recv().map_err(|_| Error::Closed)?
    }

    /// Call only after authorization and the duststreaming consent check.
    pub async fn subscribe_camera(&self) -> Result<Option<Video>> {
        if let Some(tx) = &self.metadata.camera {
            let (reply, response) = oneshot::channel();
            tx.send(Request::Subscribe(reply))
                .await
                .map_err(|_| Error::Closed)?;
            return response.await.map_err(|_| Error::Closed);
        }
        self.with_driver(|driver| driver.camera()?.subscribe().ok())
            .await
    }
}

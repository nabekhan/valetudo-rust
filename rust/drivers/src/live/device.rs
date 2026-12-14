use super::{Command, Config, Driver, Endpoints, Error, Result, Snapshot, Transport, Update};
#[cfg(feature = "dreame")]
use crate::dreame::Dreame;
#[cfg(feature = "midea")]
use crate::midea::Midea;
#[cfg(any(feature = "roborock", feature = "dreame", feature = "viomi"))]
use crate::miio::{self, Vendor};
#[cfg(feature = "midea")]
use crate::msmart;
#[cfg(feature = "roborock")]
use crate::roborock::Roborock;
#[cfg(feature = "viomi")]
use crate::viomi::Viomi;
use serde_json::Value;
use std::sync::Arc;
use tokio::sync::{broadcast, mpsc, watch};
#[cfg(feature = "midea")]
use valetudo_robot::registry::Family;

// Keep each driver paired with its own session and typed event receiver.
pub(super) enum Device {
    #[cfg(feature = "roborock")]
    Roborock(Box<Roborock>, miio::Session),
    #[cfg(feature = "dreame")]
    Dreame(Box<Dreame>, miio::Session),
    #[cfg(feature = "viomi")]
    Viomi(Box<Viomi>, miio::Session),
    #[cfg(feature = "midea")]
    Midea(Box<Midea>, msmart::Session),
}

// Each vendor exposes the same operations with different concrete error,
// event and update types. Keep these differences inside this module.
macro_rules! with_device {
    ($device:expr, |$d:ident, $s:ident| $body:expr) => {
        match $device {
            #[cfg(feature = "roborock")]
            Device::Roborock($d, $s) => $body,
            #[cfg(feature = "dreame")]
            Device::Dreame($d, $s) => $body,
            #[cfg(feature = "viomi")]
            Device::Viomi($d, $s) => $body,
            #[cfg(feature = "midea")]
            Device::Midea($d, $s) => $body,
        }
    };
}

impl Device {
    pub(super) async fn bind(
        config: &mut Config,
        transport: Transport,
    ) -> Result<(Self, axum::Router)> {
        let name = &config.profile.implementation;
        let embedded = config.embedded;
        let mismatch = || Error::Transport(name.clone());
        let (mut device, routes) = match transport {
            #[cfg(any(feature = "roborock", feature = "dreame", feature = "viomi"))]
            Transport::Miio(cfg) => {
                let model = miio::Model::from_profile(config.profile).map_err(|_| mismatch())?;
                let (ip, port, key) = (cfg.advertised_ip, cfg.advertised_port, cfg.cloud_secret);
                let session = miio::Session::bind(model, cfg).await?;
                let routes =
                    miio::gslb_router(ip, port.unwrap_or(session.cloud_addr().port()), key);
                let client = session.client.clone();
                let device = match model.vendor() {
                    #[cfg(feature = "roborock")]
                    Vendor::Roborock => {
                        Self::Roborock(Box::new(Roborock::new(client, embedded)?), session)
                    }
                    #[cfg(feature = "dreame")]
                    Vendor::Dreame => {
                        Self::Dreame(Box::new(Dreame::new(client, embedded)?), session)
                    }
                    #[cfg(feature = "viomi")]
                    Vendor::Viomi => Self::Viomi(Box::new(Viomi::new(client, embedded)?), session),
                };
                (device, routes)
            }
            #[cfg(feature = "midea")]
            Transport::MSmart(cfg) => {
                if config.profile.family() != Family::Midea {
                    return Err(mismatch());
                }
                let session = msmart::Session::bind(cfg).await?;
                let driver = Midea::from_profile(session.client.clone(), config.profile, embedded)?;
                (Self::Midea(Box::new(driver), session), msmart::ota_routes())
            }
        };
        with_device!(&mut device, |d, _s| d.low_memory =
            embedded && config.low_memory);
        if let Some(map) = config.recovered_map.take() {
            with_device!(&mut device, |d, _s| d.map = map);
        }
        Ok((device, routes))
    }
    pub(super) fn driver(&mut self) -> Driver<'_> {
        match self {
            #[cfg(feature = "roborock")]
            Self::Roborock(d, _) => Driver::Roborock(d),
            #[cfg(feature = "dreame")]
            Self::Dreame(d, _) => Driver::Dreame(d),
            #[cfg(feature = "viomi")]
            Self::Viomi(d, _) => Driver::Viomi(d),
            #[cfg(feature = "midea")]
            Self::Midea(d, _) => Driver::Midea(d),
        }
    }
    #[cfg(any(feature = "roborock", feature = "dreame", feature = "viomi"))]
    pub(super) fn miio_client(&self) -> Option<miio::Client> {
        match self {
            #[cfg(feature = "roborock")]
            Self::Roborock(_, s) => Some(s.client.clone()),
            #[cfg(feature = "dreame")]
            Self::Dreame(_, s) => Some(s.client.clone()),
            #[cfg(feature = "viomi")]
            Self::Viomi(_, s) => Some(s.client.clone()),
            #[cfg(feature = "midea")]
            Self::Midea(_, _) => None,
        }
    }
    pub(super) fn endpoints(&self) -> Endpoints {
        match self {
            #[cfg(feature = "roborock")]
            Self::Roborock(_, s) => Endpoints::Miio {
                local: s.local_addr(),
                cloud: s.cloud_addr(),
            },
            #[cfg(feature = "dreame")]
            Self::Dreame(_, s) => Endpoints::Miio {
                local: s.local_addr(),
                cloud: s.cloud_addr(),
            },
            #[cfg(feature = "viomi")]
            Self::Viomi(_, s) => Endpoints::Miio {
                local: s.local_addr(),
                cloud: s.cloud_addr(),
            },
            #[cfg(feature = "midea")]
            Self::Midea(_, s) => Endpoints::MSmart {
                mqtt: s.mqtt,
                https: s.https,
            },
        }
    }
    pub(super) fn snapshot(&self, previous: Option<&Snapshot>) -> Snapshot {
        with_device!(self, |d, _s| {
            let revision = d.map_revision();
            let map = match previous {
                Some(old)
                    if old.revision == revision
                        && old.map["metaData"]["nonce"] == d.map()["metaData"]["nonce"] =>
                {
                    old.map.clone()
                }
                _ => Arc::new(d.map().clone()),
            };
            Snapshot {
                map,
                revision,
                attributes: match previous {
                    Some(old)
                        if old
                            .attributes
                            .as_array()
                            .is_some_and(|attrs| attrs == d.attributes()) =>
                    {
                        old.attributes.clone()
                    }
                    _ => Arc::new(Value::Array(d.attributes().to_vec())),
                },
            }
        })
    }
    pub(super) async fn publish(
        &mut self,
        state: &watch::Sender<Snapshot>,
        events: &broadcast::Sender<Update>,
        observe: &mut impl AsyncFnMut(&Update),
    ) {
        let updates: Vec<Update> =
            with_device!(self, |d, _s| d.drain_updates().map(Update::from).collect());
        // A reducer can throw after mutating an attribute, or a room-name
        // lookup can fail after installing a map. Reflect those mutations
        // in direct reads without inventing a publication or map revision.
        let published = updates
            .iter()
            .any(|u| matches!(u, Update::Attributes | Update::Map));
        let next = self.snapshot(Some(&state.borrow()));
        state.send_if_modified(|cached| {
            *cached = next;
            published
        });
        for update in updates {
            if matches!(update, Update::Raise(_) | Update::Processed(_)) {
                observe(&update).await;
            }
            let _ = events.send(update);
        }
    }
    #[cfg(any(feature = "roborock", feature = "dreame", feature = "viomi"))]
    async fn upload(&mut self, upload: miio::Upload) -> Result<bool> {
        match self {
            #[cfg(feature = "roborock")]
            Self::Roborock(d, _) => Ok(d.upload(upload).await?),
            #[cfg(feature = "dreame")]
            Self::Dreame(d, _) => Ok(d.upload(&upload.data)?),
            #[cfg(feature = "viomi")]
            Self::Viomi(d, _) => Ok(d.upload(&upload.data)?),
            #[cfg(feature = "midea")]
            Self::Midea(_, _) => Err(Error::Transport("MSmart".into())),
        }
    }
    pub(super) async fn run(
        &mut self,
        mut commands: mpsc::Receiver<Command>,
        state: &watch::Sender<Snapshot>,
        events: &broadcast::Sender<Update>,
        observe: &mut impl AsyncFnMut(&Update),
    ) {
        loop {
            // Only the wait is raced. Once selected, a command or event
            // runs to completion unless the whole session shuts down.
            let command = with_device!(&mut *self, |d, s| tokio::select! {
                request = commands.recv() => match request {
                    Some(command) => command,
                    None => break,
                },
                event = d.next_event(&mut s.events) => {
                    let Some(event) = event else { break };
                    let outcome = d.handle(event).await;
                    self.publish(state, events, observe).await;
                    let notification = match outcome {
                        Ok(Some(event)) => Update::from(event),
                        Err(e) => Update::Fault(e.to_string()),
                        Ok(None) => continue,
                    };
                    let _ = events.send(notification);
                    continue;
                }
            });
            match command {
                Command::Execute {
                    capability,
                    operation,
                    args,
                    reply,
                } => {
                    let result = with_device!(&mut *self, |d, _s| d
                        .execute(&capability, &operation, &args)
                        .await
                        .map_err(Error::from));
                    self.publish(state, events, observe).await;
                    let _ = reply.send(result);
                }
                Command::Poll(reply) => {
                    let result = with_device!(&mut *self, |d, _s| d
                        .poll_state()
                        .await
                        .map_err(Error::from));
                    self.publish(state, events, observe).await;
                    let _ = reply.send(result.map(|()| Value::Null));
                }
                #[cfg(any(feature = "roborock", feature = "dreame", feature = "viomi"))]
                Command::Upload(upload, reply) => {
                    let result = self.upload(upload).await;
                    self.publish(state, events, observe).await;
                    if let Err(e) = &result {
                        let _ = events.send(Update::Fault(e.to_string()));
                    }
                    let _ = reply.send(result);
                }
                Command::Host(call) => {
                    let complete = call(self.driver());
                    self.publish(state, events, observe).await;
                    complete();
                }
            }
        }
    }
    pub(super) async fn shutdown(self) -> Result<()> {
        match self {
            #[cfg(feature = "roborock")]
            Self::Roborock(_, s) => s.shutdown().await?,
            #[cfg(feature = "dreame")]
            Self::Dreame(_, s) => s.shutdown().await?,
            #[cfg(feature = "viomi")]
            Self::Viomi(_, s) => s.shutdown().await?,
            #[cfg(feature = "midea")]
            Self::Midea(_, s) => s.shutdown().await,
        }
        Ok(())
    }
}

use super::*;
use bytes::BytesMut;
use rumqttc::{
    ConnAck, ConnectReturnCode, Packet as Mqtt, PubAck, PubComp, PubRec, QoS, SubAck,
    SubscribeReasonCode, UnsubAck,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio_rustls::server::TlsStream;
type Stream = TlsStream<tokio::net::TcpStream>;

async fn read(stream: &mut Stream, buf: &mut BytesMut) -> Option<Mqtt> {
    loop {
        match Mqtt::read(buf, 16 * 1024 * 1024) {
            Ok(packet) => return Some(packet),
            Err(rumqttc::mqttbytes::Error::InsufficientBytes(_)) => {
                if stream.read_buf(buf).await.ok()? == 0 {
                    return None;
                }
            }
            Err(_) => return None,
        }
    }
}
async fn write(stream: &mut Stream, packet: Mqtt) -> Option<()> {
    let mut bytes = BytesMut::new();
    packet.write(&mut bytes, 1024 * 1024).ok()?;
    stream.write_all(&bytes).await.ok()
}
fn incoming(msg: Value, shared: &Shared) -> Option<Event> {
    if let Some(data) = msg["data"].as_str() {
        let result = hex::decode(data).map_err(|_| Error::Hex).and_then(|b| {
            Packet::decode(&b)?;
            Ok(b)
        });
        let mut routes = shared.routing();
        if routes
            .pending
            .as_ref()
            .is_some_and(|p| msg["nonce"] == p.nonce)
        {
            if let Some(p) = routes.pending.take() {
                let _ = p.reply.send(result);
            }
            return None;
        }
        return result.ok().map(Event::Packet);
    }
    let (kind, key) = match msg["protocol"].as_str()? {
        "map" => ("map", "fullMap"),
        "track" => ("track", "fullTrack"),
        _ => return None,
    };
    Some(Event::Upload(
        kind.into(),
        json!(msg["data"][key].as_str()?),
    ))
}
pub(super) async fn serve(mut stream: Stream, shared: Arc<Shared>, events: mpsc::Sender<Event>) {
    let mut buf = BytesMut::new();
    let Ok(Some(Mqtt::Connect(connect))) =
        timeout(Duration::from_secs(15), read(&mut stream, &mut buf)).await
    else {
        return;
    };
    let (tx, mut rx) = mpsc::channel(16);
    let id = connect.client_id;
    let keep = Duration::from_millis(u64::from(connect.keep_alive) * 1500);
    if write(
        &mut stream,
        Mqtt::ConnAck(ConnAck::new(ConnectReturnCode::Success, false)),
    )
    .await
    .is_none()
    {
        return;
    }
    let _ = events.send(Event::Connected(id.clone())).await;
    let mut received = std::collections::HashSet::new();
    let mut expires = tokio::time::Instant::now() + keep;
    loop {
        let response = tokio::select! {
            _ = tokio::time::sleep_until(expires), if !keep.is_zero() => break,
            Some(outbound) = rx.recv() => outbound,
            packet = read(&mut stream, &mut buf) => {
                expires = tokio::time::Instant::now() + keep;
                match process(packet, &shared, &tx, &events, &mut received) {
                    Action::Reply(packet) => packet,
                    Action::Continue => continue,
                    Action::Close => break,
                }
            }
        };
        if !matches!(
            timeout(Duration::from_secs(5), write(&mut stream, response)).await,
            Ok(Some(()))
        ) {
            break;
        }
    }
    shared
        .routing()
        .topics
        .retain(|_, (_, sender)| !sender.same_channel(&tx));
    let _ = events.send(Event::Disconnected(id)).await;
}

enum Action {
    Reply(Mqtt),
    Continue,
    Close,
}

fn target(topic: &str) -> Option<Target> {
    if !topic.ends_with("/down") {
        return None;
    }
    match topic.split('/').next()? {
        "device" => Some(Target::Device),
        "ai" => Some(Target::Ai),
        "map" => Some(Target::Map),
        _ => None,
    }
}
fn process(
    packet: Option<Mqtt>,
    shared: &Shared,
    tx: &mpsc::Sender<Mqtt>,
    events: &mpsc::Sender<Event>,
    received: &mut std::collections::HashSet<u16>,
) -> Action {
    Action::Reply(match packet {
        Some(Mqtt::Subscribe(s)) => {
            let mut codes = Vec::with_capacity(s.filters.len());
            let mut routing = shared.routing();
            for filter in s.filters {
                codes.push(SubscribeReasonCode::Success(filter.qos));
                if let Some(target) = target(&filter.path) {
                    routing.topics.insert(target, (filter.path, tx.clone()));
                }
            }
            Mqtt::SubAck(SubAck::new(s.pkid, codes))
        }
        Some(Mqtt::Unsubscribe(u)) => {
            shared
                .routing()
                .topics
                .retain(|_, (topic, sender)| !sender.same_channel(tx) || !u.topics.contains(topic));
            Mqtt::UnsubAck(UnsubAck::new(u.pkid))
        }
        Some(Mqtt::PingReq) => Mqtt::PingResp,
        Some(Mqtt::Publish(p)) => {
            // Retransmission of an outstanding QoS 2 publish only needs the PUBREC.
            if (p.qos != QoS::ExactlyOnce || received.insert(p.pkid))
                && let Ok(msg) = serde_json::from_slice(&p.payload)
                && let Some(event) = incoming(msg, shared)
                && events.try_send(event).is_err()
            {
                // Never block incoming command replies behind a full upload queue.
                return Action::Close;
            }
            match p.qos {
                QoS::AtMostOnce => return Action::Continue,
                QoS::AtLeastOnce => Mqtt::PubAck(PubAck::new(p.pkid)),
                QoS::ExactlyOnce => Mqtt::PubRec(PubRec::new(p.pkid)),
            }
        }
        Some(Mqtt::PubRel(r)) => {
            received.remove(&r.pkid);
            Mqtt::PubComp(PubComp::new(r.pkid))
        }
        _ => return Action::Close,
    })
}

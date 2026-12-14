//! SSDP and DNS-SD for a selected LAN address or isolated test endpoints.
use crate::{Error, Server, Shared, host::Fixture};
use serde_json::Value;
use simple_dns::{
    CLASS, Name, Packet, PacketFlag, QTYPE, ResourceRecord,
    rdata::{A, AAAA, PTR, RData, SRV, TXT},
};
use std::{
    net::{IpAddr, Ipv4Addr, SocketAddr, SocketAddrV4},
    time::Duration,
};
use tokio::{
    net::UdpSocket,
    time::{Instant, sleep_until},
};

type Record = ResourceRecord<'static>;

fn records(descriptors: &[Value], addresses: &[IpAddr]) -> Result<Vec<Record>, Error> {
    let mut records = Vec::new();
    for service in descriptors {
        let kind = service["type"].as_str().ok_or("missing service type")?;
        let domain = Name::new(&format!("_{kind}._tcp.local"))?.into_owned();
        let label = service["name"].as_str().ok_or("missing service name")?;
        let label = label.replace('.', "-");
        if label.is_empty() || label.len() > 63 {
            return Err("Invalid DNS-SD instance label".into());
        }
        // Instance labels may contain spaces, unlike host labels.
        let instance = Name::new_unchecked(&format!("{label}.{domain}")).into_owned();
        let host = Name::new(service["host"].as_str().ok_or("missing host")?)?.into_owned();
        let port = service["port"]
            .as_u64()
            .and_then(|n| u16::try_from(n).ok())
            .ok_or("invalid service port")?;
        let mut txt = TXT::new();
        for (key, val) in service["txt"].as_object().ok_or("missing TXT records")? {
            let value = val.as_str().ok_or("invalid TXT record")?;
            txt.add_char_string(
                simple_dns::CharacterString::new(format!("{key}={value}").as_bytes())?.into_owned(),
            );
        }
        records.push(ResourceRecord::new(
            domain,
            CLASS::IN,
            28_800,
            RData::PTR(PTR(instance.clone())),
        ));
        records.push(ResourceRecord::new(
            instance.clone(),
            CLASS::IN,
            120,
            RData::SRV(SRV {
                priority: 0,
                weight: 0,
                port,
                target: host.clone(),
            }),
        ));
        records.push(ResourceRecord::new(
            instance,
            CLASS::IN,
            4500,
            RData::TXT(txt),
        ));
        for &ip in addresses {
            let data = match ip {
                IpAddr::V4(v4) => RData::A(A { address: v4.into() }),
                IpAddr::V6(v6) => RData::AAAA(AAAA { address: v6.into() }),
            };
            let address = ResourceRecord::new(host.clone(), CLASS::IN, 120, data);
            if !records.contains(&address) {
                records.push(address);
            }
        }
    }
    Ok(records)
}

fn answer(data: &[u8], records: &[Record]) -> Option<Vec<u8>> {
    let request = Packet::parse(data).ok()?;
    if request.has_flags(PacketFlag::RESPONSE) {
        return None;
    }
    let mut response = Packet::new_reply(request.id());
    response.set_flags(PacketFlag::AUTHORITATIVE_ANSWER);
    for question in request.questions {
        for record in records.iter().filter(|r| {
            r.name == question.qname
                && r.match_qtype(question.qtype)
                && r.match_qclass(question.qclass)
        }) {
            if !response.answers.contains(record) {
                response.answers.push(record.clone());
            }
            if question.qtype != QTYPE::ANY
                && let RData::PTR(instance) = &record.rdata
            {
                for related in records.iter().filter(|r| r.name == instance.0) {
                    if !response.additional_records.contains(related) {
                        response.additional_records.push(related.clone());
                    }
                    if let RData::SRV(srv) = &related.rdata {
                        for addr in records.iter().filter(|r| r.name == srv.target) {
                            if !response.additional_records.contains(addr) {
                                response.additional_records.push(addr.clone());
                            }
                        }
                    }
                }
            }
        }
    }
    if response.answers.is_empty() {
        return None;
    }
    response
        .additional_records
        .retain(|r| !response.answers.contains(r));
    response.build_bytes_vec_compressed().ok()
}

async fn announce(
    socket: &UdpSocket,
    peer: SocketAddrV4,
    records: &[Record],
    ttl_zero: bool,
) -> Result<(), Error> {
    let mut response = Packet::new_reply(0);
    response.set_flags(PacketFlag::AUTHORITATIVE_ANSWER);
    response.answers = records.to_vec();
    if ttl_zero {
        for answer in &mut response.answers {
            answer.ttl = 0;
        }
    }
    socket
        .send_to(&response.build_bytes_vec_compressed()?, peer)
        .await?;
    Ok(())
}

const BONJOUR: SocketAddrV4 = SocketAddrV4::new(Ipv4Addr::new(224, 0, 0, 251), 5353);
const SSDP: SocketAddrV4 = SocketAddrV4::new(Ipv4Addr::new(239, 255, 255, 250), 1900);

#[derive(Clone, Copy)]
enum Network {
    Fixture(Fixture),
    Interface(Ipv4Addr),
}

impl Network {
    async fn listen(self, group: SocketAddrV4, server: &Server) -> Option<UdpSocket> {
        let protocol = if group == BONJOUR { "mDNS" } else { "SSDP" };
        let result = match self {
            Self::Fixture(f) => {
                UdpSocket::bind((
                    Ipv4Addr::LOCALHOST,
                    if group == BONJOUR {
                        f.mdns_port
                    } else {
                        f.ssdp_port
                    },
                ))
                .await
            }
            Self::Interface(interface) => multicast_socket(interface, group),
        };
        match result {
            Ok(socket) => {
                if let Ok(addr) = socket.local_addr() {
                    let mode = match self {
                        Self::Fixture(_) => "fixture",
                        Self::Interface(_) => "multicast",
                    };
                    server
                        .streams
                        .log(&format!("{protocol} {mode} listening at {addr}"));
                }
                Some(socket)
            }
            Err(error) => {
                server
                    .streams
                    .warn(&format!("Unable to start {protocol}: {error}"));
                None
            }
        }
    }

    fn destination(self, peer: SocketAddr, query: &[u8]) -> SocketAddr {
        if matches!(self, Self::Interface(_))
            && peer.port() == BONJOUR.port()
            && Packet::parse(query).is_ok_and(|p| p.questions.iter().any(|q| !q.unicast_response))
        {
            BONJOUR.into()
        } else {
            peer
        }
    }
}

fn multicast_socket(interface: Ipv4Addr, group: SocketAddrV4) -> std::io::Result<UdpSocket> {
    use socket2::{Domain, Protocol, Socket, Type};
    let socket = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))?;
    socket.set_reuse_address(true)?;
    socket.bind(&SocketAddr::from((Ipv4Addr::UNSPECIFIED, group.port())).into())?;
    socket.set_multicast_if_v4(&interface)?;
    socket.set_multicast_ttl_v4(if group == BONJOUR { 255 } else { 2 })?;
    socket.join_multicast_v4(group.ip(), &interface)?;
    socket.set_nonblocking(true)?;
    UdpSocket::from_std(socket.into())
}

async fn receive<'a>(
    network: Network,
    socket: &'a Option<UdpSocket>,
    buf: &mut [u8],
) -> std::io::Result<(&'a UdpSocket, usize, SocketAddr)> {
    let Some(socket) = socket else {
        return std::future::pending().await;
    };
    loop {
        let (len, peer) = socket.recv_from(buf).await?;
        if peer.ip().is_loopback()
            || matches!(network, Network::Interface(_)) && crate::http::local(peer.ip())
        {
            return Ok((socket, len, peer));
        }
    }
}

fn network_state(mut addresses: Vec<IpAddr>) -> Vec<IpAddr> {
    addresses.sort_unstable();
    addresses.dedup();
    addresses
}

enum End {
    Shutdown,
    Restart,
    SocketError,
}

impl Server {
    pub async fn run_multicast(self: Shared, ip: Ipv4Addr) -> Result<(), Error> {
        self.discover(Network::Interface(ip), move || vec![ip.into()])
            .await
    }
    pub async fn run_discovery(
        self: Shared,
        fixture: Fixture,
        interfaces: impl Fn() -> Vec<IpAddr> + Send,
    ) -> Result<(), Error> {
        self.discover(Network::Fixture(fixture), interfaces).await
    }
    async fn discover(
        self: Shared,
        network: Network,
        interfaces: impl Fn() -> Vec<IpAddr> + Send,
    ) -> Result<(), Error> {
        let mut closed = self.closed.clone();
        loop {
            if closed.has_changed().unwrap_or(true) {
                return Ok(());
            }
            let services = self.services.lock().await.bonjour_services();
            if services.is_empty() {
                tokio::select! {
                    _ = closed.changed() => return Ok(()),
                    _ = self.signals.discovery.notified() => continue,
                }
            }
            let addresses = interfaces();
            let ip = addresses
                .iter()
                .find_map(|addr| match addr {
                    IpAddr::V4(ip) => Some(*ip),
                    IpAddr::V6(_) => None,
                })
                .unwrap_or(Ipv4Addr::LOCALHOST);
            let sorted = network_state(addresses);
            let ssdp = network.listen(SSDP, &self).await;
            let records = records(&services, &sorted).unwrap_or_else(|_| {
                self.streams.warn("Unable to encode Bonjour records");
                Vec::new()
            });
            let mdns = if records.is_empty() {
                None
            } else {
                network.listen(BONJOUR, &self).await
            };
            let publisher = mdns.as_ref().zip(match network {
                Network::Fixture(f) => f.bonjour_peer,
                Network::Interface(_) => Some(BONJOUR),
            });
            let mut delay = Duration::from_secs(1);
            let mut next = Instant::now();
            let mut check = Instant::now() + Duration::from_secs(30);
            let mut search = vec![0; 65_535];
            let mut query = vec![0; 65_535];
            let end = loop {
                tokio::select! {
                    biased;
                    _ = closed.changed() => break End::Shutdown,
                    _ = self.signals.discovery.notified() => break End::Restart,
                    _ = sleep_until(check) => {
                        if network_state(interfaces()) != sorted || ssdp.is_none() || mdns.is_none() {
                            break End::Restart;
                        }
                        check = Instant::now() + Duration::from_secs(30);
                    }
                    _ = sleep_until(next), if publisher.is_some() && delay < Duration::from_secs(3600) => {
                        if let Some((socket, peer)) = publisher
                            && announce(socket, peer, &records, false).await.is_err() {
                            break End::SocketError;
                        }
                        delay *= 3;
                        next = Instant::now() + delay;
                    }
                    packet = receive(network,&ssdp, &mut search) => {
                        let Ok((socket, n, peer)) = packet else { break End::SocketError };
                        let reply = self.services.lock().await.ssdp_reply(&search[..n], ip);
                        if let Some(reply) = reply {
                            let _ = socket.send_to(reply.as_bytes(), peer).await;
                        }
                    }
                    packet = receive(network,&mdns, &mut query) => {
                        let Ok((socket, n, peer)) = packet else { break End::SocketError };
                        if let Some(reply) = answer(&query[..n], &records)
                            && socket.send_to(&reply, network.destination(peer,&query[..n])).await.is_err() {
                            break End::SocketError;
                        }
                    }
                }
            };
            drop(ssdp);
            if let Some((socket, peer)) = publisher {
                let _ = announce(socket, peer, &records, true).await;
            }
            drop(mdns);
            match end {
                End::Shutdown => return Ok(()),
                End::Restart => continue,
                End::SocketError => {
                    self.streams.warn("Restarting discovery after socket error");
                    tokio::select! {
                        _ = closed.changed() => return Ok(()),
                        _ = tokio::time::sleep(Duration::from_secs(1)) => {},
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use simple_dns::{Question, TYPE};

    #[test]
    fn mdns_obeys_unicast_requests_and_legacy_source_ports() {
        let interface = Network::Interface(Ipv4Addr::LOCALHOST);
        let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, 5353));
        let legacy = SocketAddr::from((Ipv4Addr::LOCALHOST, 23001));
        for unicast in [true, false] {
            let mut request = Packet::new_query(0);
            request.questions.push(Question::new(
                Name::new("_valetudo._tcp.local").unwrap(),
                TYPE::PTR.into(),
                CLASS::IN.into(),
                unicast,
            ));
            let bytes = request.build_bytes_vec().unwrap();
            assert_eq!(
                interface.destination(addr, &bytes),
                if unicast { addr } else { BONJOUR.into() }
            );
            assert_eq!(interface.destination(legacy, &bytes), legacy);
            assert_eq!(
                Network::Fixture(Fixture::default()).destination(addr, &bytes),
                addr
            );
        }
    }
}

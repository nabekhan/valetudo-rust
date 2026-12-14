use super::*;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use valetudo_protocols::msmart::{ALL_INFO, Provisioning, RESPONSE, UUID_INFO};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
    Connecting,
    GettingUuid,
    Provisioning,
}
impl Phase {
    fn name(self) -> &'static str {
        match self {
            Self::Connecting => "connecting",
            Self::GettingUuid => "getting_uuid",
            Self::Provisioning => "provisioning",
        }
    }
}

/// The firmware needs a full UUID reply before ALL_INFO. A one-byte ACK
/// does not advance this state machine.
pub async fn provision(addr: SocketAddr, ssid: &str, password: &str) -> Result<()> {
    if !addr.ip().is_loopback() {
        return Err(Error::Address);
    }
    let mut state = Phase::Connecting;
    let sequence = async {
        let mut stream = tokio::net::TcpStream::connect(addr).await?;
        state = Phase::GettingUuid;
        stream
            .write_all(
                &Provisioning {
                    command_id: UUID_INFO,
                    payload: &[0],
                }
                .encode()?,
            )
            .await?;
        let mut buf = Vec::with_capacity(1024);
        loop {
            if stream.read_buf(&mut buf).await? == 0 {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::UnexpectedEof,
                    format!(
                        "Connection closed unexpectedly during state: {}",
                        state.name()
                    ),
                )
                .into());
            }
            let mut start = 0;
            while buf.len() - start >= 7 {
                let data = &buf[start..];
                if !data.starts_with(&[0xee, 1]) {
                    start += 1;
                    continue;
                }
                let len = 7 + usize::from(u16::from_be_bytes([data[4], data[5]]));
                if data.len() < len {
                    break;
                }
                let packet = Provisioning::decode(&data[..len])?;
                start += len;
                if state == Phase::GettingUuid
                    && packet.command_id == (UUID_INFO | RESPONSE)
                    && packet.payload.len() > 1
                {
                    state = Phase::Provisioning;
                    let id = rand::random::<u64>();
                    let payload = format!(
                        "{ssid}\n{password}\nhttps://euprod.mzrobo.com/\nGMT+00:00\n{id}\n1,13\nDE"
                    );
                    stream
                        .write_all(
                            &Provisioning {
                                command_id: ALL_INFO,
                                payload: payload.as_bytes(),
                            }
                            .encode()?,
                        )
                        .await?;
                } else if state == Phase::Provisioning && packet.command_id == (ALL_INFO | RESPONSE)
                {
                    return match packet.payload.first() {
                        Some(0) => Ok(()),
                        Some(code) => Err(Error::Provision(*code)),
                        None => Err(valetudo_protocols::Error::Length.into()),
                    };
                }
            }
            buf.drain(..start);
        }
    };
    timeout(Duration::from_secs(15), sequence)
        .await
        .map_err(|_| Error::ProvisionTimeout(state.name()))?
}

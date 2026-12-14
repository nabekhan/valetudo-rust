//! MSmart B8 packet and provisioning framing. Decoded payloads borrow the wire bytes.
use crate::Error;

pub const RESPONSE: u16 = 0x8000;
pub const ALL_INFO: u16 = 208;
pub const UUID_INFO: u16 = 213;
pub const NOTIFY_PROGRESS: u16 = 222;
pub const NOTIFY_RESULT: u16 = 223;

fn checksum(bytes: &[u8]) -> u8 {
    bytes.iter().copied().fold(0, u8::wrapping_add)
}

pub fn payload(command: u8, data: &[u8]) -> Vec<u8> {
    [&[0xaa, 1, command], data].concat()
}
pub fn legacy_payload(command: u8, data: &[u8]) -> Vec<u8> {
    [&[command], data].concat()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Packet<'a> {
    pub device_type: u8,
    pub message_id: u8,
    pub protocol_version: u8,
    pub device_protocol_version: u8,
    pub message_type: u8,
    pub payload: &'a [u8],
}
impl<'a> Packet<'a> {
    pub fn vacuum(message_type: u8, payload: &'a [u8]) -> Self {
        Self {
            message_type,
            payload,
            device_type: 0xb8,
            message_id: 0,
            protocol_version: 0,
            device_protocol_version: 0,
        }
    }
    pub fn encode(&self) -> Result<Vec<u8>, Error> {
        let length = u8::try_from(10 + self.payload.len()).map_err(|_| Error::Length)?;
        let mut out = vec![
            0xaa,
            length,
            self.device_type,
            0,
            0,
            0,
            self.message_id,
            self.protocol_version,
            self.device_protocol_version,
            self.message_type,
        ];
        out.extend(self.payload);
        out.push(checksum(&out[1..]).wrapping_neg());
        Ok(out)
    }
    pub fn decode(bytes: &'a [u8]) -> Result<Self, Error> {
        if bytes.len() < 11 {
            return Err(Error::Length);
        }
        if bytes[0] != 0xaa {
            return Err(Error::Magic);
        }
        if bytes[1] as usize != bytes.len() - 1 {
            return Err(Error::Length);
        }
        if checksum(&bytes[1..]) != 0 {
            return Err(Error::Checksum);
        }
        Ok(Self {
            device_type: bytes[2],
            message_id: bytes[6],
            protocol_version: bytes[7],
            device_protocol_version: bytes[8],
            message_type: bytes[9],
            payload: &bytes[10..bytes.len() - 1],
        })
    }
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Provisioning<'a> {
    pub command_id: u16,
    pub payload: &'a [u8],
}
impl<'a> Provisioning<'a> {
    pub fn encode(&self) -> Result<Vec<u8>, Error> {
        let length = u16::try_from(self.payload.len()).map_err(|_| Error::Length)?;
        let mut out = vec![0xee, 1];
        out.extend(self.command_id.to_be_bytes());
        out.extend(length.to_be_bytes());
        out.extend(self.payload);
        out.push(checksum(&out[2..]));
        Ok(out)
    }
    pub fn decode(bytes: &'a [u8]) -> Result<Self, Error> {
        if bytes.len() < 7 {
            return Err(Error::Length);
        }
        if !bytes.starts_with(&[0xee, 1]) {
            return Err(Error::Magic);
        }
        let end = bytes.len() - 1;
        if checksum(&bytes[2..end]) != bytes[end] {
            return Err(Error::Checksum);
        }
        if usize::from(u16::from_be_bytes([bytes[4], bytes[5]])) != end - 6 {
            return Err(Error::Length);
        }
        Ok(Self {
            command_id: u16::from_be_bytes([bytes[2], bytes[3]]),
            payload: &bytes[6..end],
        })
    }
}
mod b8;

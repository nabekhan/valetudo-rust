//! MiIO datagram codec. Time and I/O are owned by the transport.
use crate::Error;
use aes::{
    Aes128,
    cipher::{BlockDecryptMut, BlockEncryptMut, KeyIvInit, block_padding::Pkcs7},
};
use md5::{Digest, Md5};
use serde_json::Value;

#[derive(Debug, Clone, Copy)]
pub struct Stamp {
    pub value: u32,
    pub observed_ms: u64,
}
impl Stamp {
    pub fn at(self, now_ms: u64) -> Result<u32, Error> {
        let age = now_ms.saturating_sub(self.observed_ms);
        if self.value == 0 || age >= 120_000 {
            return u32::try_from(now_ms / 1000).map_err(|_| Error::Length);
        }
        self.value
            .checked_add((age / 1000) as u32)
            .ok_or(Error::Length)
    }
}
pub const fn hello() -> [u8; 32] {
    let mut bytes = [0xff; 32];
    bytes[0] = 0x21;
    bytes[1] = 0x31;
    bytes[2] = 0;
    bytes[3] = 32;
    bytes
}
pub struct Decoded {
    pub stamp: u32,
    pub device_id: u32,
    pub message: Option<Value>,
    pub token: Option<[u8; 16]>,
}
pub struct Codec {
    token: [u8; 16],
    key: [u8; 16],
    iv: [u8; 16],
}
impl Codec {
    pub fn new(token: [u8; 16]) -> Self {
        let key = Md5::digest(token).into();
        let iv = Md5::new()
            .chain_update(key)
            .chain_update(token)
            .finalize()
            .into();
        Self { token, key, iv }
    }
    fn checksum(&self, bytes: &[u8]) -> [u8; 16] {
        Md5::new()
            .chain_update(&bytes[..16])
            .chain_update(self.token)
            .chain_update(&bytes[32..])
            .finalize()
            .into()
    }
    pub fn encode(
        &self,
        value: Option<&Value>,
        device_id: u32,
        stamp: u32,
    ) -> Result<Vec<u8>, Error> {
        let mut out = hello().to_vec();
        if let Some(v) = value.filter(|v| !v.is_null()) {
            let json = serde_json::to_vec(v).map_err(|_| Error::Json)?;
            out.extend(
                cbc::Encryptor::<Aes128>::new(&self.key.into(), &self.iv.into())
                    .encrypt_padded_vec_mut::<Pkcs7>(&json),
            );
        }
        let size = u16::try_from(out.len()).map_err(|_| Error::Length)?;
        out[2..4].copy_from_slice(&size.to_be_bytes());
        out[4..8].fill(0);
        out[8..12].copy_from_slice(&device_id.to_be_bytes());
        out[12..16].copy_from_slice(&stamp.to_be_bytes());
        let sum = self.checksum(&out);
        out[16..32].copy_from_slice(&sum);
        Ok(out)
    }
    /// Accept a new handshake token only on a header-only packet.
    pub fn decode(&mut self, bytes: &[u8]) -> Result<Decoded, Error> {
        if bytes.len() < 32 || usize::from(u16::from_be_bytes([bytes[2], bytes[3]])) != bytes.len()
        {
            return Err(Error::Length);
        }
        if !bytes.starts_with(&[0x21, 0x31]) {
            return Err(Error::Magic);
        }
        let field = |offset| {
            u32::from_be_bytes([
                bytes[offset],
                bytes[offset + 1],
                bytes[offset + 2],
                bytes[offset + 3],
            ])
        };
        let mut packet = Decoded {
            stamp: field(12),
            device_id: field(8),
            token: None,
            message: None,
        };
        let check = <&[u8; 16]>::try_from(&bytes[16..32]).map_err(|_| Error::Length)?;
        if self.checksum(bytes) != *check {
            if bytes.len() != 32 {
                return Err(Error::Checksum);
            }
            packet.token = Some(*check);
            if *check != [0; 16] && *check != [255; 16] && *check != self.token {
                *self = Self::new(*check);
            }
        } else if bytes.len() > 32 {
            let data = cbc::Decryptor::<Aes128>::new(&self.key.into(), &self.iv.into())
                .decrypt_padded_vec_mut::<Pkcs7>(&bytes[32..])
                .map_err(|_| Error::Cipher)?;
            packet.message = Some(
                serde_json::from_slice(data.strip_suffix(&[0]).unwrap_or(&data))
                    .map_err(|_| Error::Json)?,
            );
        }
        Ok(packet)
    }
}

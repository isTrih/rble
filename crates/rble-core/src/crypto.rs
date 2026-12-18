//! Interoperability with the Rble/Mumble 1.5 UDP envelope only.
//! Packet format and safeguards follow src/crypto/CryptStateOCB2.cpp (BSD-3-Clause).
//! This legacy wire mode is not used for identity, storage or update signatures.
use crate::{Error, Result, control::CryptSetup};
use aes::{
    Aes128,
    cipher::{Block, BlockDecrypt, BlockEncrypt, KeyInit},
};
use subtle::ConstantTimeEq;

pub(crate) struct Cipher {
    aes: Aes128,
    outgoing: u128,
    incoming: u128,
    received: u32,
}
fn block(bytes: Option<&[u8]>) -> Result<[u8; 16]> {
    bytes
        .ok_or(Error::Protocol)?
        .try_into()
        .map_err(|_| Error::Protocol)
}
fn double(value: u128) -> u128 {
    (value << 1) ^ ((value >> 127) * 0x87)
}
impl Cipher {
    pub fn new(setup: &CryptSetup) -> Result<Self> {
        Ok(Self {
            aes: Aes128::new(&block(setup.key.as_deref())?.into()),
            outgoing: u128::from_le_bytes(block(setup.client_nonce.as_deref())?),
            incoming: u128::from_le_bytes(block(setup.server_nonce.as_deref())?),
            received: 1,
        })
    }
    pub fn client_nonce(&self) -> Vec<u8> {
        self.outgoing.to_le_bytes().to_vec()
    }
    pub fn reset_incoming(&mut self, nonce: &[u8]) -> Result<()> {
        // TLS and UDP have independent delivery order. A delayed sync
        // must not reopen the replay window for already delivered speech.
        let current = u128::from_le_bytes(block(Some(nonce))?);
        if current > self.incoming {
            self.incoming = current;
            self.received = u32::MAX;
        }
        Ok(())
    }
    fn aes_block(&self, input: u128, decode: bool) -> u128 {
        let mut buf: Block<Aes128> = input.to_be_bytes().into();
        if decode {
            self.aes.decrypt_block(&mut buf)
        } else {
            self.aes.encrypt_block(&mut buf)
        }
        u128::from_be_bytes(buf.into())
    }
    fn transform(&self, nonce: u128, mut bytes: &mut [u8], decode: bool) -> Option<[u8; 16]> {
        let mut delta = self.aes_block(nonce.swap_bytes(), false);
        let mut checksum = 0;
        while bytes.len() > 16 {
            let word = u128::from_be_bytes(bytes[..16].try_into().ok()?);
            // Use the authenticated TLS tunnel for reserved block patterns.
            if !decode && bytes.len() <= 32 && word >> 8 == 0 {
                return None;
            }
            delta = double(delta);
            let result = self.aes_block(word ^ delta, decode) ^ delta;
            checksum ^= if decode { result } else { word };
            bytes[..16].copy_from_slice(&result.to_be_bytes());
            bytes = &mut bytes[16..];
        }
        delta = double(delta);
        let mut last = self
            .aes_block(delta ^ (bytes.len() * 8) as u128, false)
            .to_be_bytes();
        for (b, k) in bytes.iter_mut().zip(&mut last) {
            let p = *b;
            *b ^= *k;
            *k = if decode { *b } else { p };
        }
        if decode && bool::from(last[..15].ct_eq(&delta.to_be_bytes()[..15])) {
            return None;
        }
        checksum ^= u128::from_be_bytes(last);
        Some(
            self.aes_block(checksum ^ delta ^ double(delta), false)
                .to_be_bytes(),
        )
    }
    pub fn seal_into<'a>(&mut self, plain: &[u8], data: &'a mut Vec<u8>) -> Option<&'a [u8]> {
        let next = self.outgoing.checked_add(1)?;
        data.clear();
        data.extend_from_slice(&[next as u8, 0, 0, 0]);
        data.extend_from_slice(plain);
        let tag = self.transform(next, &mut data[4..], false)?;
        data[1..4].copy_from_slice(&tag[..3]);
        self.outgoing = next;
        Some(data)
    }
    #[cfg(test)]
    fn seal(&mut self, plain: &[u8]) -> Option<Vec<u8>> {
        let mut data = Vec::new();
        self.seal_into(plain, &mut data)?;
        Some(data)
    }
    pub fn open<'a>(&mut self, data: &'a mut [u8]) -> Option<&'a [u8]> {
        if data.len() < 5 {
            return None;
        }
        let (header, body) = data.split_at_mut(4);
        let step = header[0].wrapping_sub(self.incoming as u8) as i8;
        if step == 0 || step <= -30 || (step < 0 && self.received & (1u32 << (-step as u32)) != 0) {
            return None;
        }
        let candidate = self.incoming.checked_add_signed(step as i128)?;
        let tag = self.transform(candidate, body, true)?;
        if !bool::from(tag[..3].ct_eq(&header[1..])) {
            return None;
        }
        // A failed tag must not advance the nonce or the replay window.
        if step > 0 {
            self.incoming = candidate;
            self.received = self.received.checked_shl(step as u32).unwrap_or(0) | 1;
        } else {
            self.received |= 1u32 << (-step as u32)
        }
        Some(body)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn fixture() -> Cipher {
        let bytes: Vec<u8> = (0..16).collect();
        Cipher::new(&CryptSetup {
            key: Some(bytes.clone()),
            client_nonce: Some(bytes.clone()),
            server_nonce: Some(bytes),
        })
        .unwrap()
    }
    #[test]
    fn reusing_the_wire_buffer_preserves_packet_boundaries() {
        let (mut sender, mut receiver) = (fixture(), fixture());
        let mut wire = Vec::with_capacity(1028);
        let capacity = wire.capacity();
        for size in [1024, 1, 100, 19, 512, 3] {
            let input = vec![42; size];
            let packet = sender.seal_into(&input, &mut wire).unwrap();
            assert_eq!(packet.len(), size + 4);
            assert_eq!(wire.capacity(), capacity);
            assert_eq!(receiver.open(&mut wire).unwrap(), input);
        }
    }
    #[test]
    fn upstream_reference_vectors() {
        let c = fixture();
        let nonce = c.outgoing;
        assert_eq!(
            c.transform(nonce, &mut [], false).unwrap(),
            0xbf3108130773ad5ec70ec69e7875a7b0u128.to_be_bytes()
        );
        let mut plain: Vec<u8> = (0..40).collect();
        let tag = c.transform(nonce, &mut plain, false).unwrap();
        assert_eq!(tag, 0x9db0cdf880f73e3e10d4eb3217766688u128.to_be_bytes());
        assert_eq!(
            &plain[..16],
            &0xf75d6bc8b4dc8d66b836a2b08b32a636u128.to_be_bytes()
        );
        assert_eq!(c.transform(nonce, &mut plain, true).unwrap(), tag);
        assert_eq!(plain, (0..40).collect::<Vec<u8>>());
    }
    #[test]
    fn sync_moves_forward_without_replaying_old_datagrams() {
        let (mut sender, mut receiver) = (fixture(), fixture());
        let initial = sender.client_nonce();
        let mut old = sender.seal(&[4, 2]).unwrap();
        let mut replay = old.clone();
        assert_eq!(receiver.open(&mut old).unwrap(), [4, 2]);
        receiver.reset_incoming(&initial).unwrap();
        assert!(receiver.open(&mut replay).is_none());
        for _ in 0..177 {
            sender.seal(&[1]).unwrap();
        }
        let mut missed = sender.seal(&[3]).unwrap();
        assert!(receiver.open(&mut missed).is_none());
        receiver.reset_incoming(&sender.client_nonce()).unwrap();
        let mut next = sender.seal(&[6, 7]).unwrap();
        assert_eq!(receiver.open(&mut next).unwrap(), [6, 7]);
        assert!(receiver.open(&mut replay).is_none());
    }
    #[test]
    fn ordered_late_duplicate_tamper_and_wrap() {
        let (mut sender, mut receiver) = (fixture(), fixture());
        for len in 1..=512 {
            let payload = vec![0x42; len];
            let mut first = sender.seal(&payload).unwrap();
            let mut second = sender.seal(&payload).unwrap();
            let mut bad = second.clone();
            bad[4] ^= 128;
            assert!(receiver.open(&mut bad).is_none());
            assert_eq!(receiver.open(&mut second).unwrap(), payload);
            let mut replay = first.clone();
            assert_eq!(receiver.open(&mut first).unwrap(), payload);
            assert!(receiver.open(&mut replay).is_none());
        }
        assert!(sender.seal(&[0; 32]).is_none());
    }
}

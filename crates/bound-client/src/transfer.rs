//! Encrypting a file once, and checking everything about it before it's saved.
use alloc::{boxed::Box, vec::Vec};

use aes_gcm::{Aes256Gcm, Nonce, aead::{Aead, KeyInit}};
use bound_domain::{CHUNK_BYTES, CHUNK_OVERHEAD, Manifest, Preamble, PublicKey, Signature, WrappedKey, chunks, encrypted_bytes, is_signed_by};
use bound_wire::{
    decode_manifest, encode_manifest, encode_preamble, encode_wrapped_keys, read_signed_manifest, signed_manifest_bytes, write_signed_manifest,
};
use hkdf::Hkdf;
use rand_core::CryptoRng;
use sha2::{Digest, Sha256};

use crate::{channel::Refused, pairing::random};

/// Opens one transfer's file and manifest. New for every transfer, which is why nonces can count.
#[derive(Clone, PartialEq, Eq)]
pub struct FileKey(pub [u8; 32]);

impl FileKey {
    /// Makes one.
    pub fn new(rng: &mut impl CryptoRng) -> Self {
        Self(random(rng))
    }

    fn cipher(&self, label: &[u8]) -> Result<Aes256Gcm, Refused> {
        let mut key = [0; 32];
        Hkdf::<Sha256>::new(None, &self.0).expand(label, &mut key).map_err(|_| Refused)?;
        Ok(Aes256Gcm::new(&key.into()))
    }
}

impl core::fmt::Debug for FileKey {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str("FileKey(hidden)")
    }
}

/// Encrypts or decrypts a file's chunks. Each stands alone, so a transfer can go on where it stopped.
pub struct Payload {
    cipher: Box<Aes256Gcm>,
    size: u64,
}

impl Payload {
    /// For a file of this size.
    pub fn new(key: &FileKey, size: u64) -> Result<Self, Refused> {
        encrypted_bytes(size).ok_or(Refused)?;
        Ok(Self { cipher: Box::new(key.cipher(b"bound/v1/transfer/payload")?), size })
    }

    /// How many chunks there are.
    pub fn chunks(&self) -> u64 {
        chunks(self.size)
    }

    /// Encrypts the chunk of this number, from 0. A file must not change while it's encrypted: use
    /// each number once.
    pub fn seal(&self, number: u64, plain: &[u8]) -> Result<Vec<u8>, Refused> {
        if plain.len() as u64 != self.length(number)? {
            return Err(Refused);
        }
        self.cipher.encrypt(&self.nonce(number), plain).map_err(|_| Refused)
    }

    /// Decrypts the chunk of this number. Refuses one that was altered, moved or cut off.
    pub fn open(&self, number: u64, sealed: &[u8]) -> Result<Vec<u8>, Refused> {
        if sealed.len() as u64 != self.length(number)? + CHUNK_OVERHEAD {
            return Err(Refused);
        }
        self.cipher.decrypt(&self.nonce(number), sealed).map_err(|_| Refused)
    }

    fn length(&self, number: u64) -> Result<u64, Refused> {
        let before = number.checked_mul(CHUNK_BYTES).filter(|_| number < self.chunks()).ok_or(Refused)?;
        Ok(self.size.saturating_sub(before).min(CHUNK_BYTES))
    }

    /// Three zeros, the number, and whether it's the last.
    fn nonce(&self, number: u64) -> Nonce<aes_gcm::aead::consts::U12> {
        let mut nonce = [0; 12];
        if let Some((counter, last)) = nonce.get_mut(3..).and_then(<[u8]>::split_first_chunk_mut::<8>) {
            *counter = number.to_be_bytes();
            last.fill(u8::from(number + 1 == self.chunks()));
        }
        nonce.into()
    }
}

/// How long the encrypted manifest will be. It doesn't depend on the hash, so the preamble can be
/// written before the file is read.
pub fn sealed_manifest_bytes(manifest: &Manifest) -> Result<u32, Refused> {
    let encoded = encode_manifest(manifest).map_err(|_| Refused)?.len();
    u32::try_from(signed_manifest_bytes(encoded) as u64 + CHUNK_OVERHEAD).map_err(|_| Refused)
}

/// What the sender signs to let a relay accept the upload.
pub fn upload_to_sign(preamble: &Preamble, keys: &[WrappedKey]) -> Vec<u8> {
    [b"bound/v1/transfer/upload".as_slice(), &header_hash(preamble, keys)].concat()
}

/// What the sender signs about the file. It covers who the transfer is for, so a recipient can't
/// pass it on as if it were for someone else.
pub fn manifest_to_sign(preamble: &Preamble, keys: &[WrappedKey], manifest: &Manifest) -> Result<Vec<u8>, Refused> {
    let encoded = encode_manifest(manifest).map_err(|_| Refused)?;
    Ok(signed_part(preamble, keys, &encoded))
}

/// Encrypts the manifest with its signature.
pub fn seal_manifest(key: &FileKey, manifest: &Manifest, signature: &Signature) -> Result<Vec<u8>, Refused> {
    let encoded = encode_manifest(manifest).map_err(|_| Refused)?;
    let plain = write_signed_manifest(&encoded, signature).map_err(|_| Refused)?;
    // The key is used for this one message.
    key.cipher(b"bound/v1/transfer/manifest")?.encrypt(&[0; 12].into(), plain.as_slice()).map_err(|_| Refused)
}

/// Decrypts the manifest, and checks that this sender made it for this transfer.
pub fn open_manifest(
    key: &FileKey,
    preamble: &Preamble,
    keys: &[WrappedKey],
    sender: &PublicKey,
    sealed: &[u8],
) -> Result<Manifest, Refused> {
    if sealed.len() as u64 != u64::from(preamble.manifest_bytes) || bound_domain::DeviceId::of(sender) != preamble.sender {
        return Err(Refused);
    }
    let plain = key.cipher(b"bound/v1/transfer/manifest")?.decrypt(&[0; 12].into(), sealed).map_err(|_| Refused)?;
    let (encoded, signature) = read_signed_manifest(&plain).map_err(|_| Refused)?;
    if !is_signed_by(sender, &signed_part(preamble, keys, encoded), &signature) {
        return Err(Refused);
    }
    let manifest = decode_manifest(encoded).map_err(|_| Refused)?;
    if encrypted_bytes(manifest.size) == Some(preamble.payload_bytes) { Ok(manifest) } else { Err(Refused) }
}

fn signed_part(preamble: &Preamble, keys: &[WrappedKey], encoded: &[u8]) -> Vec<u8> {
    [b"bound/v1/transfer/manifest".as_slice(), &header_hash(preamble, keys), encoded].concat()
}

/// Each part says where it ends, so joining them can't be ambiguous.
fn header_hash(preamble: &Preamble, keys: &[WrappedKey]) -> [u8; 32] {
    Sha256::new().chain_update(encode_preamble(preamble)).chain_update(encode_wrapped_keys(keys)).finalize().into()
}

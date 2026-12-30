//! The secrets all of an owner's devices share, and what's encrypted with them.
use alloc::vec::Vec;

use aes_gcm::{
    Aes256Gcm,
    aead::{Aead, KeyInit, Payload},
};
use bound_domain::{Change, DeviceId, DeviceName, EntryContent, IdentityLog, OwnerSecret, PublicKey, Signer};
use hkdf::Hkdf;
use hpke::{
    Deserializable, OpModeR, OpModeS, Serializable, aead::AesGcm256, kdf::HkdfSha256, kem::DhP256HkdfSha256, setup_receiver, setup_sender_with_rng,
};
use rand_core::CryptoRng;
use sha2::Sha256;

use crate::{channel::Refused, pairing::random};

type Kem = DhP256HkdfSha256;

/// The HPKE `info` for sealed owner secrets.
const SECRETS: &[u8] = b"bound/v1/owner-secrets";
/// The label of the key for names and relay details in the log.
const LOG: &[u8] = b"bound/v1/log";
const NONCE: usize = 12;

/// Makes an owner secret.
pub fn new_secret(rng: &mut impl CryptoRng) -> OwnerSecret {
    OwnerSecret(random(rng))
}

/// The key that lets the owner's devices recognize each other on a network.
pub fn discovery_key(secret: &OwnerSecret) -> Result<[u8; 32], Refused> {
    derive(secret, b"bound/v1/discovery")
}

/// Encrypts a device's name for the log.
pub fn seal_name(secret: &OwnerSecret, device: &DeviceId, name: &DeviceName, rng: &mut impl CryptoRng) -> Result<Vec<u8>, Refused> {
    seal(secret, LOG, &name_context(device), name.as_str().as_bytes(), rng)
}

/// Decrypts a device's name from the log.
pub fn open_name(secret: &OwnerSecret, device: &DeviceId, sealed: &[u8]) -> Result<DeviceName, Refused> {
    let name = open(secret, LOG, &name_context(device), sealed)?;
    core::str::from_utf8(&name).ok().and_then(DeviceName::new).ok_or(Refused)
}

/// Encrypts the relay's details for the log.
pub fn seal_relay(secret: &OwnerSecret, details: &[u8], rng: &mut impl CryptoRng) -> Result<Vec<u8>, Refused> {
    seal(secret, LOG, b"relay", details, rng)
}

/// Decrypts the relay's details from the log.
pub fn open_relay(secret: &OwnerSecret, sealed: &[u8]) -> Result<Vec<u8>, Refused> {
    open(secret, LOG, b"relay", sealed)
}

/// What a removal's entry holds for this device: the new secret as an HPKE message for its
/// agreement key. The platform opens it, because the private key never leaves secure hardware.
pub fn secret_for(content: &EntryContent, device: DeviceId) -> Option<&[u8]> {
    let Change::Revoke { sealed_secrets, .. } = &content.change else { return None };
    sealed_secrets.iter().find(|s| s.to == Signer::Device(device)).map(|s| s.sealed.as_slice())
}

/// The secrets that came after number `known`, each with its number and sealed for this device.
/// A device that isn't in the log gets none.
pub fn sealed_secrets(log: &IdentityLog, device: DeviceId, known: usize) -> Result<Vec<(usize, Vec<u8>)>, Refused> {
    if log.active(&device).is_none() {
        return Ok(Vec::new());
    }
    let removals = log.entries().iter().filter(|e| matches!(e.content().change, Change::Revoke { .. }));
    let sealed = removals.enumerate().map(|(at, entry)| (at + 1, secret_for(entry.content(), device)));
    sealed.filter(|(number, _)| *number > known).map(|(number, sealed)| Ok((number, sealed.ok_or(Refused)?.to_vec()))).collect()
}

pub(crate) fn seal_secrets(secrets: &[OwnerSecret], to: &PublicKey, rng: &mut impl CryptoRng) -> Result<Vec<u8>, Refused> {
    let plain: Vec<u8> = secrets.iter().flat_map(|s| s.0).collect();
    seal_to(to, SECRETS, &[], &plain, rng)
}

pub(crate) fn open_secrets(key: &<Kem as hpke::Kem>::PrivateKey, sealed: &[u8]) -> Result<Vec<OwnerSecret>, Refused> {
    let plain = open_with(key, SECRETS, &[], sealed)?;
    let (secrets, rest) = plain.as_chunks();
    if secrets.is_empty() || !rest.is_empty() {
        return Err(Refused);
    }
    Ok(secrets.iter().map(|s| OwnerSecret(*s)).collect())
}

/// Encrypts one message to a public key with HPKE. Returns the 65-byte key share, then the
/// ciphertext.
pub(crate) fn seal_to(to: &PublicKey, info: &[u8], context: &[u8], plain: &[u8], rng: &mut impl CryptoRng) -> Result<Vec<u8>, Refused> {
    let key = <Kem as hpke::Kem>::PublicKey::from_bytes(&to.to_uncompressed()).map_err(|_| Refused)?;
    let (encapped, mut sender) = setup_sender_with_rng::<AesGcm256, HkdfSha256, Kem>(&OpModeS::Base, &key, info, rng).map_err(|_| Refused)?;
    let sealed = sender.seal(plain, context).map_err(|_| Refused)?;
    Ok([encapped.to_bytes().as_slice(), &sealed].concat())
}

/// Decrypts what [`seal_to`] made.
pub(crate) fn open_with(key: &<Kem as hpke::Kem>::PrivateKey, info: &[u8], context: &[u8], sealed: &[u8]) -> Result<Vec<u8>, Refused> {
    let (encapped, sealed) = sealed.split_at_checked(65).ok_or(Refused)?;
    let encapped = <Kem as hpke::Kem>::EncappedKey::from_bytes(encapped).map_err(|_| Refused)?;
    let mut receiver = setup_receiver::<AesGcm256, HkdfSha256, Kem>(&OpModeR::Base, key, &encapped, info).map_err(|_| Refused)?;
    receiver.open(sealed, context).map_err(|_| Refused)
}

fn name_context(device: &DeviceId) -> Vec<u8> {
    [b"name", device.0.as_slice()].concat()
}

/// A random nonce, then the ciphertext. `context` says what it is, so one value can't be moved to
/// another place, and `label` which key to use.
pub(crate) fn seal(secret: &OwnerSecret, label: &[u8], context: &[u8], plain: &[u8], rng: &mut impl CryptoRng) -> Result<Vec<u8>, Refused> {
    let nonce: [u8; NONCE] = random(rng);
    let sealed = cipher(secret, label)?.encrypt(&nonce.into(), Payload { msg: plain, aad: context }).map_err(|_| Refused)?;
    Ok([nonce.as_slice(), &sealed].concat())
}

pub(crate) fn open(secret: &OwnerSecret, label: &[u8], context: &[u8], sealed: &[u8]) -> Result<Vec<u8>, Refused> {
    let (nonce, sealed) = sealed.split_first_chunk::<NONCE>().ok_or(Refused)?;
    cipher(secret, label)?.decrypt(&(*nonce).into(), Payload { msg: sealed, aad: context }).map_err(|_| Refused)
}

fn cipher(secret: &OwnerSecret, label: &[u8]) -> Result<Aes256Gcm, Refused> {
    Ok(Aes256Gcm::new(&derive(secret, label)?.into()))
}

fn derive(secret: &OwnerSecret, label: &[u8]) -> Result<[u8; 32], Refused> {
    let mut key = [0; 32];
    Hkdf::<Sha256>::new(None, &secret.0).expand(label, &mut key).map_err(|_| Refused)?;
    Ok(key)
}

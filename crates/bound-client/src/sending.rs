//! From a file to something that can be offered on any route.
use alloc::{collections::BTreeMap, string::String, vec::Vec};

use bound_domain::{
    DeviceId, DropId, EntryHash, IdentityLog, Manifest, PART_BYTES, Preamble, SealingKey, Sender, SentBy, Signature, TransferId, encrypted_bytes,
};
use bound_wire::Offer;
use rand_core::CryptoRng;
use sha2::{Digest, Sha256};

use crate::{
    channel::Refused,
    pairing::random,
    prekeys::{Prekey, wrap_key},
    transfer::{FileKey, Payload, seal_by, sealed_bytes, to_sign_by},
};

/// A file that's about to be sent.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileInfo {
    /// Its name.
    pub name: String,
    /// Its media type, such as `image/heic`.
    pub media_type: String,
    /// Its length. It must not change while it's encrypted.
    pub size: u64,
    /// A small JPEG of it, up to 64 KiB.
    pub thumbnail: Option<Vec<u8>>,
}

/// Why a transfer can't start.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CannotSend {
    /// This device may not send, or that one may not receive or was removed.
    NotAllowed,
    /// The file's name is too long, or its thumbnail too large.
    Unsuitable,
    /// None of the devices that it's for has left a prekey for this one. A file for a person waits for
    /// a note.
    NoPrekeys,
}

/// Encrypts one file for one device, for any of the owner's others or for another person's, chunk by
/// chunk.
pub struct Sealing {
    key: FileKey,
    offer: Offer,
    manifest: Manifest,
    /// Only for another person.
    by: Option<SentBy>,
    payload: Payload,
    hasher: Sha256,
    next: u64,
}

impl Sealing {
    /// Starts a transfer from this device to another of the owner's. `prekey` is one of the other's
    /// that was never used, or its fallback.
    pub fn new(
        log: &IdentityLog,
        me: DeviceId,
        to: DeviceId,
        prekey: &Prekey,
        file: FileInfo,
        expires_at: u64,
        rng: &mut impl CryptoRng,
    ) -> Result<Self, CannotSend> {
        let other = may_transfer(log, me, to).ok_or(CannotSend::NotAllowed)?;
        Self::start((me.into(), None), log.id(), &[(to, other, prekey)], file, expires_at, rng)
    }

    /// Starts a transfer from this device to all of the owner's others that may receive and have left a
    /// prekey. One of them will take it.
    pub fn for_any(
        log: &IdentityLog,
        me: DeviceId,
        prekeys: &BTreeMap<DeviceId, Prekey>,
        file: FileInfo,
        expires_at: u64,
        rng: &mut impl CryptoRng,
    ) -> Result<Self, CannotSend> {
        if any_receivers(log, me).next().is_none() {
            return Err(CannotSend::NotAllowed);
        }
        let to: Vec<_> = prekeys.iter().filter_map(|(id, prekey)| Some((*id, may_transfer(log, me, *id)?, prekey))).collect();
        if to.is_empty() {
            return Err(CannotSend::NoPrekeys);
        }
        Self::start((Sender::ForAny(me), None), log.id(), &to, file, expires_at, rng)
    }

    /// Starts a transfer from this device to all of another person's devices that may receive and
    /// have left a prekey. `drop` is the one that the person made for this owner, and `person` their
    /// log.
    pub fn for_person(
        log: &IdentityLog,
        me: DeviceId,
        (drop, person): (DropId, &IdentityLog),
        prekeys: &BTreeMap<DeviceId, Prekey>,
        file: FileInfo,
        expires_at: u64,
        rng: &mut impl CryptoRng,
    ) -> Result<Self, CannotSend> {
        if log.id() == person.id() || !log.active(&me).is_some_and(|record| record.policy.may_send) {
            return Err(CannotSend::NotAllowed);
        }
        let to = |(id, prekey)| {
            let record = person.active(id).filter(|record| record.policy.may_receive)?;
            Some((*id, &record.device.agreement_key, prekey))
        };
        let to: Vec<_> = prekeys.iter().filter_map(to).collect();
        if to.is_empty() {
            return Err(CannotSend::NoPrekeys);
        }
        let by = SentBy { identity: log.id(), device: me };
        Self::start((Sender::Drop(drop), Some(by)), person.id(), &to, file, expires_at, rng)
    }

    /// `to` is in order of the devices' IDs.
    fn start(
        (sender, by): (Sender, Option<SentBy>),
        recipient: EntryHash,
        to: &[(DeviceId, &SealingKey, &Prekey)],
        file: FileInfo,
        expires_at: u64,
        rng: &mut impl CryptoRng,
    ) -> Result<Self, CannotSend> {
        let FileInfo { name, media_type, size, thumbnail } = file;
        let manifest = Manifest { name, media_type, size, hash: [0; 32], thumbnail };
        let preamble = Preamble {
            transfer: TransferId(random(rng)),
            sender,
            recipient,
            expires_at,
            payload_bytes: encrypted_bytes(size).ok_or(CannotSend::Unsuitable)?,
            manifest_bytes: sealed_bytes(&manifest, by.as_ref()).map_err(|_| CannotSend::Unsuitable)?,
            part_bytes: PART_BYTES,
        };
        let key = FileKey::new(rng);
        let keys = to.iter().map(|(id, agreement_key, prekey)| wrap_key(&key, &preamble, *id, agreement_key, prekey, rng));
        let keys = keys.collect::<Result<_, _>>().map_err(|_| CannotSend::Unsuitable)?;
        let payload = Payload::new(&key, size).map_err(|_| CannotSend::Unsuitable)?;
        let offer = Offer { preamble, keys, manifest: Vec::new() };
        Ok(Self { key, offer, manifest, by, payload, hasher: Sha256::new(), next: 0 })
    }

    /// One for tests of files, and what decrypts it.
    #[cfg(feature = "store-tests")]
    pub(crate) fn for_tests(size: u64, hash: [u8; 32]) -> Result<(Self, crate::receiving::Unsealing), Refused> {
        let key = FileKey([1; 32]);
        let manifest = Manifest { name: String::new(), media_type: String::new(), size, hash, thumbnail: None };
        let preamble = Preamble {
            transfer: TransferId([1; 16]),
            sender: DeviceId([1; 32]).into(),
            recipient: EntryHash([1; 32]),
            expires_at: 0,
            payload_bytes: encrypted_bytes(size).ok_or(Refused)?,
            manifest_bytes: sealed_bytes(&manifest, None)?,
            part_bytes: PART_BYTES,
        };
        let other = crate::receiving::Opened::for_tests(manifest.clone(), Payload::new(&key, size)?).receive();
        let payload = Payload::new(&key, size)?;
        let offer = Offer { preamble, keys: Vec::new(), manifest: Vec::new() };
        Ok((Self { key, offer, manifest, by: None, payload, hasher: Sha256::new(), next: 0 }, other))
    }

    /// The transfer.
    pub fn transfer(&self) -> TransferId {
        self.offer.preamble.transfer
    }

    /// How many chunks are left to encrypt.
    pub fn chunks_left(&self) -> u64 {
        self.payload.chunks() - self.next
    }

    /// Encrypts the next chunk: 1 MiB, or what's left. An empty file has one empty chunk.
    pub fn seal(&mut self, plain: &[u8]) -> Result<Vec<u8>, Refused> {
        let sealed = self.payload.seal(self.next, plain)?;
        self.hasher.update(plain);
        self.next += 1;
        Ok(sealed)
    }

    /// What this device's signing key must sign once every chunk is encrypted.
    pub fn to_sign(&mut self) -> Result<Vec<u8>, Refused> {
        if self.chunks_left() > 0 {
            return Err(Refused);
        }
        self.manifest.hash = self.hasher.clone().finalize().into();
        to_sign_by(&self.offer.preamble, &self.offer.keys, &self.manifest, self.by.as_ref())
    }

    /// The finished offer.
    pub fn finish(mut self, signature: &Signature) -> Result<Offer, Refused> {
        self.offer.manifest = seal_by(&self.key, &self.manifest, self.by.as_ref(), signature)?;
        Ok(self.offer)
    }
}

/// The devices that a file from this one to any of the owner's can be for, as far as the policies go.
/// It's worth offering the choice once there are two.
pub fn any_receivers(log: &IdentityLog, me: DeviceId) -> impl Iterator<Item = DeviceId> {
    log.devices().map(|(id, _)| *id).filter(move |id| may_transfer(log, me, *id).is_some())
}

/// The receiver's agreement key, if both devices belong to the owner and the policy lets one send
/// to the other. Both sides check this, each time.
pub(crate) fn may_transfer(log: &IdentityLog, from: DeviceId, to: DeviceId) -> Option<&SealingKey> {
    let (sender, receiver) = (log.active(&from)?, log.active(&to)?);
    (from != to && sender.policy.may_send && receiver.policy.may_receive).then_some(&receiver.device.agreement_key)
}

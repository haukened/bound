use alloc::vec::Vec;

use sha2::{Digest, Sha256};

use crate::{DeviceId, EntryHash, SealingKey, Signature, VerifyingKey};

/// Where a device says its private keys are kept. Nothing proves the claim.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyProtection {
    /// Secure Enclave, a TPM or similar.
    Hardware,
    /// Ordinary storage.
    Software,
}

/// What a device is allowed to do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Policy {
    /// May send files.
    pub may_send: bool,
    /// May receive files.
    pub may_receive: bool,
    /// May use the relay.
    pub may_use_relay: bool,
}

impl Policy {
    /// No restrictions. New devices start with this unless the owner chooses otherwise.
    pub const UNRESTRICTED: Self = Self { may_send: true, may_receive: true, may_use_relay: true };

    /// Whether anything is forbidden. A restricted device can't change devices, policy or the relay.
    pub fn is_restricted(&self) -> bool {
        *self != Self::UNRESTRICTED
    }
}

/// Stands for a key, whatever it's for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct KeyHash([u8; 32]);

impl KeyHash {
    fn of(key: &[u8]) -> Self {
        Self(Sha256::digest(key).into())
    }
}

/// A device as its owner's log describes it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Device {
    /// Signs transfers, receipts and requests.
    pub signing_key: VerifyingKey,
    /// Opens file keys.
    pub agreement_key: SealingKey,
    /// Signs log entries, with the user present.
    pub admin_key: VerifyingKey,
    /// Where the device says its keys are.
    pub protection: KeyProtection,
    /// The name, encrypted for the owner's devices.
    pub sealed_name: Vec<u8>,
}

impl Device {
    /// The device's ID.
    pub fn id(&self) -> DeviceId {
        DeviceId::of(&self.signing_key)
    }

    /// Its keys, with the halves of the one that opens on their own.
    pub(crate) fn keys(&self) -> [KeyHash; 4] {
        let [ml_kem, p256] = self.agreement_key.halves();
        [self.signing_key.as_bytes(), ml_kem, p256, self.admin_key.as_bytes()].map(KeyHash::of)
    }
}

/// The public half of a recovery key.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RecoveryKeys {
    /// Signs entries that outrank every device.
    pub signing_key: VerifyingKey,
    /// Opens the owner's secrets.
    pub agreement_key: SealingKey,
}

impl RecoveryKeys {
    /// Like [`Device::keys`].
    pub(crate) fn keys(&self) -> [KeyHash; 3] {
        let [ml_kem, p256] = self.agreement_key.halves();
        [self.signing_key.as_bytes(), ml_kem, p256].map(KeyHash::of)
    }
}

/// A new owner secret, encrypted for one reader.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SealedSecret {
    /// Who can open it.
    pub to: Signer,
    /// The encrypted secret.
    pub sealed: Vec<u8>,
}

impl SealedSecret {
    /// How long a sealed secret of 32 bytes is: a key share of ML-KEM-768 and one of P-256, the secret and a
    /// tag. More secrets sealed together take 32 bytes each.
    pub const BYTES: usize = 1088 + 65 + 32 + 16;
}

/// What an entry changes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Change {
    /// Starts an identity. Always and only the first entry.
    Create {
        /// The first device.
        device: Device,
        /// The recovery key.
        recovery: RecoveryKeys,
        /// The first owner secret, encrypted for the recovery key.
        sealed_secrets: Vec<u8>,
    },
    /// Adds a device.
    Enroll {
        /// The new device.
        device: Device,
        /// What it may do.
        policy: Policy,
    },
    /// Removes a device for good.
    Revoke {
        /// The device to remove.
        device: DeviceId,
        /// The new owner secret, encrypted for each remaining device and the recovery key.
        sealed_secrets: Vec<SealedSecret>,
    },
    /// Changes what a device may do.
    SetPolicy {
        /// The device to change.
        device: DeviceId,
        /// What it may do from now on.
        policy: Policy,
    },
    /// Replaces the recovery key. Final once a verifier has accepted it.
    ReplaceRecoveryKey {
        /// The new recovery key.
        recovery: RecoveryKeys,
        /// Every owner secret so far, encrypted for the new recovery key.
        sealed_secrets: Vec<u8>,
    },
    /// Changes the relay that holds the identity's inbox.
    SetRelay {
        /// The relay's details, encrypted for the owner's devices. `None` stops using a relay.
        sealed_relay: Option<Vec<u8>>,
    },
}

/// An entry without its signatures.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EntryContent {
    /// Position in the log, from 0.
    pub sequence: u64,
    /// The hash of the entry before it.
    pub previous: EntryHash,
    /// Seconds since 1970, as the signing device claims. Only for display.
    pub claimed_time: u64,
    /// What it changes.
    pub change: Change,
}

/// Who signed an entry, or can open a secret in it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Signer {
    /// A device, with its admin key.
    Device(DeviceId),
    /// The recovery key.
    Recovery,
    /// The recovery key that an entry brings, which proves that whoever replaced the old one has it.
    NewRecovery,
    /// The device that an entry brings, with its signing key. That key is what its ID stands for, so this
    /// proves that nobody lists somebody else's device as theirs.
    NewDevice,
}

/// What a new device signs with its signing key: a label of its own, then the bytes that the others sign.
pub fn new_device_to_sign(signed_bytes: &[u8]) -> Vec<u8> {
    [b"bound/v2/new-device".as_slice(), signed_bytes].concat()
}

/// A signature and who claims to have made it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Signed {
    /// The claimed signer.
    pub by: Signer,
    /// The signature.
    pub signature: Signature,
}

/// A signed log entry. Its signatures aren't checked until it joins an [`IdentityLog`](crate::IdentityLog).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    content: EntryContent,
    signed_bytes: Vec<u8>,
    signatures: Vec<Signed>,
}

impl Entry {
    /// Joins content to the exact bytes that were signed.
    ///
    /// The caller guarantees that `signed_bytes` is the one encoding of `content`. Only
    /// `bound-wire` should call this; everything else gets entries from there.
    pub fn from_encoded(content: EntryContent, signed_bytes: Vec<u8>, signatures: Vec<Signed>) -> Self {
        Self { content, signed_bytes, signatures }
    }

    /// The entry without its signatures.
    pub fn content(&self) -> &EntryContent {
        &self.content
    }

    /// The bytes the signatures cover.
    pub fn signed_bytes(&self) -> &[u8] {
        &self.signed_bytes
    }

    /// The signatures.
    pub fn signatures(&self) -> &[Signed] {
        &self.signatures
    }

    /// How much room the entry takes in a log. Its encoding is never longer than this, and only a little
    /// shorter.
    pub fn size(&self) -> usize {
        // A signature comes with its signer's ID, and both with their lengths.
        const SIGNED: usize = Signature::BYTES + 32 + 8;
        self.signed_bytes.len() + self.signatures.len() * SIGNED
    }

    /// The hash that the next entry must name.
    pub fn hash(&self) -> EntryHash {
        EntryHash::of(&self.signed_bytes)
    }

    /// Whether the recovery key signed it, alone or with a device.
    pub fn is_recovery_signed(&self) -> bool {
        self.signatures.iter().any(|s| s.by == Signer::Recovery)
    }

    /// Whether the recovery key signed it where a device could have, which overrules what devices
    /// did instead.
    pub fn overrules(&self) -> bool {
        self.is_recovery_signed() && !matches!(self.content.change, Change::Create { .. } | Change::ReplaceRecoveryKey { .. })
    }
}

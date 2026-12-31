//! What a transfer says about itself.
use alloc::{string::String, vec::Vec};
use core::num::NonZeroU64;

use crate::{DeviceId, DropId, EntryHash, Signature, VerifyingKey};

/// How much of the file each encrypted chunk holds. Only the last holds less.
pub const CHUNK_BYTES: u64 = 1024 * 1024;
/// What encryption adds to each chunk.
pub const CHUNK_OVERHEAD: u64 = 16;

/// How much of an encrypted file each upload to a relay holds. Only the last holds less.
pub const PART_BYTES: NonZeroU64 = NonZeroU64::new(64 * 1024 * 1024).unwrap();

/// Names a transfer. Random, and kept when it's sent again.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct TransferId(pub [u8; 16]);

/// Names one of a device's prekeys.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct PrekeyId(pub [u8; 16]);

/// Who sends a transfer, as far as a relay may know.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sender {
    /// Another of the owner's devices, for one that was chosen.
    Device(DeviceId),
    /// Another of the owner's devices, for whichever takes it first. Every device asks its user, whatever
    /// its settings say, so this isn't the same as [`Sender::Device`] with several keys.
    ForAny(DeviceId),
    /// Whoever was given this drop, which is one other person. Only the manifest says which device.
    Drop(DropId),
}

impl Sender {
    /// The owner's device, unless it's another person.
    pub fn device(self) -> Option<DeviceId> {
        match self {
            Self::Device(device) | Self::ForAny(device) => Some(device),
            Self::Drop(_) => None,
        }
    }

    /// Whether it's for any of the owner's devices.
    pub fn is_for_any(self) -> bool {
        matches!(self, Self::ForAny(_))
    }

    /// Whether several devices may be able to open it, and the first to take it gets it.
    pub fn is_for_several(self) -> bool {
        !matches!(self, Self::Device(_))
    }

    /// The ID, whichever it is.
    pub fn bytes(self) -> [u8; 32] {
        match self {
            Self::Device(DeviceId(id)) | Self::ForAny(DeviceId(id)) | Self::Drop(DropId(id)) => id,
        }
    }
}

impl From<DeviceId> for Sender {
    fn from(device: DeviceId) -> Self {
        Self::Device(device)
    }
}

/// Which device of which person sends a file. Only the recipient can read it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SentBy {
    /// The person's identity.
    pub identity: EntryHash,
    /// The device, which signs for it.
    pub device: DeviceId,
}

/// The part of a transfer that a relay can read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Preamble {
    /// The transfer.
    pub transfer: TransferId,
    /// Who sends it.
    pub sender: Sender,
    /// The identity it's for.
    pub recipient: EntryHash,
    /// When it ends, in seconds since 1970.
    pub expires_at: u64,
    /// The length of the encrypted file.
    pub payload_bytes: u64,
    /// The length of the encrypted manifest.
    pub manifest_bytes: u32,
    /// How much of the payload each upload holds. Only the last holds less.
    pub part_bytes: NonZeroU64,
}

impl Preamble {
    /// How many uploads the payload takes, not counting the one with everything else.
    pub fn parts(&self) -> u64 {
        self.payload_bytes.div_ceil(self.part_bytes.get())
    }
}

/// The file key, encrypted for one device.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WrappedKey {
    /// The device.
    pub device: DeviceId,
    /// Which of its prekeys was used.
    pub prekey: PrekeyId,
    /// The encrypted key.
    pub sealed: Vec<u8>,
}

/// What only the recipient can read about the file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Manifest {
    /// The name, exactly as the sender had it. Never use it as a path without cleaning it.
    pub name: String,
    /// The media type, such as `image/heic`.
    pub media_type: String,
    /// The length of the original.
    pub size: u64,
    /// The SHA-256 hash of the original.
    pub hash: [u8; 32],
    /// A small picture of it, as a JPEG.
    pub thumbnail: Option<Vec<u8>>,
}

/// How long a file of this size is once encrypted. An empty file still takes one chunk, which
/// proves that it's meant to be empty. `None` if that's more than can be counted.
pub fn encrypted_bytes(size: u64) -> Option<u64> {
    chunks(size).checked_mul(CHUNK_OVERHEAD)?.checked_add(size)
}

/// How many chunks a file of this size takes.
pub fn chunks(size: u64) -> u64 {
    size.div_ceil(CHUNK_BYTES).max(1)
}

/// Whether a device's signing key signed this message, which must start with a label for its use.
pub fn is_signed_by(key: &VerifyingKey, message: &[u8], signature: &Signature) -> bool {
    key.verifies(message, signature)
}

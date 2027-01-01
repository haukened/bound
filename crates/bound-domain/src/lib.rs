//! Bound's rules. This crate has no I/O and knows nothing about encodings, storage or platforms.
//! Every other Bound crate may depend on it; it depends on none of them.
#![no_std]

extern crate alloc;

mod enrollment;
mod entry;
mod folder;
mod histories;
mod keys;
mod log;
mod names;
mod pairing;
mod people;
mod people_list;
mod receipt;
#[cfg(feature = "remember-signatures")]
mod remembered;
mod signable;
mod transfer;

pub use enrollment::{DeviceName, NewDevice, OwnerSecret};
pub use entry::{Change, Device, Entry, EntryContent, KeyProtection, Policy, RecoveryKeys, SealedSecret, Signed, Signer, new_device_to_sign};
pub use folder::{Folder, FolderItem, ItemKind, MAX_FOLDER_ITEMS, MAX_FOLDER_LEVELS, MAX_ITEM_NAME_BYTES, MAX_ITEM_PATH_BYTES, RefusedFolder};
pub use histories::Histories;
pub use keys::{CodeKey, DeviceId, EntryHash, InvalidKey, NotASignature, SealingKey, Signature, VerifyingKey};
pub use log::{DeviceRecord, IdentityLog, MAX_DEVICES, MAX_LOG_BYTES, MAX_LOG_ENTRIES, MergeOutcome, RejectedEntry, RejectedLog};
pub use names::without_invisible;
pub use pairing::{
    Address, DeviceCode, Invitation, Network, NotANetwork, NotAnAddress, PersonCode, Role, Secret, SessionId, ShownSecrets, TooManyAddresses,
    TypedCode,
};
pub use people::{DropAt, DropId, DropSeed, Fallback, NearbyKey, Number, NumberedKey, SignedFallback};
pub use people_list::{
    Details, KnownPerson, MAX_PEOPLE, MAX_REMOVED_PEOPLE, MadeDrop, MadeKey, People, Person, SignedPart, Standing, UncheckedPeople,
};
pub use receipt::{Outcome, Problem, Receipt, TransferState};
pub use signable::{MAX_SIGNED_BYTES, into_signable, signable};
pub use transfer::{
    CHUNK_BYTES, CHUNK_OVERHEAD, Manifest, PART_BYTES, Preamble, PrekeyId, Sender, SentBy, TransferId, WrappedKey, chunks, encrypted_bytes,
    is_signed_by,
};

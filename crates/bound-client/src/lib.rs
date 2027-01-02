//! What a Bound device does. It decides; the platform carries out network, disk and screen work.
//!
//! Time and randomness are always passed in, and `no_std` keeps files, sockets and clocks out.
#![no_std]

extern crate alloc;

mod adding;
mod channel;
mod conflict;
mod cpace;
mod discovery;
mod enrollment;
mod envelope;
mod file_names;
mod hybrid;
mod identity;
mod looking;
mod notes;
mod pairing;
mod people;
mod people_list;
mod person_relay;
mod prekeys;
mod receiving;
mod recovery;
mod relay;
mod secrets;
mod sending;
mod session;
mod software_key;
mod store;
#[cfg(feature = "store-tests")]
pub mod store_tests;
mod sync;
mod transfer;
mod typed_code;

pub use adding::{Adding, AddingStep, CannotAdd, NewPerson, check_person, prove_to_person};
pub use bound_wire::{
    AnyInbox, DropStatus, FOLDER_MEDIA_TYPE, Fate, FolderChanged, FolderPacker, Inbox, Invite, LogHead, MAX_PUSH_TOKEN_BYTES, MAX_SETTLED,
    NoteContents, NoteSlot, Offer, PackStep, PackedFolder, PeopleInbox, PeopleRun, PeopleUpdate, PrekeysLeft, RelayStatus, RelayUse, SealedNote,
    Settled, SignedPrekeys, UnreadableCode, UnsignedPart, decode_batches, decode_drop_status, decode_inbox, decode_offer, decode_offer_for_any,
    decode_people_answer, decode_people_run, decode_person_offer, decode_relay_status, decode_relay_use, decode_sealed_note, decode_settled,
    decode_signed_prekeys, decode_taken, details_part, encode_new_drop, encode_note_contents, encode_offer, encode_people_run, encode_people_update,
    encode_push_token, encode_settled, encode_signed_note, encode_signed_prekeys, encode_signed_receipt, encode_taken, is_relay_address,
    log_for_note, note_to_sign, own_name_part, read_device_code, read_folder, read_person_code, read_relay_code, standing_part,
};
pub use channel::{Channel, Refused};
pub use conflict::{can_keep, settle};
pub use discovery::{Advertisement, Greeting, MAX_RECORDS, MAX_TAG_ENTRIES, PERIOD_SECONDS, recognize, recognize_person};
pub use enrollment::{Approval, ApprovalStep, Failed, Joining, JoiningStep};
pub use envelope::Envelope;
pub use file_names::{is_windows_device, numbered_file_name, safe_file_name};
pub use hybrid::{Halves, ML_KEM_SHARE_BYTES, P256_SHARE_BYTES, SHARE_BYTES, Sealed, open_with_halves, seal_to, shares};
pub use identity::{NewIdentity, PendingChange, recover, recovered_secrets, remove_device, replace_recovery_key, set_policy, set_relay};
pub use notes::{DropKey, NOTE_INFO, NewFallback, Note, new_drop_seed, open_note, read_note, seal_note};
pub use pairing::{Connected, Purpose, ShownCode, join_device, join_person};
pub use people::{DirectNote, Exchanged, Keeper, OwnPeople, Reachable, RelayNote, SignWith, digest_of, removed_people};
pub use people_list::{open_people, seal_people};
pub use person_relay::{DropRequest, PEOPLE_PATH, drop_path, hash_of, new_note_slot, note_path};
pub use prekeys::{
    BATCH_PREKEYS, BATCH_PREKEYS_FOR_PERSON, FEW_PREKEYS, NewPrekeys, PREKEY_INFO, PREKEY_KEPT, PREKEY_SECONDS, Prekey, PrekeyBatch, PrekeySecret,
    WRAPPING_INFO, top_up, unwrap_key, wrap_key,
};
pub use receiving::{
    OnOffer, Opened, Unsealing, can_retry, has_expired, may_send, offer_hash, on_offer, on_person_offer, read_receipt, receipt_device, wrapped_for,
    wrapping_context, write_receipt,
};
pub use recovery::{RecoveryKey, WrongWords};
pub use relay::{
    Deletion, LogAtRelay, LogFromRelay, MergedLog, PartToFetch, PartToUpload, RelayRequest, compare_with_relay, google_push_path, log_path,
    may_use_relay, prekeys_path, push_path, read_relay_address, recovery_request, relay_address, transfer_path, whole_log,
};
pub use secrets::{SECRETS_INFO, discovery_key, new_secret, open_name, open_relay, seal_name, seal_relay, sealed_secrets, secret_for};
pub use sending::{CannotSend, FileInfo, Sealing, any_receivers};
pub use session::{Carrier, ConnectionId, Ending, PairingSession, Party, SameRole, Step};
pub use store::{
    AtRelay, ConflictStore, Contact, ContactStore, Direction, DropAtRelay, IdentityStore, LastNote, ListAtRelay, LoadError, Other, PeopleCheck,
    PeopleStore, PersonChange, PrekeyStore, RemovalStore, Removals, SavedLog, SavedPeople, SealedPrekey, SentTo, StoreError, Transfer, TransferStore,
    load_conflicting, load_identity, may_miss_a_removal, oldest_secret, save_conflicting, save_identity, secrets_replaced,
};
pub use sync::{LogSync, SyncStep, Synced};
pub use transfer::{FileKey, Payload, manifest_to_sign, open_manifest, open_person_manifest, seal_manifest, sealed_manifest_bytes};
pub use typed_code::{AfterProof, AfterShare, ShownDigits, TypedAttempt, WrongCode};

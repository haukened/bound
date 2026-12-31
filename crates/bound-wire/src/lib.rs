//! The only way bytes from outside become Bound's domain types, and the only way back.
//!
//! Decoding is strict: every value has exactly one accepted encoding, so the bytes that were
//! signed are always the bytes that would be produced again.
#![no_std]

extern crate alloc;

mod base45;
mod cbor;
mod crc;
mod enrollment;
mod folder;
mod frame;
mod header;
mod log;
mod note;
mod padding;
mod pairing;
mod people_list;
mod person;
mod person_lan;
mod person_relay;
mod prekeys;
mod receipt;
mod relay;
mod sync;
mod transfer;

pub use bound_domain::MAX_LOG_ENTRIES;
pub use cbor::Malformed;
pub use enrollment::{EnrollmentMessage, MAX_ENROLLMENT_BYTES, decode_enrollment, encode_enrollment};
pub use folder::{FOLDER_MEDIA_TYPE, FolderChanged, FolderPacker, PackStep, PackedFile, PackedFolder, read_folder};
pub use frame::{Frame, FrameReader, TooLong, write_frame};
pub use header::{read_header, write_header};
pub use log::{MAX_ENTRY_BYTES, MAX_LOG_BYTES, UnsignedEntry, decode_entry, decode_log, encode_entry, encode_log};
pub use note::{
    MAX_NOTE_BYTES, MAX_NOTE_CONTENTS_BYTES, MAX_NOTE_LOG_BYTES, NoteContents, SealedNote, SignedPrekeys, decode_note_contents, decode_sealed_note,
    decode_signed_note, encode_note_contents, encode_sealed_note, encode_signed_note, fallback_to_sign, log_for_note, note_to_sign, pad_note,
    unpad_note,
};
pub use pairing::{
    MAX_CODE_CHARACTERS, UnreadableCode, read_device_code, read_person_code, read_relay_code, write_device_code, write_person_code, write_relay_code,
};
pub use people_list::{
    MAX_PEOPLE_BYTES, UnsignedPart, decode_people, details_part, encode_people, own_name_part, pad_people, standing_part, unpad_people,
};
pub use person::{PersonMessage, PersonProof, decode_person_message, encode_person_message, person_proof_to_sign};
pub use person_lan::{PeopleRun, decode_people_run, decode_settled, decode_taken, encode_people_run, encode_settled, encode_taken};
pub use person_relay::{
    AnyInbox, DropCaller, DropStatus, Fate, MAX_DROPS, MAX_NOTES_AT_DROP, MAX_SETTLED, NoteSlot, PeopleInbox, PeopleUpdate, Settled,
    decode_any_inbox, decode_drop_caller, decode_drop_status, decode_new_drop, decode_people_answer, decode_people_inbox, decode_people_update,
    drop_request_to_sign, encode_any_inbox, encode_drop_caller, encode_drop_status, encode_new_drop, encode_people_answer, encode_people_inbox,
    encode_people_update,
};
pub use prekeys::{
    MAX_PREKEYS, PrekeysLeft, UnsignedPrekeys, decode_prekeys, decode_prekeys_left, decode_signed_prekeys, encode_prekeys, encode_prekeys_left,
    encode_signed_prekeys, prekeys_to_sign,
};
pub use receipt::{
    Offer, decode_accept, decode_cancel, decode_offer, decode_offer_for_any, decode_person_offer, decode_receipt, decode_signed_receipt,
    encode_accept, encode_cancel, encode_offer, encode_receipt, encode_signed_receipt, receipt_to_sign,
};
pub use relay::{
    Caller, Fetch, Inbox, Invite, MAX_FIRST_PART_BYTES, MAX_PUSH_TOKEN_BYTES, MAX_RELAY_ADDRESS_BYTES, RelayStatus, RelayUse, Request, UploadPart,
    decode_batches, decode_caller, decode_fetch, decode_inbox, decode_invite, decode_part_for_any, decode_person_part, decode_push_token,
    decode_recovery, decode_registration, decode_relay_status, decode_relay_use, decode_upload_part, deletion_to_sign, encode_batches, encode_caller,
    encode_fetch, encode_inbox, encode_invite, encode_push_token, encode_recovery, encode_registration, encode_relay_status, encode_relay_use,
    encode_upload_part, fetch_to_sign, is_relay_address, part_to_sign, recovery_to_sign, request_to_sign,
};
pub use sync::{LogEntries, LogHead, decode_log_entries, decode_log_head, encode_log_entries, encode_log_head};
pub use transfer::{
    MAX_FILE_NAME_BYTES, MAX_THUMBNAIL_BYTES, MAX_WRAPPED_KEYS, decode_manifest, decode_person_manifest, decode_person_preamble, decode_preamble,
    decode_preamble_for_any, decode_wrapped_keys, encode_manifest, encode_person_manifest, encode_preamble, encode_wrapped_keys,
    read_signed_manifest, signed_manifest_bytes, write_signed_manifest,
};

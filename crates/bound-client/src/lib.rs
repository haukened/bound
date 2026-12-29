//! What a Bound device does. It decides; the platform carries out network, disk and screen work.
//!
//! Time and randomness are always passed in, and `no_std` keeps files, sockets and clocks out.
#![no_std]

extern crate alloc;

mod channel;
mod cpace;
mod enrollment;
mod identity;
mod pairing;
mod recovery;
mod secrets;
mod typed_code;

pub use channel::{Channel, Refused};
pub use enrollment::{Approval, ApprovalStep, Failed, Joining, JoiningStep};
pub use identity::{NewIdentity, PendingChange, recover, remove_device, replace_recovery_key, set_policy, set_relay};
pub use pairing::{Connected, Purpose, ShownCode, join_device, join_person};
pub use recovery::{RecoveryKey, WrongWords};
pub use secrets::{discovery_key, new_secret, open_name, open_relay, seal_name, seal_relay, secret_for};
pub use typed_code::{AfterProof, AfterShare, ShownDigits, TypedAttempt, WrongCode};

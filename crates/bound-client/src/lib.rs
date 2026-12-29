//! What a Bound device does. It decides; the platform carries out network, disk and screen work.
//!
//! Time and randomness are always passed in, and `no_std` keeps files, sockets and clocks out.
#![no_std]

extern crate alloc;

mod channel;
mod cpace;
mod enrollment;
mod pairing;
mod typed_code;

pub use channel::{Channel, Refused};
pub use enrollment::{Approval, ApprovalStep, Failed, Joining, JoiningStep};
pub use pairing::{Connected, Purpose, ShownCode, join_device, join_person};
pub use typed_code::{AfterProof, AfterShare, ShownDigits, TypedAttempt, WrongCode};

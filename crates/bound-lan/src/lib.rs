//! One direct connection between two of an owner's devices or those of two people, without the socket.
//!
//! A TLS server shows its permanent key to anyone who connects. So both sides first prove that
//! they know one of the owner's secrets, or the nearby key that one person made for the other. Only
//! then does TLS start on the same connection. TLS uses the devices' own signing keys, without
//! certificates (RFC 7250).

// The shared test helpers name the crate from outside.
#[cfg(test)]
extern crate self as bound_lan;
#[cfg(test)]
#[path = "../tests/common/mod.rs"]
mod common;

mod connection;
mod session;
mod tls;

pub use connection::{Connection, Event, MAX_BODY_BYTES, Role, Secrets};
pub use session::{Me, Session, Step};
pub use tls::SigningKey;

/// The connection failed, or the other side is a stranger's. Close it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Broken;

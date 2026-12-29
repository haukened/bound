//! One direct connection between two of an owner's devices, without the socket.
//!
//! A TLS server shows its permanent key to anyone who connects. So both sides first prove that
//! they know one of the owner's secrets, and only then does TLS start on the same connection. TLS
//! uses the devices' own signing keys, without certificates (RFC 7250).

mod connection;
mod session;
mod tls;

pub use connection::{Connection, Event, MAX_BODY_BYTES, Role};
pub use session::{Me, Session, Step};
pub use tls::SigningKey;

/// The connection failed, or the other side isn't one of the owner's devices. Close it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Broken;

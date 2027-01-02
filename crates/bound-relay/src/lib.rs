//! A Bound relay: HTTP, SQLite and disk around the rules in `bound-relay-core`.

pub mod apns;
mod bodies;
pub mod care;
mod client_ip;
pub mod config;
mod connection;
pub mod fcm;
mod gate;
pub mod http;
mod internal;
pub mod log;
mod metrics;
pub mod parts;
mod people;
pub mod push;
pub mod store;
mod turns;

/// Bytes as they appear in addresses and file names.
pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// Reads what [`hex`] wrote. Capital letters are refused, so that everything has one name.
pub fn unhex<const N: usize>(text: &str) -> Option<[u8; N]> {
    let digit = |c: u8| match c {
        b'0'..=b'9' => Some(c - b'0'),
        b'a'..=b'f' => Some(c - b'a' + 10),
        _ => None,
    };
    let bytes: Option<Vec<u8>> =
        text.as_bytes().chunks(2).map(|pair| <[u8; 2]>::try_from(pair).ok().and_then(|[a, b]| Some(digit(a)? * 16 + digit(b)?))).collect();
    bytes?.try_into().ok()
}

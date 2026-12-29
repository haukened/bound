use alloc::{string::String, vec::Vec};
use core::net::IpAddr;

use bound_domain::{Address, DeviceCode, Invitation, PersonCode, Role, Secret, SessionId};
use minicbor::Decoder;

use crate::{
    base45,
    cbor::{Malformed, Writer, Written, encode, exact, expect_array, read_key},
};

const DEVICE: &str = "BOUND1D:";
const PERSON: &str = "BOUND1P:";

/// The longest code accepted.
pub const MAX_CODE_CHARACTERS: usize = 199;

/// Why a scanned code can't be used.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UnreadableCode {
    /// Not a Bound pairing code.
    NotBound,
    /// Made by a newer version of Bound.
    NewerVersion,
    /// A Bound code, but for the other purpose: adding a person instead of a device, or the reverse.
    OtherPurpose,
    /// A Bound code with contents that make no sense.
    Damaged,
}

impl From<Malformed> for UnreadableCode {
    fn from(_: Malformed) -> Self {
        Self::Damaged
    }
}

impl From<minicbor::decode::Error> for UnreadableCode {
    fn from(_: minicbor::decode::Error) -> Self {
        Self::Damaged
    }
}

/// The text of a QR code for adding a device.
pub fn write_device_code(code: &DeviceCode) -> String {
    write(DEVICE, |e| {
        e.array(5)?.u8(match code.role {
            Role::Existing => 0,
            Role::New => 1,
        })?;
        write_invitation(e, &code.invitation)
    })
}

/// The text of a QR code for adding a person.
pub fn write_person_code(code: &PersonCode) -> String {
    write(PERSON, |e| {
        e.array(4)?;
        write_invitation(e, &code.invitation)
    })
}

/// Reads a scanned code while adding a device. A code for adding a person is refused.
pub fn read_device_code(text: &str) -> Result<DeviceCode, UnreadableCode> {
    let bytes = contents(text, DEVICE, PERSON)?;
    let d = &mut Decoder::new(&bytes);
    expect_array(d, 5)?;
    let role = match d.u8()? {
        0 => Role::Existing,
        1 => Role::New,
        _ => return Err(UnreadableCode::Damaged),
    };
    let code = DeviceCode { role, invitation: read_invitation(d)? };
    if write_device_code(&code) == text { Ok(code) } else { Err(UnreadableCode::Damaged) }
}

/// Reads a scanned code while adding a person. A code for adding a device is refused.
pub fn read_person_code(text: &str) -> Result<PersonCode, UnreadableCode> {
    let bytes = contents(text, PERSON, DEVICE)?;
    let d = &mut Decoder::new(&bytes);
    expect_array(d, 4)?;
    let code = PersonCode { invitation: read_invitation(d)? };
    if write_person_code(&code) == text { Ok(code) } else { Err(UnreadableCode::Damaged) }
}

fn write(prefix: &str, fields: impl FnOnce(&mut Writer) -> Written) -> String {
    let mut text = String::from(prefix);
    text += &base45::encode(&encode(fields));
    text
}

fn contents(text: &str, wanted: &str, other: &str) -> Result<Vec<u8>, UnreadableCode> {
    if text.starts_with(other) {
        return Err(UnreadableCode::OtherPurpose);
    }
    let Some(encoded) = text.strip_prefix(wanted) else {
        return Err(if is_newer(text) { UnreadableCode::NewerVersion } else { UnreadableCode::NotBound });
    };
    if text.len() > MAX_CODE_CHARACTERS {
        return Err(UnreadableCode::Damaged);
    }
    base45::decode(encoded).ok_or(UnreadableCode::Damaged)
}

/// Whether the prefix is `BOUND`, a version above 1, then `D` or `P`.
fn is_newer(text: &str) -> bool {
    let version = text
        .strip_prefix("BOUND")
        .and_then(|rest| rest.split_once(':'))
        .and_then(|(start, _)| start.strip_suffix(['D', 'P']));
    version.is_some_and(|v| !v.starts_with('0') && v.bytes().all(|b| b.is_ascii_digit()) && v.parse::<u16>().is_ok_and(|v| v > 1))
}

fn write_invitation(e: &mut Writer, invitation: &Invitation) -> Written {
    e.bytes(invitation.key.as_bytes())?.bytes(&invitation.secret.0)?.bytes(&invitation.session.0)?;
    e.array(invitation.addresses().len() as u64)?;
    for address in invitation.addresses() {
        let mut bytes = match address.ip() {
            IpAddr::V4(ip) => ip.octets().to_vec(),
            IpAddr::V6(ip) => ip.octets().to_vec(),
        };
        bytes.extend(address.port().to_be_bytes());
        e.bytes(&bytes)?;
    }
    Ok(())
}

fn read_invitation(d: &mut Decoder) -> Result<Invitation, UnreadableCode> {
    let key = read_key(d)?;
    let secret = Secret(exact(d.bytes()?)?);
    let session = SessionId(exact(d.bytes()?)?);
    let count = d.array()?.ok_or(UnreadableCode::Damaged)?;
    if count > Invitation::MAX_ADDRESSES as u64 {
        return Err(UnreadableCode::Damaged);
    }
    let addresses = (0..count).map(|_| read_address(d)).collect::<Result<_, _>>()?;
    Invitation::new(key, secret, session, addresses).map_err(|_| UnreadableCode::Damaged)
}

fn read_address(d: &mut Decoder) -> Result<Address, UnreadableCode> {
    let (ip, port) = d.bytes()?.split_last_chunk::<2>().ok_or(UnreadableCode::Damaged)?;
    let ip = match ip.len() {
        4 => IpAddr::from(exact::<4>(ip)?),
        _ => IpAddr::from(exact::<16>(ip)?),
    };
    Address::new(ip, u16::from_be_bytes(*port)).map_err(|_| UnreadableCode::Damaged)
}

use alloc::vec::Vec;

use bound_domain::{DeviceName, Entry, KeyProtection, NewDevice, OwnerSecret, Signature};
use minicbor::Decoder;

use crate::{
    cbor::{Malformed, encode, exact, read_name, read_sealing_key, read_signature, read_verifying_key},
    decode_entry, decode_log, encode_entry, encode_log,
    log::MAX_LOG_BYTES,
};

/// The largest message accepted, before encryption. It must hold a whole log and an entry.
pub const MAX_ENROLLMENT_BYTES: usize = MAX_LOG_BYTES + 128 * 1024;

/// What two devices say while one joins the other's identity. The channel is already private and
/// delivers each message once and in order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EnrollmentMessage {
    /// The existing device introduces itself.
    ExistingHello(DeviceName),
    /// The new device introduces itself.
    NewHello(DeviceName, NewDevice),
    /// The existing device's log, and the entry that adds the new device. It has no signatures yet:
    /// with the existing device's, the new one could finish it even if this attempt ends here.
    Offer {
        /// The log so far.
        log: Vec<Entry>,
        /// The entry to sign.
        entry: Entry,
    },
    /// The new device's signatures on that entry.
    Accepted {
        /// With its admin key.
        admin: Signature,
        /// With its signing key.
        proof: Signature,
    },
    /// The device is in the log. Here is the existing device's signature on the entry, and the
    /// owner's secrets, oldest first.
    Welcome(Signature, Vec<OwnerSecret>),
    /// The new device saved everything.
    Done,
    /// Someone said no, or the sender gave up.
    Declined,
    /// A second device used the same code, so nothing will be added. Warn the user.
    CodeUsedTwice,
}

/// Encodes a message.
pub fn encode_enrollment(message: &EnrollmentMessage) -> Vec<u8> {
    encode(|e| {
        match message {
            EnrollmentMessage::ExistingHello(name) => e.array(2)?.u8(0)?.str(name.as_str())?,
            EnrollmentMessage::NewHello(name, device) => e
                .array(6)?
                .u8(1)?
                .str(name.as_str())?
                .bytes(device.signing_key.as_bytes())?
                .bytes(device.agreement_key.as_bytes())?
                .bytes(device.admin_key.as_bytes())?
                .u8(match device.protection {
                    KeyProtection::Hardware => 0,
                    KeyProtection::Software => 1,
                })?,
            EnrollmentMessage::Offer { log, entry } => e.array(3)?.u8(2)?.bytes(&encode_log(log))?.bytes(&encode_entry(entry))?,
            EnrollmentMessage::Accepted { admin, proof } => e.array(3)?.u8(3)?.bytes(admin.as_bytes())?.bytes(proof.as_bytes())?,
            EnrollmentMessage::Welcome(signature, secrets) => {
                e.array(3)?.u8(4)?.bytes(signature.as_bytes())?.array(secrets.len() as u64)?;
                for secret in secrets {
                    e.bytes(&secret.0)?;
                }
                e
            }
            EnrollmentMessage::Done => e.array(1)?.u8(5)?,
            EnrollmentMessage::Declined => e.array(1)?.u8(6)?,
            EnrollmentMessage::CodeUsedTwice => e.array(1)?.u8(7)?,
        };
        Ok(())
    })
}

/// Decodes a message. The log's signatures aren't checked here.
pub fn decode_enrollment(bytes: &[u8]) -> Result<EnrollmentMessage, Malformed> {
    if bytes.len() > MAX_ENROLLMENT_BYTES {
        return Err(Malformed::TooLarge);
    }
    let d = &mut Decoder::new(bytes);
    let fields = d.array()?.ok_or(Malformed::NotCanonical)?;
    let message = match (d.u8()?, fields) {
        (0, 2) => EnrollmentMessage::ExistingHello(read_name(d)?),
        (1, 6) => EnrollmentMessage::NewHello(
            read_name(d)?,
            NewDevice {
                signing_key: read_verifying_key(d)?,
                agreement_key: read_sealing_key(d)?,
                admin_key: read_verifying_key(d)?,
                protection: match d.u8()? {
                    0 => KeyProtection::Hardware,
                    1 => KeyProtection::Software,
                    _ => return Err(Malformed::Invalid),
                },
            },
        ),
        (2, 3) => EnrollmentMessage::Offer { log: decode_log(d.bytes()?)?, entry: decode_entry(d.bytes()?)? },
        (3, 3) => EnrollmentMessage::Accepted { admin: read_signature(d)?, proof: read_signature(d)? },
        (4, 3) => {
            let signature = read_signature(d)?;
            let count = d.array()?.ok_or(Malformed::NotCanonical)?;
            EnrollmentMessage::Welcome(signature, (0..count).map(|_| Ok(OwnerSecret(exact(d.bytes()?)?))).collect::<Result<_, Malformed>>()?)
        }
        (5, 1) => EnrollmentMessage::Done,
        (6, 1) => EnrollmentMessage::Declined,
        (7, 1) => EnrollmentMessage::CodeUsedTwice,
        _ => return Err(Malformed::Invalid),
    };
    if encode_enrollment(&message) != bytes {
        return Err(Malformed::NotCanonical);
    }
    Ok(message)
}

//! What two people's devices say while they add each other. The channel is already private and
//! delivers each message once and in order.
use alloc::vec::Vec;

use bound_domain::{DeviceId, DeviceName, Entry, EntryHash, Signature};
use minicbor::Decoder;

use crate::{
    cbor::{Malformed, encode, exact, read_name, read_signature},
    decode_log, encode_log,
    enrollment::MAX_ENROLLMENT_BYTES,
};

/// One message. It's a separate type from [`EnrollmentMessage`](crate::EnrollmentMessage), so that
/// one can't be used where the other is expected.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PersonMessage {
    /// What the sender is called.
    Hello(DeviceName),
    /// Who the sender is.
    Identity {
        /// The sender's log. Nothing in it is checked yet.
        log: Vec<Entry>,
        /// The device that's talking.
        device: DeviceId,
    },
    /// The device's signature over what [`person_proof_to_sign`] returns.
    Proof(Signature),
    /// The sender's user wants to add the other person.
    Agreed,
    /// How to reach the sender from now on.
    Note {
        /// The encoded contents.
        contents: Vec<u8>,
        /// The device's signature over them.
        signature: Signature,
    },
    /// The sender saved the other person.
    Done,
    /// Someone said no, or the sender gave up.
    Declined,
    /// A second device used the same code, so nobody will be added. Warn the user.
    CodeUsedTwice,
}

/// Encodes a message.
pub fn encode_person_message(message: &PersonMessage) -> Vec<u8> {
    encode(|e| {
        match message {
            PersonMessage::Hello(name) => e.array(2)?.u8(0)?.str(name.as_str())?,
            PersonMessage::Identity { log, device } => e.array(3)?.u8(1)?.bytes(&encode_log(log))?.bytes(&device.0)?,
            PersonMessage::Proof(signature) => e.array(2)?.u8(2)?.bytes(signature.as_bytes())?,
            PersonMessage::Agreed => e.array(1)?.u8(3)?,
            PersonMessage::Note { contents, signature } => e.array(3)?.u8(4)?.bytes(contents)?.bytes(signature.as_bytes())?,
            PersonMessage::Done => e.array(1)?.u8(5)?,
            PersonMessage::Declined => e.array(1)?.u8(6)?,
            PersonMessage::CodeUsedTwice => e.array(1)?.u8(7)?,
        };
        Ok(())
    })
}

/// Decodes a message. No signature is checked here, and neither are a note's contents.
pub fn decode_person_message(bytes: &[u8]) -> Result<PersonMessage, Malformed> {
    if bytes.len() > MAX_ENROLLMENT_BYTES {
        return Err(Malformed::TooLarge);
    }
    let d = &mut Decoder::new(bytes);
    let fields = d.array()?.ok_or(Malformed::NotCanonical)?;
    let message = match (d.u8()?, fields) {
        (0, 2) => PersonMessage::Hello(read_name(d)?),
        (1, 3) => PersonMessage::Identity { log: decode_log(d.bytes()?)?, device: DeviceId(exact(d.bytes()?)?) },
        (2, 2) => PersonMessage::Proof(read_signature(d)?),
        (3, 1) => PersonMessage::Agreed,
        (4, 3) => PersonMessage::Note { contents: d.bytes()?.into(), signature: read_signature(d)? },
        (5, 1) => PersonMessage::Done,
        (6, 1) => PersonMessage::Declined,
        (7, 1) => PersonMessage::CodeUsedTwice,
        _ => return Err(Malformed::Invalid),
    };
    if encode_person_message(&message) == bytes { Ok(message) } else { Err(Malformed::NotCanonical) }
}

/// What a device proves while adding a person: that its key was used in this very channel, between
/// these two identities.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PersonProof {
    /// What only the two ends of the channel know.
    pub binding: [u8; 32],
    /// Whether the device that signs is the one that showed the code.
    pub by_showing: bool,
    /// The identity of the side that showed the code.
    pub showing: EntryHash,
    /// The identity of the side that scanned or typed it.
    pub joining: EntryHash,
    /// The device that signs.
    pub device: DeviceId,
}

/// What the device signs, with its signing key.
pub fn person_proof_to_sign(proof: &PersonProof) -> Vec<u8> {
    let fields = encode(|e| {
        e.array(5)?.bytes(&proof.binding)?.u8(u8::from(!proof.by_showing))?;
        e.bytes(&proof.showing.0)?.bytes(&proof.joining.0)?.bytes(&proof.device.0)?.ok()
    });
    [b"bound/v2/person/proof".as_slice(), &fields].concat()
}

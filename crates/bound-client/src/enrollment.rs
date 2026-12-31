//! Adding a device, once a channel is open.
//!
//! The existing device approves and signs, the new device checks the log and signs too, and only
//! then does it get the other's signature and the owner's secrets. Each side saves its result before it tells the other.
use alloc::vec::Vec;

use bound_domain::{
    Change, DeviceId, DeviceName, Entry, EntryContent, IdentityLog, KeyProtection, NewDevice, OwnerSecret, Policy, Signature, Signed, Signer,
    is_signed_by, new_device_to_sign,
};
use bound_wire::{EnrollmentMessage as Message, MAX_ENROLLMENT_BYTES, UnsignedEntry, decode_enrollment, encode_enrollment};
use rand_core::CryptoRng;

use crate::secrets::seal_name;

/// The other device broke the rules, or a step was taken out of turn. Close the connection and add
/// nothing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Failed;

/// The existing device's side.
pub struct Approval {
    me: DeviceId,
    state: ApprovalState,
}

enum ApprovalState {
    AwaitingHello,
    Asking(DeviceName, NewDevice),
    Signing(UnsignedEntry),
    /// This device's signature stays here until the new one has signed. Whoever has both can add the
    /// device, whatever this attempt comes to.
    Offered(Entry, Signature),
    Added(Signature),
    Over,
}

/// What the existing device does next.
#[derive(Debug, PartialEq, Eq)]
pub enum ApprovalStep {
    /// Ask the user whether to add this device. Then call [`Approval::approve`] or [`Approval::decline`].
    Ask {
        /// What it calls itself.
        name: DeviceName,
        /// Where it says its keys are.
        protection: KeyProtection,
    },
    /// Save this log. Then send what [`Approval::welcome`] returns.
    Save(IdentityLog),
    /// Both devices are finished.
    Finished,
    /// The new device said no.
    Declined,
}

impl Approval {
    /// Starts on the device `me`, already in the identity.
    pub fn new(me: DeviceId) -> Self {
        Self { me, state: ApprovalState::AwaitingHello }
    }

    /// The first message to send.
    pub fn hello(name: DeviceName) -> Vec<u8> {
        encode_enrollment(&Message::ExistingHello(name))
    }

    /// Handles a message from the new device. `log` is this device's newest copy.
    pub fn receive(&mut self, message: &[u8], log: &IdentityLog) -> Result<ApprovalStep, Failed> {
        // Anything unexpected leaves the state at Over.
        let state = core::mem::replace(&mut self.state, ApprovalState::Over);
        match (state, decode_enrollment(message).map_err(|_| Failed)?) {
            (ApprovalState::AwaitingHello, Message::NewHello(name, device)) => {
                let protection = device.protection;
                self.state = ApprovalState::Asking(name.clone(), device);
                Ok(ApprovalStep::Ask { name, protection })
            }
            (ApprovalState::Offered(entry, own), Message::Accepted { admin, proof }) => {
                let Change::Enroll { device, .. } = &entry.content().change else { return Err(Failed) };
                let entry = with_all(&entry, (self.me, own.clone()), (device.id(), admin), proof);
                let mut log = log.clone();
                log.append(entry).map_err(|_| Failed)?;
                self.state = ApprovalState::Added(own);
                Ok(ApprovalStep::Save(log))
            }
            (ApprovalState::Added(_), Message::Done) => Ok(ApprovalStep::Finished),
            // Once it's in the log, only removing it takes it out again.
            (ApprovalState::Added(_) | ApprovalState::Over, Message::Declined) => Err(Failed),
            (_, Message::Declined) => Ok(ApprovalStep::Declined),
            _ => Err(Failed),
        }
    }

    /// The user agreed. `newest` is the newest owner secret, which hides the device's name in the
    /// log. Returns the bytes to sign with the admin key, which asks for Face ID, Touch ID or
    /// passcode.
    pub fn approve(
        &mut self,
        log: &IdentityLog,
        policy: Policy,
        newest: &OwnerSecret,
        claimed_time: u64,
        rng: &mut impl CryptoRng,
    ) -> Result<Vec<u8>, Failed> {
        let ApprovalState::Asking(name, device) = &self.state else { return Err(Failed) };
        let sealed_name = seal_name(newest, &DeviceId::of(&device.signing_key), name, rng).map_err(|_| Failed)?;
        let entry = UnsignedEntry::new(EntryContent {
            sequence: log.entries().len() as u64,
            previous: log.head(),
            claimed_time,
            change: Change::Enroll { device: device.with_sealed_name(sealed_name), policy },
        });
        let to_sign = entry.signed_bytes().to_vec();
        self.state = ApprovalState::Signing(entry);
        Ok(to_sign)
    }

    /// The signature is made. Returns the message to send.
    pub fn signed(&mut self, log: &IdentityLog, signature: Signature) -> Result<Vec<u8>, Failed> {
        let ApprovalState::Signing(entry) = core::mem::replace(&mut self.state, ApprovalState::Over) else { return Err(Failed) };
        let entry = entry.with_signatures(Vec::new());
        let message = encode_enrollment(&Message::Offer { log: log.entries().to_vec(), entry: entry.clone() });
        if message.len() > MAX_ENROLLMENT_BYTES {
            return Err(Failed);
        }
        self.state = ApprovalState::Offered(entry, signature);
        Ok(message)
    }

    /// The message to send after saving the log. `secrets` are all the owner's, oldest first.
    pub fn welcome(&self, secrets: Vec<OwnerSecret>) -> Result<Vec<u8>, Failed> {
        match self.state {
            ApprovalState::Added(ref own) if !secrets.is_empty() => Ok(encode_enrollment(&Message::Welcome(own.clone(), secrets))),
            _ => Err(Failed),
        }
    }

    /// The user said no or didn't confirm it's them. Returns the message to send. Fails if the
    /// device was already added.
    pub fn decline(&mut self) -> Result<Vec<u8>, Failed> {
        if matches!(self.state, ApprovalState::Added(_)) {
            return Err(Failed);
        }
        self.state = ApprovalState::Over;
        Ok(encode_enrollment(&Message::Declined))
    }
}

/// The new device's side.
pub struct Joining {
    me: NewDevice,
    /// Whether this device's user agreed, or doesn't need to.
    confirmed: bool,
    state: JoiningState,
}

enum JoiningState {
    AwaitingHello,
    AwaitingOffer,
    /// The offer came before the user agreed.
    Holding(IdentityLog, Entry),
    Signing(IdentityLog, Entry),
    AwaitingWelcome(IdentityLog, Entry, [Signature; 2]),
    Joined,
    Over,
}

/// What the new device does next.
#[derive(Debug, PartialEq, Eq)]
pub enum JoiningStep {
    /// Ask the user whether to join this device. Then call [`Joining::confirm`] or [`Joining::decline`].
    Ask(DeviceName),
    /// Show that this device must approve.
    Wait(DeviceName),
    /// Nothing until the user answers.
    AwaitingUser,
    /// Sign these bytes with this device's admin key, and [`Joining::to_prove`] with its signing key. Then call [`Joining::signed`].
    Sign(Vec<u8>),
    /// Save both. Then send what [`Joining::done`] returns.
    Save {
        /// The identity this device is now part of.
        log: IdentityLog,
        /// The owner's secrets, oldest first.
        secrets: Vec<OwnerSecret>,
    },
    /// The other device said no.
    Declined,
}

impl Joining {
    /// Starts on a device that isn't in any identity. If it showed the code, its user must agree
    /// too, because whoever photographed the code could otherwise take it.
    pub fn new(me: NewDevice, showed_code: bool) -> Self {
        Self { me, confirmed: !showed_code, state: JoiningState::AwaitingHello }
    }

    /// The first message to send.
    pub fn hello(&self, name: DeviceName) -> Vec<u8> {
        encode_enrollment(&Message::NewHello(name, self.me.clone()))
    }

    /// Handles a message from the existing device.
    pub fn receive(&mut self, message: &[u8]) -> Result<JoiningStep, Failed> {
        let state = core::mem::replace(&mut self.state, JoiningState::Over);
        match (state, decode_enrollment(message).map_err(|_| Failed)?) {
            (JoiningState::AwaitingHello, Message::ExistingHello(name)) => {
                self.state = JoiningState::AwaitingOffer;
                Ok(if self.confirmed { JoiningStep::Wait(name) } else { JoiningStep::Ask(name) })
            }
            (JoiningState::AwaitingOffer, Message::Offer { log, entry }) => {
                let log = IdentityLog::from_entries(log).map_err(|_| Failed)?;
                match &entry.content().change {
                    Change::Enroll { device, .. } if self.me.is(device) && entry.signatures().is_empty() => {}
                    _ => return Err(Failed),
                }
                if self.confirmed {
                    return Ok(self.sign(log, entry));
                }
                self.state = JoiningState::Holding(log, entry);
                Ok(JoiningStep::AwaitingUser)
            }
            (JoiningState::AwaitingWelcome(mut log, entry, [admin, proof]), Message::Welcome(theirs, secrets)) if !secrets.is_empty() => {
                // Whoever signed must be in the log and may be anyone there, as this device only knows
                // what it was sent.
                let me = (DeviceId::of(&self.me.signing_key), admin);
                let approver = log
                    .devices()
                    .map(|(id, _)| *id)
                    .find(|id| log.active(id).is_some_and(|record| is_signed_by(&record.device.admin_key, entry.signed_bytes(), &theirs)));
                log.append(with_all(&entry, (approver.ok_or(Failed)?, theirs), me, proof)).map_err(|_| Failed)?;
                self.state = JoiningState::Joined;
                Ok(JoiningStep::Save { log, secrets })
            }
            (JoiningState::Joined | JoiningState::Over, _) => Err(Failed),
            (_, Message::Declined) => Ok(JoiningStep::Declined),
            _ => Err(Failed),
        }
    }

    /// The user agreed to join. Returns what to do if the other device is already waiting.
    pub fn confirm(&mut self) -> Result<Option<JoiningStep>, Failed> {
        if self.confirmed || !matches!(self.state, JoiningState::AwaitingOffer | JoiningState::Holding(..)) {
            return Err(Failed);
        }
        self.confirmed = true;
        match core::mem::replace(&mut self.state, JoiningState::AwaitingOffer) {
            JoiningState::Holding(log, entry) => Ok(Some(self.sign(log, entry))),
            _ => Ok(None),
        }
    }

    /// What to sign with this device's signing key too, when [`JoiningStep::Sign`] was the last step.
    pub fn to_prove(&self) -> Option<Vec<u8>> {
        let JoiningState::Signing(_, entry) = &self.state else { return None };
        Some(new_device_to_sign(entry.signed_bytes()))
    }

    /// The signatures are made, `admin` with the admin key and `proof` with the signing key. Returns the
    /// message to send.
    pub fn signed(&mut self, admin: Signature, proof: Signature) -> Result<Vec<u8>, Failed> {
        let JoiningState::Signing(log, entry) = core::mem::replace(&mut self.state, JoiningState::Over) else {
            return Err(Failed);
        };
        if !is_signed_by(&self.me.admin_key, entry.signed_bytes(), &admin)
            || !is_signed_by(&self.me.signing_key, &new_device_to_sign(entry.signed_bytes()), &proof)
        {
            return Err(Failed);
        }
        self.state = JoiningState::AwaitingWelcome(log, entry, [admin.clone(), proof.clone()]);
        Ok(encode_enrollment(&Message::Accepted { admin, proof }))
    }

    /// The message to send after saving.
    pub fn done(&self) -> Result<Vec<u8>, Failed> {
        match self.state {
            JoiningState::Joined => Ok(encode_enrollment(&Message::Done)),
            _ => Err(Failed),
        }
    }

    /// The user said no. Returns the message to send. Fails once this device has signed, because
    /// the other may already have added it.
    pub fn decline(&mut self) -> Result<Vec<u8>, Failed> {
        if matches!(self.state, JoiningState::AwaitingWelcome(..) | JoiningState::Joined) {
            return Err(Failed);
        }
        self.state = JoiningState::Over;
        Ok(encode_enrollment(&Message::Declined))
    }

    fn sign(&mut self, log: IdentityLog, entry: Entry) -> JoiningStep {
        let to_sign = entry.signed_bytes().to_vec();
        self.state = JoiningState::Signing(log, entry);
        JoiningStep::Sign(to_sign)
    }
}

/// The entry, signed by the device that approves and then by the new one with both keys.
fn with_all(entry: &Entry, approver: (DeviceId, Signature), new: (DeviceId, Signature), proof: Signature) -> Entry {
    let mut signatures = Vec::from([approver, new].map(|(id, signature)| Signed { by: Signer::Device(id), signature }));
    signatures.push(Signed { by: Signer::NewDevice, signature: proof });
    Entry::from_encoded(entry.content().clone(), entry.signed_bytes().to_vec(), signatures)
}

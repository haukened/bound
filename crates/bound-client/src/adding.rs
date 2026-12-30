//! Adding a person, once a channel is open.
//!
//! Both sides do the same. Each proves who it is before anybody is asked, and says how to reach it
//! only after both users agreed. Each saves the other before it says that it's done.
use alloc::{boxed::Box, vec, vec::Vec};

use bound_domain::{
    Details, DeviceId, DeviceName, DropAt, EntryHash, Histories, IdentityLog, KnownPerson, MAX_PEOPLE, MadeDrop, MadeKey, People, Person, Signature,
    SignedPart, Standing, is_signed_by,
};
use bound_wire::{
    LogHead, NoteContents, PersonMessage as Message, PersonProof, UnsignedPart, decode_person_message, encode_note_contents, encode_person_message,
    encode_signed_note, note_to_sign, person_proof_to_sign,
};
use rand_core::CryptoRng;

use crate::{
    LastNote, NewFallback, NewPrekeys, OwnPeople, PrekeyBatch, PrekeySecret,
    channel::{Channel, Refused},
    people::{Keeper, newest_fallbacks},
    read_note, relay_address,
};

/// What this device must sign with its signing key, to prove to the person at the other end that it
/// belongs to its owner's identity. `showed_code` is about this device.
pub fn prove_to_person(channel: &Channel, showed_code: bool, me: (EntryHash, DeviceId), other: EntryHash) -> Vec<u8> {
    proof(channel, showed_code, me, other)
}

/// Checks the other device's proof, given the log it presented. `showed_code` is about this device,
/// whose owner has the identity `me`.
pub fn check_person(
    channel: &Channel,
    showed_code: bool,
    me: EntryHash,
    log: &IdentityLog,
    device: DeviceId,
    signature: &Signature,
) -> Result<(), Refused> {
    let key = log.active(&device).filter(|_| log.id() != me).ok_or(Refused)?.device.signing_key;
    let signed = proof(channel, !showed_code, (log.id(), device), me);
    if is_signed_by(&key, &signed, signature) { Ok(()) } else { Err(Refused) }
}

fn proof(channel: &Channel, by_showing: bool, (identity, device): (EntryHash, DeviceId), other: EntryHash) -> Vec<u8> {
    let (showing, joining) = if by_showing { (identity, other) } else { (other, identity) };
    person_proof_to_sign(&PersonProof { binding: *channel.binding(), by_showing, showing, joining, device })
}

/// Somebody who was just added, ready to be saved.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewPerson {
    /// Their identity.
    pub person: EntryHash,
    /// What they're called.
    pub name: DeviceName,
    /// The list with only them in it.
    pub(crate) version: People,
    /// When it was, in seconds since 1970.
    pub(crate) time: u64,
    pub(crate) note: LastNote,
    pub(crate) prekeys: Option<PrekeyBatch>,
    /// The number of this device's note to them.
    pub(crate) sent: u64,
    /// The private halves of what's in it. A fallback has no device.
    pub(crate) own_prekeys: Vec<(Option<DeviceId>, PrekeySecret)>,
}

/// What to do next while adding a person.
#[derive(Debug, PartialEq, Eq)]
pub enum AddingStep {
    /// Send this in the channel.
    Say(Vec<u8>),
    /// Ask the user whether to add this person. Then call [`Adding::approve`] or [`Adding::decline`].
    Ask {
        /// What they call themselves.
        name: DeviceName,
        /// Whether they're one of the owner's people already. Then both get new keys.
        is_known: bool,
    },
    /// This side agreed. Show that the other must approve.
    Wait(DeviceName),
    /// Save this. Then call [`Adding::saved`].
    Save(Box<NewPerson>),
    /// Both have saved each other.
    Finished,
    /// The other side said no.
    Declined,
}

/// Why a person can't be added. Nothing was kept.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CannotAdd {
    /// It's this owner, maybe with another device.
    Yourself,
    /// There are as many people as there can be.
    TooMany,
    /// Their log has two histories, which only they can settle.
    TwoHistories,
    /// The other side broke the rules, or a step was taken out of turn.
    Failed,
}

impl From<Refused> for CannotAdd {
    fn from(_: Refused) -> Self {
        Self::Failed
    }
}

/// One side of adding a person.
#[derive(Clone)]
pub struct Adding {
    people: OwnPeople,
    name: DeviceName,
    state: State,
    /// The other side may agree first.
    they_agreed: bool,
    they_are_done: bool,
    /// Stays, whatever happens to the session after it.
    is_saved: bool,
}

#[derive(Clone)]
enum State {
    AwaitingHello,
    AwaitingIdentity(DeviceName),
    AwaitingProof(Other),
    Asking(Other),
    Signing(Other, UnsignedPart<Standing>),
    Agreed(Other, SignedPart<Standing>),
    AwaitingNote(Other, SignedPart<Standing>, Made),
    Saving,
    Saved,
    Finished,
    Over,
}

#[derive(Clone)]
struct Other {
    name: DeviceName,
    id: EntryHash,
    /// With whatever is known here already.
    log: IdentityLog,
    device: DeviceId,
}

/// What this side told the other in its note.
#[derive(Clone)]
struct Made {
    time: u64,
    drops: Vec<MadeDrop>,
    nearby: Vec<MadeKey>,
    sent: u64,
    own_prekeys: Vec<(Option<DeviceId>, PrekeySecret)>,
}

impl Adding {
    /// Starts, given this device's list. Refused if the owner has no name for other people yet, or if
    /// this device may not add anybody. The owner's own log must have no conflict.
    pub fn new(people: OwnPeople) -> Result<Self, Refused> {
        if !people.keeper().may_sign() {
            return Err(Refused);
        }
        let name = people.everybody().own_name().ok_or(Refused)?.content().clone();
        Ok(Self { people, name, state: State::AwaitingHello, they_agreed: false, they_are_done: false, is_saved: false })
    }

    /// The first message to send.
    pub fn hello(&self) -> Vec<u8> {
        encode_person_message(&Message::Hello(self.name.clone()))
    }

    /// Handles a message. `showed_code` is about this device.
    pub fn receive(&mut self, message: &[u8], channel: &Channel, showed_code: bool, rng: &mut impl CryptoRng) -> Result<Vec<AddingStep>, CannotAdd> {
        let by = self.people.keeper().clone();
        let me = by.log.id();
        // Anything unexpected leaves the state at Over.
        let state = core::mem::replace(&mut self.state, State::Over);
        match (state, decode_person_message(message).map_err(|_| CannotAdd::Failed)?) {
            (State::AwaitingHello, Message::Hello(name)) => {
                self.state = State::AwaitingIdentity(name);
                Ok(vec![say(&Message::Identity { log: by.log.entries().to_vec(), device: by.me })])
            }
            (State::AwaitingIdentity(name), Message::Identity { log, device }) => {
                let log = IdentityLog::from_entries(log).map_err(|_| CannotAdd::Failed)?;
                let other = self.look_at(name, &log, device)?;
                let proof = (by.sign)(&prove_to_person(channel, showed_code, (me, by.me), other.id)).ok_or(CannotAdd::Failed)?;
                self.state = State::AwaitingProof(other);
                Ok(vec![say(&Message::Proof(proof))])
            }
            (State::AwaitingProof(other), Message::Proof(signature)) => {
                check_person(channel, showed_code, me, &other.log, other.device, &signature)?;
                let ask = AddingStep::Ask { name: other.name.clone(), is_known: self.is_known(&other.id) };
                self.state = State::Asking(other);
                Ok(vec![ask])
            }
            (state @ (State::Asking(_) | State::Signing(..) | State::Agreed(..)), Message::Agreed) if !self.they_agreed => {
                self.they_agreed = true;
                self.state = state;
                self.tell(rng)
            }
            (State::AwaitingNote(other, standing, made), Message::Note { contents, signature }) => {
                let new = self.take(other, standing, made, &encode_signed_note(&contents, &signature))?;
                self.state = State::Saving;
                Ok(vec![AddingStep::Save(Box::new(new))])
            }
            (state @ (State::Saving | State::Saved), Message::Done) if !self.they_are_done => {
                self.they_are_done = true;
                self.state = state;
                Ok(if self.is_saved() { self.finish(showed_code) } else { Vec::new() })
            }
            // Once it's saved, only removing the person takes it back.
            (State::Saved | State::Finished | State::Over, _) => Err(CannotAdd::Failed),
            (_, Message::Declined) => Ok(vec![AddingStep::Declined]),
            _ => Err(CannotAdd::Failed),
        }
    }

    /// The user agreed. Returns the bytes to sign with the admin key, which asks for Face ID, Touch ID
    /// or passcode.
    pub fn approve(&mut self, now: u64) -> Result<Vec<u8>, CannotAdd> {
        let State::Asking(other) = core::mem::replace(&mut self.state, State::Over) else { return Err(CannotAdd::Failed) };
        let before = self.people.everybody().get(&other.id).map(|person| person.standing.number());
        let part = self.people.keeper().adding(other.id, before, now)?;
        let to_sign = part.signed_bytes().to_vec();
        self.state = State::Signing(other, part);
        Ok(to_sign)
    }

    /// The signature is made.
    pub fn signed(&mut self, signature: Signature, rng: &mut impl CryptoRng) -> Result<Vec<AddingStep>, CannotAdd> {
        let State::Signing(other, part) = core::mem::replace(&mut self.state, State::Over) else { return Err(CannotAdd::Failed) };
        let name = other.name.clone();
        self.state = State::Agreed(other, self.people.keeper().added(part, signature)?);
        let mut steps = vec![say(&Message::Agreed)];
        steps.extend(if self.they_agreed { self.tell(rng)? } else { vec![AddingStep::Wait(name)] });
        Ok(steps)
    }

    /// The person is saved. `showed_code` is about this device.
    pub fn saved(&mut self, showed_code: bool) -> Result<Vec<AddingStep>, CannotAdd> {
        let State::Saving = self.state else { return Err(CannotAdd::Failed) };
        self.state = State::Saved;
        self.is_saved = true;
        let mut steps = if showed_code { vec![say(&Message::Done)] } else { Vec::new() };
        if self.they_are_done {
            steps.extend(self.finish(showed_code));
        }
        Ok(steps)
    }

    /// Both have saved each other. The side that scanned or typed only says so now, so that the other
    /// can leave as soon as it hears it.
    fn finish(&mut self, showed_code: bool) -> Vec<AddingStep> {
        self.state = State::Finished;
        let done = (!showed_code).then(|| say(&Message::Done));
        done.into_iter().chain([AddingStep::Finished]).collect()
    }

    /// The user said no. Returns the message to send, unless it's too late for that.
    pub fn decline(&mut self) -> Option<Vec<u8>> {
        let state = core::mem::replace(&mut self.state, State::Over);
        let is_open = !matches!(state, State::AwaitingNote(..) | State::Saving | State::Saved | State::Finished | State::Over);
        is_open.then(|| encode_person_message(&Message::Declined))
    }

    /// Whether the person is saved here.
    pub fn is_saved(&self) -> bool {
        self.is_saved
    }

    /// Whether both have saved each other.
    pub fn is_finished(&self) -> bool {
        matches!(self.state, State::Finished)
    }

    fn is_known(&self, person: &EntryHash) -> bool {
        self.people.everybody().get(person).is_some_and(|person| person.standing.content().added)
    }

    /// Checks whom the other side says it is, before it proves it.
    fn look_at(&self, name: DeviceName, log: &IdentityLog, device: DeviceId) -> Result<Other, CannotAdd> {
        let (id, people) = (log.id(), self.people.everybody());
        if id == self.people.keeper().log.id() {
            return Err(CannotAdd::Yourself);
        }
        let count = people.iter().filter(|(_, person)| person.standing.content().added).count();
        if count >= MAX_PEOPLE && !self.is_known(&id) {
            return Err(CannotAdd::TooMany);
        }
        let mut known = people.get(&id).and_then(|person| person.details.as_ref()).map_or(Histories::NONE, |known| known.log.clone());
        known.learn(log);
        let log = known.settled().ok_or(CannotAdd::TwoHistories)?.clone();
        // Their owner's other devices would ignore what a limited one adds.
        log.active(&device).filter(|record| !record.policy.is_restricted()).ok_or(CannotAdd::Failed)?;
        Ok(Other { name, id, log, device })
    }

    /// Says how to reach this side, once both have agreed.
    fn tell(&mut self, rng: &mut impl CryptoRng) -> Result<Vec<AddingStep>, CannotAdd> {
        let (other, standing) = match core::mem::replace(&mut self.state, State::Over) {
            State::Agreed(other, standing) if self.they_agreed => (other, standing),
            state => {
                self.state = state;
                return Ok(Vec::new());
            }
        };
        let by = self.people.keeper();
        let (made, note) = self.introduce(by, &other, standing.content().time, rng)?;
        let contents = encode_note_contents(&note);
        let signature = (by.sign)(&note_to_sign(by.log.id(), other.id, &contents)).ok_or(CannotAdd::Failed)?;
        self.state = State::AwaitingNote(other, standing, made);
        Ok(vec![say(&Message::Note { contents, signature })])
    }

    /// Makes keys for somebody, and the note that brings them.
    fn introduce(&self, by: &Keeper, other: &Other, time: u64, rng: &mut impl CryptoRng) -> Result<(Made, NoteContents), CannotAdd> {
        let (drops, nearby) = by.new_keys(self.details_of(&other.id), time, rng)?;
        let sent = self.people.notes_sent(&other.id).checked_add(1).ok_or(CannotAdd::Failed)?;
        let sign = |bytes: &[u8]| (by.sign)(bytes).ok_or(CannotAdd::Failed);
        let (mut own_prekeys, mut prekeys) = (Vec::new(), Vec::new());
        for (device, _) in other.log.devices().filter(|(_, record)| record.active) {
            let new = NewPrekeys::for_person(by.me, *device, time, rng)?;
            prekeys.push(new.signed(sign(&new.to_sign())?));
            own_prekeys.extend(new.secrets.into_iter().map(|secret| (Some(*device), secret)));
        }
        prekeys.sort_by_key(|signed| signed.batch.sender);
        let fallback = NewFallback::new(by.me, other.id, time, rng)?;
        let fallbacks = vec![fallback.signed(sign(&fallback.to_sign())?)];
        own_prekeys.push((None, fallback.secret));
        let note = NoteContents {
            device: by.me,
            number: sent,
            time,
            name: self.name.clone(),
            // They have it already.
            log: None,
            drop: DropAt { relay: relay_address(&by.log, &by.secrets), seed: drops.last().ok_or(CannotAdd::Failed)?.seed.clone() },
            nearby: nearby.last().ok_or(CannotAdd::Failed)?.key.clone(),
            prekeys,
            fallbacks,
            seen_log: LogHead { sequence: other.log.entries().len() as u64 - 1, hash: other.log.head() },
            seen_nearby: None,
        };
        Ok((Made { time, drops, nearby, sent, own_prekeys }, note))
    }

    /// Takes in their note.
    fn take(&self, other: Other, standing: SignedPart<Standing>, made: Made, signed: &[u8]) -> Result<NewPerson, CannotAdd> {
        let by = self.people.keeper();
        let note = read_note(signed, &Histories::one(other.log.clone()), by.log.id())?;
        // It's from this very device, so whatever number it has is the newest.
        if note.contents.device != other.device || note.log.settled().is_none() {
            return Err(CannotAdd::Failed);
        }
        let prekeys = note.prekeys_for(by.me);
        let contents = note.contents;
        let before = self.details_of(&other.id);
        let earlier = before.and_then(|before| before.their_nearby.iter().rfind(|key| key.number < contents.nearby.number)).cloned();
        let details = Details {
            name: other.name.clone(),
            own_name_for_them: before.and_then(|before| before.own_name_for_them.clone()),
            drops: made.drops,
            nearby: made.nearby,
            their_drop: contents.drop,
            their_nearby: earlier.into_iter().chain([contents.nearby]).collect(),
            their_fallbacks: newest_fallbacks(before.map_or(&[], |before| &before.their_fallbacks), &contents.fallbacks, &other.log),
        };
        let known = self.people.everybody().get(&other.id).and_then(|person| person.details.as_ref());
        let details = by.details(other.id, known.map(|known| known.details.number()), details)?;
        let person = Person { standing, details: Some(KnownPerson { details, log: note.log }) };
        let last = LastNote {
            device: contents.device,
            number: contents.number,
            time: contents.time,
            read_at: made.time,
            name: contents.name,
            seen_log: contents.seen_log,
            seen_nearby: contents.seen_nearby,
        };
        Ok(NewPerson {
            person: other.id,
            name: other.name,
            version: People::new(None, [(other.id, person)]),
            time: made.time,
            note: last,
            prekeys,
            sent: made.sent,
            own_prekeys: made.own_prekeys,
        })
    }

    fn details_of(&self, person: &EntryHash) -> Option<&Details> {
        self.people.everybody().get(person).and_then(|person| Some(person.details.as_ref()?.details.content()))
    }
}

fn say(message: &Message) -> AddingStep {
    AddingStep::Say(encode_person_message(message))
}

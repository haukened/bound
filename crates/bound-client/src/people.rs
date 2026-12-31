//! This device's copy of the list of people, and every change to it.
//!
//! The copy keeps what it had when one of the owner's other devices was removed, although parts
//! which that device signed no longer count. This device signs them again: by itself whatever takes
//! only the signing key, and with the owner's approval that somebody was added.
use alloc::{collections::BTreeMap, string::String, sync::Arc, vec, vec::Vec};

use bound_domain::{
    Change, Details, DeviceId, DeviceName, DropAt, DropId, DropSeed, Entry, EntryHash, Histories, IdentityLog, KnownPerson, MadeDrop, MadeKey,
    NearbyKey, Number, NumberedKey, OwnerSecret, People, Person, PrekeyId, Signature, SignedFallback, SignedPart, Standing, TransferId,
    UncheckedPeople, is_signed_by,
};
use bound_wire::{
    LogHead, NoteContents, SignedPrekeys, UnsignedPart, details_part, encode_note_contents, encode_people, encode_signed_note, log_for_note,
    note_to_sign, own_name_part, standing_part,
};
use rand_core::CryptoRng;
use sha2::{Digest, Sha256};

use crate::{
    DropKey, LastNote, NewFallback, NewPerson, NewPrekeys, Note, PREKEY_SECONDS, PeopleCheck, PeopleStore, PersonChange, PrekeyBatch, PrekeySecret,
    Removals, SavedPeople, SealedPrekey, SentTo, StoreError,
    channel::Refused,
    new_drop_seed, open_people,
    pairing::random,
    people_list::open_unchecked,
    prekeys::{FALLBACK_SECONDS, FEW_PREKEYS_FOR_PERSON},
    read_note, relay_address, seal_note, seal_people,
    secrets::{open, seal},
    whole_log,
};

/// How long an old drop stays after there's a new one.
const DROP_LASTS: u64 = 30 * 24 * 60 * 60;
/// How long the last confirmed nearby key stays while the new one isn't confirmed.
const NEARBY_KEY_LASTS: u64 = 90 * 24 * 60 * 60;
/// The label of the key for the private halves of prekeys for people.
const PREKEYS: &[u8] = b"bound/v2/person/prekeys";
/// The label of the key for the drop that a file is for.
const SENT_TO: &[u8] = b"bound/v2/person/sent-to";

/// Signs with this device's signing key, which needs nobody's presence. `None` if the key can't be
/// used now.
pub type SignWith = Arc<dyn Fn(&[u8]) -> Option<Signature> + Send + Sync>;

/// This device, as the one that reads and signs the list.
#[derive(Clone)]
pub struct Keeper {
    /// Its ID.
    pub me: DeviceId,
    /// The owner's log.
    pub log: IdentityLog,
    /// The owner's secrets, oldest first.
    pub secrets: Vec<OwnerSecret>,
    /// Its signing key.
    pub sign: SignWith,
}

impl Keeper {
    /// Whether what this device signs counts.
    pub fn may_sign(&self) -> bool {
        self.log.active(&self.me).is_some_and(|me| !me.policy.is_restricted())
    }

    /// The newest secret and its number, which is the count of removals.
    fn newest(&self) -> Result<(usize, &OwnerSecret), Refused> {
        let number = removals(&self.log);
        Ok((number, self.secrets.get(number).ok_or(Refused)?))
    }

    fn next(&self, before: Option<Number>) -> Result<Number, Refused> {
        Number::next(before, &self.log).ok_or(Refused)
    }

    fn signed<T>(&self, part: UnsignedPart<T>) -> Result<SignedPart<T>, Refused> {
        let signature = self.may_sign().then_some(part.signed_bytes()).and_then(|bytes| (self.sign)(bytes)).ok_or(Refused)?;
        Ok(part.with_signature(signature))
    }

    /// Says that somebody is one of the owner's people. It takes the admin key.
    pub(crate) fn adding(&self, person: EntryHash, before: Option<Number>, time: u64) -> Result<UnsignedPart<Standing>, Refused> {
        if !self.may_sign() {
            return Err(Refused);
        }
        Ok(standing_part(self.log.id(), person, self.next(before)?, self.me, Standing { added: true, time }))
    }

    /// Adds the admin key's signature.
    pub(crate) fn added(&self, part: UnsignedPart<Standing>, signature: Signature) -> Result<SignedPart<Standing>, Refused> {
        let key = self.log.active(&self.me).ok_or(Refused)?.device.admin_key.clone();
        if is_signed_by(&key, part.signed_bytes(), &signature) { Ok(part.with_signature(signature)) } else { Err(Refused) }
    }

    pub(crate) fn details(&self, person: EntryHash, before: Option<Number>, details: Details) -> Result<SignedPart<Details>, Refused> {
        self.signed(details_part(self.log.id(), person, self.next(before)?, self.me, details))
    }

    /// A new drop and nearby key for somebody, each after the last one that they may still use.
    pub(crate) fn new_keys(&self, before: Option<&Details>, now: u64, rng: &mut impl CryptoRng) -> Result<(Vec<MadeDrop>, Vec<MadeKey>), Refused> {
        let mut drops: Vec<_> = before.and_then(|before| before.drops.last()).cloned().into_iter().collect();
        // The list wants them in order, whatever the clocks say.
        let time = drops.last().map_or(now, |drop| drop.time.max(now));
        drops.push(MadeDrop { time, seed: new_drop_seed(rng) });

        Ok((drops, self.new_nearby(before.map_or(&[], |before| &before.nearby), now, rng)?))
    }

    /// A new nearby key after these, which stays with the last one that they surely have.
    fn new_nearby(&self, old: &[MadeKey], now: u64, rng: &mut impl CryptoRng) -> Result<Vec<MadeKey>, Refused> {
        let number = Number::next_nearby(old.last().map(|made| made.key.number), &self.log).ok_or(Refused)?;
        let mut nearby: Vec<_> = old.iter().rfind(|made| made.confirmed).or(old.last()).cloned().into_iter().collect();
        // Somebody new either gets the first key, or doesn't have this owner at all.
        let confirmed = nearby.is_empty();
        nearby.push(MadeKey { key: NumberedKey { number, key: NearbyKey(random(rng)) }, time: now, confirmed });
        Ok(nearby)
    }
}

impl Keeper {
    /// Opens the private half of a prekey for a person.
    pub fn open_prekey(&self, person: EntryHash, prekey: &SealedPrekey) -> Result<PrekeySecret, Refused> {
        let secret = self.secrets.get(prekey.secret).ok_or(Refused)?;
        let key = open(secret, PREKEYS, &context(person, prekey.id), &prekey.sealed)?;
        key.try_into().map(PrekeySecret).map_err(|_| Refused)
    }

    /// Encrypts the drop that a file is for, to keep it with the transfer.
    pub fn seal_sent_to(&self, transfer: TransferId, to: &DropAt, rng: &mut impl CryptoRng) -> Result<SentTo, Refused> {
        let (number, secret) = self.newest()?;
        let plain = [&to.seed.0, to.relay.as_deref().unwrap_or_default().as_bytes()].concat();
        Ok(SentTo { secret: number, sealed: seal(secret, SENT_TO, &transfer.0, &plain, rng)? })
    }

    /// Decrypts it.
    pub fn open_sent_to(&self, transfer: TransferId, sent_to: &SentTo) -> Result<DropAt, Refused> {
        let secret = self.secrets.get(sent_to.secret).ok_or(Refused)?;
        let plain = open(secret, SENT_TO, &transfer.0, &sent_to.sealed)?;
        let (seed, relay) = plain.split_first_chunk().ok_or(Refused)?;
        let relay = String::from_utf8(relay.into()).map_err(|_| Refused)?;
        Ok(DropAt { relay: Some(relay).filter(|relay| !relay.is_empty()), seed: DropSeed(*seed) })
    }

    /// Prekeys for a note to a person: a new batch for each of these devices, and the fallback that
    /// they have already, or a new one. Also returns the private halves to save.
    #[allow(clippy::type_complexity)]
    pub(crate) fn new_prekeys(
        &self,
        person: EntryHash,
        devices: &[DeviceId],
        fallback: Option<NewFallback>,
        time: u64,
        rng: &mut impl CryptoRng,
    ) -> Result<(Vec<SignedPrekeys>, SignedFallback, Vec<(Option<DeviceId>, PrekeySecret)>), Refused> {
        let sign = |bytes: &[u8]| (self.sign)(bytes).ok_or(Refused);
        let (mut batches, mut secrets) = (Vec::new(), Vec::new());
        for device in devices {
            let new = NewPrekeys::for_person(self.me, *device, time, rng)?;
            batches.push(new.signed(sign(&new.to_sign())?));
            secrets.extend(new.secrets.into_iter().map(|secret| (Some(*device), secret)));
        }
        let fallback = match fallback {
            Some(known) => known,
            None => {
                let new = NewFallback::new(self.me, person, time, rng)?;
                secrets.push((None, new.secret.clone()));
                new
            }
        };
        Ok((batches, fallback.signed(sign(&fallback.to_sign())?), secrets))
    }
}

/// What this device told somebody or heard from them, ready to be saved.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Exchanged {
    pub(crate) person: EntryHash,
    /// When it was, in seconds since 1970.
    pub(crate) time: u64,
    /// Their note, and the prekeys in it for this device.
    pub(crate) heard: Option<(LastNote, Option<PrekeyBatch>)>,
    /// The number of this device's newest note to them.
    pub(crate) sent: u64,
    /// The private halves of what's in it. A fallback has no device.
    pub(crate) own_prekeys: Vec<(Option<DeviceId>, PrekeySecret)>,
}

/// A note for the device at the other end of a direct connection. Save [`DirectNote::exchanged`] before
/// it goes out.
pub struct DirectNote {
    /// `log_entries` messages to send first, if the log is too large for a note.
    pub log: Vec<Vec<u8>>,
    /// The note with its signature.
    pub signed: Vec<u8>,
    /// What to save.
    pub exchanged: Exchanged,
}

/// A note to leave at a relay. Save [`RelayNote::exchanged`] before it goes out.
pub struct RelayNote {
    /// The note, encrypted for the person's devices.
    pub sealed: Vec<u8>,
    /// What to save.
    pub exchanged: Exchanged,
    /// Stands for what it says. Once the relay has it, give this to [`OwnPeople::write_for_relay`]
    /// the next time.
    pub said: [u8; 32],
}

/// Somebody to whom files can go, and from whom they can come.
#[derive(Clone, Debug)]
pub struct Reachable {
    /// Their log, unless it was too large for the list.
    pub log: Option<IdentityLog>,
    /// How they reach the owner, and the owner them.
    pub details: Details,
}

impl Reachable {
    /// The drops that only this person was given.
    pub fn drops(&self) -> Vec<DropId> {
        self.details.drops.iter().filter_map(|drop| DropKey::new(&drop.seed).id().ok()).collect()
    }
}

/// This device's copy of the list.
#[derive(Clone)]
pub struct OwnPeople {
    by: Keeper,
    /// Everything, including what no longer counts since the device that signed it was removed.
    kept: People,
    check: PeopleCheck,
    version: Option<u64>,
    sent: BTreeMap<EntryHash, u64>,
}

impl OwnPeople {
    /// Loads it. [`StoreError::Changed`] if another process knows a newer log than `by` does.
    pub fn load(store: &impl PeopleStore, by: Keeper) -> Result<Self, StoreError> {
        let (version, kept, check) = match store.people()? {
            Some((version, saved)) => {
                let secret = by.secrets.get(saved.secret).ok_or(StoreError::Changed)?;
                let list = open_unchecked(&saved.sealed, secret, saved.secret, by.log.id()).map_err(|_| StoreError::Damaged)?;
                (Some(version), list.as_kept(), saved.check)
            }
            None => {
                let came_with_recovery_key = enrollment(&by).is_some_and(|(_, entry)| entry.is_recovery_signed());
                (None, People::default(), if came_with_recovery_key { PeopleCheck::Due } else { PeopleCheck::Done })
            }
        };
        Ok(Self { by, kept, check, version, sent: store.notes_sent()?.into_iter().collect() })
    }

    /// Saves it, with what was exchanged with a new person. On [`StoreError::Changed`], start over
    /// from [`OwnPeople::load`].
    pub fn save(&mut self, store: &mut impl PeopleStore, new: Option<&NewPerson>, rng: &mut impl CryptoRng) -> Result<(), StoreError> {
        self.save_with(store, new.map(|new| &new.exchanged), rng)
    }

    /// Saves it, with a note that came or is about to go out.
    pub fn save_with(&mut self, store: &mut impl PeopleStore, new: Option<&Exchanged>, rng: &mut impl CryptoRng) -> Result<(), StoreError> {
        if self.needs_check() && !self.kept.iter().any(|(_, person)| is_shown(person)) {
            self.check = PeopleCheck::Done;
        }
        let removed: Vec<_> = removed_people(&self.kept).into_iter().map(|(person, _)| person).collect();
        // One of the owner's other devices may have removed them meanwhile.
        let new = new.filter(|new| !removed.contains(&new.person));
        let (saved, change) = self.seal(new, rng).map_err(|_| StoreError::Damaged)?;
        self.version = Some(store.save_people(self.version, &saved, &removed, change.as_ref())?);
        self.sent.extend(change.map(|change| (change.person, change.sent)));
        Ok(())
    }

    fn seal(&self, new: Option<&Exchanged>, rng: &mut impl CryptoRng) -> Result<(SavedPeople, Option<PersonChange>), Refused> {
        let (number, secret) = self.by.newest()?;
        let saved = SavedPeople { secret: number, sealed: seal_people(&self.kept, secret, number, rng)?, check: self.check };
        let Some(new) = new else { return Ok((saved, None)) };
        let mut own_prekeys = Vec::new();
        for (sender, key) in &new.own_prekeys {
            let id = key.public()?.id();
            let sealed = seal(secret, PREKEYS, &context(new.person, id), &key.0, rng)?;
            own_prekeys.push(SealedPrekey { id, sender: *sender, time: new.time, secret: number, sealed });
        }
        let change = PersonChange { person: new.person, heard: new.heard.clone(), sent: new.sent, own_prekeys };
        Ok((saved, Some(change)))
    }

    /// The part of it that counts, as the owner's other devices get it.
    pub fn people(&self) -> People {
        UncheckedPeople::new(self.kept.clone()).check(&self.by.log)
    }

    /// Everything that's kept here, also people who only count again once the owner approves them.
    pub fn everybody(&self) -> &People {
        &self.kept
    }

    /// Whether the owner has yet to look through the people, after a recovery.
    pub fn needs_check(&self) -> bool {
        self.check == PeopleCheck::Open
    }

    /// What's saved of that with the list.
    pub fn check(&self) -> PeopleCheck {
        self.check
    }

    /// Call it with what a relay had. After a recovery, the owner has to look through the people whom the
    /// earlier devices added. They're asked once.
    pub fn ask_to_check(&mut self) {
        let Some((at, _)) = enrollment(&self.by).filter(|_| self.check == PeopleCheck::Due) else { return };
        let entries = self.by.log.entries().iter().skip(at);
        let later: Vec<_> = entries.filter_map(|entry| enrolled(&entry.content().change)).collect();
        if self.kept.iter().any(|(_, person)| is_shown(person) && !later.contains(&person.standing.by())) {
            self.check = PeopleCheck::Open;
        }
    }

    /// The owner looked through the people and keeps these. Refused if there's anybody else by now.
    pub fn checked(&mut self, seen: &[EntryHash]) -> Result<(), Refused> {
        if self.kept.iter().any(|(id, person)| is_shown(person) && !seen.contains(id)) {
            return Err(Refused);
        }
        self.check = PeopleCheck::Done;
        Ok(())
    }

    /// Everybody to whom something can be sent now. Whoever waits for the owner's approval isn't there,
    /// nor is anybody whose log has two histories. There's nobody while the owner has yet to look through them.
    pub fn reachable(&self) -> BTreeMap<EntryHash, Reachable> {
        let settled = self.listened_to().into_iter().filter(|(_, known)| !known.log.disagree());
        settled.map(|(id, known)| (id, Reachable { log: known.log.settled().cloned(), details: known.details.content().clone() })).collect()
    }

    /// Everybody whose notes are read. Unlike in [`OwnPeople::reachable`], that's also whoever has a log
    /// with two histories, because only their notes can say that it was settled.
    pub fn listened_to(&self) -> BTreeMap<EntryHash, KnownPerson> {
        if self.needs_check() {
            return BTreeMap::new();
        }
        let added = |person: &Person| person.details.clone().filter(|_| person.standing.content().added);
        self.people().iter().filter_map(|(id, person)| Some((*id, added(person)?))).collect()
    }

    /// The version that was loaded or saved last, as [`PeopleStore::people_version`] tells it.
    pub fn version(&self) -> Option<u64> {
        self.version
    }

    /// This device, as given to [`OwnPeople::load`].
    pub fn keeper(&self) -> &Keeper {
        &self.by
    }

    /// The number of this device's newest note to somebody.
    pub fn notes_sent(&self, person: &EntryHash) -> u64 {
        self.sent.get(person).copied().unwrap_or_default()
    }

    /// The list for the owner's other devices, encrypted.
    pub fn sealed(&self, rng: &mut impl CryptoRng) -> Result<Vec<u8>, Refused> {
        let (number, secret) = self.by.newest()?;
        seal_people(&self.people(), secret, number, rng)
    }

    /// Decrypts what another of the owner's devices sent.
    pub fn open(&self, sealed: &[u8]) -> Result<People, Refused> {
        let (number, secret) = self.by.newest()?;
        open_people(sealed, secret, number, &self.by.log)
    }

    /// Opens the private half of a prekey.
    pub fn open_prekey(&self, person: EntryHash, prekey: &SealedPrekey) -> Result<PrekeySecret, Refused> {
        self.by.open_prekey(person, prekey)
    }

    /// Stands for what the owner's other devices would get, so that two copies can be compared.
    pub fn digest(&self) -> Result<[u8; 32], Refused> {
        digest_of(&self.people())
    }

    /// Takes people out of a list from before the last removal, as only the relay may still have it:
    /// everybody who isn't known here, going by the owner's log of that time. Afterwards, whatever a
    /// removed device had signed waits for the owner's approval as usual. Returns whether there was
    /// anybody.
    pub fn take_older(&mut self, sealed: &[u8]) -> bool {
        let older = self.by.secrets.iter().enumerate().take(removals(&self.by.log)).rev();
        let Some(list) = older.into_iter().find_map(|(number, secret)| {
            let list = open_unchecked(sealed, secret, number, self.by.log.id()).ok()?;
            let entries = self.by.log.entries();
            let length = (1..=entries.len()).rev().find(|length| self.by.log.secret_number(*length) == number)?;
            Some(list.check(&self.by.log.first(length)?))
        }) else {
            return false;
        };
        let new: Vec<_> = list.iter().filter(|(id, _)| self.kept.get(id).is_none()).map(|(id, person)| (*id, person.clone())).collect();
        let own_name = list.own_name().filter(|_| self.kept.own_name().is_none()).cloned();
        let is_any = !new.is_empty() || own_name.is_some();
        self.kept.merge(People::new(own_name, new));
        is_any
    }

    /// Whether a device that knows of these removals may still show somebody whom this one doesn't.
    pub fn is_missing_removals(&self, known: &Removals) -> bool {
        removed_people(&self.kept).iter().any(|(person, number)| !known.iter().any(|(other, theirs)| other == person && theirs >= number))
    }

    /// Whom the owner has to approve again, because a device that was removed or limited had added
    /// them. Nothing is sent to them or accepted from them until then.
    pub fn to_approve(&self) -> Vec<EntryHash> {
        let counting = self.people();
        let waits = |id: &EntryHash, person: &Person| person.details.is_some() && counting.get(id).is_none();
        self.kept.iter().filter(|(id, person)| waits(id, person)).map(|(id, _)| *id).collect()
    }

    /// Starts approving them. Sign each with the admin key, then call [`OwnPeople::approved`].
    pub fn approve(&self) -> Result<Vec<(EntryHash, UnsignedPart<Standing>)>, Refused> {
        let again = |id: EntryHash| {
            let standing = &self.kept.get(&id).ok_or(Refused)?.standing;
            Ok((id, self.by.adding(id, Some(standing.number()), standing.content().time)?))
        };
        self.to_approve().into_iter().map(again).collect()
    }

    /// The signatures are made, in the same order. These people get new keys.
    pub fn approved(
        &mut self,
        parts: Vec<(EntryHash, UnsignedPart<Standing>)>,
        signatures: &[Signature],
        now: u64,
        rng: &mut impl CryptoRng,
    ) -> Result<(), Refused> {
        if parts.len() != signatures.len() {
            return Err(Refused);
        }
        let mut people = Vec::new();
        for ((id, part), signature) in parts.into_iter().zip(signatures) {
            let standing = self.by.added(part, signature.clone())?;
            let known = self.kept.get(&id).and_then(|person| person.details.as_ref()).ok_or(Refused)?;
            let details = self.renewed(id, known, now, rng)?;
            people.push((id, Person { standing, details: Some(KnownPerson { details, log: known.log.clone() }) }));
        }
        self.kept.merge(People::new(None, people));
        Ok(())
    }

    /// Signs again whatever a removed or limited device had signed, as far as that takes nobody's
    /// approval, and makes new drops and nearby keys for everybody who has none from after the last
    /// removal. Whoever has no nearby key from after the last change of relay gets one, so that its number
    /// says which address is newer. They keep their drop, because the notes at the old relay are left there.
    /// Also leaves out old ones that are due. Returns whether anything changed.
    ///
    /// Call it before showing, sending or changing the list. Any of the owner's devices may have done
    /// the removing, also one with a version that knows nothing of people.
    pub fn renew(&mut self, now: u64, rng: &mut impl CryptoRng) -> Result<bool, Refused> {
        if !self.by.may_sign() {
            return Ok(false);
        }
        let counting = self.people();
        let own_name = match self.kept.own_name() {
            Some(part) if counting.own_name().is_none() => Some(self.own_name(part.content().clone())?),
            _ => None,
        };
        let first_since_relay = Number::first_since_relay(&self.by.log);
        let mut people = Vec::new();
        for (id, Person { standing, details }) in self.kept.iter() {
            match (counting.get(id), details) {
                (None, None) if !standing.content().added => people.push((*id, self.removed(*id, standing.number(), standing.content().time)?)),
                (Some(counts), Some(known)) => {
                    let content = known.details.content();
                    let details = if counts.details.is_none() || known.details.number().removals() < removals(&self.by.log) as u64 {
                        self.renewed(*id, known, now, rng)?
                    } else {
                        let mut left = content.clone();
                        leave_out_old_keys(&mut left, now);
                        if left.nearby.last().is_none_or(|made| made.key.number < first_since_relay) {
                            left.nearby = self.by.new_nearby(&left.nearby, now, rng)?;
                        }
                        if left == *content {
                            continue;
                        }
                        self.by.details(*id, Some(known.details.number()), left)?
                    };
                    people.push((*id, Person { standing: standing.clone(), details: Some(KnownPerson { details, log: known.log.clone() }) }));
                }
                _ => {}
            }
        }
        let changed = own_name.is_some() || !people.is_empty();
        self.kept.merge(People::new(own_name, people));
        Ok(changed)
    }

    /// Takes in the list of another of the owner's devices, from [`OwnPeople::open`]. Returns whether
    /// anything changed here.
    pub fn merge(&mut self, other: People, now: u64, rng: &mut impl CryptoRng) -> Result<bool, Refused> {
        let before = self.kept.clone();
        self.renew(now, rng)?;
        let ours = self.people();
        let clashes: Vec<_> = other.iter().filter_map(|(id, person)| Some((*id, clash(ours.get(id)?, person)?))).collect();
        let mut merged = ours.clone();
        merged.merge(other);
        // What doesn't count gives way to whatever does, unless that's from before a removal.
        let mut waiting = Vec::new();
        for (id, person) in self.kept.iter() {
            let stays = match merged.get(id) {
                None => true,
                Some(now) if ours.get(id).is_none() => !person.standing.content().added && now.standing.number() < person.standing.number(),
                Some(now) => {
                    // The details were by a device that was removed, and the standing wasn't.
                    let is_same = now.standing.content().added && now.standing.number() == person.standing.number();
                    is_same && now.details.is_none() && person.details.is_some()
                }
            };
            if stays {
                waiting.push((*id, person.clone()));
            }
        }
        let own_name = merged.own_name().or(self.kept.own_name()).cloned();
        self.kept = People::new(own_name, merged.iter().map(|(id, person)| (*id, person.clone())).chain(waiting));

        self.renew(now, rng)?;
        for (id, both) in if self.by.may_sign() { clashes } else { Vec::new() } {
            let Some(known) = self.kept.get(&id).and_then(|person| person.details.clone()) else { continue };
            let newest = |details: &Details| details.nearby.last().map(|made| made.key.clone());
            let (kept, number) = (newest(known.details.content()), |details: &Details| newest(details).map(|key| key.number));
            let other = both.iter().filter(|one| newest(one) != kept).max_by_key(|one| number(one));
            // With a lower number, it's only an older version.
            if let Some(other) = other.filter(|other| number(other) >= kept.as_ref().map(|key| key.number)) {
                self.change(id, now, rng, |details, by| settle(details, other, known.log.settled(), by))?;
            }
        }
        Ok(self.kept != before)
    }

    /// Changes what other people call the owner.
    pub fn set_own_name(&mut self, name: DeviceName) -> Result<(), Refused> {
        let part = self.own_name(name)?;
        self.kept.merge(People::new(Some(part), []));
        Ok(())
    }

    /// Calls somebody something else, only on the owner's devices. `None` for their own name.
    pub fn rename(&mut self, person: EntryHash, name: Option<DeviceName>, now: u64, rng: &mut impl CryptoRng) -> Result<(), Refused> {
        self.change(person, now, rng, |details, _| {
            details.own_name_for_them = name;
            Ok(())
        })
    }

    /// Accepts the name that somebody has now, instead of any that the owner gave them.
    pub fn use_name(&mut self, person: EntryHash, name: DeviceName, now: u64, rng: &mut impl CryptoRng) -> Result<(), Refused> {
        self.change(person, now, rng, |details, _| {
            details.name = name;
            details.own_name_for_them = None;
            Ok(())
        })
    }

    /// Removes somebody. It needs nobody's approval, so that it's quick.
    pub fn remove(&mut self, person: EntryHash, now: u64) -> Result<(), Refused> {
        let standing = &self.kept.get(&person).filter(|person| person.standing.content().added).ok_or(Refused)?.standing;
        let removed = self.removed(person, standing.number(), now)?;
        self.kept.merge(People::new(None, [(person, removed)]));
        Ok(())
    }

    /// Takes in somebody who was just added.
    pub fn add(&mut self, new: &NewPerson) {
        self.kept.merge(new.version.clone());
    }

    /// Takes in a person's note, given the last ones from all of their devices. Returns whether it
    /// was new.
    pub fn take_note(&mut self, person: EntryHash, note: &Note, last: &[LastNote], now: u64, rng: &mut impl CryptoRng) -> Result<bool, Refused> {
        let contents = &note.contents;
        if last.iter().any(|last| last.device == contents.device && last.number >= contents.number) {
            return Ok(false);
        }
        if self.needs_check() {
            return Err(Refused);
        }
        self.renew(now, rng)?;
        let counting = self.people();
        let Some(Person { standing, details: Some(known) }) = counting.get(&person) else { return Err(Refused) };
        if note.log.identity() != Some(person) {
            return Err(Refused);
        }
        let mut log = known.log.clone();
        log.merge(&note.log);
        let mut details = known.details.content().clone();
        // With two histories, that's all it's good for.
        if let Some(settled) = log.settled() {
            // The recovery key overruled what somebody else may have said as this person, or have been told.
            let is_overruled = known.log.logs().iter().any(|before| before.shared_with(settled) < before.entries().len());
            if is_overruled {
                details.their_nearby.clear();
            }
            learn(&mut details, contents, settled, last.iter().map(|last| last.time).max());
            if is_overruled || known.log.settled().is_some_and(|before| removals(before) < removals(settled)) {
                (details.drops, details.nearby) = self.by.new_keys(Some(&details), now, rng)?;
            }
        }
        // One with a limit still has to know their devices, but its word about the rest wouldn't count.
        let details = if details == *known.details.content() || !self.by.may_sign() {
            known.details.clone()
        } else {
            self.by.details(person, Some(known.details.number()), details)?
        };
        self.kept.merge(People::new(None, [(person, Person { standing: standing.clone(), details: Some(KnownPerson { details, log }) })]));
        Ok(true)
    }

    /// Reads a note that came on a direct connection with this device of a person, and takes it in. `log`
    /// is what came before it, for logs that are too large for a note. Save what this returns together
    /// with the list. `None` if the note isn't new.
    ///
    /// Afterwards, only go on if the person is still [reachable](OwnPeople::reachable) and the device in
    /// their log.
    pub fn hear(
        &mut self,
        (person, device): (EntryHash, DeviceId),
        log: Option<&IdentityLog>,
        signed: &[u8],
        last: &[LastNote],
        now: u64,
        rng: &mut impl CryptoRng,
    ) -> Result<Option<Exchanged>, Refused> {
        let mut known = self.known_log(person)?;
        if !log.is_none_or(|log| log.id() == person && known.learn(log)) {
            return Err(Refused);
        }
        let note = read_note(signed, &known, self.by.log.id())?;
        if note.contents.device != device || note.log.identity() != Some(person) {
            return Err(Refused);
        }
        self.heard(person, &note, last, now, rng)
    }

    /// The same for a note that was at a relay, given what [`open_note`](crate::open_note) returned. It
    /// can be from any of the person's devices.
    pub fn hear_from_relay(
        &mut self,
        person: EntryHash,
        signed: &[u8],
        last: &[LastNote],
        now: u64,
        rng: &mut impl CryptoRng,
    ) -> Result<Option<Exchanged>, Refused> {
        let note = read_note(signed, &self.known_log(person)?, self.by.log.id())?;
        if note.log.identity() != Some(person) {
            return Err(Refused);
        }
        self.heard(person, &note, last, now, rng)
    }

    fn known_log(&self, person: EntryHash) -> Result<Histories, Refused> {
        self.listened_to().remove(&person).map(|known| known.log).ok_or(Refused)
    }

    fn heard(&mut self, person: EntryHash, note: &Note, last: &[LastNote], now: u64, rng: &mut impl CryptoRng) -> Result<Option<Exchanged>, Refused> {
        let before = last.iter().find(|last| last.device == note.contents.device && last.number > note.contents.number);
        let is_new = self.take_note(person, note, last, now, rng)?;
        let prekeys = note.prekeys_for(self.by.me);
        let heard = match before {
            // The device that wrote it counts these keys as given, and they're only kept once.
            Some(newer) if prekeys.is_some() => newer.clone(),
            _ if is_new => last_note(note, now),
            _ => return Ok(None),
        };
        Ok(Some(Exchanged { person, time: now, heard: Some((heard, prekeys)), sent: self.notes_sent(&person), own_prekeys: Vec::new() }))
    }

    /// Writes a note for the device of a person that's connected, given the prekeys that this device
    /// already made for them. The list must be [renewed](OwnPeople::renew) before.
    pub fn write_note(&self, to: (EntryHash, DeviceId), made: &[SealedPrekey], now: u64, rng: &mut impl CryptoRng) -> Result<DirectNote, Refused> {
        let (person, device) = to;
        let to = self.reachable().remove(&person).ok_or(Refused)?;
        let needs: &[_] = if has_few(made, device, now) { &[device] } else { &[] };
        let contents = self.contents(person, &to)?;
        let runs = if contents.log.is_none() { whole_log(&self.by.log, None) } else { Vec::new() };
        let (signed, exchanged) = self.finish_note(person, contents, needs, made, now, rng)?;
        Ok(DirectNote { log: runs, signed, exchanged })
    }

    /// Writes a note for all of a person's devices, to leave it at this drop: one of theirs, or the one
    /// that they were given. `None` if they'd learn nothing from it, going by what the last one there
    /// said. The list must be [renewed](OwnPeople::renew) before.
    pub fn write_for_relay(
        &self,
        (person, drop): (EntryHash, DropId),
        made: &[SealedPrekey],
        before: Option<[u8; 32]>,
        now: u64,
        rng: &mut impl CryptoRng,
    ) -> Result<Option<RelayNote>, Refused> {
        let to = self.reachable().remove(&person).ok_or(Refused)?;
        let theirs = to.log.as_ref().ok_or(Refused)?;
        let mut devices: Vec<_> = theirs.devices().filter(|(_, record)| record.active).map(|(id, _)| *id).collect();
        devices.sort_unstable();
        let contents = self.contents(person, &to)?;
        let readers = devices.iter().flat_map(|device| device.0);
        let said = Sha256::new().chain_update(encode_note_contents(&contents)).chain_update(readers.collect::<Vec<_>>()).finalize().into();
        let needs_more = devices.iter().any(|device| has_few(made, *device, now)) || fallback_in_use(made, now).is_none();
        if before == Some(said) && !needs_more {
            return Ok(None);
        }
        // All of them, as this note takes the place of one that some may not have read.
        let (signed, exchanged) = self.finish_note(person, contents, &devices, made, now, rng)?;
        Ok(Some(RelayNote { sealed: seal_note(&signed, drop, theirs, rng)?, exchanged, said }))
    }

    /// What a note says, apart from its number, its time and its prekeys.
    fn contents(&self, person: EntryHash, Reachable { log: theirs, details }: &Reachable) -> Result<NoteContents, Refused> {
        let by = &self.by;
        Ok(NoteContents {
            device: by.me,
            number: 0,
            time: 0,
            name: self.kept.own_name().ok_or(Refused)?.content().clone(),
            log: log_for_note(&by.log),
            drop: DropAt { relay: relay_address(&by.log, &by.secrets), seed: details.drops.last().ok_or(Refused)?.seed.clone() },
            nearby: details.nearby.last().ok_or(Refused)?.key.clone(),
            prekeys: Vec::new(),
            fallbacks: Vec::new(),
            // The first entry's hash is the identity's ID, and that's all that's known without a log.
            seen_log: theirs.as_ref().map_or(LogHead { sequence: 0, hash: person }, head_of),
            seen_nearby: details.their_nearby.last().map(|key| key.number),
        })
    }

    fn finish_note(
        &self,
        person: EntryHash,
        contents: NoteContents,
        needs: &[DeviceId],
        made: &[SealedPrekey],
        now: u64,
        rng: &mut impl CryptoRng,
    ) -> Result<(Vec<u8>, Exchanged), Refused> {
        let by = &self.by;
        let fallback = fallback_in_use(made, now);
        let fallback = fallback.map(|prekey| NewFallback::again(by.me, person, prekey.time, self.open_prekey(person, prekey)?)).transpose()?;
        let (prekeys, fallback, own_prekeys) = by.new_prekeys(person, needs, fallback, now, rng)?;
        let number = self.notes_sent(&person).checked_add(1).ok_or(Refused)?;
        let contents = encode_note_contents(&NoteContents { number, time: now, prekeys, fallbacks: vec![fallback], ..contents });
        let signature = (by.sign)(&note_to_sign(by.log.id(), person, &contents)).ok_or(Refused)?;
        Ok((encode_signed_note(&contents, &signature), Exchanged { person, time: now, heard: None, sent: number, own_prekeys }))
    }

    fn own_name(&self, name: DeviceName) -> Result<SignedPart<DeviceName>, Refused> {
        let number = self.by.next(self.kept.own_name().map(SignedPart::number))?;
        self.by.signed(own_name_part(self.by.log.id(), number, self.by.me, name))
    }

    fn removed(&self, person: EntryHash, before: Number, time: u64) -> Result<Person, Refused> {
        let standing = standing_part(self.by.log.id(), person, self.by.next(Some(before))?, self.by.me, Standing { added: false, time });
        Ok(Person { standing: self.by.signed(standing)?, details: None })
    }

    /// The same details with a new drop and nearby key.
    fn renewed(&self, person: EntryHash, known: &KnownPerson, now: u64, rng: &mut impl CryptoRng) -> Result<SignedPart<Details>, Refused> {
        let mut details = known.details.content().clone();
        (details.drops, details.nearby) = self.by.new_keys(Some(&details), now, rng)?;
        self.by.details(person, Some(known.details.number()), details)
    }

    fn change(
        &mut self,
        person: EntryHash,
        now: u64,
        rng: &mut impl CryptoRng,
        change: impl FnOnce(&mut Details, &Keeper) -> Result<(), Refused>,
    ) -> Result<(), Refused> {
        // Otherwise, the new signature would hide that this person still has old keys.
        self.renew(now, rng)?;
        let Some(Person { standing, details: Some(known) }) = self.kept.get(&person) else { return Err(Refused) };
        let mut details = known.details.content().clone();
        change(&mut details, &self.by)?;
        let details = self.by.details(person, Some(known.details.number()), details)?;
        let changed = Person { standing: standing.clone(), details: Some(KnownPerson { details, log: known.log.clone() }) };
        self.kept.merge(People::new(None, [(person, changed)]));
        Ok(())
    }
}

/// Whether the owner sees this person in the list.
fn is_shown(person: &Person) -> bool {
    person.standing.content().added && person.details.is_some()
}

fn enrolled(change: &Change) -> Option<DeviceId> {
    if let Change::Enroll { device, .. } = change { Some(device.id()) } else { None }
}

/// The entry that added this device, and its place in the log.
fn enrollment(by: &Keeper) -> Option<(usize, &Entry)> {
    by.log.entries().iter().enumerate().rfind(|(_, entry)| enrolled(&entry.content().change) == Some(by.me))
}

/// The newest entry of a log, as a note names it.
pub(crate) fn head_of(log: &IdentityLog) -> LogHead {
    LogHead { sequence: log.entries().len() as u64 - 1, hash: log.head() }
}

/// What's kept of a note.
pub(crate) fn last_note(note: &Note, read_at: u64) -> LastNote {
    let NoteContents { device, number, time, name, seen_log, seen_nearby, .. } = note.contents.clone();
    LastNote { device, number, time, read_at, name, seen_log, seen_nearby }
}

/// Stands for what's in a list, as [`OwnPeople::digest`] does.
pub fn digest_of(list: &People) -> Result<[u8; 32], Refused> {
    encode_people(list).map(|encoded| Sha256::digest(encoded).into()).map_err(|_| Refused)
}

/// The people that a list says were removed.
pub fn removed_people(list: &People) -> Removals {
    list.iter().filter(|(_, person)| !person.standing.content().added).map(|(id, person)| (*id, person.standing.number())).collect()
}

/// Takes in what a note says, given the settled log that it's from. `latest` is when the last one from
/// any of the person's devices was written.
pub(crate) fn learn(details: &mut Details, note: &NoteContents, log: &IdentityLog, latest: Option<u64>) {
    // A new drop always comes with a new nearby key, so that key's number also says which drop is newer.
    let known = details.their_nearby.last().map(|key| key.number);
    let is_newest = known < Some(note.nearby.number) || (known == Some(note.nearby.number) && latest.is_none_or(|latest| note.time >= latest));
    // What's known may come from an own device that was stolen, with a number that nobody reaches. Its removal
    // led to a new nearby key, so the first note from somebody who has that counts in any case. If one of
    // their devices was behind, their next note puts it right.
    let is_first_answer = details.nearby.last().is_some_and(|made| !made.confirmed && Some(made.key.number) == note.seen_nearby);
    // A device with a limit can't make either, so it doesn't get to say which count.
    let may_say = log.active(&note.device).is_some_and(|device| !device.policy.is_restricted());
    if may_say && (is_newest || is_first_answer) {
        details.their_drop = note.drop.clone();
        let before = details.their_nearby.iter().rfind(|key| key.number < note.nearby.number).cloned();
        details.their_nearby = before.into_iter().chain([note.nearby.clone()]).collect();
    }
    details.their_fallbacks = newest_fallbacks(&details.their_fallbacks, &note.fallbacks, log);
    if let Some(seen) = details.nearby.iter_mut().find(|made| Some(made.key.number) == note.seen_nearby) {
        seen.confirmed = true;
    }
}

/// The newest fallback of each device that's still in the log.
pub(crate) fn newest_fallbacks(known: &[SignedFallback], new: &[SignedFallback], log: &IdentityLog) -> Vec<SignedFallback> {
    let mut newest: BTreeMap<DeviceId, SignedFallback> = BTreeMap::new();
    for one in known.iter().chain(new).filter(|one| log.active(&one.fallback.device).is_some()) {
        if newest.get(&one.fallback.device).is_none_or(|other| other.fallback.time <= one.fallback.time) {
            newest.insert(one.fallback.device, one.clone());
        }
    }
    newest.into_values().collect()
}

/// The details of both, if their newest nearby keys differ. Two of the owner's devices may each have made
/// one, and the version that wins doesn't always have the higher number.
fn clash(one: &Person, other: &Person) -> Option<[Details; 2]> {
    let details = |person: &Person| Some(person.details.as_ref()?.details.content().clone());
    let both = [details(one)?, details(other)?];
    let [ours, theirs] = both.each_ref().map(|details| details.nearby.last().map(|made| &made.key));
    (ours != theirs && one.standing.number() == other.standing.number()).then_some(both)
}

/// Gives the nearby key that's kept the next number after both, so that the person can tell which is
/// newer, and a confirmation is never about the other. They may have either now, so the other stays too
/// if there's room, or if they surely have it. Every device that sees both does the same.
fn settle(kept: &mut Details, other: &Details, log: Option<&IdentityLog>, by: &Keeper) -> Result<(), Refused> {
    let mut newest = kept.nearby.pop().ok_or(Refused)?;
    let highest = other.nearby.last().map(|made| made.key.number).max(Some(newest.key.number));
    newest.key.number = Number::next_nearby(highest, &by.log).ok_or(Refused)?;
    newest.confirmed = false;
    let is_used = other.nearby.last().is_some_and(|made| made.confirmed);
    if kept.nearby.is_empty() || is_used {
        kept.nearby = other.nearby.last().cloned().into_iter().collect();
    }
    kept.nearby.push(newest);
    // After a change of relay, both have the same drop.
    let is_other_drop = kept.drops.last().map(|drop| &drop.seed) != other.drops.last().map(|drop| &drop.seed);
    if is_other_drop
        && (kept.drops.len() == 1 || is_used)
        && let (Some(before), Some(mut drop)) = (other.drops.last(), kept.drops.pop())
    {
        drop.time = drop.time.max(before.time);
        kept.drops = vec![before.clone(), drop];
    }
    let number = |details: &Details| details.their_nearby.last().map(|key| key.number);
    if number(kept) < number(other) {
        (kept.their_drop, kept.their_nearby) = (other.their_drop.clone(), other.their_nearby.clone());
    }
    if let Some(log) = log {
        kept.their_fallbacks = newest_fallbacks(&kept.their_fallbacks, &other.their_fallbacks, log);
    }
    Ok(())
}

fn leave_out_old_keys(details: &mut Details, now: u64) {
    if matches!(details.drops.as_slice(), [_, newest] if now.saturating_sub(newest.time) >= DROP_LASTS) {
        details.drops.remove(0);
    }
    if matches!(details.nearby.as_slice(), [_, newest] if newest.confirmed || now.saturating_sub(newest.time) >= NEARBY_KEY_LASTS) {
        details.nearby.remove(0);
    }
}

/// Whether a person's device has too few prekeys of this one left.
fn has_few(made: &[SealedPrekey], device: DeviceId, now: u64) -> bool {
    made.iter().filter(|prekey| prekey.sender == Some(device) && prekey.time.saturating_add(PREKEY_SECONDS) > now).count() < FEW_PREKEYS_FOR_PERSON
}

/// The fallback to give out, unless it's time for a new one.
fn fallback_in_use(made: &[SealedPrekey], now: u64) -> Option<&SealedPrekey> {
    let newest = made.iter().filter(|prekey| prekey.sender.is_none()).max_by_key(|prekey| prekey.time);
    newest.filter(|prekey| now.saturating_sub(prekey.time) < FALLBACK_SECONDS)
}

fn removals(log: &IdentityLog) -> usize {
    log.secret_number(log.entries().len())
}

fn context(person: EntryHash, prekey: PrekeyId) -> Vec<u8> {
    [person.0.as_slice(), &prekey.0].concat()
}

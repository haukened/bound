use std::{collections::BTreeSet, sync::Arc, time::Duration};

use bound_client::{Failed, LogSync, NewPrekeys, PrekeyBatch, PrekeysLeft, SyncStep, Synced, top_up};
use bound_domain::{DeviceId, EntryHash, IdentityLog, NearbyKey, OwnerSecret, TransferId};
use bound_wire::{
    Offer, PeopleRun, Settled, decode_accept, decode_cancel, decode_offer, decode_offer_for_any, decode_people_run, decode_person_offer,
    decode_prekeys_left, decode_receipt, decode_settled, decode_signed_prekeys, decode_signed_receipt, decode_taken, encode_accept, encode_cancel,
    encode_offer, encode_people_run, encode_prekeys_left, encode_settled, encode_signed_prekeys, encode_taken,
};
use rand_core::CryptoRng;

use crate::{Connection, Event, Role, Secrets, SigningKey};

const LOG_HEAD: u8 = 1;
const LOG_ENTRIES: u8 = 2;
const OFFER: u8 = 3;
const ACCEPT: u8 = 4;
const CHUNK: u8 = 7;
const RECEIPT: u8 = 8;
const CANCEL: u8 = 9;
const PREKEYS_LEFT: u8 = 10;
const PREKEYS: u8 = 11;
/// Only between two people, and for files that any device can take since version 3.
const TAKEN: u8 = 12;
/// Only between two people.
const NOTE: u8 = 13;
/// Only since version 2 of the protocol, like the next.
const PEOPLE: u8 = 14;
const SETTLED: u8 = 15;

/// The most bytes of the list of people in one message.
const PEOPLE_RUN_BYTES: usize = 1024 * 1024;

/// The most bytes of offers and of the list of people that wait while this side saves the log.
const MAX_EARLY: usize = 8 * 1024 * 1024;

/// How long a stranger can hold a connection open.
const TO_OPEN: Duration = Duration::from_secs(10);
/// How long either side can say nothing.
const IDLE: Duration = Duration::from_secs(30);

/// What the platform should do next.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Step {
    /// Send these bytes.
    Send(Vec<u8>),
    /// Send what's waiting, then close the connection. Nothing follows.
    Close,
    /// Open these new owner secrets with this device's agreement key and save them, then save
    /// [`Session::log`] and call [`Session::saved`]. There may be no new secrets.
    Save {
        /// Each secret's number, and the HPKE message that holds it.
        sealed_secrets: Vec<(usize, Vec<u8>)>,
    },
    /// Both logs are compared. [`Session::other`] says which device this is.
    Synced(Synced),
    /// The other device has saved the same log as this one.
    OtherIsCurrent,
    /// The other device said how many of this one's prekeys it has left. Call
    /// [`Session::make_prekeys`], save the secrets, and call [`Session::send_prekeys`].
    TopUp,
    /// The other device made these prekeys for this one. Keep them.
    KeepPrekeys(PrekeyBatch),
    /// The other device wants to send this file. Nothing about it is checked yet.
    Offered(Box<Offer>),
    /// The other device wants this file, from this chunk on. Send them with [`Session::chunk`].
    Accepted {
        /// One that this device offered.
        transfer: TransferId,
        /// The first chunk to send.
        first: u64,
    },
    /// The next chunk of the transfer that this device accepted.
    Chunk {
        /// The transfer.
        transfer: TransferId,
        /// The encrypted chunk. It isn't checked yet.
        sealed: Vec<u8>,
    },
    /// A receipt for a transfer that this device offered or cancelled. It isn't checked yet.
    Receipt {
        /// The transfer.
        transfer: TransferId,
        /// The receipt with its signature.
        signed: Vec<u8>,
    },
    /// The other device won't send this after all.
    Cancelled(TransferId),
    /// The other device's list of people, encrypted. Nothing in it is checked yet.
    People(Vec<u8>),
    /// What the owner's devices did with files that several of them could take, as far as the other device
    /// knows.
    Settled(Vec<Settled>),
    /// The device on the other side, which [`Session::other`] names, knows the nearby key of this number.
    /// Whether it belongs to that person is still to be checked. Tell it about this owner with
    /// [`Session::introduce`].
    Met(usize),
    /// Part of the other person's log, as a `log_entries` message. It comes before their note.
    TheirLog(Vec<u8>),
    /// The other person's note with its signature. Nothing about it is checked yet. If it and the device
    /// are right, call [`Session::trust`].
    Note(Vec<u8>),
    /// This file goes to another of the owner's devices.
    Taken(TransferId),
}

/// What this device brings to a connection.
#[derive(Clone)]
pub struct Me {
    /// This device.
    pub id: DeviceId,
    /// Its log.
    pub log: IdentityLog,
    /// The owner's secrets that still count nearby, oldest first.
    pub secrets: Vec<OwnerSecret>,
    /// The nearby keys that this side may prove. See [`Secrets::people`].
    pub people: Vec<NearbyKey>,
    /// Its signing key.
    pub key: Arc<dyn SigningKey>,
}

/// A direct connection to another of the owner's devices or to another person's, from the first byte
/// until it closes. Which it is shows when it opens, and each has messages that end the other.
pub struct Session {
    connection: Connection,
    id: DeviceId,
    log: IdentityLog,
    other: Option<DeviceId>,
    sync: Option<LogSync>,
    other_is_current: bool,
    last_heard: Duration,
    over: bool,
    key: Arc<dyn SigningKey>,
    /// Both devices belong to the identity, and have the same log.
    ready: bool,
    /// What the other device has left of this one's prekeys. Counts once for each connection.
    left: Option<PrekeysLeft>,
    was_told: bool,
    new_prekeys: Vec<NewPrekeys>,
    /// What this device has offered or cancelled here. Only those can be accepted.
    named: BTreeSet<TransferId>,
    /// What arrives now, and the number of its next chunk.
    receiving: Option<(TransferId, u64)>,
    /// What the other device said about files and people while this one was still saving the log.
    early: Vec<(u8, Vec<u8>)>,
    /// What has arrived of the other device's list of people.
    people: Vec<u8>,
    /// How much of another person's log has arrived.
    their_log: usize,
}

impl Session {
    /// Starts one. `now` is on any clock that only moves forward.
    pub fn new(role: Role, me: Me, rng: &mut impl CryptoRng, now: Duration) -> (Self, Vec<Step>) {
        let (connection, events) = Connection::new(role, Secrets { own: me.secrets, people: me.people }, me.key.clone(), rng);
        let mut session = Self {
            connection,
            id: me.id,
            log: me.log,
            other: None,
            sync: None,
            other_is_current: false,
            last_heard: now,
            over: false,
            key: me.key,
            ready: false,
            left: None,
            was_told: false,
            new_prekeys: Vec::new(),
            named: BTreeSet::new(),
            receiving: None,
            early: Vec::new(),
            people: Vec::new(),
            their_log: 0,
        };
        let steps = session.handle(events);
        (session, steps)
    }

    /// This device's log, with what the other device added.
    pub fn log(&self) -> &IdentityLog {
        self.sync.as_ref().map_or(&self.log, LogSync::log)
    }

    /// The other device's log, if neither can settle which is right.
    pub fn conflicting(&self) -> Option<&IdentityLog> {
        self.sync.as_ref()?.conflicting()
    }

    /// The device on the other side, once it has proved who it is.
    pub fn other(&self) -> Option<DeviceId> {
        self.other
    }

    /// The newest entry the other device is known to have saved, once it has the same as this one.
    pub fn others_head(&self) -> Option<EntryHash> {
        self.other_is_current.then(|| self.log().head())
    }

    /// Bytes arrived.
    pub fn received(&mut self, bytes: &[u8], now: Duration) -> Vec<Step> {
        if self.over {
            return Vec::new();
        }
        // Another person's device can't hold the connection open before it's known to be theirs.
        if self.ready || self.other.is_some() && !self.is_with_person() {
            self.last_heard = now;
        }
        match self.connection.received(bytes) {
            Ok(events) => self.handle(events),
            Err(_) => self.close(),
        }
    }

    /// The step [`Step::Save`] is done.
    pub fn saved(&mut self) -> Vec<Step> {
        let steps = self.sync.as_mut().map(LogSync::saved).unwrap_or_default();
        self.carry_out(steps)
    }

    /// Says how many of the other device's prekeys are left here. Call on [`Synced::Ready`].
    pub fn say_prekeys_left(&mut self, left: PrekeysLeft) -> Vec<Step> {
        if self.is_with_person() {
            return Vec::new();
        }
        self.send(PREKEYS_LEFT, &encode_prekeys_left(&left))
    }

    /// Makes the prekeys that the other device needs. `time` is in seconds since 1970. There may
    /// be none.
    pub fn make_prekeys(&mut self, time: u64, rng: &mut impl CryptoRng) -> &[NewPrekeys] {
        if let (Some(other), Some(left)) = (self.other, self.left.take()) {
            self.new_prekeys = top_up(self.id, other, left, time, rng).unwrap_or_default();
        }
        &self.new_prekeys
    }

    /// The secrets from [`Session::make_prekeys`] are saved.
    pub fn send_prekeys(&mut self) -> Vec<Step> {
        let mut steps = Vec::new();
        for new in core::mem::take(&mut self.new_prekeys) {
            // Without the key, the other device just goes without.
            let Some(signature) = self.key.sign(&new.to_sign()) else { break };
            steps.extend(self.send(PREKEYS, &encode_signed_prekeys(&new.encoded(), &signature)));
        }
        steps
    }

    /// Whether the other side proved a nearby key, so that it's another person's device or a stranger's.
    pub fn is_with_person(&self) -> bool {
        self.other.is_some() && self.connection.person().is_some()
    }

    /// Tells the other person's device about this owner: `log_entries` messages if needed, then the signed
    /// note. Before the device is known to be theirs, send only the log.
    pub fn introduce(&mut self, log: &[Vec<u8>], note: Option<&[u8]>) -> Vec<Step> {
        if !self.is_with_person() {
            return Vec::new();
        }
        let mut steps: Vec<_> = log.iter().flat_map(|run| self.send(LOG_ENTRIES, run)).collect();
        steps.extend(note.map(|note| self.send(NOTE, note)).unwrap_or_default());
        steps
    }

    /// The other person's note and device are right, and saved. From now on, files can be sent.
    pub fn trust(&mut self) -> Vec<Step> {
        if self.over || !self.is_with_person() || core::mem::replace(&mut self.ready, true) {
            return Vec::new();
        }
        self.catch_up()
    }

    /// Says that another device has this file: one of the same person's, or of the owner's. Does nothing if
    /// an own device has an older version.
    pub fn taken(&mut self, transfer: TransferId) -> Vec<Step> {
        if !self.is_with_person() && !self.knows_any() {
            return Vec::new();
        }
        // A device that saved it already answers with its receipt.
        self.named.insert(transfer);
        self.send_if_ready(TAKEN, &encode_taken(transfer))
    }

    /// Whether files can be sent and received.
    pub fn is_ready(&self) -> bool {
        self.ready && !self.over
    }

    /// Whether the other device knows files for any of the owner's devices. An older version doesn't.
    pub fn knows_any(&self) -> bool {
        self.is_ready() && !self.is_with_person() && self.connection.version() >= 3
    }

    /// Offers a file. Offering it again does no harm. Does nothing if it's for any device and the other one
    /// has an older version.
    pub fn offer(&mut self, offer: &Offer) -> Vec<Step> {
        if offer.preamble.sender.is_for_any() && !self.knows_any() {
            return Vec::new();
        }
        self.named.insert(offer.preamble.transfer);
        self.send_if_ready(OFFER, &encode_offer(offer))
    }

    /// Asks for a file that was offered, from this chunk on. One at a time: the next only after
    /// [`Session::receipt`].
    pub fn accept(&mut self, transfer: TransferId, first: u64) -> Vec<Step> {
        self.receiving = Some((transfer, first));
        self.send_if_ready(ACCEPT, &encode_accept(transfer, first))
    }

    /// Whether the other device takes part in sharing the list of people. An older version doesn't.
    pub fn shares_people(&self) -> bool {
        self.is_ready() && !self.is_with_person() && self.connection.version() >= 2
    }

    /// Sends the encrypted list of people. Does nothing if the other device has an older version.
    pub fn send_people(&mut self, sealed: &[u8]) -> Vec<Step> {
        if !self.shares_people() {
            return Vec::new();
        }
        let (count, mut position) = (sealed.len().div_ceil(PEOPLE_RUN_BYTES), 0);
        let mut steps = Vec::new();
        for (number, bytes) in sealed.chunks(PEOPLE_RUN_BYTES).enumerate() {
            let run = PeopleRun { position, is_last: number + 1 == count, bytes: bytes.into() };
            position += bytes.len() as u64;
            steps.extend(self.send(PEOPLE, &encode_people_run(&run)));
        }
        steps
    }

    /// Says what the owner's devices did with files that several of them could take, the newest first. Does
    /// nothing if the other device has an older version.
    pub fn send_settled(&mut self, settled: &[Settled]) -> Vec<Step> {
        if self.shares_people() { self.send(SETTLED, &encode_settled(settled)) } else { Vec::new() }
    }

    /// What arrives now, if anything.
    pub fn receiving(&self) -> Option<TransferId> {
        self.receiving.map(|(transfer, _)| transfer)
    }

    /// Sends a chunk of what the other device accepted. Call it again once the network has taken
    /// this one, so that a slow connection doesn't fill the memory.
    pub fn chunk(&mut self, number: u64, sealed: &[u8], now: Duration) -> Vec<Step> {
        // The other device says nothing until it has the whole file.
        self.last_heard = now;
        self.send_if_ready(CHUNK, &[&number.to_be_bytes(), sealed].concat())
    }

    /// Sends a signed receipt. If that ends a transfer halfway, the connection closes too, because
    /// more chunks of it may be on the way.
    pub fn receipt(&mut self, transfer: TransferId, signed: &[u8], is_halfway: bool) -> Vec<Step> {
        self.receiving = self.receiving.filter(|(current, _)| *current != transfer);
        let mut steps = self.send_if_ready(RECEIPT, signed);
        if is_halfway {
            steps.extend(self.close());
        }
        steps
    }

    /// Says that a file won't be sent after all.
    pub fn cancel(&mut self, transfer: TransferId) -> Vec<Step> {
        self.named.insert(transfer);
        self.send_if_ready(CANCEL, &encode_cancel(transfer))
    }

    /// Call every second or so.
    pub fn tick(&mut self, now: Duration) -> Vec<Step> {
        let limit = if self.ready || self.other.is_some() && !self.is_with_person() { IDLE } else { TO_OPEN };
        if self.over || now.saturating_sub(self.last_heard) < limit { Vec::new() } else { self.close() }
    }

    /// Ends it.
    pub fn close(&mut self) -> Vec<Step> {
        if core::mem::replace(&mut self.over, true) {
            return Vec::new();
        }
        let goodbye = self.connection.close();
        [(!goodbye.is_empty()).then_some(Step::Send(goodbye)), Some(Step::Close)].into_iter().flatten().collect()
    }

    fn handle(&mut self, events: Vec<Event>) -> Vec<Step> {
        let mut steps = Vec::new();
        for event in events {
            if self.over {
                break;
            }
            match event {
                Event::Send(bytes) => steps.push(Step::Send(bytes)),
                Event::Open(other) => {
                    self.other = Some(other);
                    if let Some(person) = self.connection.person() {
                        steps.push(Step::Met(person));
                        continue;
                    }
                    let (sync, first) = LogSync::new(self.log.clone(), self.id, other);
                    self.sync = Some(sync);
                    steps.extend(self.carry_out(first));
                }
                Event::Message { kind, body } => {
                    steps.extend(self.message(kind, &body).unwrap_or_else(|_| self.close()));
                }
            }
        }
        steps
    }

    fn message(&mut self, kind: u8, body: &[u8]) -> Result<Vec<Step>, Failed> {
        if self.is_with_person() {
            return self.person_message(kind, body);
        }
        match (kind, &mut self.sync) {
            (LOG_HEAD, Some(sync)) => sync.receive_head(body).map(|more| self.carry_out(more)),
            (LOG_ENTRIES, Some(sync)) => sync.receive_entries(body).map(|more| self.carry_out(more)),
            (PREKEYS_LEFT, Some(_)) if !self.was_told => {
                self.left = Some(decode_prekeys_left(body).map_err(|_| Failed)?);
                self.was_told = true;
                // It may come while this side still saves the log. Then it waits.
                Ok(if self.ready { vec![Step::TopUp] } else { Vec::new() })
            }
            (PREKEYS, Some(_)) if self.ready => {
                let (batch, signature) = decode_signed_prekeys(body).map_err(|_| Failed)?;
                let other = self.other.and_then(|id| self.log().active(&id)).ok_or(Failed)?;
                let batch = PrekeyBatch::read(batch, &signature, &other.device.signing_key, self.id).map_err(|_| Failed)?;
                Ok(vec![Step::KeepPrekeys(batch)])
            }
            (kind, Some(_)) if self.ready => self.ready_message(kind, body),
            (OFFER | CANCEL | PEOPLE | SETTLED, Some(_)) => self.keep_early(kind, body),
            _ => Err(Failed),
        }
    }

    /// Another person's device never hears or says what only an owner's devices tell each other.
    fn person_message(&mut self, kind: u8, body: &[u8]) -> Result<Vec<Step>, Failed> {
        match kind {
            LOG_ENTRIES if !self.ready => {
                self.their_log += body.len();
                if self.their_log > MAX_EARLY { Err(Failed) } else { Ok(vec![Step::TheirLog(body.into())]) }
            }
            NOTE => Ok(vec![Step::Note(body.into())]),
            OFFER | ACCEPT | CHUNK | RECEIPT | CANCEL | TAKEN if self.ready => self.ready_message(kind, body),
            // The other side may have checked everything while this one hasn't yet.
            OFFER | CANCEL => self.keep_early(kind, body),
            _ => Err(Failed),
        }
    }

    fn keep_early(&mut self, kind: u8, body: &[u8]) -> Result<Vec<Step>, Failed> {
        if self.early.iter().map(|(_, body)| body.len()).sum::<usize>() + body.len() > MAX_EARLY {
            return Err(Failed);
        }
        self.early.push((kind, body.into()));
        Ok(Vec::new())
    }

    /// Handles what arrived too early.
    fn catch_up(&mut self) -> Vec<Step> {
        let mut steps = Vec::new();
        for (kind, body) in core::mem::take(&mut self.early) {
            steps.extend(self.ready_message(kind, &body).unwrap_or_else(|_| self.close()));
        }
        steps
    }

    fn ready_message(&mut self, kind: u8, body: &[u8]) -> Result<Vec<Step>, Failed> {
        let step = match kind {
            PEOPLE if self.connection.version() >= 2 => {
                let run = decode_people_run(body).map_err(|_| Failed)?;
                if run.position != self.people.len() as u64 {
                    return Err(Failed);
                }
                self.people.extend(run.bytes);
                if !run.is_last {
                    return Ok(Vec::new());
                }
                Step::People(core::mem::take(&mut self.people))
            }
            SETTLED if self.connection.version() >= 2 && !self.is_with_person() => Step::Settled(decode_settled(body).map_err(|_| Failed)?),
            // Each kind of offer is refused where the other belongs.
            OFFER if self.is_with_person() => Step::Offered(Box::new(decode_person_offer(body).map_err(|_| Failed)?)),
            OFFER => {
                let any = || if self.knows_any() { decode_offer_for_any(body).ok() } else { None };
                Step::Offered(Box::new(decode_offer(body).ok().or_else(any).ok_or(Failed)?))
            }
            TAKEN if self.is_with_person() || self.knows_any() => {
                let transfer = decode_taken(body).map_err(|_| Failed)?;
                self.receiving = self.receiving.filter(|(current, _)| *current != transfer);
                Step::Taken(transfer)
            }
            ACCEPT => {
                let (transfer, first) = decode_accept(body).map_err(|_| Failed)?;
                self.named.get(&transfer).ok_or(Failed)?;
                Step::Accepted { transfer, first }
            }
            CHUNK => {
                let (number, sealed) = body.split_first_chunk::<8>().ok_or(Failed)?;
                let (transfer, next) = self.receiving.as_mut().ok_or(Failed)?;
                if u64::from_be_bytes(*number) != *next {
                    return Err(Failed);
                }
                *next += 1;
                Step::Chunk { transfer: *transfer, sealed: sealed.into() }
            }
            RECEIPT => {
                let (receipt, _) = decode_signed_receipt(body).map_err(|_| Failed)?;
                let transfer = decode_receipt(receipt).map_err(|_| Failed)?.transfer;
                self.named.get(&transfer).ok_or(Failed)?;
                Step::Receipt { transfer, signed: body.into() }
            }
            CANCEL => {
                let transfer = decode_cancel(body).map_err(|_| Failed)?;
                self.receiving = self.receiving.filter(|(current, _)| *current != transfer);
                Step::Cancelled(transfer)
            }
            _ => return Err(Failed),
        };
        Ok(vec![step])
    }

    fn send_if_ready(&mut self, kind: u8, body: &[u8]) -> Vec<Step> {
        if self.ready { self.send(kind, body) } else { Vec::new() }
    }

    fn carry_out(&mut self, sync_steps: Vec<SyncStep>) -> Vec<Step> {
        let mut steps = Vec::new();
        for step in sync_steps {
            match step {
                SyncStep::SendHead(body) => steps.extend(self.send(LOG_HEAD, &body)),
                SyncStep::SendEntries(body) => steps.extend(self.send(LOG_ENTRIES, &body)),
                SyncStep::Save { sealed_secrets } => steps.push(Step::Save { sealed_secrets }),
                SyncStep::Synced(result) => {
                    steps.push(Step::Synced(result));
                    if result == Synced::Ready {
                        self.ready = true;
                        steps.extend(self.left.map(|_| Step::TopUp));
                        steps.extend(self.catch_up());
                    } else {
                        steps.extend(self.close());
                    }
                }
                SyncStep::OtherIsCurrent => {
                    self.other_is_current = true;
                    steps.push(Step::OtherIsCurrent);
                }
            }
        }
        steps
    }

    fn send(&mut self, kind: u8, body: &[u8]) -> Vec<Step> {
        if self.over {
            return Vec::new();
        }
        self.connection.send(kind, body).map_or_else(|_| self.close(), |bytes| vec![Step::Send(bytes)])
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::indexing_slicing)]
    use bound_client::NewIdentity;
    use bound_domain::{
        Change, DeviceName, EntryContent, KeyProtection, NewDevice, Policy, Preamble, PrekeyId, PublicKey, Sender, Signature, Signed, Signer,
        WrappedKey,
    };
    use bound_wire::Fate;
    use p256::ecdsa::signature::Signer as _;

    use super::*;

    struct TestKey(p256::ecdsa::SigningKey);
    impl SigningKey for TestKey {
        fn public(&self) -> PublicKey {
            PublicKey::from_compressed(self.0.verifying_key().to_sec1_point(true).as_bytes().try_into().unwrap()).unwrap()
        }
        fn sign(&self, message: &[u8]) -> Option<Signature> {
            let signature: p256::ecdsa::Signature = self.0.sign(message);
            Some(Signature(signature.to_bytes().into()))
        }
    }
    fn key(n: u8) -> TestKey {
        TestKey(p256::ecdsa::SigningKey::from_slice(&[n; 32]).unwrap())
    }
    fn device(first: u8) -> NewDevice {
        let [signing_key, agreement_key, admin_key] = [0, 1, 2].map(|n| key(first + n).public());
        NewDevice { signing_key, agreement_key, admin_key, protection: KeyProtection::Hardware }
    }
    fn rng() -> impl CryptoRng {
        rand_core::UnwrapErr(getrandom::SysRng)
    }
    /// A connection between two devices of one owner, with what each was told when it opened.
    fn connected(versions: [usize; 2]) -> ([Session; 2], [Vec<Step>; 2]) {
        let new = NewIdentity::new(&device(1), &DeviceName::new("Phone").unwrap(), 100, &mut rng()).unwrap();
        let signature = key(3).sign(new.pending.to_sign()).unwrap();
        let mut log = new.pending.finish(signature).unwrap();
        let change = Change::Enroll { device: device(4).with_sealed_name(vec![4; 40]), policy: Policy::UNRESTRICTED };
        let content = EntryContent { sequence: 1, previous: log.head(), claimed_time: 200, change };
        let entry = bound_wire::UnsignedEntry::new(content);
        let signed = |n: u8| Signed { by: Signer::Device(DeviceId::of(&key(n).public())), signature: key(n + 2).sign(entry.signed_bytes()).unwrap() };
        let signatures = vec![signed(1), signed(4)];
        log.append(entry.with_signatures(signatures)).unwrap();
        let start = |role, n: u8, version| {
            let me =
                Me { id: DeviceId::of(&key(n).public()), log: log.clone(), secrets: vec![new.secret.clone()], people: vec![], key: Arc::new(key(n)) };
            let (mut session, steps) = Session::new(role, me, &mut rng(), Duration::ZERO);
            session.connection.be_old(version);
            (session, steps)
        };
        let ((phone, hello), (mac, answer)) = (start(Role::Connecting(0), 1, versions[0]), start(Role::Listening, 4, versions[1]));
        let mut sides = [phone, mac];
        let told = talk(&mut sides, [hello, answer]);
        (sides, told)
    }
    fn talk(sides: &mut [Session; 2], mut waiting: [Vec<Step>; 2]) -> [Vec<Step>; 2] {
        let mut told = [vec![], vec![]];
        while let Some(from) = waiting.iter().position(|steps| !steps.is_empty()) {
            match waiting[from].remove(0) {
                Step::Send(bytes) => {
                    let more = sides[1 - from].received(&bytes, Duration::ZERO);
                    waiting[1 - from].extend(more);
                }
                step => told[from].push(step),
            }
        }
        told
    }

    #[test]
    fn the_list_of_people_goes_both_ways_in_one_piece_or_several() {
        for size in [1, PEOPLE_RUN_BYTES, PEOPLE_RUN_BYTES + 1, 4 * PEOPLE_RUN_BYTES] {
            let (mut sides, _) = connected([3, 3]);
            let list: Vec<u8> = (0..size).map(|n| n as u8).collect();
            let sent = sides.each_mut().map(|side| side.send_people(&list));
            assert_eq!(sent[0].len(), size.div_ceil(PEOPLE_RUN_BYTES));
            assert_eq!(talk(&mut sides, sent), [vec![Step::People(list.clone())], vec![Step::People(list)]]);
        }
    }

    #[test]
    fn devices_say_what_they_did_with_files() {
        let settled = |n: u8, fate| Settled { transfer: TransferId([n; 16]), device: DeviceId([n; 32]), fate };
        let all = vec![settled(2, Fate::Claimed), settled(1, Fate::Declined), settled(3, Fate::Delivered)];
        let (mut sides, _) = connected([3, 3]);
        let sent = sides[0].send_settled(&all);
        assert_eq!(talk(&mut sides, [sent, vec![]])[1], [Step::Settled(all)]);
        let broken = sides[0].send(SETTLED, &[1]);
        assert_eq!(talk(&mut sides, [broken, vec![]])[1], [Step::Close]);
    }

    /// Version 1 closes the connection when it gets a type that it doesn't know.
    #[test]
    fn an_older_version_never_hears_of_people() {
        for versions in [[1, 3], [2, 1], [1, 1]] {
            let (mut sides, told) = connected(versions);
            assert!(told.iter().all(|told| *told == [Step::Synced(Synced::Ready), Step::OtherIsCurrent]), "{told:?}");
            assert!(sides.iter().all(|side| side.is_ready() && !side.shares_people()));
            assert!(sides.iter_mut().all(|side| side.send_people(&[1; 100]).is_empty()));
            // Everything else goes on.
            let asked = sides[0].say_prekeys_left(PrekeysLeft { one_time: 0, fallback: None });
            assert_eq!(talk(&mut sides, [asked, vec![]])[1], [Step::TopUp]);
            let cancelled = sides[1].cancel(TransferId([1; 16]));
            assert_eq!(talk(&mut sides, [vec![], cancelled])[0], [Step::Cancelled(TransferId([1; 16]))]);
            assert!(sides.iter_mut().all(|side| side.send_settled(&[]).is_empty()));
            // Someone who sends it anyway is cut off, as before.
            let run = encode_people_run(&PeopleRun { position: 0, is_last: true, bytes: vec![1] });
            for (kind, body) in [(PEOPLE, run), (SETTLED, encode_settled(&[]))] {
                let (mut sides, _) = connected(versions);
                let sent = sides[0].send(kind, &body);
                assert_eq!(talk(&mut sides, [sent, vec![]])[1], [Step::Close]);
            }
        }
    }

    fn offer(sender: Sender) -> Offer {
        let preamble = Preamble {
            transfer: TransferId([1; 16]),
            recipient: EntryHash([2; 32]),
            sender,
            expires_at: 900,
            payload_bytes: 16,
            manifest_bytes: 5,
            part_bytes: 1024.try_into().unwrap(),
        };
        let key = WrappedKey { device: DeviceId([4; 32]), prekey: PrekeyId([5; 16]), sealed: vec![6; 194] };
        Offer { preamble, keys: vec![key], manifest: vec![7; 5] }
    }

    #[test]
    fn a_file_for_any_device_is_only_offered_to_those_that_know_such_files() {
        let id = DeviceId::of(&key(1).public());
        let (one, any) = (offer(Sender::Device(id)), offer(Sender::ForAny(id)));
        let (mut sides, _) = connected([3, 3]);
        assert!(sides.iter().all(|side| side.knows_any() && side.shares_people()));
        for offer in [&one, &any] {
            let sent = sides[0].offer(offer);
            assert_eq!(talk(&mut sides, [sent, vec![]])[1], [Step::Offered(Box::new(offer.clone()))]);
        }
        let asked = sides[1].accept(any.preamble.transfer, 0);
        assert_eq!(talk(&mut sides, [vec![], asked])[0], [Step::Accepted { transfer: any.preamble.transfer, first: 0 }]);
        let taken = sides[0].taken(any.preamble.transfer);
        assert_eq!(talk(&mut sides, [taken, vec![]])[1], [Step::Taken(any.preamble.transfer)]);
        assert_eq!(sides[1].receiving(), None);

        for versions in [[2, 3], [3, 2], [3, 1], [1, 3], [2, 2]] {
            let (mut sides, _) = connected(versions);
            assert!(sides.iter().all(|side| !side.knows_any()));
            assert!(sides[0].offer(&any).is_empty() && sides[0].taken(any.preamble.transfer).is_empty());
            let sent = sides[0].offer(&one);
            assert_eq!(talk(&mut sides, [sent, vec![]])[1], [Step::Offered(Box::new(one.clone()))], "everything else goes on");
            // Someone who sends it anyway is cut off, as before.
            for (kind, body) in [(OFFER, encode_offer(&any)), (TAKEN, encode_taken(any.preamble.transfer))] {
                let (mut sides, _) = connected(versions);
                let sent = sides[0].send(kind, &body);
                assert_eq!(talk(&mut sides, [sent, vec![]])[1], [Step::Close]);
            }
        }
    }

    #[test]
    fn runs_out_of_order_end_it() {
        let run = |position, is_last| encode_people_run(&PeopleRun { position, is_last, bytes: vec![1; 10] });
        for runs in [vec![run(5, true)], vec![run(0, false), run(0, false)], vec![run(0, false), run(20, true)]] {
            let (mut sides, _) = connected([3, 3]);
            let sent = runs.iter().flat_map(|run| sides[0].send(PEOPLE, run)).collect();
            assert_eq!(talk(&mut sides, [sent, vec![]])[1], [Step::Close]);
        }
    }
}

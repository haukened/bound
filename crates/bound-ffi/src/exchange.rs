//! Sending and receiving files on one connection.
use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

use bound_client::{AtRelay, Direction, Keeper, Offer, OnOffer, Opened, Other, PrekeySecret, Settled, Transfer, TransferStore};
use bound_domain::{CHUNK_BYTES, DeviceId, DropId, EntryHash, IdentityLog, Outcome, Problem, TransferId, TransferState, chunks};
use bound_lan::{Session, Step};
use bound_store::{FileError, PartialFile};

use crate::{
    BoundError, DeviceSigner, NearbyStep, OpenedFileKey, Transfers,
    transfers::{Claim, TakenIn, sealed_key, write_receipt},
};

/// The most offers that one connection keeps.
const MAX_OFFERS: usize = 1000;
/// How long a relay has to say whether another device is getting a file.
const ASK_FIRST: Duration = Duration::from_secs(5);

/// The part of an offer that this device's agreement key opens.
#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct SealedFileKey {
    /// The transfer.
    pub transfer: Vec<u8>,
    /// The device that sends it. Only its prekeys can fit. Empty if it came through a relay from a person,
    /// as the relay doesn't know.
    pub sender: Vec<u8>,
    /// The ID of the prekey that's needed too, for `find_prekey`. Not if it's from a person.
    pub prekey: Vec<u8>,
    /// The HPKE key share, 65 bytes.
    pub encapsulated_key: Vec<u8>,
    /// The HPKE ciphertext. Its `info` is `bound/v1/transfer/device`.
    pub ciphertext: Vec<u8>,
    /// The HPKE associated data.
    pub context: Vec<u8>,
    /// Whether another person sends it. Then the prekey isn't in the keychain: leave
    /// `OpenedFileKey::prekey` empty, and Bound finds it.
    #[uniffi(default = false)]
    pub is_from_person: bool,
}

/// What came of putting a file where it belongs.
#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum PlaceResult {
    /// It's there.
    Done,
    /// The disk is full.
    DiskFull,
    /// The folder can't be used now. The file waits.
    Unavailable,
    /// It's a folder that no honest Bound sends. It's deleted.
    Damaged,
}

/// The person on the other side of a connection, once their device and note were checked.
pub(crate) struct Friend {
    pub id: EntryHash,
    /// Their log.
    pub log: IdentityLog,
    /// The drops that only they were given.
    pub drops: Vec<DropId>,
    /// This device.
    pub keeper: Keeper,
}

/// Tells connections apart, for [`crate::given::Given`] and [`crate::settled`].
static CONNECTIONS: AtomicU64 = AtomicU64::new(crate::settled::RELAY + 1);

/// What a connection knows about files.
pub(crate) struct Exchange {
    /// `None` if the other side is one of the owner's devices.
    pub friend: Option<Friend>,
    number: u64,
    /// The news that this connection has passed on.
    heard: Option<(u64, u64)>,
    /// What this device last said about files that several devices could take.
    said: Vec<Settled>,
    /// Files that the other device accepted while the relay has them for several devices: which chunk is
    /// first, and when it asked.
    asking: BTreeMap<TransferId, (u64, Instant)>,
    transfers: Arc<Transfers>,
    signer: Arc<dyn DeviceSigner>,
    me: DeviceId,
    /// What this device has offered here.
    offered: BTreeSet<TransferId>,
    /// How often the owner had tried again by then.
    retries: u64,
    /// What this device has said here that it won't send.
    cancelled: BTreeSet<TransferId>,
    sending: Option<Outgoing>,
    /// What the other device has offered here, until it's over.
    offers: BTreeMap<TransferId, Offer>,
    /// Offers that the app is opening.
    opening: BTreeSet<TransferId>,
    /// Files that the owner wants, in the order they'll arrive.
    queue: VecDeque<(TransferId, Opened)>,
    arriving: Option<Incoming>,
    /// A file that's here, until the app has put it where it belongs, and its receipt.
    placing: Option<(Claim, Vec<u8>)>,
}

struct Outgoing {
    id: TransferId,
    size: u64,
    next: u64,
}

struct Incoming {
    claim: Claim,
    name: String,
    size: u64,
}

impl Exchange {
    pub fn new(transfers: Arc<Transfers>, signer: Arc<dyn DeviceSigner>, me: DeviceId) -> Self {
        Self {
            friend: None,
            number: CONNECTIONS.fetch_add(1, Ordering::Relaxed),
            heard: None,
            said: Vec::new(),
            asking: BTreeMap::new(),
            transfers,
            signer,
            me,
            offered: BTreeSet::new(),
            retries: 0,
            cancelled: BTreeSet::new(),
            sending: None,
            offers: BTreeMap::new(),
            opening: BTreeSet::new(),
            queue: VecDeque::new(),
            arriving: None,
            placing: None,
        }
    }

    /// Lets another connection have what was arriving. A file that the app is putting in its place
    /// stays claimed until that's done.
    pub fn stop(&mut self) {
        self.sending = None;
        self.arriving = None;
        self.queue.clear();
        self.asking.clear();
        self.transfers.given().lost(self.number, Instant::now());
        self.transfers.forget_claims(self.number);
    }

    /// Tells the other device what happened to files on other connections.
    pub fn pass_on(&mut self, session: &mut Session, now: u64) -> Result<Vec<NearbyStep>, BoundError> {
        if !session.is_ready() {
            return Ok(Vec::new());
        }
        let mut steps = self.go_by_relay(session)?;
        if self.heard != Some(self.transfers.news()) {
            steps.extend(if self.friend.is_some() { self.update(session, now)? } else { self.pass_on_own(session, now)? });
        }
        // A chunk's bytes only follow once these were sent.
        let (more, mut first): (Vec<_>, Vec<_>) = steps.into_iter().partition(|step| *step == NearbyStep::SendMore);
        first.extend(more);
        Ok(first)
    }

    /// The same with another of the owner's devices. A file for any of them can be free again.
    fn pass_on_own(&mut self, session: &mut Session, now: u64) -> Result<Vec<NearbyStep>, BoundError> {
        let mut steps = self.say_settled(session)?;
        let Some(other) = session.other().filter(|_| session.knows_any()) else { return Ok(steps) };
        if self.is_in_conflict(session)? {
            return Ok(steps);
        }
        let all = self.transfers.store.lock().transfers()?;
        for transfer in all.iter().rev().filter(|transfer| transfer.direction == Direction::Sending && transfer.other.is_any()) {
            steps.extend(self.bring(session, transfer, other, now)?);
        }
        Ok(steps)
    }

    /// Tells another of the owner's devices what became of files that several could take.
    fn say_settled(&mut self, session: &mut Session) -> Result<Vec<NearbyStep>, BoundError> {
        self.heard = Some(self.transfers.news());
        let settled = self.transfers.settled(self.me, session.knows_any())?;
        if settled == self.said {
            return Ok(Vec::new());
        }
        let steps = session.send_settled(&settled).into_iter().filter_map(plain).collect();
        self.said = settled;
        Ok(steps)
    }

    /// Gives away files that no other device is getting from the relay, or whose relay doesn't answer in time.
    fn go_by_relay(&mut self, session: &mut Session) -> Result<Vec<NearbyStep>, BoundError> {
        let (Some(other), mut steps) = (session.other(), Vec::new()) else { return Ok(Vec::new()) };
        for (id, (first, since)) in self.asking.clone() {
            let answer = self.transfers.visits().is_claimed(id);
            if answer.is_none() && since.elapsed() < ASK_FIRST {
                continue;
            }
            self.asking.remove(&id);
            self.transfers.visits().forget_asked(id);
            if answer == Some(true) {
                self.transfers.given().hold(id, Instant::now());
                self.offered.remove(&id);
                steps.extend(session.taken(id).into_iter().filter_map(plain));
            } else if let Some(known) = self.known(Direction::Sending, id, other)?.filter(|known| known.state == TransferState::Waiting) {
                steps.extend(self.give(session, &known, first, other));
            }
        }
        Ok(steps)
    }

    /// Starts sending a file that the other device accepted, unless another one has it.
    fn give(&mut self, session: &mut Session, known: &Transfer, first: u64, other: DeviceId) -> Vec<NearbyStep> {
        let id = known.id;
        if known.other.has_several() && !self.transfers.given().give(id, other, self.number, Instant::now()) {
            self.offered.remove(&id);
            return session.taken(id).into_iter().filter_map(plain).collect();
        }
        self.sending = Some(Outgoing { id, size: known.size, next: first });
        vec![NearbyStep::Started { transfer: id.0.into() }, NearbyStep::SendMore]
    }

    /// Says and asks for whatever is new since last time.
    pub fn update(&mut self, session: &mut Session, now: u64) -> Result<Vec<NearbyStep>, BoundError> {
        let Some(other) = session.other().filter(|_| session.is_ready()) else { return Ok(Vec::new()) };
        if self.is_in_conflict(session)? {
            return Ok(Vec::new());
        }
        if self.friend.is_some() {
            self.heard = Some(self.transfers.news());
        }
        // What failed on another connection was offered here too.
        let retries = self.transfers.retries.load(Ordering::Relaxed);
        if core::mem::replace(&mut self.retries, retries) != retries {
            self.offered.clear();
        }
        let mut steps = if self.friend.is_none() { self.say_settled(session)? } else { Vec::new() };
        let mut all = self.transfers.store.lock().transfers()?;
        all.retain(|transfer| self.is_with(transfer, other) && (session.knows_any() || !transfer.other.is_any()));
        // Oldest first.
        for transfer in all.iter().rev() {
            let id = transfer.id;
            if transfer.direction == Direction::Sending {
                steps.extend(self.bring(session, transfer, other, now)?);
                continue;
            }
            let is_late = bound_client::has_expired(transfer.expires_at, now);
            match transfer.state {
                TransferState::Accepted if !is_late && !transfer.is_taken => steps.extend(self.open(id, other)),
                TransferState::Declined if self.offers.remove(&id).is_some() => {
                    let is_halfway = self.drop_incoming(id);
                    steps.extend(self.repeat_receipt(session, transfer, is_halfway)?);
                }
                _ => {}
            }
        }
        steps.extend(self.start_next(session, now));
        Ok(steps)
    }

    /// Offers a file that this device sends, or says that it was cancelled or went to another device.
    fn bring(&mut self, session: &mut Session, transfer: &Transfer, other: DeviceId, now: u64) -> Result<Vec<NearbyStep>, BoundError> {
        let id = transfer.id;
        if bound_client::has_expired(transfer.expires_at, now) {
            return Ok(Vec::new());
        }
        let mut steps = Vec::new();
        if transfer.other.has_several() {
            steps = self.tell_about_others(session, transfer, other)?;
            if transfer.state == TransferState::Waiting && self.transfers.given().is_with_another(id, other, Instant::now()) {
                return Ok(steps);
            }
        }
        match transfer.state {
            TransferState::Waiting if !self.offered.contains(&id) => {
                // A device that was added later has no key to this file.
                let is_for_it = |offer: &Offer| bound_client::wrapped_for(offer, other).is_some();
                if let Some(offer) = self.transfers.offer(transfer)?.filter(is_for_it) {
                    self.offered.insert(id);
                    steps.extend(session.offer(&offer).into_iter().filter_map(plain));
                }
            }
            TransferState::Cancelled if self.cancelled.insert(id) => {
                self.sending = self.sending.take().filter(|sending| sending.id != id);
                steps.extend(session.cancel(id).into_iter().filter_map(plain));
            }
            _ => {}
        }
        Ok(steps)
    }

    /// Tells one of several devices what another one did with a file that this device sends.
    fn tell_about_others(&mut self, session: &mut Session, transfer: &Transfer, other: DeviceId) -> Result<Vec<NearbyStep>, BoundError> {
        let id = transfer.id;
        let steps = match transfer.state {
            // If it becomes free, it's offered again.
            TransferState::Waiting if self.transfers.given().is_with_another(id, other, Instant::now()) => {
                if self.offered.remove(&id) {
                    session.taken(id)
                } else {
                    Vec::new()
                }
            }
            TransferState::Delivered | TransferState::Declined => {
                let receipt = self.transfers.store.lock().receipt(Direction::Sending, id)?;
                let is_by_another = receipt.and_then(|receipt| bound_client::receipt_device(&receipt)).is_some_and(|device| device != other);
                match transfer.state {
                    _ if !is_by_another || !self.cancelled.insert(id) => Vec::new(),
                    TransferState::Delivered => session.taken(id),
                    // The file is gone here. A device that has saved it says so, and then it was delivered.
                    _ => session.cancel(id),
                }
            }
            _ => Vec::new(),
        };
        Ok(steps.into_iter().filter_map(plain).collect())
    }

    /// Something about a file arrived.
    pub fn handle(&mut self, session: &mut Session, step: Step, now: u64) -> Result<Vec<NearbyStep>, BoundError> {
        let Some(other) = session.other() else { return Ok(Vec::new()) };
        match step {
            // Which devices belong to the owner is in doubt.
            Step::Offered(_) | Step::Accepted { .. } if self.is_in_conflict(session)? => Ok(Vec::new()),
            Step::Offered(offer) => self.offered(session, other, *offer, now),
            Step::Accepted { transfer, first } => {
                let known = self.known(Direction::Sending, transfer, other)?;
                let Some(known) = known.filter(|known| known.state == TransferState::Waiting) else { return Ok(Vec::new()) };
                // Another device may be getting it from the relay.
                if known.other.has_several() && known.at_relay == AtRelay::Everything && !self.transfers.given().is_given(transfer, Instant::now()) {
                    self.asking.insert(transfer, (first, Instant::now()));
                    self.transfers.visits().ask_first(transfer);
                    let ask = |friend: &Friend| NearbyStep::AskTheirRelay { person: friend.id.0.into() };
                    return Ok(vec![self.friend.as_ref().map_or(NearbyStep::AskOwnRelay, ask)]);
                }
                Ok(self.give(session, &known, first, other))
            }
            Step::Settled(all) if self.friend.is_none() => {
                let has_changed = self.transfers.hear_settled(self.number, self.me, &all)?;
                Ok(if has_changed { vec![NearbyStep::TransfersChanged] } else { Vec::new() })
            }
            Step::Chunk { transfer, sealed } => self.chunk(session, transfer, &sealed, now),
            Step::Taken(transfer) => {
                let Some(known) = self.known(Direction::Receiving, transfer, other)? else { return Ok(Vec::new()) };
                if known.state == TransferState::Delivered {
                    return self.repeat_receipt(session, &known, false);
                }
                self.offers.remove(&transfer);
                self.drop_incoming(transfer);
                self.transfers.store.lock().note_taken(transfer, true)?;
                // While this one asked for it, it may have heard already that the other one is done.
                let is_settled = self.transfers.store.lock().settled()?.iter().any(|settled| settled.transfer == transfer);
                if is_settled && known.state.needs_file() {
                    self.end_once(&known, TransferState::Cancelled, None)?;
                }
                Ok([vec![NearbyStep::TransfersChanged], self.start_next(session, now)].concat())
            }
            Step::Receipt { transfer, signed } => self.receipt(session, other, transfer, &signed),
            Step::Cancelled(transfer) => {
                self.offers.remove(&transfer);
                self.drop_incoming(transfer);
                let Some(known) = self.known(Direction::Receiving, transfer, other)? else { return Ok(Vec::new()) };
                if known.state == TransferState::Delivered {
                    return self.repeat_receipt(session, &known, false);
                }
                if !known.state.can_become(TransferState::Cancelled) {
                    return Ok(Vec::new());
                }
                let changed = self.end_once(&known, TransferState::Cancelled, None)?;
                Ok([changed, self.start_next(session, now)].concat())
            }
            _ => Ok(Vec::new()),
        }
    }

    /// The next chunk of what's being sent. Empty if there's nothing to send.
    pub fn send_more(&mut self, session: &mut Session, now: Duration) -> Vec<NearbyStep> {
        let Some(sending) = self.sending.as_mut().filter(|_| session.is_ready()) else { return Vec::new() };
        if sending.next >= chunks(sending.size) {
            self.sending = None;
            return Vec::new();
        }
        let sealed = match bound_store::read_sealed_chunk(&self.transfers.file(Direction::Sending, sending.id), sending.next) {
            Ok(sealed) => sealed,
            Err(error) => {
                let id = sending.id;
                self.sending = None;
                // Otherwise it may work on the next connection.
                if error == FileError::Damaged {
                    let failed = TransferState::Failed(Problem::Damaged);
                    let _ = self.transfers.store.lock().move_transfer(Direction::Sending, id, TransferState::Waiting, failed, None);
                }
                return [vec![NearbyStep::TransfersChanged], session.close().into_iter().filter_map(plain).collect()].concat();
            }
        };
        let steps = session.chunk(sending.next, &sealed, now);
        sending.next += 1;
        let done = (sending.next * CHUNK_BYTES).min(sending.size);
        let progress = NearbyStep::Progress { transfer: sending.id.0.into(), is_sending: true, bytes: done };
        steps.into_iter().filter_map(plain).chain([progress, NearbyStep::SendMore]).collect()
    }

    /// The app opened an offer, or found that its prekey is gone.
    pub fn opened(
        &mut self,
        session: &mut Session,
        id: TransferId,
        found: Option<OpenedFileKey>,
        save_automatically: bool,
        now: u64,
    ) -> Result<Vec<NearbyStep>, BoundError> {
        let (Some(other), true) = (session.other(), self.opening.remove(&id)) else { return Ok(Vec::new()) };
        let Some(offer) = self.offers.get(&id) else { return Ok(Vec::new()) };
        let taken = if let Some(friend) = &self.friend {
            // The owner is always asked.
            let from = Other::Person { person: friend.id, device: Some(other) };
            let open = || found.and_then(|found| self.open_from(friend, other, offer, &found.inner));
            self.transfers.take_in(offer, from, open, TransferState::Waiting, now)?
        } else {
            let prekey = |found: &OpenedFileKey| found.prekey.as_slice().try_into().map(PrekeySecret).map_err(|_| BoundError::Invalid);
            let prekey = found.as_ref().map(prekey).transpose()?;
            let open = || Opened::new(session.log(), offer, &found?.inner, &prekey?).ok();
            // Where the owner chooses the device, each of them asks.
            let (from, wanted) = match offer.preamble.sender.is_for_any() {
                true => (Other::Any { device: Some(other) }, TransferState::Waiting),
                false if save_automatically => (Other::Device(other), TransferState::Accepted),
                false => (Other::Device(other), TransferState::Waiting),
            };
            self.transfers.take_in(offer, from, open, wanted, now)?
        };
        let (state, is_new, opened) = match taken {
            TakenIn::Kept { state, is_new, opened } => (state, is_new, opened),
            TakenIn::CannotOpen(known) => return self.fail(session, id, known, Problem::CannotOpen, now),
            TakenIn::Over(answered) => {
                self.offers.remove(&id);
                return answered.map_or(Ok(Vec::new()), |known| self.repeat_receipt(session, &known, false));
            }
        };
        let mut steps = Vec::new();
        if is_new {
            steps.push(NearbyStep::TransfersChanged);
        }
        if state == TransferState::Accepted {
            self.queue.push_back((id, opened));
            steps.extend(self.start_next(session, now));
        }
        Ok(steps)
    }

    /// Opens a person's offer with the prekey that this device made for them. The file must be from the
    /// device that's connected, whatever it says.
    fn open_from(&self, friend: &Friend, device: DeviceId, offer: &Offer, inner: &[u8]) -> Option<Opened> {
        let (opened, by) = self.transfers.open_from(&friend.keeper, (friend.id, &friend.log, &friend.drops), offer, inner).ok()?;
        (by == device).then_some(opened)
    }

    /// The app put a file where it belongs, or couldn't.
    pub fn placed(&mut self, session: &mut Session, result: PlaceResult, now: u64) -> Result<Vec<NearbyStep>, BoundError> {
        // Nobody else may have the file until this is written down.
        let Some((claim, receipt)) = self.placing.take() else { return Ok(Vec::new()) };
        let id = claim.id();
        let known = self.transfers.store.lock().transfer(Direction::Receiving, id)?;
        match result {
            PlaceResult::Done => {}
            PlaceResult::Unavailable => return Ok(self.start_next(session, now)),
            PlaceResult::DiskFull | PlaceResult::Damaged => {
                PartialFile::delete(&self.transfers.file(Direction::Receiving, id));
                let problem = if result == PlaceResult::DiskFull { Problem::NoSpace } else { Problem::Damaged };
                return self.fail(session, id, known, problem, now);
            }
        }
        let transfer = known.ok_or(BoundError::Changed)?;
        self.offers.remove(&id);
        self.transfers.end(&transfer, TransferState::Delivered, Some(&receipt))?;
        let sent = session.receipt(id, &receipt, false).into_iter().filter_map(plain).collect();
        Ok([sent, vec![NearbyStep::TransfersChanged], self.start_next(session, now)].concat())
    }

    /// Decides about an offer. It can come again and again, on every connection.
    fn offered(&mut self, session: &mut Session, other: DeviceId, offer: Offer, now: u64) -> Result<Vec<NearbyStep>, BoundError> {
        let id = offer.preamble.transfer;
        let known = self.transfers.store.lock().transfer(Direction::Receiving, id)?;
        if let Some(known) = &known
            && (!self.is_with(known, other) || !self.transfers.is_same(known, &offer)?)
        {
            return Ok(Vec::new());
        }
        let mut steps = Vec::new();
        if let Some(known) = &known
            && known.at_relay == AtRelay::Over
            && !known.state.is_over()
        {
            // It's no longer at the relay, but it can still come this way.
            self.transfers.store.lock().note_at_relay(Direction::Receiving, id, AtRelay::Nothing)?;
            steps.push(NearbyStep::TransfersChanged);
        }
        if known.as_ref().is_some_and(|known| known.is_taken) {
            // The other device didn't finish.
            self.transfers.store.lock().note_taken(id, false)?;
            steps.push(NearbyStep::TransfersChanged);
        }
        let state = known.as_ref().map(|known| known.state);
        let answer = match &self.friend {
            Some(friend) => bound_client::on_person_offer(session.log(), self.me, (&friend.log, Some(other)), &friend.drops, &offer, state, now),
            None => bound_client::on_offer(session.log(), self.me, other, &offer, state, now),
        };
        if let Some(friend) = &self.friend
            && state.is_none()
            && self.transfers.is_full(friend.id)?
        {
            return Ok(Vec::new());
        }
        match (answer, known) {
            (OnOffer::Ignore, _) => Ok(Vec::new()),
            // Replacing one that's being opened would mix them up.
            (OnOffer::Open | OnOffer::Accept | OnOffer::KeepAsking, _) if self.offers.len() >= MAX_OFFERS || self.opening.contains(&id) => {
                Ok(Vec::new())
            }
            (OnOffer::Repeat, Some(known)) => self.repeat_receipt(session, &known, false),
            (OnOffer::Open | OnOffer::Accept, _) => {
                self.offers.insert(id, offer);
                steps.extend(self.open(id, other));
                Ok(steps)
            }
            _ => {
                self.offers.insert(id, offer);
                Ok(steps)
            }
        }
    }

    /// Asks the app to open an offer, unless that's done or going on.
    fn open(&mut self, id: TransferId, other: DeviceId) -> Option<NearbyStep> {
        let is_under_way = self.transfers.is_claimed(id) || self.queue.iter().any(|(queued, _)| *queued == id);
        let offer = self.offers.get(&id).filter(|_| !is_under_way)?;
        let key = sealed_key(offer, self.me, self.friend.is_some().then_some(other))?;
        self.opening.insert(id).then_some(NearbyStep::OpenFileKey { key })
    }

    /// Asks for the next file, if none is arriving.
    fn start_next(&mut self, session: &mut Session, now: u64) -> Vec<NearbyStep> {
        if self.arriving.is_some() || self.placing.is_some() || !session.is_ready() {
            return Vec::new();
        }
        while let Some((id, opened)) = self.queue.pop_front() {
            let (name, size) = (bound_client::safe_file_name(&opened.manifest.name), opened.manifest.size);
            // Another connection may have it, or may have finished it. Only look after claiming it.
            let Some(mut claim) = self.transfers.claim(id) else { continue };
            let known = self.transfers.store.lock().transfer(Direction::Receiving, id);
            if !known.is_ok_and(|known| known.is_some_and(|known| known.state == TransferState::Accepted)) {
                continue;
            }
            // If the folder can't be used, the file waits until the next connection.
            let Ok(file) = claim.open(opened) else { continue };
            let (first, is_complete) = (file.next_chunk(), file.is_complete());
            self.arriving = Some(Incoming { claim, name, size });
            if is_complete {
                // It was complete before, but couldn't be put where it belongs.
                return self.complete(session, now).unwrap_or_default();
            }
            let asked = session.accept(id, first).into_iter().filter_map(plain);
            return core::iter::once(NearbyStep::Started { transfer: id.0.into() }).chain(asked).collect();
        }
        Vec::new()
    }

    /// Whether another version of the log is waiting for the owner's decision.
    fn is_in_conflict(&self, session: &Session) -> Result<bool, BoundError> {
        Ok(bound_client::load_conflicting(&*self.transfers.store.lock(), session.log())?.is_some())
    }

    fn chunk(&mut self, session: &mut Session, id: TransferId, sealed: &[u8], now: u64) -> Result<Vec<NearbyStep>, BoundError> {
        let Some(arriving) = self.arriving.as_mut().filter(|arriving| arriving.claim.id() == id) else { return Ok(Vec::new()) };
        let Some(file) = arriving.claim.file() else { return Ok(Vec::new()) };
        match file.append(sealed) {
            Ok(()) => {}
            Err(FileError::Unavailable) => {
                // Some of the chunk may be there, so the file is checked again before it goes on.
                arriving.claim.take();
                self.arriving = None;
                return Ok(session.close().into_iter().filter_map(plain).collect());
            }
            Err(error) => {
                let is_full = error == FileError::NoSpace;
                arriving.claim.take();
                self.arriving = None;
                PartialFile::delete(&self.transfers.file(Direction::Receiving, id));
                let known = self.transfers.store.lock().transfer(Direction::Receiving, id)?;
                return self.fail(session, id, known, if is_full { Problem::NoSpace } else { Problem::Damaged }, now);
            }
        }
        let bytes = (file.next_chunk() * CHUNK_BYTES).min(arriving.size);
        let is_complete = file.is_complete();
        let mut steps = vec![NearbyStep::Progress { transfer: id.0.into(), is_sending: false, bytes }];
        if is_complete {
            steps.extend(self.complete(session, now)?);
        }
        Ok(steps)
    }

    /// Every chunk is here.
    fn complete(&mut self, session: &mut Session, now: u64) -> Result<Vec<NearbyStep>, BoundError> {
        let Some(Incoming { mut claim, name, .. }) = self.arriving.take() else { return Ok(Vec::new()) };
        let (id, Some(file)) = (claim.id(), claim.take()) else { return Ok(Vec::new()) };
        let known = self.transfers.store.lock().transfer(Direction::Receiving, id)?;
        match file.finish() {
            Ok(()) => {}
            Err(FileError::Unavailable) => return Ok(Vec::new()),
            Err(error) => {
                let problem = if error == FileError::NoSpace { Problem::NoSpace } else { Problem::Damaged };
                return self.fail(session, id, known, problem, now);
            }
        }
        let Some(offer) = self.offers.get(&id) else { return Ok(Vec::new()) };
        // Signed first. If it can't be signed now, saving the file would only save it twice.
        let receipt = write_receipt(offer, self.me, Outcome::Delivered, now, &*self.signer).ok_or(BoundError::Unavailable)?;
        self.placing = Some((claim, receipt));
        let path = self.transfers.file(Direction::Receiving, id).to_string_lossy().into_owned();
        Ok(vec![NearbyStep::PlaceFile { transfer: id.0.into(), path, name }])
    }

    /// Tells the sender that this device can't save a file.
    fn fail(
        &mut self,
        session: &mut Session,
        id: TransferId,
        known: Option<Transfer>,
        problem: Problem,
        now: u64,
    ) -> Result<Vec<NearbyStep>, BoundError> {
        let is_halfway = session.receiving() == Some(id);
        let mut steps = Vec::new();
        if let Some(known) = known.filter(|known| known.state.can_become(TransferState::Failed(problem))) {
            self.transfers.end(&known, TransferState::Failed(problem), None)?;
            steps.push(NearbyStep::TransfersChanged);
        }
        // If it's tried again, it's offered again.
        let Some(offer) = self.offers.remove(&id) else { return Ok(steps) };
        let receipt = write_receipt(&offer, self.me, Outcome::Failed(problem), now, &*self.signer).ok_or(BoundError::Unavailable)?;
        steps.extend(session.receipt(id, &receipt, is_halfway).into_iter().filter_map(plain));
        steps.extend(self.start_next(session, now));
        Ok(steps)
    }

    /// A receipt counts only with the right signature. Any other is ignored.
    fn receipt(&mut self, session: &mut Session, other: DeviceId, id: TransferId, signed: &[u8]) -> Result<Vec<NearbyStep>, BoundError> {
        let Some(known) = self.known(Direction::Sending, id, other)? else { return Ok(Vec::new()) };
        let Some(offer) = self.transfers.offer(&known)? else { return Ok(Vec::new()) };
        let log = self.friend.as_ref().map_or(session.log(), |friend| &friend.log);
        let Ok(receipt) = bound_client::read_receipt(log, &offer, signed) else { return Ok(Vec::new()) };
        let state = TransferState::from(receipt.outcome);
        // Whatever goes wrong on one of several devices doesn't matter while another has the file.
        let is_with_another = || known.other.has_several() && self.transfers.given().is_with_another(id, receipt.device, Instant::now());
        if state != TransferState::Delivered && is_with_another() {
            self.offered.remove(&id);
            return Ok(Vec::new());
        }
        if self.sending.as_ref().is_some_and(|sending| sending.id == id) {
            self.sending = None;
        }
        // The owner's others can still save what this device couldn't. It's offered here again next time.
        let is_its_own = matches!(receipt.outcome, Outcome::Failed(Problem::CannotOpen | Problem::NoSpace));
        if known.other.is_any() && is_its_own && offer.keys.len() > 1 {
            self.transfers.given().release(id);
            return Ok(Vec::new());
        }
        // If it's tried again, it has to be offered again.
        self.offered.remove(&id);
        if !known.state.can_become(state) {
            return Ok(Vec::new());
        }
        self.end_once(&known, state, Some(signed))
    }

    /// Two devices are often connected twice, and say the same on both connections at the same moment.
    /// Only one of those can end the transfer. For the other there's nothing left to do.
    fn end_once(&self, known: &Transfer, state: TransferState, receipt: Option<&[u8]>) -> Result<Vec<NearbyStep>, BoundError> {
        match self.transfers.end(known, state, receipt) {
            Ok(()) => Ok(vec![NearbyStep::TransfersChanged]),
            Err(BoundError::Changed) => Ok(Vec::new()),
            Err(error) => Err(error),
        }
    }

    fn repeat_receipt(&self, session: &mut Session, known: &Transfer, is_halfway: bool) -> Result<Vec<NearbyStep>, BoundError> {
        let receipt = self.transfers.store.lock().receipt(known.direction, known.id)?;
        let Some(receipt) = receipt else { return Ok(Vec::new()) };
        Ok(session.receipt(known.id, &receipt, is_halfway).into_iter().filter_map(plain).collect())
    }

    /// Stops receiving a file. Returns whether some of it was on the way.
    fn drop_incoming(&mut self, id: TransferId) -> bool {
        self.queue.retain(|(queued, _)| *queued != id);
        self.placing = self.placing.take().filter(|(claim, _)| claim.id() != id);
        self.arriving.take_if(|arriving| arriving.claim.id() == id).is_some()
    }

    fn known(&self, direction: Direction, id: TransferId, other: DeviceId) -> Result<Option<Transfer>, BoundError> {
        Ok(self.transfers.store.lock().transfer(direction, id)?.filter(|known| self.is_with(known, other)))
    }

    /// Whether a transfer is with this device. What several can take is with any of them, but only comes from
    /// the one that sends it.
    fn is_with(&self, transfer: &Transfer, device: DeviceId) -> bool {
        let sender = (transfer.direction == Direction::Receiving).then_some(device);
        match &self.friend {
            None => [Other::Device(device), Other::Any { device: sender }].contains(&transfer.other),
            Some(friend) => transfer.other == Other::Person { person: friend.id, device: sender },
        }
    }
}

impl Drop for Exchange {
    fn drop(&mut self) {
        self.transfers.given().lost(self.number, Instant::now());
        self.transfers.forget_claims(self.number);
    }
}

/// Sending and closing are all that these calls ask for.
fn plain(step: Step) -> Option<NearbyStep> {
    match step {
        Step::Send(bytes) => Some(NearbyStep::Send { bytes }),
        Step::Close => Some(NearbyStep::Close),
        _ => None,
    }
}

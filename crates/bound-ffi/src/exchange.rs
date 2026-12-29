//! Sending and receiving files on one connection.
use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    sync::Arc,
    time::Duration,
};

use bound_client::{AtRelay, Direction, OnOffer, Offer, Opened, PrekeySecret, Transfer, TransferStore, encode_offer};
use bound_domain::{CHUNK_BYTES, DeviceId, Outcome, Problem, TransferId, TransferState, chunks};
use bound_lan::{Session, Step};
use bound_store::{FileError, PartialFile};

use crate::{
    BoundError, DeviceSigner, NearbyStep, Transfers,
    transfers::{Claim, write_receipt},
};

/// The most offers that one connection keeps.
const MAX_OFFERS: usize = 1000;

/// The part of an offer that this device's agreement key opens.
#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct SealedFileKey {
    /// The transfer.
    pub transfer: Vec<u8>,
    /// The device that sends it. Only its prekeys can fit.
    pub sender: Vec<u8>,
    /// The ID of the prekey that's needed too, for `find_prekey`.
    pub prekey: Vec<u8>,
    /// The HPKE key share, 65 bytes.
    pub encapsulated_key: Vec<u8>,
    /// The HPKE ciphertext. Its `info` is `bound/v1/transfer/device`.
    pub ciphertext: Vec<u8>,
    /// The HPKE associated data.
    pub context: Vec<u8>,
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
}

/// What a connection knows about files.
pub(crate) struct Exchange {
    transfers: Arc<Transfers>,
    signer: Arc<dyn DeviceSigner>,
    me: DeviceId,
    /// What this device has offered here.
    offered: BTreeSet<TransferId>,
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
            transfers,
            signer,
            me,
            offered: BTreeSet::new(),
            cancelled: BTreeSet::new(),
            sending: None,
            offers: BTreeMap::new(),
            opening: BTreeSet::new(),
            queue: VecDeque::new(),
            arriving: None,
            placing: None,
        }
    }

    /// Says and asks for whatever is new since last time.
    pub fn update(&mut self, session: &mut Session, now: u64) -> Result<Vec<NearbyStep>, BoundError> {
        let Some(other) = session.other().filter(|_| session.is_ready()) else { return Ok(Vec::new()) };
        if self.is_in_conflict(session)? {
            return Ok(Vec::new());
        }
        let all = self.transfers.store.lock().transfers()?;
        let mut steps = Vec::new();
        // Oldest first.
        for transfer in all.iter().rev().filter(|transfer| transfer.other == other) {
            let id = transfer.id;
            let is_late = bound_client::has_expired(transfer.expires_at, now);
            match (transfer.direction, transfer.state) {
                (Direction::Sending, TransferState::Waiting) if !is_late && !self.offered.contains(&id) => {
                    if let Some(offer) = self.transfers.offer(transfer)? {
                        self.offered.insert(id);
                        steps.extend(session.offer(&offer).into_iter().filter_map(plain));
                    }
                }
                (Direction::Sending, TransferState::Cancelled) if !is_late && self.cancelled.insert(id) => {
                    self.sending = self.sending.take().filter(|sending| sending.id != id);
                    steps.extend(session.cancel(id).into_iter().filter_map(plain));
                }
                (Direction::Receiving, TransferState::Accepted) if !is_late => steps.extend(self.open(id)),
                (Direction::Receiving, TransferState::Declined) if self.offers.remove(&id).is_some() => {
                    let is_halfway = self.drop_incoming(id);
                    steps.extend(self.repeat_receipt(session, transfer, is_halfway)?);
                }
                _ => {}
            }
        }
        steps.extend(self.start_next(session, now));
        Ok(steps)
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
                self.sending = Some(Outgoing { id: transfer, size: known.size, next: first });
                Ok(vec![NearbyStep::SendMore])
            }
            Step::Chunk { transfer, sealed } => self.chunk(session, transfer, &sealed, now),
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
                self.transfers.end(&known, TransferState::Cancelled, None)?;
                Ok([vec![NearbyStep::TransfersChanged], self.start_next(session, now)].concat())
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
        found: Option<(&[u8], PrekeySecret)>,
        save_automatically: bool,
        now: u64,
    ) -> Result<Vec<NearbyStep>, BoundError> {
        let (Some(other), true) = (session.other(), self.opening.remove(&id)) else { return Ok(Vec::new()) };
        let Some(offer) = self.offers.get(&id) else { return Ok(Vec::new()) };
        // Opening it took a while, and the same file can have come over another connection.
        let known = self.transfers.store.lock().transfer(Direction::Receiving, id)?;
        if let Some(known) = &known {
            let is_same = self.transfers.is_same(known, offer)?;
            let is_over = known.state.is_over() && !matches!(known.state, TransferState::Failed(_));
            if !is_same || is_over {
                self.offers.remove(&id);
                let is_answered = is_same && matches!(known.state, TransferState::Delivered | TransferState::Declined);
                return if is_answered { self.repeat_receipt(session, known, false) } else { Ok(Vec::new()) };
            }
        }
        let opened = found.and_then(|(inner, prekey)| Opened::new(session.log(), offer, inner, &prekey).ok());
        let Some(opened) = opened else { return self.fail(session, id, known, Problem::CannotOpen, now) };
        let wanted = if save_automatically { TransferState::Accepted } else { TransferState::Waiting };
        let mut steps = Vec::new();
        let state = match known {
            None => {
                let transfer = Transfer {
                    id,
                    direction: Direction::Receiving,
                    other,
                    name: opened.manifest.name.clone(),
                    media_type: opened.manifest.media_type.clone(),
                    size: opened.manifest.size,
                    created_at: now,
                    expires_at: offer.preamble.expires_at,
                    state: wanted,
                    at_relay: AtRelay::Nothing,
                };
                self.transfers.store.lock().add_transfer(&transfer, &encode_offer(offer))?;
                self.transfers.keep_thumbnail(&transfer, opened.manifest.thumbnail.as_deref());
                steps.push(NearbyStep::TransfersChanged);
                wanted
            }
            Some(known) if matches!(known.state, TransferState::Failed(_)) => {
                self.transfers.store.lock().move_transfer(Direction::Receiving, id, known.state, wanted, None)?;
                steps.push(NearbyStep::TransfersChanged);
                wanted
            }
            Some(known) => known.state,
        };
        if state == TransferState::Accepted {
            self.queue.push_back((id, opened));
            steps.extend(self.start_next(session, now));
        }
        Ok(steps)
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
            PlaceResult::DiskFull => {
                PartialFile::delete(&self.transfers.file(Direction::Receiving, id));
                return self.fail(session, id, known, Problem::NoSpace, now);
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
            && (known.other != other || !self.transfers.is_same(known, &offer)?)
        {
            return Ok(Vec::new());
        }
        let answer = bound_client::on_offer(session.log(), self.me, other, &offer, known.as_ref().map(|known| known.state), now);
        match (answer, known) {
            (OnOffer::Ignore, _) => Ok(Vec::new()),
            // Replacing one that's being opened would mix them up.
            (OnOffer::Open | OnOffer::Accept | OnOffer::KeepAsking, _) if self.offers.len() >= MAX_OFFERS || self.opening.contains(&id) => {
                Ok(Vec::new())
            }
            (OnOffer::Repeat, Some(known)) => self.repeat_receipt(session, &known, false),
            (OnOffer::Open | OnOffer::Accept, _) => {
                self.offers.insert(id, offer);
                Ok(self.open(id).into_iter().collect())
            }
            _ => {
                self.offers.insert(id, offer);
                Ok(Vec::new())
            }
        }
    }

    /// Asks the app to open an offer, unless that's done or going on.
    fn open(&mut self, id: TransferId) -> Option<NearbyStep> {
        let is_under_way = self.transfers.is_claimed(id) || self.queue.iter().any(|(queued, _)| *queued == id);
        let offer = self.offers.get(&id).filter(|_| !is_under_way)?;
        let (prekey, sealed) = bound_client::wrapped_for(offer, self.me)?;
        let (encapsulated_key, ciphertext) = sealed.split_at_checked(65)?;
        let key = SealedFileKey {
            transfer: id.0.into(),
            sender: offer.preamble.sender.0.into(),
            prekey: prekey.0.into(),
            encapsulated_key: encapsulated_key.into(),
            ciphertext: ciphertext.into(),
            context: bound_client::wrapping_context(offer),
        };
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
            return session.accept(id, first).into_iter().filter_map(plain).collect();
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
        let Ok(receipt) = bound_client::read_receipt(session.log(), &offer, signed) else { return Ok(Vec::new()) };
        let state = TransferState::from(receipt.outcome);
        if self.sending.as_ref().is_some_and(|sending| sending.id == id) {
            self.sending = None;
        }
        // If it's tried again, it has to be offered again.
        self.offered.remove(&id);
        if !known.state.can_become(state) {
            return Ok(Vec::new());
        }
        self.transfers.end(&known, state, Some(signed))?;
        Ok(vec![NearbyStep::TransfersChanged])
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
        Ok(self.transfers.store.lock().transfer(direction, id)?.filter(|known| known.other == other))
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

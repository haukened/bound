//! What a connection to the relay does for files that this device sends.
use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    sync::{Arc, PoisonError},
    time::Instant,
};

use bound_client::{
    AtRelay, Direction, FEW_PREKEYS, Inbox, NewPrekeys, Offer, Other, PartToUpload, PrekeyBatch, PrekeyStore, RelayStatus, Transfer, TransferStore,
    decode_batches, decode_relay_status, decode_signed_prekeys, encode_signed_prekeys, may_use_relay, prekeys_path, transfer_path,
};
use bound_domain::{DeviceId, DropAt, IdentityLog, PART_BYTES, Problem, TransferId, TransferState};
use bound_store::{measure_part, part_of};

use crate::{
    NewPrekeySecrets, RelayProblem, RelayRefusal, RelayStep, RelayUpload, Transfers,
    nearby::unix_now,
    relay::{Purpose, Running, problem},
    relay_people::{Folk, Visit},
    rng,
    transfers::sign,
};

/// How long a file has to go directly to a device nearby before it goes to the relay as well. The
/// owner may close the app before the other device's owner has answered.
const HEAD_START_SECONDS: u64 = 120;
/// How long a claim lasts at the relay.
const END_AGAIN_SECONDS: u64 = 10 * 60;
/// How long to wait before making more prekeys for the same device.
const TOP_UP_SECONDS: u64 = 10 * 60;
/// How often a connection tries a file that the relay keeps refusing without a good reason.
const MAX_TRIES: u32 = 3;

pub(crate) enum FilePurpose {
    Upload(TransferId, u64),
    Status(TransferId),
    Cancel(TransferId),
    PublishPrekeys,
    FetchPrekeys(DeviceId),
}

/// What a connection knows about files.
pub(crate) struct Files {
    pub transfers: Arc<Transfers>,
    /// Devices and people that files can go to directly. Nothing is uploaded before the app has said so.
    pub nearby: Option<BTreeSet<[u8; 32]>>,
    /// Files whose parts the system uploads by itself, even while the app is closed. `None` if this
    /// device has no such system, and the connection uploads them.
    pub by_system: Option<BTreeSet<TransferId>>,
    /// The part that's on its way, one at a time.
    uploading: Option<(u32, TransferId, u64)>,
    /// The parts that the relay lacks.
    missing: BTreeMap<TransferId, VecDeque<u64>>,
    /// What the relay was asked about since it last said that something ended.
    asked_about: BTreeSet<TransferId>,
    /// Transfers that the relay needn't keep, and when it was told so.
    ended: BTreeMap<TransferId, u64>,
    tries: BTreeMap<TransferId, u32>,
    /// What isn't tried any more until something has ended.
    given_up: BTreeSet<TransferId>,
    /// How many of this device's transfers were over at the relay.
    over: Option<u64>,
    /// Prekeys to publish once they're saved.
    new_prekeys: Vec<NewPrekeys>,
    /// Whether the owner's relay takes files for any device. `None` until it has answered this process.
    pub knows_any: Option<bool>,
    /// Files that somebody had before they were cancelled, as the app knows.
    too_late: BTreeSet<TransferId>,
}

impl Files {
    /// Whether to tell the relay that a transfer is over. It refuses while the other device is getting
    /// it, which can stop halfway, so it's told again later.
    fn may_end(&mut self, id: TransferId, now: u64) -> bool {
        let is_soon = self.ended.get(&id).is_some_and(|told| is_soon_after(*told, now, END_AGAIN_SECONDS));
        if !is_soon {
            self.ended.insert(id, now);
        }
        !is_soon
    }

    pub fn new(transfers: Arc<Transfers>) -> Self {
        Self {
            transfers,
            nearby: None,
            by_system: None,
            uploading: None,
            missing: BTreeMap::new(),
            asked_about: BTreeSet::new(),
            ended: BTreeMap::new(),
            tries: BTreeMap::new(),
            given_up: BTreeSet::new(),
            over: None,
            new_prekeys: Vec::new(),
            knows_any: None,
            too_late: BTreeSet::new(),
        }
    }

    fn find(&self, id: TransferId) -> Result<Option<Transfer>, RelayProblem> {
        self.transfers.store.lock().transfer(Direction::Sending, id).map_err(stored)
    }

    /// Tries again whatever the relay refused, as something has changed there.
    pub fn start_over(&mut self) {
        self.asked_about.clear();
        self.ended.clear();
        self.given_up.clear();
    }

    /// Doesn't try a file that several devices can take any more until something changes. Tells the app once.
    pub fn refuse(&mut self, id: TransferId, refusal: RelayRefusal) -> Option<RelayStep> {
        self.transfers.visits().note_refusal(id, Some(refusal));
        self.given_up.insert(id).then(|| RelayStep::NotTaken { transfer: id.0.into(), refusal })
    }

    /// Doesn't try a file any more until something changes.
    fn give_up(&mut self, id: TransferId, refusal: Option<RelayRefusal>, has_several: bool) -> Vec<RelayStep> {
        if let Some(refusal) = refusal.filter(|_| has_several) {
            return self.refuse(id, refusal).into_iter().collect();
        }
        self.given_up.insert(id);
        refusal.map(|refusal| RelayStep::NotTaken { transfer: id.0.into(), refusal }).into_iter().collect()
    }

    pub fn note(&self, id: TransferId, at_relay: AtRelay) -> Result<(), RelayProblem> {
        self.transfers.store.lock().note_at_relay(Direction::Sending, id, at_relay).map_err(stored)
    }

    /// Whether a file still waits, and isn't going directly to one of several devices.
    fn is_waiting(&self, transfer: &Transfer) -> bool {
        let is_given = || transfer.other.has_several() && self.transfers.given().is_given(transfer.id, Instant::now());
        transfer.direction == Direction::Sending && transfer.state == TransferState::Waiting && !is_given()
    }

    /// From when on the relay should have more of this file, as far as the owner's rules go. `is_ready` is
    /// whether another person's relay may get files.
    fn wants_relay(&self, transfer: &Transfer, log: &IdentityLog, me: DeviceId, is_ready: bool, now: u64) -> Option<u64> {
        let nearby = self.nearby.as_ref()?;
        let (is_near, is_allowed) = match transfer.other {
            Other::Device(other) => (nearby.contains(&other.0), may_use_relay(log, me, other)),
            // An older relay would refuse it.
            Other::Any { .. } => {
                let mut others = bound_client::any_receivers(log, me);
                let is_near = others.any(|other| nearby.contains(&other.0));
                let has_use = bound_client::any_receivers(log, me).any(|other| may_use_relay(log, me, other));
                (is_near, self.knows_any == Some(true) && has_use)
            }
            Other::Person { person, .. } => (nearby.contains(&person.0), is_ready && bound_client::may_send(log, me)),
        };
        let head_start = if is_near { HEAD_START_SECONDS } else { 0 };
        let may_go = is_allowed && self.is_waiting(transfer) && !bound_client::has_expired(transfer.expires_at, now);
        may_go.then(|| transfer.created_at.saturating_add(head_start))
    }
}

/// Whether less than this many seconds have passed. A clock that was set back doesn't count.
pub(crate) fn is_soon_after(last: u64, now: u64, seconds: u64) -> bool {
    now.checked_sub(last).is_some_and(|passed| passed < seconds)
}

/// If this device's own records can't be used now, a later connection may help.
pub(crate) fn stored<E>(_: E) -> RelayProblem {
    RelayProblem::Offline
}

impl Running {
    /// The relay said what it has for this device.
    pub fn look(&mut self, inbox: &Inbox) -> Result<Vec<RelayStep>, RelayProblem> {
        if self.files.over.replace(inbox.over) != Some(inbox.over) {
            // There may be room now.
            self.files.start_over();
        }
        let mut steps = self.fetch_prekeys()?;
        steps.extend(self.make_prekeys(inbox)?);
        if !self.is_in_conflict()? {
            steps.extend(self.look_at_waiting(inbox)?);
        }
        steps.extend(self.work()?);
        Ok(steps)
    }

    /// Until the owner has settled a conflict, it isn't sure which devices are theirs.
    pub fn is_in_conflict(&self) -> Result<bool, RelayProblem> {
        Ok(bound_client::load_conflicting(&*self.files.transfers.store.lock(), &self.log).map_err(stored)?.is_some())
    }

    /// The files that this connection is about, newest first.
    pub fn all(&self) -> Result<Vec<Transfer>, RelayProblem> {
        let transfers = &self.files.transfers;
        match &self.folk {
            Some(Folk { visit: Some(visit), keeper, .. }) => transfers.files_at(keeper, &visit.place),
            _ => transfers.at_own_relay(),
        }
        .map_err(stored)
    }

    /// Does whatever is next about people and for each file.
    pub fn work(&mut self) -> Result<Vec<RelayStep>, RelayProblem> {
        if self.is_in_conflict()? {
            return Ok(Vec::new());
        }
        let steps = self.work_on_people()?;
        let files = self.work_on_files()?;
        Ok([steps, files, self.wait_or_finish()?].concat())
    }

    /// Whether another person's relay may get files. They could be from a device that nobody there knows.
    fn is_introduced(&self) -> bool {
        let visit = self.folk.as_ref().and_then(|folk| folk.visit.as_ref());
        // Sending to somebody can be paused.
        let is_reachable = |visit: &Visit| {
            let keeper = self.folk.as_ref().map(|folk| &folk.keeper);
            keeper.and_then(|keeper| self.files.transfers.known(keeper).ok()).is_some_and(|known| known.reachable.contains_key(&visit.place.person))
        };
        visit.is_some_and(|visit| visit.is_introduced && is_reachable(visit))
    }

    fn work_on_files(&mut self) -> Result<Vec<RelayStep>, RelayProblem> {
        let now = unix_now();
        let all = self.all()?;
        let mut steps = self.work_with_system(&all, now)?;
        // What the system has downloaded can be put together without the relay.
        if !self.is_visiting() && (self.is_connected || self.incoming.by_system.is_some()) {
            steps.extend(self.work_on_incoming()?);
        }
        if !self.is_connected {
            return Ok(steps);
        }
        if self.files.knows_any == Some(false) {
            for transfer in all.iter().filter(|transfer| transfer.other.is_any() && transfer.at_relay == AtRelay::Nothing) {
                if self.files.is_waiting(transfer) && !self.files.given_up.contains(&transfer.id) {
                    steps.extend(self.files.refuse(transfer.id, RelayRefusal::TooOld));
                }
            }
        }
        if let Some((number, id, _)) = self.files.uploading
            && !all.iter().any(|transfer| transfer.id == id && self.files.is_waiting(transfer))
        {
            self.files.uploading = None;
            // Its answer no longer counts, so what the relay lacks isn't known.
            self.files.missing.remove(&id);
            self.asked.remove(&number);
            steps.push(RelayStep::Stop { number });
        }
        // Oldest first.
        for transfer in all.iter().rev().filter(|transfer| transfer.direction == Direction::Sending) {
            let id = transfer.id;
            if !matches!(transfer.at_relay, AtRelay::Something | AtRelay::Everything) {
                continue;
            }
            // Somebody waits to get it directly.
            if self.files.transfers.visits().is_asked(id) {
                self.files.asked_about.remove(&id);
            }
            match transfer.state {
                // It came another way, or isn't wanted. The relay needn't keep it.
                TransferState::Cancelled | TransferState::Delivered | TransferState::Declined if self.files.may_end(id, now) => {
                    steps.push(self.ask(Purpose::File(FilePurpose::Cancel(id)), ("DELETE", transfer_path(id), Vec::new()), 0));
                }
                // A receipt still counts after the end.
                TransferState::Waiting | TransferState::Expired if !self.files.missing.contains_key(&id) && self.files.asked_about.insert(id) => {
                    steps.push(self.ask_status(id))
                }
                _ => {}
            }
        }
        if self.files.uploading.is_none() && self.files.by_system.is_none() {
            for transfer in all.iter().rev().filter(|transfer| transfer.direction == Direction::Sending) {
                if self.files.wants_relay(transfer, &self.log, self.me, self.is_introduced(), now).is_some_and(|from| from <= now)
                    && !self.files.given_up.contains(&transfer.id)
                    && let Some(step) = self.upload(transfer)?
                {
                    steps.push(step);
                    break;
                }
            }
        }
        Ok(steps)
    }

    /// Hands over files that the system can upload, without waiting for the relay to answer first, and
    /// takes back those that needn't go there any more.
    fn work_with_system(&mut self, all: &[Transfer], now: u64) -> Result<Vec<RelayStep>, RelayProblem> {
        let Some(by_system) = &self.files.by_system else { return Ok(Vec::new()) };
        let is_waiting = |id: &TransferId| all.iter().any(|transfer| transfer.id == *id && self.files.is_waiting(transfer));
        let over: Vec<_> = by_system.iter().filter(|id| !is_waiting(id)).copied().collect();
        let mut steps: Vec<_> = over.into_iter().filter_map(|id| self.take_back(id)).collect();
        for transfer in all.iter().rev().filter(|transfer| transfer.direction == Direction::Sending) {
            let id = transfer.id;
            let is_theirs = self.files.by_system.as_ref().is_some_and(|by_system| by_system.contains(&id));
            let from = self.files.wants_relay(transfer, &self.log, self.me, self.is_introduced(), now);
            let Some(from) = from.filter(|_| !is_theirs && !self.files.given_up.contains(&id)) else { continue };
            let mut uploads = Vec::new();
            let Some(offer) = self.files.transfers.offer(transfer).map_err(stored)? else { continue };
            if transfer.at_relay == AtRelay::Nothing && !self.files.missing.contains_key(&id) {
                self.files.missing.insert(id, (0..=offer.preamble.parts()).collect());
            }
            for part in self.files.missing.get(&id).cloned().unwrap_or_default() {
                let Some(upload) = self.sign_part(&offer, id, part)? else {
                    self.files.transfers.end(transfer, TransferState::Failed(Problem::Damaged), None).map_err(stored)?;
                    uploads.clear();
                    steps.push(RelayStep::TransfersChanged);
                    break;
                };
                uploads.push(upload);
            }
            if uploads.is_empty() {
                continue;
            }
            // From now on, the relay has to hear if it's cancelled.
            self.note_started(transfer)?;
            self.files.by_system.get_or_insert_default().insert(id);
            steps.push(RelayStep::HandOver { transfer: id.0.into(), uploads, not_before: from, expires_at: transfer.expires_at });
        }
        Ok(steps)
    }

    fn note_started(&self, transfer: &Transfer) -> Result<(), RelayProblem> {
        if transfer.at_relay != AtRelay::Nothing {
            return Ok(());
        }
        if let Some(Folk { visit: Some(visit), keeper, .. }) = &self.folk {
            // It stays at this relay, also if they change to another.
            let to = DropAt { relay: Some(visit.place.relay.clone()), seed: visit.place.seed.clone() };
            let sent_to = keeper.seal_sent_to(transfer.id, &to, &mut rng()).map_err(stored)?;
            self.files.transfers.store.lock().note_sent_to(transfer.id, &sent_to).map_err(stored)?;
        }
        self.files.transfers.visits().note_refusal(transfer.id, None);
        self.files.note(transfer.id, AtRelay::Something)
    }

    /// Has the system stop with a file, if it's busy with that.
    pub fn take_back(&mut self, id: TransferId) -> Option<RelayStep> {
        self.files.missing.remove(&id);
        self.files.by_system.as_mut()?.remove(&id).then(|| RelayStep::TakeBack { transfer: id.0.into() })
    }

    /// The system is done with a part. `left` is how many it still has of the same file. No status
    /// means that it gave up, for example because the owner closed the app by force.
    pub fn system_finished(
        &mut self,
        id: TransferId,
        part: u64,
        status: Option<u16>,
        body: &[u8],
        left: u32,
    ) -> Result<Vec<RelayStep>, RelayProblem> {
        if left == 0
            && let Some(by_system) = &mut self.files.by_system
        {
            by_system.remove(&id);
        }
        let mut steps = match status {
            Some(status @ (200..=202 | 400 | 403 | 409 | 410 | 413 | 507)) => {
                let steps = self.uploaded(id, part, status, body)?;
                let is_refused = self.files.given_up.contains(&id);
                if is_refused { self.take_back(id).into_iter().chain(steps).collect() } else { steps }
            }
            // The relay may be busy, or be gone for a moment. What it lacks is sent again.
            _ => Vec::new(),
        };
        // Something didn't get there. Until the relay has said what, nothing is handed over again.
        if left == 0 && self.files.missing.remove(&id).is_some() {
            let tries = self.files.tries.entry(id).or_default();
            *tries += 1;
            if *tries >= MAX_TRIES {
                self.files.given_up.insert(id);
            } else if self.is_connected {
                self.files.asked_about.insert(id);
                steps.push(self.ask_status(id));
            }
        }
        steps.extend(self.work()?);
        Ok(steps)
    }

    fn ask_status(&mut self, id: TransferId) -> RelayStep {
        self.ask(Purpose::File(FilePurpose::Status(id)), ("GET", format!("{}/status", transfer_path(id)), Vec::new()), 0)
    }

    /// The next part of a file, if the relay lacks one.
    fn upload(&mut self, transfer: &Transfer) -> Result<Option<RelayStep>, RelayProblem> {
        let id = transfer.id;
        let Some(offer) = self.files.transfers.offer(transfer).map_err(stored)? else { return Ok(None) };
        if transfer.at_relay == AtRelay::Nothing && !self.files.missing.contains_key(&id) {
            self.files.missing.insert(id, (0..=offer.preamble.parts()).collect());
        }
        let Some(part) = self.files.missing.get(&id).and_then(|missing| missing.front().copied()) else { return Ok(None) };
        let Some(signed) = self.sign_part(&offer, id, part)? else {
            // The same as when it goes directly.
            let failed = TransferState::Failed(Problem::Damaged);
            self.files.transfers.end(transfer, failed, None).map_err(stored)?;
            return Ok(Some(RelayStep::TransfersChanged));
        };
        // From now on, the relay has to hear if it's cancelled.
        self.note_started(transfer)?;
        let number = self.next;
        self.next += 1;
        self.asked.insert(number, Purpose::File(FilePurpose::Upload(id, part)));
        self.files.uploading = Some((number, id, part));
        Ok(Some(RelayStep::Upload { upload: RelayUpload { number, ..signed } }))
    }

    /// A part with its proof, which has no time in it and so stays good. `None` if the file on disk
    /// isn't what was offered.
    fn sign_part(&self, offer: &Offer, id: TransferId, part: u64) -> Result<Option<RelayUpload>, RelayProblem> {
        let folder = self.files.transfers.file(Direction::Sending, id);
        let (bytes, hash) = measure_part(&folder, part).map_err(stored)?;
        let Some(upload) = PartToUpload::new(offer, part, bytes, hash) else { return Ok(None) };
        let signature = match self.folk.as_ref().and_then(|folk| folk.visit.as_ref()) {
            Some(visit) => visit.key.sign(&upload.to_sign()).ok(),
            // The keys can't be used before the first unlock.
            None => sign(&*self.signer, upload.to_sign()),
        };
        let signature = signature.ok_or(RelayProblem::Offline)?;
        let path = part_of(&folder, part).to_string_lossy().into_owned();
        Ok(Some(RelayUpload { number: 0, part, bytes, url: format!("{}{}", self.relay, upload.path()), proof: upload.header(&signature), path }))
    }

    pub fn progress(&self, number: u32, sent: u64) -> Option<RelayStep> {
        let (_, id, part) = self.files.uploading.filter(|uploading| uploading.0 == number)?;
        let before = part.checked_sub(1)?.saturating_mul(PART_BYTES.get());
        let size = self.files.find(id).ok()??.size;
        Some(RelayStep::Progress { transfer: id.0.into(), is_sending: true, bytes: before.saturating_add(sent).min(size) })
    }

    pub fn file_answered(&mut self, purpose: FilePurpose, status: u16, body: &[u8]) -> Result<Vec<RelayStep>, RelayProblem> {
        let mut steps = match purpose {
            FilePurpose::Upload(id, part) => self.uploaded(id, part, status, body)?,
            FilePurpose::Status(id) => self.status(id, status, body)?,
            FilePurpose::Cancel(id) => match status {
                204 | 404 | 410 => {
                    self.files.note(id, AtRelay::Over)?;
                    vec![RelayStep::TransfersChanged]
                }
                // The other device is getting it, or has it.
                409 => {
                    let is_shared = |transfer: Transfer| transfer.other.has_several() && transfer.state == TransferState::Cancelled;
                    let is_late = self.files.find(id)?.is_some_and(is_shared) && self.files.too_late.insert(id);
                    let late = is_late.then(|| RelayStep::TooLate { transfer: id.0.into() });
                    return Ok(late.into_iter().chain([self.ask_status(id)]).collect());
                }
                _ => return Err(problem(status, body)),
            },
            FilePurpose::PublishPrekeys if status == 204 => Vec::new(),
            FilePurpose::FetchPrekeys(_) if status == 404 => Vec::new(),
            FilePurpose::FetchPrekeys(from) if status == 200 => self.keep_prekeys(from, body)?,
            FilePurpose::PublishPrekeys | FilePurpose::FetchPrekeys(_) => return Err(problem(status, body)),
        };
        steps.extend(self.work()?);
        Ok(steps)
    }

    fn uploaded(&mut self, id: TransferId, part: u64, status: u16, body: &[u8]) -> Result<Vec<RelayStep>, RelayProblem> {
        self.files.uploading = None;
        let is_visiting = self.is_visiting();
        let has_several = self.files.find(id)?.is_some_and(|transfer| transfer.other.has_several());
        match (status, body) {
            (201, _) => {
                self.files.missing.remove(&id);
                self.files.note(id, AtRelay::Everything)?;
                return Ok(vec![RelayStep::TransfersChanged]);
            }
            (200 | 202, _) => {
                let missing = self.files.missing.entry(id).or_default();
                missing.retain(|number| *number != part);
                if !missing.is_empty() {
                    return Ok(Vec::new());
                }
            }
            (413, _) => return Ok(self.files.give_up(id, Some(RelayRefusal::TooLarge), has_several)),
            (507, _) => return Ok(self.files.give_up(id, Some(RelayRefusal::Full), has_several)),
            (403, _) => return Ok(self.files.give_up(id, is_visiting.then_some(RelayRefusal::Gone), has_several)),
            (400 | 409 | 410, _) => {
                let tries = self.files.tries.entry(id).or_default();
                *tries += 1;
                if *tries >= MAX_TRIES {
                    return Ok(self.files.give_up(id, None, has_several));
                }
            }
            _ => return Err(problem(status, body)),
        }
        // Either nothing is missing any more, or the relay sees things differently.
        self.files.missing.remove(&id);
        self.files.asked_about.insert(id);
        Ok(vec![self.ask_status(id)])
    }

    fn status(&mut self, id: TransferId, status: u16, body: &[u8]) -> Result<Vec<RelayStep>, RelayProblem> {
        let Some(transfer) = self.files.find(id)? else { return Ok(Vec::new()) };
        let is_waiting = transfer.state == TransferState::Waiting;
        let reader = match transfer.other {
            Other::Device(_) | Other::Any { .. } => Some(self.log.clone()),
            Other::Person { person, .. } => {
                let keeper = self.folk.as_ref().map(|folk| &folk.keeper).ok_or(RelayProblem::Offline)?;
                let known = self.files.transfers.known(keeper).map_err(stored)?;
                if known.heard.get(&person).is_some_and(|person| person.log.disagree()) {
                    // Which devices may answer is in doubt. It's asked again once that's settled.
                    return Ok(Vec::new());
                }
                known.reachable.get(&person).and_then(|person| person.log.clone())
            }
        };
        let is_claimed = status == 200 && decode_relay_status(body) == Ok(RelayStatus::Claimed);
        self.files.transfers.visits().answer(id, is_claimed);
        let at_relay = match status {
            // It was never there, or the relay lost it.
            // With the system it can still be on its way.
            404 if is_waiting => {
                if self.files.by_system.as_ref().is_some_and(|ids| ids.contains(&id)) {
                    transfer.at_relay
                } else {
                    AtRelay::Nothing
                }
            }
            404 => AtRelay::Over,
            200 => match decode_relay_status(body).map_err(|_| RelayProblem::Damaged)? {
                RelayStatus::Uploading(missing) => {
                    if is_waiting {
                        self.files.missing.insert(id, missing.into());
                    }
                    AtRelay::Something
                }
                RelayStatus::Stored | RelayStatus::Claimed => AtRelay::Everything,
                RelayStatus::Expired | RelayStatus::Cancelled => AtRelay::Over,
                RelayStatus::Answered(signed) => {
                    let offer = self.files.transfers.offer(&transfer).map_err(stored)?;
                    // Only the other device can say so. The relay's word is not enough.
                    let receipt = offer.zip(reader).and_then(|(offer, log)| bound_client::read_receipt(&log, &offer, &signed).ok());
                    if let Some(state) = receipt.map(|receipt| receipt.outcome.into()).filter(|state| transfer.state.can_become(*state)) {
                        self.files.transfers.end(&transfer, state, Some(&signed)).map_err(stored)?;
                    }
                    AtRelay::Over
                }
            },
            _ => return Err(problem(status, body)),
        };
        if at_relay == transfer.at_relay && self.files.find(id)?.is_some_and(|now| now.state == transfer.state) {
            return Ok(Vec::new());
        }
        self.files.note(id, at_relay)?;
        Ok(vec![RelayStep::TransfersChanged])
    }

    /// Picks up prekeys of devices that this one has few of.
    fn fetch_prekeys(&mut self) -> Result<Vec<RelayStep>, RelayProblem> {
        let is_asking = |asked: &Purpose| matches!(asked, Purpose::File(FilePurpose::FetchPrekeys(_)));
        if self.asked.values().any(is_asking) {
            return Ok(Vec::new());
        }
        let mut needed = Vec::new();
        for (id, _) in self.log.devices() {
            if may_use_relay(&self.log, self.me, *id) && self.files.transfers.store.lock().prekeys_left(*id).map_err(stored)?.one_time < FEW_PREKEYS {
                needed.push(*id);
            }
        }
        let ask = |id| self.ask(Purpose::File(FilePurpose::FetchPrekeys(id)), ("GET", prekeys_path(id), Vec::new()), 0);
        Ok(needed.into_iter().map(ask).collect())
    }

    fn keep_prekeys(&mut self, from: DeviceId, body: &[u8]) -> Result<Vec<RelayStep>, RelayProblem> {
        let Some(device) = self.log.active(&from) else { return Ok(Vec::new()) };
        for signed in decode_batches(body).map_err(|_| RelayProblem::Damaged)? {
            let (batch, signature) = decode_signed_prekeys(&signed).map_err(|_| RelayProblem::Damaged)?;
            let batch = PrekeyBatch::read(batch, &signature, &device.device.signing_key, self.me).map_err(|_| RelayProblem::Damaged)?;
            self.files.transfers.store.lock().keep_prekeys(from, &batch).map_err(stored)?;
        }
        Ok(Vec::new())
    }

    /// Makes prekeys for devices that could pick up only few of this one's.
    fn make_prekeys(&mut self, inbox: &Inbox) -> Result<Vec<RelayStep>, RelayProblem> {
        let now = unix_now();
        let mut new = Vec::new();
        for (sender, left) in &inbox.prekeys {
            let last = self.files.transfers.topped_up.lock().unwrap_or_else(PoisonError::into_inner).get(sender).copied();
            if last.is_some_and(|last| is_soon_after(last, now, TOP_UP_SECONDS)) || !may_use_relay(&self.log, *sender, self.me) {
                continue;
            }
            let more = bound_client::top_up(self.me, *sender, *left, now, &mut rng()).map_err(stored)?;
            if !more.is_empty() {
                self.files.transfers.topped_up.lock().unwrap_or_else(PoisonError::into_inner).insert(*sender, now);
                new.extend(more.into_iter().map(|batch| (*sender, batch)));
            }
        }
        if new.is_empty() {
            return Ok(Vec::new());
        }
        let secrets = new.iter().map(|(sender, batch)| NewPrekeySecrets::of(*sender, batch)).collect();
        self.files.new_prekeys.extend(new.into_iter().map(|(_, batch)| batch));
        Ok(vec![RelayStep::SavePrekeys { secrets }])
    }

    pub fn publish_prekeys(&mut self) -> Result<Vec<RelayStep>, RelayProblem> {
        let mut steps = Vec::new();
        for batch in core::mem::take(&mut self.files.new_prekeys) {
            let signature = sign(&*self.signer, batch.to_sign()).ok_or(RelayProblem::Offline)?;
            let body = encode_signed_prekeys(&batch.encoded(), &signature);
            steps.push(self.ask(Purpose::File(FilePurpose::PublishPrekeys), ("PUT", prekeys_path(self.me), body), 0));
        }
        Ok(steps)
    }
}

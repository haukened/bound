//! What a connection to the relay does for files that this device receives.
use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    sync::Arc,
};

use bound_client::{
    AtRelay, Direction, Inbox, Offer, OnOffer, Opened, Other, PartToFetch, PrekeySecret, Reachable, Transfer, TransferStore, decode_offer,
    decode_offer_for_any, decode_person_offer, transfer_path,
};
use bound_domain::{CHUNK_BYTES, CHUNK_OVERHEAD, DropId, EntryHash, Outcome, PART_BYTES, Problem, TransferId, TransferState};
use bound_store::{FileError, part_of, parts_folder};

use crate::{
    PlaceResult, RelayDownload, RelayProblem, RelayStep, Transfers,
    hardware::sign,
    nearby::unix_now,
    relay::{Purpose, Running, problem},
    relay_files::{is_soon_after, stored},
    transfers::{CannotOpen, Claim, TakenIn, is_folder, sealed_key, write_receipt},
};

/// The most offers that one connection keeps.
const MAX_OFFERS: usize = 1000;
/// How long a download goes on before it asks to keep its turn. The relay gives it 10 minutes.
const RENEW_SECONDS: u64 = 4 * 60;
/// The relay is asked again for a file that arrived damaged, but not forever.
const MAX_DAMAGED: u32 = 2;
/// When a file is asked for again after the disk was full.
const FULL_SECONDS: u64 = 60 * 60;
/// When a file is asked for again after the relay refused it, or another device was getting it.
const REFUSED_SECONDS: u64 = 10 * 60;
/// How often in a row the system may come back without a part before a file waits as long.
const MAX_TRIES: u32 = 3;
/// The longest that a claim lasts, whatever the relay says.
const LONGEST_CLAIM: u64 = 24 * 60 * 60;

pub(crate) enum InboxPurpose {
    Offer(TransferId),
    /// It no longer waits at the relay. The answer tells whether it ended or was lost.
    Missing(TransferId),
    Claim(TransferId),
    /// The same for downloads by the system: the parts that aren't here, and how long they are.
    LongClaim(TransferId, Vec<(u64, u64)>),
    /// The download goes on, whatever the answer.
    Renew,
    Release,
    Download(TransferId),
    Receipt,
}

/// What a connection knows about files for this device.
pub(crate) struct Incoming {
    transfers: Arc<Transfers>,
    /// What the relay was asked for, or told, on this connection.
    asked: BTreeSet<TransferId>,
    offers: BTreeMap<TransferId, Offer>,
    /// Offers that the app is opening.
    opening: BTreeSet<TransferId>,
    /// Files that the owner wants, in the order they'll arrive.
    queue: VecDeque<(TransferId, Opened)>,
    arriving: Option<Arriving>,
    /// A file that's here, until the app has put it where it belongs, and its receipt.
    placing: Option<(Claim, Vec<u8>)>,
    damaged: BTreeMap<TransferId, u32>,
    /// What's tried again on this connection: since when it waits, and for how many seconds.
    later: BTreeMap<TransferId, (u64, u64)>,
    /// Files whose parts the system is downloading by itself. `None` if this device has no such
    /// system, and the connection downloads them.
    pub by_system: Option<BTreeSet<TransferId>>,
    /// The only transfer that this connection is about, if it's one with little memory.
    only: Option<TransferId>,
    /// Files that are all here while another one is put in its place.
    ready: BTreeSet<TransferId>,
    /// How often a chunk in a downloaded part was damaged.
    damaged_chunks: BTreeMap<(TransferId, u64), u32>,
    tries: BTreeMap<TransferId, u32>,
    /// Files from people whose sender this device doesn't know.
    ignored: BTreeSet<TransferId>,
    /// Those for which the notes were read once more.
    looked_up: BTreeSet<TransferId>,
}

struct Arriving {
    claim: Claim,
    name: String,
    size: u64,
    /// The length of the encrypted file.
    sealed_bytes: u64,
    /// What came of the next chunk.
    buffer: Vec<u8>,
    claimed_at: u64,
}

impl Arriving {
    /// The length of the next encrypted chunk. `None` once everything is here.
    fn next_length(&mut self) -> Option<usize> {
        let length = CHUNK_BYTES + CHUNK_OVERHEAD;
        let left = self.sealed_bytes.checked_sub(self.claim.file()?.next_chunk().checked_mul(length)?)?;
        usize::try_from(left.min(length)).ok().filter(|length| *length > 0)
    }
}

impl Incoming {
    pub fn new(transfers: Arc<Transfers>) -> Self {
        Self {
            transfers,
            asked: BTreeSet::new(),
            offers: BTreeMap::new(),
            opening: BTreeSet::new(),
            queue: VecDeque::new(),
            arriving: None,
            placing: None,
            damaged: BTreeMap::new(),
            later: BTreeMap::new(),
            by_system: None,
            only: None,
            ready: BTreeSet::new(),
            damaged_chunks: BTreeMap::new(),
            tries: BTreeMap::new(),
            ignored: BTreeSet::new(),
            looked_up: BTreeSet::new(),
        }
    }

    pub fn offer(&self, id: TransferId) -> Option<Offer> {
        self.offers.get(&id).cloned()
    }

    pub fn drop_offer(&mut self, id: TransferId) {
        self.offers.remove(&id);
    }

    /// Whether this is the first time that this file couldn't be opened.
    pub fn is_first_try(&mut self, id: TransferId) -> bool {
        self.looked_up.insert(id)
    }

    /// Doesn't show a file, unless something about people changes.
    pub fn ignore(&mut self, id: TransferId) {
        self.ignored.insert(id);
    }

    pub fn look_at_ignored(&mut self) {
        for id in core::mem::take(&mut self.ignored) {
            self.asked.remove(&id);
            self.looked_up.remove(&id);
        }
    }

    /// Another device let go of these, so they needn't wait any longer.
    pub fn try_again(&mut self, ids: impl Iterator<Item = TransferId>) {
        for id in ids {
            if self.later.remove(&id).is_some() {
                self.asked.remove(&id);
            }
        }
    }

    /// Lets another connection have what was arriving. A file that the app is putting in its place
    /// stays claimed until that's done.
    pub fn stop(&mut self) {
        self.arriving = None;
        self.queue.clear();
    }

    fn find(&self, id: TransferId) -> Result<Option<Transfer>, RelayProblem> {
        self.transfers.store.lock().transfer(Direction::Receiving, id).map_err(stored)
    }

    fn note(&self, id: TransferId, at_relay: AtRelay) -> Result<(), RelayProblem> {
        self.transfers.store.lock().note_at_relay(Direction::Receiving, id, at_relay).map_err(stored)
    }
}

/// Where an offer is.
fn offer_path(id: TransferId) -> String {
    format!("{}/offer", transfer_path(id))
}

type Steps = Result<Vec<RelayStep>, RelayProblem>;

impl Running {
    /// The relay said which files wait for this device.
    pub fn look_at_waiting(&mut self, inbox: &Inbox) -> Steps {
        let (mut steps, now) = (Vec::new(), unix_now());
        // Long connections must not fill up, nor give up on anything for good.
        let due = |(since, seconds): &(u64, u64)| !is_soon_after(*since, now, *seconds);
        let Incoming { asked, later, .. } = &mut self.incoming;
        asked.retain(|id| inbox.waiting.contains(id) && !later.get(id).is_some_and(due));
        later.retain(|_, wait| !due(wait));
        let all = self.all()?;
        let known = |id| all.iter().find(|transfer: &&Transfer| transfer.id == id && transfer.direction == Direction::Receiving);
        for id in &inbox.waiting {
            if self.incoming.asked.len() >= MAX_OFFERS || self.incoming.asked.contains(id) {
                continue;
            }
            match known(*id).filter(|known| matches!(known.state, TransferState::Delivered | TransferState::Declined)) {
                // It came another way, or the relay never got the receipt.
                Some(known) => steps.extend(self.repeat(known)?),
                None => {
                    self.incoming.asked.insert(*id);
                    let path = offer_path(*id);
                    steps.push(self.ask(Purpose::Incoming(InboxPurpose::Offer(*id)), ("GET", path, Vec::new()), 0));
                }
            }
        }
        for gone in all.iter().filter(|transfer| transfer.direction == Direction::Receiving && transfer.at_relay == AtRelay::Something) {
            let is_asked = |purpose: &Purpose| matches!(purpose, Purpose::Incoming(InboxPurpose::Missing(id)) if *id == gone.id);
            if !inbox.waiting.contains(&gone.id) && !self.asked.values().any(is_asked) {
                let path = offer_path(gone.id);
                steps.push(self.ask(Purpose::Incoming(InboxPurpose::Missing(gone.id)), ("GET", path, Vec::new()), 0));
            }
        }
        Ok(steps)
    }

    /// Does whatever the owner decided meanwhile.
    pub fn work_on_incoming(&mut self) -> Steps {
        let all = self.all()?;
        let mut steps = Vec::new();
        let is_wanted = |id: &TransferId| {
            all.iter().any(|other| other.id == *id && other.direction == Direction::Receiving && other.state == TransferState::Accepted)
        };
        let over: Vec<_> = self.incoming.by_system.iter().flatten().filter(|id| !is_wanted(id)).copied().collect();
        steps.extend(over.into_iter().filter_map(|id| self.take_back_download(id)));
        for transfer in all.iter().rev().filter(|transfer| transfer.direction == Direction::Receiving) {
            if self.incoming.only.is_some_and(|only| only != transfer.id) {
                continue;
            }
            if !self.incoming.offers.contains_key(&transfer.id) {
                // What's here needs no relay to be put together.
                let is_started = transfer.state == TransferState::Accepted
                    && (self.incoming.by_system.is_some() && self.incoming.transfers.has_parts(transfer.id)
                        || self.incoming.transfers.is_here(transfer));
                let Some(offer) = is_started.then(|| self.incoming.transfers.offer(transfer)).transpose().map_err(stored)?.flatten() else {
                    continue;
                };
                self.incoming.offers.insert(transfer.id, offer);
            }
            if self.is_arriving(transfer.id) && self.incoming.transfers.is_held(transfer) {
                steps.extend(self.stop_download());
                // Another device may get it meanwhile.
                self.asked.retain(|_, purpose| !matches!(purpose, Purpose::Incoming(InboxPurpose::Claim(id)) if *id == transfer.id));
                steps.push(self.release(transfer.id));
            }
            match transfer.state {
                TransferState::Accepted if !self.incoming.transfers.has_expired(transfer, unix_now()) => steps.extend(self.go_on_with(transfer.id)?),
                TransferState::Declined | TransferState::Delivered => {
                    self.incoming.offers.remove(&transfer.id);
                    self.incoming.queue.retain(|(queued, _)| *queued != transfer.id);
                    if self.incoming.arriving.as_ref().is_some_and(|arriving| arriving.claim.id() == transfer.id) {
                        steps.extend(self.stop_download());
                    }
                    steps.extend(self.repeat(transfer)?);
                }
                _ => {}
            }
        }
        steps.extend(self.start_next()?);
        Ok(steps)
    }

    pub fn inbox_answered(&mut self, purpose: InboxPurpose, status: u16, body: &[u8]) -> Steps {
        match (purpose, status) {
            (InboxPurpose::Offer(id), 200) => {
                let offer = decode_offer(body).or_else(|_| decode_person_offer(body)).or_else(|_| decode_offer_for_any(body));
                self.offered(id, offer.map_err(|_| RelayProblem::Damaged)?)
            }
            (InboxPurpose::Claim(id), 200) => {
                let Some(arriving) = self.incoming.arriving.as_mut().filter(|arriving| arriving.claim.id() == id) else { return Ok(Vec::new()) };
                arriving.claimed_at = unix_now();
                let first = arriving.claim.file().map_or(0, |file| file.next_chunk());
                let from = first.saturating_mul(CHUNK_BYTES + CHUNK_OVERHEAD);
                let path = format!("{}/payload", transfer_path(id));
                let step = self.ask(Purpose::Incoming(InboxPurpose::Download(id)), ("GET", path, Vec::new()), 0);
                Ok(match step {
                    RelayStep::Ask { request } => vec![RelayStep::Download { request, from }],
                    other => vec![other],
                })
            }
            (InboxPurpose::LongClaim(id, missing), 200) => {
                let seconds = std::str::from_utf8(body).ok().and_then(|seconds| seconds.parse().ok()).ok_or(RelayProblem::Damaged)?;
                self.hand_over_downloads(id, &missing, unix_now().saturating_add(LONGEST_CLAIM.min(seconds)))
            }
            // The relay sent everything it wanted to, but not everything there is.
            (InboxPurpose::Download(id), 200 | 206) if self.is_arriving(id) => Err(RelayProblem::Offline),
            (
                InboxPurpose::Offer(id)
                | InboxPurpose::Missing(id)
                | InboxPurpose::Claim(id)
                | InboxPurpose::LongClaim(id, _)
                | InboxPurpose::Download(id),
                404 | 410,
            ) => {
                let steps = self.is_gone(id, status == 410)?;
                Ok([steps, self.start_next()?].concat())
            }
            // Another device is getting it, or this one may no longer.
            (InboxPurpose::Offer(id) | InboxPurpose::Claim(id) | InboxPurpose::LongClaim(id, _) | InboxPurpose::Download(id), 403 | 409) => {
                self.incoming.arriving.take_if(|arriving| arriving.claim.id() == id);
                self.incoming.later.insert(id, (unix_now(), REFUSED_SECONDS));
                self.incoming.offers.remove(&id);
                self.start_next()
            }
            // It's there after all, and the next look at the inbox says so.
            (InboxPurpose::Missing(_), 200 | 403) => Ok(Vec::new()),
            (InboxPurpose::Renew | InboxPurpose::Release | InboxPurpose::Receipt, 200..300 | 403..=410) | (InboxPurpose::Download(_), 200 | 206) => {
                Ok(Vec::new())
            }
            _ => Err(problem(status, body)),
        }
    }

    /// Decides about an offer. It comes again on every connection until it's answered.
    fn offered(&mut self, id: TransferId, offer: Offer) -> Steps {
        let known = self.incoming.find(id)?;
        if offer.preamble.transfer != id {
            return Err(RelayProblem::Damaged);
        }
        if self.is_in_conflict()? {
            return Ok(Vec::new());
        }
        if let Some(known) = &known
            && !self.incoming.transfers.is_same(known, &offer).map_err(stored)?
        {
            return Ok(Vec::new());
        }
        let state = known.as_ref().map(|known| known.state);
        let Some(sender) = offer.preamble.sender.device() else {
            // Their notes come first, and with them the devices that they have now.
            if self.incoming.only.is_some() {
                return self.decide_about(id, offer);
            }
            let Some(folk) = &mut self.folk else { return Ok(Vec::new()) };
            folk.offers.insert(id, offer);
            return self.work_on_people();
        };
        let answer = bound_client::on_offer(&self.log, self.me, sender, &offer, state, unix_now());
        self.go_by(id, offer, answer, known)
    }

    /// Decides about an offer from a person, once everything about them is known.
    pub fn decide_about(&mut self, id: TransferId, offer: Offer) -> Steps {
        let Some((_, person)) = self.sender_of(&offer)? else {
            self.incoming.ignore(id);
            return Ok(Vec::new());
        };
        let Some(log) = &person.log else { return Ok(Vec::new()) };
        let known = self.incoming.find(id)?;
        let state = known.as_ref().map(|known| known.state);
        let answer = bound_client::on_person_offer(&self.log, self.me, (log, None), &person.drops(), &offer, state, unix_now());
        self.go_by(id, offer, answer, known)
    }

    /// The person whose drop an offer came through.
    fn sender_of(&self, offer: &Offer) -> Result<Option<(EntryHash, Reachable)>, RelayProblem> {
        let Some(folk) = &self.folk else { return Ok(None) };
        let known = self.incoming.transfers.known(&folk.keeper).map_err(stored)?;
        let person = known.drops.get(&DropId(offer.preamble.sender.bytes())).map(|(person, _)| *person);
        Ok(person.and_then(|person| Some((person, known.reachable.get(&person)?.clone()))))
    }

    fn go_by(&mut self, id: TransferId, offer: Offer, answer: OnOffer, known: Option<Transfer>) -> Steps {
        match (answer, known) {
            (OnOffer::Ignore, _) => Ok(Vec::new()),
            (OnOffer::Repeat, Some(known)) => self.repeat(&known),
            (answer, known) => {
                if known.is_some() {
                    self.incoming.note(id, AtRelay::Something)?;
                }
                self.incoming.offers.insert(id, offer);
                if answer == OnOffer::KeepAsking { Ok(Vec::new()) } else { self.go_on_with(id) }
            }
        }
    }

    /// Takes the next step with a file that the owner wants, or may want.
    fn go_on_with(&mut self, id: TransferId) -> Steps {
        if let Some(by_system) = &self.incoming.by_system {
            let (is_started, is_busy) = (self.incoming.transfers.has_parts(id), by_system.contains(&id));
            // A process with little memory leaves it to the app once there's something to read.
            if is_busy && !is_started || is_started && self.incoming.only.is_some() || self.is_claiming(id) {
                return Ok(Vec::new());
            }
            if self.incoming.transfers.is_open(id) {
                return self.gather(id, None);
            }
        }
        Ok(self.open_offer(id).into_iter().collect())
    }

    /// Asks the app to open an offer, unless that's done or going on.
    fn open_offer(&mut self, id: TransferId) -> Option<RelayStep> {
        let is_under_way = self.incoming.transfers.is_claimed(id) || self.incoming.queue.iter().any(|(queued, _)| *queued == id);
        let key = sealed_key(self.incoming.offers.get(&id).filter(|_| !is_under_way)?, self.me, None)?;
        self.incoming.opening.insert(id).then_some(RelayStep::OpenFileKey { key })
    }

    /// The app opened an offer, or found that its prekey is gone.
    pub fn opened(&mut self, id: TransferId, found: Option<(&[u8], Option<PrekeySecret>)>, wanted: TransferState) -> Steps {
        if !self.incoming.opening.remove(&id) || self.is_in_conflict()? {
            return Ok(Vec::new());
        }
        let Some(offer) = self.incoming.offers.get(&id) else { return Ok(Vec::new()) };
        let taken = if let Some(sender) = offer.preamble.sender.device() {
            let open = || found.and_then(|(inner, prekey)| Opened::new(&self.log, offer, inner, &prekey?).ok());
            // The owner chooses the device, so each of them asks.
            let is_for_any = offer.preamble.sender.is_for_any();
            let (from, wanted) =
                if is_for_any { (Other::Any { device: Some(sender) }, TransferState::Waiting) } else { (Other::Device(sender), wanted) };
            self.incoming.transfers.take_in(offer, from, open, wanted, unix_now())
        } else {
            let Some((person, Reachable { log: Some(log), details })) = self.sender_of(offer)? else { return Ok(Vec::new()) };
            let drops = Reachable { log: None, details }.drops();
            let Some(folk) = &self.folk else { return Ok(Vec::new()) };
            let opened = found.ok_or(CannotOpen::NoKey);
            let opened = opened.and_then(|(inner, _)| self.incoming.transfers.open_from(&folk.keeper, (person, &log, &drops), offer, inner));
            match opened {
                // The owner is always asked.
                Ok((opened, by)) => {
                    let from = Other::Person { person, device: Some(by) };
                    self.incoming.transfers.take_in(offer, from, || Some(opened), TransferState::Waiting, unix_now())
                }
                Err(why) => return self.cannot_open(id, why),
            }
        };
        let taken = taken.map_err(stored)?;
        let (state, is_new, opened) = match taken {
            TakenIn::Kept { state, is_new, opened } => (state, is_new, opened),
            // Another device may still be able to.
            TakenIn::CannotOpen(known) if offer.preamble.sender.is_for_any() && offer.keys.len() > 1 => {
                let failed = TransferState::Failed(Problem::CannotOpen);
                let mut steps = self.cannot_open(id, CannotOpen::NoKey)?;
                if let Some(known) = known.filter(|known| known.state.can_become(failed)) {
                    self.incoming.transfers.end(&known, failed, None).map_err(stored)?;
                    steps.push(RelayStep::TransfersChanged);
                }
                return Ok(steps);
            }
            TakenIn::CannotOpen(_) => return self.fail(id, Problem::CannotOpen),
            TakenIn::Over(answered) => {
                self.incoming.offers.remove(&id);
                return answered.map_or(Ok(Vec::new()), |known| self.repeat(&known));
            }
        };
        self.incoming.note(id, AtRelay::Something)?;
        let mut steps = Vec::new();
        if is_new {
            steps.push(RelayStep::TransfersChanged);
        }
        if state == TransferState::Accepted {
            self.incoming.queue.push_back((id, opened));
            steps.extend(self.start_next()?);
        }
        Ok(steps)
    }

    /// The first file in the queue that isn't held back.
    fn next_in_queue(&mut self) -> Result<Option<(TransferId, Opened)>, RelayProblem> {
        let mut at = None;
        for (place, (id, _)) in self.incoming.queue.iter().enumerate() {
            if !self.incoming.find(*id)?.is_some_and(|known| self.incoming.transfers.is_held(&known)) {
                at = Some(place);
                break;
            }
        }
        Ok(at.and_then(|at| self.incoming.queue.remove(at)))
    }

    /// Asks for the next file, if none is arriving.
    fn start_next(&mut self) -> Steps {
        if self.incoming.by_system.is_some() {
            return self.start_by_system();
        }
        if self.incoming.arriving.is_some() || self.incoming.placing.is_some() || self.is_in_conflict()? {
            return Ok(Vec::new());
        }
        while let Some((id, opened)) = self.next_in_queue()? {
            let (name, size) = (bound_client::safe_file_name(&opened.manifest.name), opened.manifest.size);
            // It may be arriving directly, or may have arrived. Only look after claiming it.
            let Some(mut claim) = self.incoming.transfers.claim(id) else { continue };
            if !self.incoming.find(id)?.is_some_and(|known| known.state == TransferState::Accepted) {
                continue;
            }
            let Some(sealed_bytes) = self.incoming.offers.get(&id).map(|offer| offer.preamble.payload_bytes) else { continue };
            // If the folder can't be used, the file waits until the next connection.
            let Ok(file) = claim.open(opened) else { continue };
            let is_complete = file.is_complete();
            self.incoming.arriving = Some(Arriving { claim, name, size, sealed_bytes, buffer: Vec::new(), claimed_at: 0 });
            if is_complete {
                // It was complete before, but couldn't be put where it belongs.
                return self.complete();
            }
            return Ok(vec![self.ask_to_claim(id, InboxPurpose::Claim(id))]);
        }
        Ok(Vec::new())
    }

    /// Asks about one transfer, and nothing else.
    pub fn ask_about(&mut self, id: TransferId) -> RelayStep {
        self.incoming.only = Some(id);
        self.incoming.by_system.get_or_insert_default();
        self.ask(Purpose::Incoming(InboxPurpose::Offer(id)), ("GET", offer_path(id), Vec::new()), 0)
    }

    /// Goes on with files that were opened, all at once, as the system can download them while the app
    /// is closed.
    fn start_by_system(&mut self) -> Steps {
        let mut steps = Vec::new();
        while let Some((id, opened)) = self.incoming.queue.pop_front() {
            steps.extend(self.gather(id, Some(opened))?);
        }
        while self.incoming.placing.is_none()
            && let Some(id) = self.incoming.ready.pop_first()
        {
            steps.extend(self.go_on_with(id)?);
        }
        Ok(steps)
    }

    /// Puts together what's here of a file, and has the system get the rest.
    fn gather(&mut self, id: TransferId, opened: Option<Opened>) -> Steps {
        let Some(known) = self.incoming.find(id)?.filter(|known| known.state == TransferState::Accepted) else { return Ok(Vec::new()) };
        let Some(sealed_bytes) = self.incoming.offers.get(&id).map(|offer| offer.preamble.payload_bytes) else { return Ok(Vec::new()) };
        if self.is_in_conflict()? {
            return Ok(Vec::new());
        }
        let missing = if self.incoming.only.is_some() {
            // Putting it together is left to the app.
            if self.incoming.transfers.is_here(&known) {
                return Ok(Vec::new());
            }
            bound_store::parts_in(sealed_bytes).collect()
        } else {
            // It may be arriving directly. If that ends halfway, this goes on.
            let Some(mut claim) = self.incoming.transfers.claim(id) else { return Ok(Vec::new()) };
            let file = match opened {
                // If the folder can't be used, the file waits until the next connection.
                Some(opened) => claim.open(opened).ok(),
                None => claim.file(),
            };
            let Some(file) = file else { return Ok(Vec::new()) };
            match file.take_parts(sealed_bytes) {
                Ok(()) => {}
                Err(FileError::Damaged) => {
                    let times = self.incoming.damaged_chunks.entry((id, file.next_chunk())).or_default();
                    *times += 1;
                    if *times >= MAX_DAMAGED {
                        claim.take();
                        drop(claim);
                        self.incoming.damaged.insert(id, MAX_DAMAGED);
                        return self.spoiled(id, FileError::Damaged);
                    }
                }
                Err(error) => {
                    // Some of a chunk may be there, so the file is checked again before it goes on.
                    claim.take();
                    drop(claim);
                    return if error == FileError::NoSpace { self.spoiled(id, error) } else { Err(RelayProblem::Offline) };
                }
            }
            if file.is_complete() {
                // The rest came directly.
                let mut steps: Vec<_> = self.take_back_download(id).into_iter().collect();
                if self.incoming.placing.is_some() {
                    self.incoming.ready.insert(id);
                    return Ok(steps);
                }
                let name = bound_client::safe_file_name(&known.name);
                self.incoming.arriving = Some(Arriving { claim, name, size: known.size, sealed_bytes, buffer: Vec::new(), claimed_at: 0 });
                steps.extend(self.complete()?);
                return Ok(steps);
            }
            file.missing_parts(sealed_bytes)
        };
        let is_busy = self.incoming.by_system.as_ref().is_some_and(|by_system| by_system.contains(&id));
        let may_ask = (self.is_connected || self.incoming.only.is_some()) && known.at_relay == AtRelay::Something;
        if is_busy || !may_ask || self.is_claiming(id) || self.incoming.later.contains_key(&id) {
            return Ok(Vec::new());
        }
        let path = format!("{}/claim?for=background", transfer_path(id));
        Ok(vec![self.ask(Purpose::Incoming(InboxPurpose::LongClaim(id, missing)), ("POST", path, Vec::new()), 0)])
    }

    fn is_claiming(&self, id: TransferId) -> bool {
        self.asked.values().any(|purpose| matches!(purpose, Purpose::Incoming(InboxPurpose::LongClaim(other, _)) if *other == id))
    }

    /// Prepares a request for each part that's missing. They stay good for as long as the claim.
    fn hand_over_downloads(&mut self, id: TransferId, missing: &[(u64, u64)], valid_until: u64) -> Steps {
        let Some(known) = self.incoming.find(id)?.filter(|known| known.state == TransferState::Accepted) else {
            return Ok(vec![self.release(id)]);
        };
        let folder = parts_folder(&self.incoming.transfers.file(Direction::Receiving, id));
        match std::fs::create_dir_all(&folder).map_err(FileError::from) {
            Ok(()) => {}
            Err(FileError::NoSpace) => return self.no_space_for(id),
            Err(_) => return Err(RelayProblem::Offline),
        }
        let mut downloads = Vec::new();
        for (part, bytes) in missing {
            let fetch = PartToFetch::new(&self.relay, &self.log, self.me, id, *part, valid_until);
            // The keys can't be used before the first unlock.
            let signature = sign(&*self.signer, fetch.to_sign()).ok_or(RelayProblem::Offline)?;
            downloads.push(RelayDownload {
                part: *part,
                bytes: *bytes,
                url: format!("{}{}", self.relay, fetch.path()),
                proof: fetch.header(&signature),
                path: part_of(&folder, *part).to_string_lossy().into_owned(),
            });
        }
        // A part is only deleted once what was in it is saved, with the chunk that lies across its end.
        let mut space = missing.iter().map(|(_, bytes)| bytes).sum::<u64>().saturating_add(PART_BYTES.get() + CHUNK_BYTES);
        if is_folder(&known) {
            // It's unpacked while the packed one is still there.
            space = space.saturating_add(known.size);
        }
        self.incoming.by_system.get_or_insert_default().insert(id);
        Ok(vec![RelayStep::HandOverDownloads { transfer: id.0.into(), downloads, valid_until, space }])
    }

    /// The system is done with a part, which is in its place if it's here.
    pub fn system_downloaded(&mut self, id: TransferId, part: u64, status: Option<u16>, left: u32) -> Steps {
        if left == 0
            && let Some(by_system) = &mut self.incoming.by_system
        {
            by_system.remove(&id);
        }
        let Some(known) = self.incoming.find(id)?.filter(|known| known.state == TransferState::Accepted) else { return Ok(Vec::new()) };
        let mut steps = Vec::new();
        match status {
            Some(status @ (404 | 410)) => {
                steps.extend(self.take_back_download(id));
                steps.extend(self.is_gone(id, status == 410)?);
                return Ok(steps);
            }
            // The claim lapsed, or this device may no longer have the file. The others would hear the same.
            Some(403 | 409) => steps.extend(self.take_back_download(id)),
            _ => {}
        }
        if !self.incoming.offers.contains_key(&id) {
            let Some(offer) = self.incoming.transfers.offer(&known).map_err(stored)? else { return Ok(steps) };
            self.incoming.offers.insert(id, offer);
        }
        let file = self.incoming.transfers.file(Direction::Receiving, id);
        let sealed_bytes = self.incoming.offers.get(&id).map_or(0, |offer| offer.preamble.payload_bytes);
        let is_busy = self.incoming.by_system.as_ref().is_some_and(|by_system| by_system.contains(&id));
        if status == Some(200) && bound_store::has_part(&file, sealed_bytes, part) {
            self.incoming.tries.remove(&id);
        } else if !is_busy {
            let tries = self.incoming.tries.entry(id).or_default();
            *tries += 1;
            if *tries >= MAX_TRIES {
                self.incoming.tries.remove(&id);
                self.incoming.later.insert(id, (unix_now(), REFUSED_SECONDS));
                steps.push(self.release(id));
                return Ok(steps);
            }
        }
        steps.extend(self.go_on_with(id)?);
        Ok(steps)
    }

    /// Has the system stop with a file, if it's busy with that.
    fn take_back_download(&mut self, id: TransferId) -> Option<RelayStep> {
        self.incoming.by_system.as_mut()?.remove(&id).then(|| RelayStep::TakeBack { transfer: id.0.into() })
    }

    pub fn no_space_for(&mut self, id: TransferId) -> Steps {
        let mut steps: Vec<_> = self.take_back_download(id).into_iter().collect();
        self.incoming.transfers.delete_file(Direction::Receiving, id);
        steps.extend(self.is_full(id)?);
        Ok(steps)
    }

    fn ask_to_claim(&mut self, id: TransferId, purpose: InboxPurpose) -> RelayStep {
        self.ask(Purpose::Incoming(purpose), ("POST", format!("{}/claim", transfer_path(id)), Vec::new()), 0)
    }

    fn is_arriving(&self, id: TransferId) -> bool {
        self.incoming.arriving.as_ref().is_some_and(|arriving| arriving.claim.id() == id)
    }

    /// Some of a file arrived.
    pub fn arrived(&mut self, number: u32, bytes: &[u8]) -> Steps {
        let Some(Purpose::Incoming(InboxPurpose::Download(id))) = self.asked.get(&number) else { return Ok(Vec::new()) };
        let id = *id;
        let Some(arriving) = self.incoming.arriving.as_mut().filter(|arriving| arriving.claim.id() == id) else { return Ok(Vec::new()) };
        arriving.buffer.extend_from_slice(bytes);
        let mut has_moved = false;
        while let Some(length) = arriving.next_length() {
            if arriving.buffer.len() < length {
                break;
            }
            let rest = arriving.buffer.split_off(length);
            let sealed = core::mem::replace(&mut arriving.buffer, rest);
            let Some(file) = arriving.claim.file() else { return Ok(Vec::new()) };
            match file.append(&sealed) {
                Ok(()) => has_moved = true,
                Err(FileError::Unavailable) => {
                    // Some of the chunk may be there, so the file is checked again before it goes on.
                    arriving.claim.take();
                    return Err(RelayProblem::Offline);
                }
                Err(error) => return self.spoiled(id, error),
            }
        }
        if !has_moved {
            return Ok(Vec::new());
        }
        let (next, is_complete) = arriving.claim.file().map_or((0, false), |file| (file.next_chunk(), file.is_complete()));
        let mut steps = vec![RelayStep::Progress { transfer: id.0.into(), is_sending: false, bytes: (next * CHUNK_BYTES).min(arriving.size) }];
        if is_complete {
            self.asked.remove(&number);
            steps.extend(self.complete()?);
        } else if unix_now() >= arriving.claimed_at.saturating_add(RENEW_SECONDS) {
            arriving.claimed_at = unix_now();
            steps.push(self.ask_to_claim(id, InboxPurpose::Renew));
        }
        Ok(steps)
    }

    /// Whether a file is from a person, and the owner has yet to look through them after a recovery.
    fn waits_for_check(&self, id: TransferId) -> Result<bool, RelayProblem> {
        let is_from_person = self.incoming.find(id)?.is_some_and(|known| known.other.person().is_some());
        let Some(folk) = self.folk.as_ref().filter(|_| is_from_person) else { return Ok(false) };
        Ok(self.incoming.transfers.known(&folk.keeper).map_err(stored)?.needs_check)
    }

    /// Every chunk is here.
    fn complete(&mut self) -> Steps {
        let Some(Arriving { mut claim, name, .. }) = self.incoming.arriving.take() else { return Ok(Vec::new()) };
        let id = claim.id();
        if self.waits_for_check(id)? {
            // It stays as it is, and comes again after the answer.
            drop(claim);
            return self.start_next();
        }
        let Some(file) = claim.take() else { return Ok(Vec::new()) };
        match file.finish() {
            Ok(()) => {}
            Err(FileError::Unavailable) => return Err(RelayProblem::Offline),
            Err(error) => {
                drop(claim);
                return self.spoiled(id, error);
            }
        }
        let Some(offer) = self.incoming.offers.get(&id) else { return Ok(Vec::new()) };
        // Signed first. If it can't be signed now, saving the file would only save it twice.
        let receipt = write_receipt(offer, self.me, Outcome::Delivered, unix_now(), &*self.signer).ok_or(RelayProblem::Offline)?;
        self.incoming.placing = Some((claim, receipt));
        let path = self.incoming.transfers.file(Direction::Receiving, id).to_string_lossy().into_owned();
        Ok(vec![RelayStep::PlaceFile { transfer: id.0.into(), path, name }])
    }

    /// The app put a file where it belongs, or couldn't. This counts even once the connection is over.
    pub fn placed(&mut self, result: PlaceResult) -> Steps {
        // Nobody else may have the file until this is written down.
        let Some((claim, receipt)) = self.incoming.placing.take() else { return Ok(Vec::new()) };
        let id = claim.id();
        let transfer = self.incoming.find(id)?.ok_or(RelayProblem::Offline)?;
        let mut steps = match result {
            PlaceResult::Done => {
                self.incoming.transfers.end(&transfer, TransferState::Delivered, Some(&receipt)).map_err(stored)?;
                self.incoming.offers.remove(&id);
                self.incoming.note(id, AtRelay::Over)?;
                vec![RelayStep::TransfersChanged, self.answer(id, receipt)]
            }
            PlaceResult::Unavailable => vec![self.release(id)],
            PlaceResult::DiskFull => {
                self.incoming.transfers.delete_file(Direction::Receiving, id);
                self.is_full(id)?
            }
            PlaceResult::Damaged => {
                self.incoming.transfers.delete_file(Direction::Receiving, id);
                self.fail(id, Problem::Damaged)?
            }
        };
        drop(claim);
        steps.extend(self.start_next()?);
        Ok(steps)
    }

    /// What arrived can't be used, or couldn't be written.
    fn spoiled(&mut self, id: TransferId, error: FileError) -> Steps {
        // Otherwise the next try would go on in the file that's deleted here.
        if let Some(arriving) = &mut self.incoming.arriving {
            arriving.claim.take();
        }
        let mut steps = self.stop_download();
        steps.extend(self.take_back_download(id));
        self.incoming.transfers.delete_file(Direction::Receiving, id);
        if error == FileError::NoSpace {
            steps.extend(self.is_full(id)?);
        } else {
            let times = self.incoming.damaged.entry(id).or_default();
            *times += 1;
            // Perhaps only on the way.
            steps.extend(if *times < MAX_DAMAGED { self.open_offer(id).into_iter().collect() } else { self.fail(id, Problem::Damaged)? });
        }
        steps.extend(self.start_next()?);
        Ok(steps)
    }

    /// The disk is full. The relay keeps the file, and it's tried again later.
    fn is_full(&mut self, id: TransferId) -> Steps {
        self.incoming.offers.remove(&id);
        self.incoming.later.insert(id, (unix_now(), FULL_SECONDS));
        let failed = TransferState::Failed(Problem::NoSpace);
        if let Some(known) = self.incoming.find(id)?.filter(|known| known.state.can_become(failed)) {
            self.incoming.transfers.end(&known, failed, None).map_err(stored)?;
        }
        Ok(vec![RelayStep::TransfersChanged, self.release(id)])
    }

    /// Tells the sender that this device can't save a file. That ends it at the relay.
    pub fn fail(&mut self, id: TransferId, problem: Problem) -> Steps {
        let Some(offer) = self.incoming.offers.remove(&id) else { return Ok(Vec::new()) };
        let receipt = write_receipt(&offer, self.me, Outcome::Failed(problem), unix_now(), &*self.signer).ok_or(RelayProblem::Offline)?;
        let failed = TransferState::Failed(problem);
        let mut steps = Vec::new();
        if let Some(known) = self.incoming.find(id)?.filter(|known| known.state.can_become(failed)) {
            self.incoming.transfers.end(&known, failed, None).map_err(stored)?;
            self.incoming.note(id, AtRelay::Over)?;
            steps.push(RelayStep::TransfersChanged);
        }
        steps.push(self.answer(id, receipt));
        Ok(steps)
    }

    /// The relay no longer has a transfer, and this device never answered it. If the relay doesn't
    /// know that it ended, it lost it, and the sender may bring it again.
    fn is_gone(&mut self, id: TransferId, has_ended: bool) -> Steps {
        let mut steps = if self.is_arriving(id) { self.stop_download() } else { Vec::new() };
        self.incoming.offers.remove(&id);
        self.incoming.queue.retain(|(queued, _)| *queued != id);
        let Some(known) = self.incoming.find(id)? else { return Ok(steps) };
        // Only the relay says so, and it can be wrong. The sender can still offer it directly, so this
        // doesn't end the transfer. Its time does.
        let at_relay = if has_ended { AtRelay::Over } else { AtRelay::Nothing };
        if !has_ended {
            self.incoming.asked.remove(&id);
        }
        if known.at_relay != at_relay {
            self.incoming.note(id, at_relay)?;
            steps.push(RelayStep::TransfersChanged);
        }
        Ok(steps)
    }

    fn stop_download(&mut self) -> Vec<RelayStep> {
        self.incoming.arriving = None;
        let is_download = |purpose: &Purpose| matches!(purpose, Purpose::Incoming(InboxPurpose::Download(_)));
        let number = self.asked.iter().find(|(_, purpose)| is_download(purpose)).map(|(number, _)| *number);
        number.inspect(|number| drop(self.asked.remove(number))).map(|number| RelayStep::Stop { number }).into_iter().collect()
    }

    fn repeat(&mut self, known: &Transfer) -> Steps {
        self.incoming.asked.insert(known.id);
        self.incoming.note(known.id, AtRelay::Over)?;
        let receipt = self.incoming.transfers.store.lock().receipt(Direction::Receiving, known.id).map_err(stored)?;
        Ok(receipt.map(|receipt| self.answer(known.id, receipt)).into_iter().collect())
    }

    fn answer(&mut self, id: TransferId, receipt: Vec<u8>) -> RelayStep {
        self.ask(Purpose::Incoming(InboxPurpose::Receipt), ("POST", format!("{}/receipt", transfer_path(id)), receipt), 0)
    }

    fn release(&mut self, id: TransferId) -> RelayStep {
        self.ask(Purpose::Incoming(InboxPurpose::Release), ("DELETE", format!("{}/claim", transfer_path(id)), Vec::new()), 0)
    }
}

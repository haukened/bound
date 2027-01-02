//! The owner's relay. The app sends the requests and hands back the answers.
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};

use bound_client::{
    DropRequest, Invite, LogAtRelay, LogFromRelay, MAX_PUSH_TOKEN_BYTES, PrekeySecret, UnreadableCode, decode_inbox, decode_relay_use,
    read_relay_code,
};
use bound_domain::{DeviceId, DropId, IdentityLog, MergeOutcome, TransferId, TransferState, signable};

use crate::{
    BoundError, BoundStore, DeviceSigner, Identity, NewPrekeySecrets, OpenedFileKey, PendingChange, PersonRelay, PlaceResult, Rest, SealedFileKey,
    SealedNoteKey, SealedOwnerSecret, Transfers,
    farewell::Farewell,
    hardware,
    nearby::{split, unix_now},
    relay_files::{FilePurpose, Files},
    relay_inbox::{InboxPurpose, Incoming},
    relay_people::{Folk, PeoplePurpose, Visit},
    rng,
    settled::RELAY,
};

/// How long the relay may hold a request while there's nothing new, in seconds.
pub(crate) const WAIT: u32 = 50;

/// Why a relay's code can't be used.
#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Error)]
pub enum RelayCodeError {
    /// Not one of Bound's. Keep scanning.
    NotBound,
    /// It needs a newer version of Bound.
    NewerVersion,
    /// The relay has a version before v0.5: "Update your relay, then make a new code".
    OlderVersion,
    /// It's for adding a device or a person.
    ForPairing,
    /// It can't be read.
    Damaged,
}

impl std::fmt::Display for RelayCodeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Debug::fmt(self, f)
    }
}

impl std::error::Error for RelayCodeError {}

/// A request to send to the relay, exactly like this. Don't follow redirects.
#[derive(Clone, PartialEq, Eq, uniffi::Record)]
pub struct RelayRequest {
    /// Hand it back with the answer.
    pub number: u32,
    /// The HTTP method.
    pub method: String,
    /// The whole address.
    pub url: String,
    /// The value of the header that `header` names.
    pub proof: String,
    /// The body, which can be empty.
    pub body: Vec<u8>,
    /// How long the relay may take on purpose, in seconds. Wait that much longer than usual.
    pub waits: u32,
    /// The name of the header for `proof`. It's `Bound-Drop` at another person's relay.
    #[uniffi(default = "Bound-Request")]
    pub header: String,
}

/// A part of a file to send to the relay, with `PUT`, from the file on disk. Don't follow redirects.
#[derive(Clone, PartialEq, Eq, uniffi::Record)]
pub struct RelayUpload {
    /// Hand it back with the answer. 0 if it was handed over to the system.
    pub number: u32,
    /// Which part it is.
    pub part: u64,
    /// How long it is.
    pub bytes: u64,
    /// The whole address.
    pub url: String,
    /// The value of the header `Bound-Part`.
    pub proof: String,
    /// Where the part is.
    pub path: String,
}

/// A part of a file to get from the relay, with `GET`. It can be asked for more than once. Don't
/// follow redirects.
#[derive(Clone, PartialEq, Eq, uniffi::Record)]
pub struct RelayDownload {
    /// Which part it is.
    pub part: u64,
    /// How long it is.
    pub bytes: u64,
    /// The whole address.
    pub url: String,
    /// The value of the header `Bound-Fetch`.
    pub proof: String,
    /// Where to move the part once all of it is here and the status is 200, replacing what's there.
    /// Move it in one go, as whatever is there counts as finished. Its folder exists.
    pub path: String,
}

/// Why the relay doesn't take a file. It can still go directly.
#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum RelayRefusal {
    /// It's larger than the relay allows.
    TooLarge,
    /// There's no room for it now.
    Full,
    /// The other person's relay takes nothing from the owner any more: they removed the owner, or changed
    /// something that this device hasn't heard of. "Not sent, no longer available".
    Gone,
}

/// Why the relay can't be used now.
#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum RelayProblem {
    /// It can't be reached, or has a problem of its own. Try again later.
    Offline,
    /// It doesn't know this device, or doesn't let it in. Adding it again can help.
    Refused,
    /// It doesn't know this identity at all. The owner deleted it on another device, or the operator did.
    /// Only the relay says so, so nothing here may be deleted because of it. Don't add it again by itself.
    Unknown,
    /// This device's clock is wrong, or the relay's.
    WrongTime,
    /// The setup code was used or is too old.
    CodeUsed,
    /// The relay has a version before v0.5, which nothing works with any more: "Update your relay". On a
    /// connection to a person's relay, it's theirs.
    TooOld,
    /// The relay said something that makes no sense.
    Damaged,
}

/// What the app should do next.
#[derive(Clone, PartialEq, Eq, uniffi::Enum)]
pub enum RelayStep {
    /// Send this, then call `answered` or `failed`. Others can be on their way at the same time.
    Ask {
        /// The request.
        request: RelayRequest,
    },
    /// Open these and save them in the keychain, then call `save`. There may be none.
    Save {
        /// The secrets, oldest first.
        secrets: Vec<SealedOwnerSecret>,
    },
    /// Two devices made changes while apart, and only the recovery key can settle it. Call
    /// `note_conflict`.
    Conflict,
    /// The relay answers, and has the same list of devices.
    Connected,
    /// How much of the relay the owner's transfers use, in bytes.
    Usage {
        /// What they take.
        used: u64,
        /// What they may take.
        allowed: u64,
        /// The largest file that the relay takes.
        largest_file: u64,
    },
    /// Send this part, then call `answered` or `failed`. Call `uploaded` from time to time.
    Upload {
        /// The part.
        upload: RelayUpload,
    },
    /// Get this file, from byte `from` on, with the header `Range: bytes=<from>-` if that's not 0.
    /// Call `arrived` with what comes, in order, and `answered` with nothing at the end. If the status
    /// isn't 200, or 206 with that header, call only `answered`.
    Download {
        /// The request.
        request: RelayRequest,
        /// Where to start.
        from: u64,
    },
    /// Have the system upload these, in this order, even while the app is closed. Call
    /// `system_finished` for each.
    HandOver {
        /// The transfer.
        transfer: Vec<u8>,
        /// The parts that the relay may lack.
        uploads: Vec<RelayUpload>,
        /// When to start, in seconds since 1970. Until then, the file may go directly.
        not_before: u64,
        /// When it's of no use any more.
        expires_at: u64,
    },
    /// Have the system download these, in this order, even while the app is closed. Call
    /// `system_downloaded` for each. If there's less than `space` free on the disk, call
    /// `no_space_for` instead.
    HandOverDownloads {
        /// The transfer.
        transfer: Vec<u8>,
        /// The parts that aren't here yet.
        downloads: Vec<RelayDownload>,
        /// The relay refuses them after this, in seconds since 1970. They're prepared again then.
        valid_until: u64,
        /// How much room they need until the file is put together, in bytes.
        space: u64,
    },
    /// Have the system stop with all parts of this file, whether they're uploads or downloads.
    TakeBack {
        /// The transfer.
        transfer: Vec<u8>,
    },
    /// Stop the upload or download with this number.
    Stop {
        /// Its number.
        number: u32,
    },
    /// More of a file has gone or arrived.
    Progress {
        /// The transfer.
        transfer: Vec<u8>,
        /// Whether this device sends it.
        is_sending: bool,
        /// How much of the file.
        bytes: u64,
    },
    /// The relay doesn't take a file. It's asked again once another transfer
    /// is over, or on the next connection.
    NotTaken {
        /// The transfer.
        transfer: Vec<u8>,
        /// Why.
        refusal: RelayRefusal,
    },
    /// The list of transfers changed. Load it again.
    TransfersChanged,
    /// Open this with the agreement key, find the prekey in the keychain, and call
    /// `file_key_opened`. If the keys can't be used now, do nothing: the file waits.
    OpenFileKey {
        /// What to open.
        key: SealedFileKey,
    },
    /// A file is here and genuine. Move it to its folder with `place_file`, then call `placed`.
    PlaceFile {
        /// The transfer.
        transfer: Vec<u8>,
        /// Where it is.
        path: String,
        /// The name to give it.
        name: String,
    },
    /// Save these in the keychain, then call `publish_prekeys`.
    SavePrekeys {
        /// The keys.
        secrets: Vec<NewPrekeySecrets>,
    },
    /// The relay tells this device about files through Apple or Google from now on.
    PushTokenSaved,
    /// The relay has no token of this device any more.
    PushTokenDeleted,
    /// This relay can't tell devices about files through Apple or Google. That's normal: files come when Bound
    /// is opened.
    NoPush,
    /// Open one of these keys with the agreement key and `context` as associated data: try each until one
    /// works. Then call `note_key_opened`, also if none does, which is normal for a device that's new. If
    /// the agreement key can't be used now, do nothing: the note waits.
    OpenNoteKey {
        /// The sealed keys.
        keys: Vec<SealedNoteKey>,
        /// The HPKE associated data.
        context: Vec<u8>,
    },
    /// The list of people changed. Load it again, make new `NearbyPeople`, and call `exchange_people` on
    /// connections to own devices.
    PeopleChanged,
    /// The operator turned people off: "This relay only takes files from your own devices". All else goes
    /// on.
    PeopleOff,
    /// Somebody already has this file, or is getting it, so it can't be cancelled. Only for one that several
    /// devices could take.
    TooLate {
        /// The transfer.
        transfer: Vec<u8>,
    },
    /// Nothing is left to do at the other person's relay. Close this connection.
    Done,
    /// This connection is over. Make another later.
    Ended {
        /// Why.
        problem: RelayProblem,
    },
}

/// A code that lets the owner use a relay.
#[derive(uniffi::Object)]
pub struct RelayCode(Invite);

#[uniffi::export]
impl RelayCode {
    /// Reads a code that was scanned or pasted.
    #[uniffi::constructor]
    pub fn read(text: &str) -> Result<Arc<Self>, RelayCodeError> {
        let invite = read_relay_code(text).map_err(|error| match error {
            UnreadableCode::NotBound => RelayCodeError::NotBound,
            UnreadableCode::NewerVersion => RelayCodeError::NewerVersion,
            UnreadableCode::OlderVersion => RelayCodeError::OlderVersion,
            UnreadableCode::OtherPurpose => RelayCodeError::ForPairing,
            UnreadableCode::Damaged => RelayCodeError::Damaged,
        })?;
        Ok(Arc::new(Self(invite)))
    }

    /// The relay's address without `https://`, to show to the owner.
    pub fn name(&self) -> String {
        shown(&self.0.relay)
    }

    /// Asks the relay to let the owner in. It's safe to repeat.
    pub fn registration(&self, identity: &Identity, signer: Arc<dyn DeviceSigner>) -> Result<RelayRequest, BoundError> {
        let request = bound_client::RelayRequest::registration(&self.0, &identity.log, identity.me, unix_now(), &mut rng());
        sign(request, 0, 0, &*signer).ok_or(BoundError::Unavailable)
    }

    /// Once the relay let the owner in: starts telling the owner's other devices to use it.
    pub fn use_relay(&self, identity: &Identity, now: u64) -> Result<Arc<PendingChange>, BoundError> {
        identity.change_relay(Some(&self.0.relay), now)
    }
}

/// What the answer to a registration means: `None` if the owner is in.
#[uniffi::export]
pub fn registration_problem(status: u16, body: &[u8]) -> Option<RelayProblem> {
    match status {
        201 => None,
        // The system sent it twice. The relay says this only to an identity that it has.
        401 if body == b"replayed" => None,
        _ if is_too_old(status, body) => Some(RelayProblem::TooOld),
        _ => Some(problem(status, body)),
    }
}

#[uniffi::export]
impl Identity {
    /// The relay in use, without `https://`.
    pub fn relay(&self) -> Option<String> {
        bound_client::relay_address(&self.log, &self.secrets).map(|relay| shown(&relay))
    }

    /// Starts telling the owner's devices to stop using the relay.
    pub fn stop_using_relay(&self, now: u64) -> Result<Arc<PendingChange>, BoundError> {
        self.change_relay(None, now)
    }
}

impl Identity {
    fn change_relay(&self, relay: Option<&str>, now: u64) -> Result<Arc<PendingChange>, BoundError> {
        let secret = self.secrets.last().ok_or(BoundError::Damaged)?;
        let sealed = relay.map(|relay| bound_client::seal_relay(secret, relay.as_bytes(), &mut rng())).transpose()?;
        let change = bound_client::set_relay(&self.log, self.me, sealed, now);
        Ok(Arc::new(PendingChange {
            to_sign: signable(change.to_sign()).into_owned(),
            new_secret: None,
            rest: Mutex::new(Some(Rest { change, before: Some(self.log.clone()), me: self.me, secrets: self.secrets.clone() })),
        }))
    }
}

/// Requests to the relay for as long as the identity stays the same. Once it changed, make another.
#[derive(uniffi::Object)]
pub struct RelayConnection(Mutex<Running>);

pub(crate) struct Running {
    pub relay: String,
    pub log: IdentityLog,
    pub me: DeviceId,
    pub signer: Arc<dyn DeviceSigner>,
    /// What each request was for.
    pub asked: BTreeMap<u32, Purpose>,
    pub next: u32,
    arriving: LogFromRelay,
    /// The relay's log and this device's, before they're saved.
    merged: Option<IdentityLog>,
    conflicting: Option<IdentityLog>,
    /// Whether everything was sent once, including what the recovery key settled.
    has_sent_log: bool,
    pub is_connected: bool,
    /// The newest transfer that the relay has told of.
    newest: u64,
    pub files: Files,
    pub incoming: Incoming,
    /// `None` for the relay that the owner leaves.
    pub folk: Option<Folk>,
    /// Only for that one.
    pub farewell: Option<Farewell>,
}

pub(crate) enum Purpose {
    Inbox,
    Usage,
    SavePushToken,
    DeletePushToken,
    /// The same for Google.
    SavePushId,
    DeletePushId,
    /// More entries of the relay's log.
    ReadLog,
    /// Entries for the relay, and those to send after them.
    SendLog(Vec<Vec<u8>>),
    File(FilePurpose),
    Incoming(InboxPurpose),
    People(PeoplePurpose),
    /// A note at the relay that the owner leaves, and what it says.
    Farewell(DropId, [u8; 32]),
}

#[uniffi::export]
impl RelayConnection {
    /// Connects to the relay in use. Fails with `NotAllowed` if there's none, or if this device may
    /// not use it.
    ///
    /// It also keeps the relay's copy of the list of people, their drops and the notes up to date. Call
    /// `update_transfers` after every change to people.
    #[uniffi::constructor]
    pub fn open(identity: &Identity, signer: Arc<dyn DeviceSigner>, transfers: Arc<Transfers>) -> Result<Arc<Self>, BoundError> {
        let connection = Self::to_relay_of(identity, identity, signer.clone(), transfers.clone())?;
        let mut running = connection.lock();
        running.folk = Some(Folk::new(transfers, identity.keeper(signer), &running.relay, None));
        drop(running);
        Ok(connection)
    }

    /// Connects to another person's relay, which `Transfers::relays_to_ask` named. Fails with `Changed` if
    /// that isn't right any more, and with `NotAllowed` if this device may not use relays.
    ///
    /// It works like a connection to the owner's relay, but sends only this device's files for that person,
    /// and nothing comes from there except notes. `use_system_uploads` works as usual, with the transfers to
    /// this person that the system is busy with. Nothing is handed over before the relay has answered,
    /// because their devices have to be able to read this one's note first. In `update_transfers`, give the
    /// person's ID among those nearby if there's a connection with them. Close it on `Done`.
    #[uniffi::constructor]
    pub fn to_person(
        identity: &Identity,
        signer: Arc<dyn DeviceSigner>,
        relay: PersonRelay,
        transfers: Arc<Transfers>,
    ) -> Result<Arc<Self>, BoundError> {
        let visit = Visit::new(transfers.place(&identity.reader(), &relay)?)?;
        let address = visit.place.relay.clone();
        let folk = Folk::new(transfers.clone(), identity.keeper(signer.clone()), &address, Some(visit));
        Self::new(address, identity, signer, transfers, Some(folk))
    }

    /// Connects to the relay that was in use `before`, to leave word there that it isn't any more. The
    /// owner's other devices and people then read there which one is, or that there's none. Close it on
    /// `Connected`: it's done then. If it ends before that, try again later. `Identity::relays_left` names
    /// the relays.
    #[uniffi::constructor]
    pub fn leave(before: &Identity, identity: &Identity, signer: Arc<dyn DeviceSigner>, transfers: Arc<Transfers>) -> Result<Arc<Self>, BoundError> {
        let connection = Self::to_relay_of(before, identity, signer.clone(), transfers.clone())?;
        let mut running = connection.lock();
        running.farewell = Some(Farewell::new(transfers, identity.keeper(signer), &running.relay));
        drop(running);
        Ok(connection)
    }

    /// What to do first.
    pub fn start(&self) -> Vec<RelayStep> {
        let mut running = self.lock();
        if let Some(visit) = running.folk.as_ref().and_then(|folk| folk.visit.as_ref()) {
            running.files.transfers.visits().note_tried(visit.drop, unix_now(), false);
            return running.ask_about_drop(0).into_iter().collect();
        }
        vec![running.ask_inbox(0)]
    }

    /// Asks how much of the relay is in use.
    pub fn ask_usage(&self) -> Vec<RelayStep> {
        vec![self.lock().ask(Purpose::Usage, ("GET", "/v2/usage".into(), Vec::new()), 0)]
    }

    /// Has the relay tell this device about files through Apple. Call on `Connected` with the bytes
    /// that Apple gave the app, whenever they changed and at least every 30 days. `PushTokenSaved` or
    /// `NoPush` follows.
    pub fn save_push_token(&self, token: &[u8]) -> Result<Vec<RelayStep>, BoundError> {
        if token.is_empty() || token.len() > MAX_PUSH_TOKEN_BYTES {
            return Err(BoundError::Invalid);
        }
        let mut running = self.lock();
        let path = bound_client::push_path(running.me);
        let what = ("PUT", path, bound_client::encode_push_token(token));
        Ok(vec![running.ask(Purpose::SavePushToken, what, 0)])
    }

    /// Has the relay forget how to reach this device, such as when the owner turned notifications
    /// off, or before leaving the relay. `PushTokenDeleted` follows.
    pub fn delete_push_token(&self) -> Vec<RelayStep> {
        let mut running = self.lock();
        let what = ("DELETE", bound_client::push_path(running.me), Vec::new());
        vec![running.ask(Purpose::DeletePushToken, what, 0)]
    }

    /// Uploads and asks for whatever is new in the list of transfers. Call on `Connected`, and after
    /// the owner did something or another device came near or went. `nearby` are the devices that
    /// files can go to directly, and the people. They get a head start of two minutes.
    pub fn update_transfers(&self, nearby: Vec<Vec<u8>>) -> Vec<RelayStep> {
        let mut running = self.lock();
        running.files.nearby = Some(nearby.into_iter().filter_map(|id| id.try_into().ok()).collect());
        running.work().unwrap_or_else(|problem| running.end(problem))
    }

    /// Leaves uploads to the system, which has these transfers already. Call before
    /// `update_transfers`. That then works even before the relay has answered.
    pub fn use_system_uploads(&self, busy_with: Vec<Vec<u8>>) {
        let ids = busy_with.into_iter().filter_map(|id| Some(TransferId(id.try_into().ok()?)));
        self.lock().files.by_system = Some(ids.collect());
    }

    /// The system is done with a part. `status` is missing if there was no answer. `left` is how many
    /// parts of the same file it still has.
    pub fn system_finished(&self, transfer: Vec<u8>, part: u64, status: Option<u16>, body: &[u8], left: u32) -> Vec<RelayStep> {
        let Ok(id) = transfer.try_into().map(TransferId) else { return Vec::new() };
        let mut running = self.lock();
        running.system_finished(id, part, status, body, left).unwrap_or_else(|problem| running.end(problem))
    }

    /// Leaves downloads to the system, which is busy with these transfers already. Call before
    /// anything else, and only where the system can go on while the app is closed.
    ///
    /// - A file that the owner wants comes as one `HandOverDownloads`, never as `Download`. For each
    ///   part that ends, move it to its `path` first, then call `system_downloaded`.
    /// - The app can be closed in between. Moving the part is enough then. The next connection finds
    ///   it in `update_transfers`, even without an answer from the relay, and asks for whatever is
    ///   missing.
    /// - Parts are decrypted in order as they come, and deleted. Then `PlaceFile` follows as usual.
    ///   If the file can't be put in its place now, it's kept, and comes again on the next connection.
    /// - There's no `Progress`, as only the system knows how far it is.
    pub fn use_system_downloads(&self, busy_with: Vec<Vec<u8>>) {
        let ids = busy_with.into_iter().filter_map(|id| Some(TransferId(id.try_into().ok()?)));
        self.lock().incoming.by_system = Some(ids.collect());
    }

    /// The system is done with a part. `status` is missing if there was no answer. `left` is how many
    /// parts of the same file it still has.
    pub fn system_downloaded(&self, transfer: Vec<u8>, part: u64, status: Option<u16>, left: u32) -> Vec<RelayStep> {
        let Ok(id) = transfer.try_into().map(TransferId) else { return Vec::new() };
        let mut running = self.lock();
        running.system_downloaded(id, part, status, left).unwrap_or_else(|problem| running.end(problem))
    }

    /// There's too little room for a file. Deletes what's here of it, and leaves it at the relay. It
    /// counts as failed, and is offered again after an hour or on the next connection.
    pub fn no_space_for(&self, transfer: Vec<u8>) -> Vec<RelayStep> {
        let Ok(id) = transfer.try_into().map(TransferId) else { return Vec::new() };
        let mut running = self.lock();
        running.no_space_for(id).unwrap_or_else(|problem| running.end(problem))
    }

    /// What to do first if only one transfer matters, instead of `start`. For a process that has
    /// little memory or time, such as the one that shows notifications, or one that the owner's
    /// answer to a notification has woken.
    ///
    /// Call `use_system_downloads` before this. It asks for the offer, then come `OpenFileKey` and
    /// `TransfersChanged`, and `Transfers::received` has the name, size and type. If the owner wants
    /// the file, by `file_key_opened` or by `Transfers::accept` and then `update_transfers`,
    /// `HandOverDownloads` follows. If it was declined, the relay hears of that. Nothing of the file
    /// itself is read here. It's done when no request is open.
    pub fn start_with(&self, transfer: Vec<u8>) -> Vec<RelayStep> {
        let Ok(id) = transfer.try_into().map(TransferId) else { return Vec::new() };
        vec![self.lock().ask_about(id)]
    }

    /// This much of a part has gone.
    pub fn uploaded(&self, number: u32, bytes: u64) -> Vec<RelayStep> {
        self.lock().progress(number, bytes).into_iter().collect()
    }

    /// The keychain has everything from `SavePrekeys`.
    pub fn publish_prekeys(&self) -> Vec<RelayStep> {
        let mut running = self.lock();
        running.publish_prekeys().unwrap_or_else(|problem| running.end(problem))
    }

    /// Some of a file arrived.
    pub fn arrived(&self, number: u32, bytes: &[u8]) -> Vec<RelayStep> {
        let mut running = self.lock();
        running.arrived(number, bytes).unwrap_or_else(|problem| running.end(problem))
    }

    /// The answer to `OpenFileKey`, as for a direct connection.
    pub fn file_key_opened(&self, transfer: Vec<u8>, opened: Option<OpenedFileKey>, save_automatically: bool) -> Result<Vec<RelayStep>, BoundError> {
        let id = TransferId(transfer.try_into().map_err(|_| BoundError::Invalid)?);
        // Bound finds those for people itself.
        let prekey = opened.as_ref().filter(|opened| !opened.prekey.is_empty());
        let prekey = prekey.map(|opened| opened.prekey.as_slice().try_into().map(PrekeySecret)).transpose();
        let prekey = prekey.map_err(|_| BoundError::Invalid)?;
        let found = opened.as_ref().map(|opened| (opened.inner.as_slice(), prekey));
        let wanted = if save_automatically { TransferState::Accepted } else { TransferState::Waiting };
        let mut running = self.lock();
        Ok(running.opened(id, found, wanted).unwrap_or_else(|problem| running.end(problem)))
    }

    /// The answer to `OpenNoteKey`: the 32 bytes that were inside, or `None` if none of them opened.
    pub fn note_key_opened(&self, key: Option<Vec<u8>>) -> Vec<RelayStep> {
        let mut running = self.lock();
        running.note_opened(key.as_deref()).unwrap_or_else(|problem| running.end(problem))
    }

    /// The answer to `PlaceFile`. Always give it, even if the connection is over.
    pub fn placed(&self, result: PlaceResult) -> Vec<RelayStep> {
        let mut running = self.lock();
        running.placed(result).unwrap_or_else(|problem| running.end(problem))
    }

    /// Ends the connection, so that others can go on with what was arriving.
    pub fn close(&self) {
        self.lock().end(RelayProblem::Offline);
    }

    /// The relay answered a request or an upload.
    pub fn answered(&self, number: u32, status: u16, body: &[u8]) -> Vec<RelayStep> {
        let mut running = self.lock();
        let Some(purpose) = running.asked.remove(&number) else { return Vec::new() };
        running.answered(purpose, status, body).unwrap_or_else(|problem| running.end(problem))
    }

    /// There was no answer to a request or an upload.
    pub fn failed(&self, number: u32) -> Vec<RelayStep> {
        let mut running = self.lock();
        if running.asked.remove(&number).is_some() { running.end(RelayProblem::Offline) } else { Vec::new() }
    }

    /// The keychain has everything from `Save`. Saves the log. Load the identity afterwards, and
    /// make a new connection.
    pub fn save(&self, store: &BoundStore) -> Result<(), BoundError> {
        let mut running = self.lock();
        let Some(log) = running.merged.take() else { return Ok(()) };
        Ok(bound_client::save_identity(&mut *store.lock(), Some(&running.log), &log)?)
    }

    /// Keeps the other version of the log for the owner to look at. Call on `Conflict`.
    pub fn note_conflict(&self, store: &BoundStore) -> Result<(), BoundError> {
        let running = self.lock();
        let Some(other) = &running.conflicting else { return Ok(()) };
        Ok(bound_client::save_conflicting(&mut *store.lock(), other)?)
    }
}

/// Only for the engine, which is in Rust itself.
impl RelayConnection {
    /// Has the relay tell this device about files through Google. `save_push_token` has the rules.
    pub fn save_push_id(&self, id: &str) -> Result<Vec<RelayStep>, BoundError> {
        if id.is_empty() || id.len() > MAX_PUSH_TOKEN_BYTES {
            return Err(BoundError::Invalid);
        }
        let mut running = self.lock();
        let what = ("PUT", bound_client::google_push_path(running.me), bound_client::encode_push_token(id.as_bytes()));
        Ok(vec![running.ask(Purpose::SavePushId, what, 0)])
    }

    /// Has the relay forget that. `NoPush` follows if it can't use Google at all, and otherwise `PushTokenDeleted`, also
    /// if it had none.
    pub fn delete_push_id(&self) -> Vec<RelayStep> {
        let mut running = self.lock();
        let what = ("DELETE", bound_client::google_push_path(running.me), Vec::new());
        vec![running.ask(Purpose::DeletePushId, what, 0)]
    }
}

impl RelayConnection {
    fn to_relay_of(
        before: &Identity,
        identity: &Identity,
        signer: Arc<dyn DeviceSigner>,
        transfers: Arc<Transfers>,
    ) -> Result<Arc<Self>, BoundError> {
        let relay = bound_client::relay_address(&before.log, &before.secrets).ok_or(BoundError::NotAllowed)?;
        if !identity.log.active(&identity.me).is_some_and(|me| me.policy.may_use_relay) {
            return Err(BoundError::NotAllowed);
        }
        Self::new(relay, identity, signer, transfers, None)
    }

    fn new(
        relay: String,
        identity: &Identity,
        signer: Arc<dyn DeviceSigner>,
        transfers: Arc<Transfers>,
        folk: Option<Folk>,
    ) -> Result<Arc<Self>, BoundError> {
        if !identity.log.active(&identity.me).is_some_and(|me| me.policy.may_use_relay) {
            return Err(BoundError::NotAllowed);
        }
        let files = Files::new(transfers.clone());
        Ok(Arc::new(Self(Mutex::new(Running {
            relay,
            log: identity.log.clone(),
            me: identity.me,
            signer,
            asked: BTreeMap::new(),
            next: 1,
            arriving: LogFromRelay::default(),
            merged: None,
            conflicting: None,
            has_sent_log: false,
            is_connected: false,
            newest: 0,
            files,
            incoming: Incoming::new(transfers),
            folk,
            farewell: None,
        }))))
    }

    fn lock(&self) -> MutexGuard<'_, Running> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Running {
    /// Ends it. Answers that still come are ignored.
    fn end(&mut self, problem: RelayProblem) -> Vec<RelayStep> {
        self.asked.clear();
        self.incoming.stop();
        match self.folk.as_ref().map(|folk| folk.visit.as_ref()) {
            Some(Some(visit)) if matches!(problem, RelayProblem::Refused | RelayProblem::TooOld) => {
                self.files.transfers.visits().note_tried(visit.drop, unix_now(), true);
            }
            Some(None) => self.files.transfers.forget_claims(RELAY),
            _ => {}
        }
        vec![RelayStep::Ended { problem }]
    }

    pub(crate) fn ask(&mut self, purpose: Purpose, what: (&'static str, String, Vec<u8>), waits: u32) -> RelayStep {
        let number = self.next;
        self.next += 1;
        if let Some(visit) = self.folk.as_ref().and_then(|folk| folk.visit.as_ref()) {
            let Ok(request) = DropRequest::new(&self.relay, &visit.key, what, unix_now(), &mut rng()) else {
                return RelayStep::Ended { problem: RelayProblem::Damaged };
            };
            self.asked.insert(number, purpose);
            let DropRequest { relay, method, path, body, header } = request;
            let (url, name) = (format!("{relay}{path}"), "Bound-Drop".into());
            return RelayStep::Ask { request: RelayRequest { number, method: method.into(), url, proof: header, body, waits, header: name } };
        }
        let request = bound_client::RelayRequest::new(&self.relay, &self.log, self.me, what, unix_now(), &mut rng());
        match sign(request, number, waits, &*self.signer) {
            Some(request) => {
                self.asked.insert(number, purpose);
                RelayStep::Ask { request }
            }
            // The keys can't be used before the first unlock.
            None => RelayStep::Ended { problem: RelayProblem::Offline },
        }
    }

    pub(crate) fn ask_inbox(&mut self, wait: u32) -> RelayStep {
        let path = format!("/v2/inbox?after={}&wait={wait}", self.newest);
        self.ask(Purpose::Inbox, ("GET", path, Vec::new()), wait)
    }

    fn read_log(&mut self) -> RelayStep {
        let path = format!("{}?from={}", bound_client::log_path(&self.log), self.arriving.next());
        self.ask(Purpose::ReadLog, ("GET", path, Vec::new()), 0)
    }

    fn send_log(&mut self, mut runs: Vec<Vec<u8>>) -> RelayStep {
        self.has_sent_log = true;
        if runs.is_empty() {
            return self.ask_inbox(0);
        }
        let first = runs.remove(0);
        self.ask(Purpose::SendLog(runs), ("POST", bound_client::log_path(&self.log), first), 0)
    }

    fn answered(&mut self, purpose: Purpose, status: u16, body: &[u8]) -> Result<Vec<RelayStep>, RelayProblem> {
        if self.is_visiting() && (status, body) == (401, b"removed") {
            return self.drop_is_gone();
        }
        // The body of an answer about a file isn't always here. But something else is asked before.
        if !matches!(purpose, Purpose::File(_) | Purpose::Incoming(_)) && is_too_old(status, body) {
            return Err(RelayProblem::TooOld);
        }
        let purpose = match purpose {
            Purpose::People(purpose) => return self.people_answered(purpose, status, body),
            Purpose::File(purpose) => return self.file_answered(purpose, status, body),
            Purpose::Incoming(purpose) => return self.inbox_answered(purpose, status, body),
            Purpose::Farewell(drop, said) => return self.farewell_answered((drop, said), status, body),
            other => other,
        };
        if !(200..300).contains(&status) {
            // The relay may not have heard yet that the recovery key brought this device back. Entries
            // need no proof but their own signatures.
            if matches!(purpose, Purpose::Inbox) && (status, body) == (401, b"unauthorized") && !self.has_sent_log {
                return Ok(vec![self.send_log(bound_client::whole_log(&self.log, None))]);
            }
            if status == 404 {
                match purpose {
                    Purpose::SavePushToken | Purpose::SavePushId | Purpose::DeletePushId => return Ok(vec![RelayStep::NoPush]),
                    Purpose::DeletePushToken => return Ok(vec![RelayStep::PushTokenDeleted]),
                    _ => {}
                }
            }
            if matches!(purpose, Purpose::SendLog(_)) && (status, body) == (404, b"not_found") {
                return Err(RelayProblem::Unknown);
            }
            // The relay's log changed since it was last read. The next connection reads it again.
            let is_behind = matches!(purpose, Purpose::SendLog(_)) && status == 409;
            return Err(if is_behind { RelayProblem::Offline } else { problem(status, body) });
        }
        let step = match purpose {
            Purpose::File(_) | Purpose::Incoming(_) | Purpose::People(_) | Purpose::Farewell(..) => return Ok(Vec::new()),
            Purpose::Usage => {
                let about = decode_relay_use(body).map_err(|_| RelayProblem::Damaged)?;
                RelayStep::Usage { used: about.used, allowed: about.allowed, largest_file: about.largest_file }
            }
            Purpose::SavePushToken | Purpose::SavePushId => RelayStep::PushTokenSaved,
            Purpose::DeletePushToken | Purpose::DeletePushId => RelayStep::PushTokenDeleted,
            Purpose::SendLog(rest) => self.send_log(rest),
            Purpose::ReadLog => {
                if !self.arriving.add(body).map_err(|_| RelayProblem::Damaged)? {
                    return Ok(vec![self.read_log()]);
                }
                let merged = core::mem::take(&mut self.arriving).merge(&self.log, self.me).map_err(|_| RelayProblem::Damaged)?;
                match merged.outcome {
                    MergeOutcome::Extended | MergeOutcome::Replaced => {
                        self.merged = Some(merged.log);
                        RelayStep::Save { secrets: merged.sealed_secrets.into_iter().filter_map(split).collect() }
                    }
                    MergeOutcome::Conflict => {
                        self.conflicting = Some(merged.theirs);
                        RelayStep::Conflict
                    }
                    _ if self.has_sent_log => return Err(RelayProblem::Damaged),
                    _ => self.send_log(bound_client::whole_log(&self.log, None)),
                }
            }
            Purpose::Inbox => {
                let (mut inbox, mut people, any) = decode_inbox(body).map_err(|_| RelayProblem::Damaged)?;
                match bound_client::compare_with_relay(&self.log, inbox.log, !self.has_sent_log) {
                    LogAtRelay::Different => self.read_log(),
                    LogAtRelay::Behind(runs) => self.send_log(runs),
                    LogAtRelay::Same => {
                        if let Some(step) = self.say_farewell()? {
                            return Ok(vec![step]);
                        }
                        self.newest = self.newest.max(inbox.newest);
                        inbox.waiting.extend(any.waiting);
                        people.settled.extend(any.settled);
                        let mut steps = vec![self.ask_inbox(WAIT)];
                        if !core::mem::replace(&mut self.is_connected, true) {
                            steps.insert(0, RelayStep::Connected);
                        }
                        // The owner leaves this relay, and all is said.
                        if self.farewell.is_some() {
                            return Ok(steps);
                        }
                        steps.extend(self.look_at_people(people)?);
                        steps.extend(self.look(&inbox)?);
                        return Ok(steps);
                    }
                }
            }
        };
        Ok(vec![step])
    }
}

/// Whether a relay from before v0.5 answered: it knows none of these addresses. Later ones always say why.
pub(crate) fn is_too_old(status: u16, body: &[u8]) -> bool {
    status == 404 && body.is_empty()
}

pub(crate) fn problem(status: u16, body: &[u8]) -> RelayProblem {
    match (status, body) {
        (401, b"wrong_time") => RelayProblem::WrongTime,
        // The connection broke off, and the system sent the same request once more.
        (401, b"replayed") => RelayProblem::Offline,
        (403, b"bad_invite") => RelayProblem::CodeUsed,
        (401 | 403 | 404, _) => RelayProblem::Refused,
        (429 | 500.., _) => RelayProblem::Offline,
        _ => RelayProblem::Damaged,
    }
}

pub(crate) fn shown(relay: &str) -> String {
    relay.strip_prefix("https://").unwrap_or(relay).into()
}

pub(crate) fn sign(request: bound_client::RelayRequest, number: u32, waits: u32, signer: &dyn DeviceSigner) -> Option<RelayRequest> {
    let signature = hardware::sign(signer, request.to_sign())?;
    let (url, proof) = (format!("{}{}", request.relay, request.path), request.header(&signature));
    Some(RelayRequest { number, method: request.method.into(), url, proof, body: request.body, waits, header: "Bound-Request".into() })
}

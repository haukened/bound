//! A relay in memory, and devices that sign what they say to it.
use std::{
    cell::RefCell,
    collections::BTreeMap,
    rc::Rc,
    sync::{Arc, OnceLock},
};

use bound_domain::*;
use bound_relay_core::*;
use bound_wire::*;
use ml_dsa::{
    MlDsa65, SigningKey,
    signature::{Keypair as _, Signer as _},
};
use sha2::{Digest, Sha256};

pub const NOW: u64 = 1_800_000_000;
pub const MIB: u64 = 1024 * 1024;
pub const ADDRESS: &str = "https://relay.example";

#[derive(Default)]
pub struct Memory {
    logs: BTreeMap<EntryHash, (Arc<IdentityLog>, [u8; 32])>,
    invites: BTreeMap<[u8; 32], u64>,
    transfers: BTreeMap<TransferId, Transfer>,
    prekeys: BTreeMap<PrekeysOf, Prekeys>,
    tokens: BTreeMap<(EntryHash, DeviceId), PushToken>,
    pushes: BTreeMap<(TransferId, DeviceId), Push>,
    people: BTreeMap<EntryHash, ([u8; 32], Vec<u8>)>,
    drops: BTreeMap<DropId, DropBox>,
    notes: BTreeMap<(DropId, bool, NoteSlot), (Note, Vec<u8>)>,
    number: u64,
}

impl Memory {
    /// How many records of each kind there are.
    pub fn sizes(&self) -> [usize; 9] {
        let (people, drops, notes) = (self.people.len(), self.drops.len(), self.notes.len());
        let (logs, invites, transfers) = (self.logs.len(), self.invites.len(), self.transfers.len());
        [logs, invites, transfers, self.prekeys.len(), self.tokens.len(), self.pushes.len(), people, drops, notes]
    }

    fn answered(&self, is_one: impl Fn(&Transfer) -> bool, after: u64, most: usize) -> Result<Vec<Transfer>, StoreError> {
        let was_answered = |t: &&Transfer| t.end.as_ref().is_some_and(|end| end.at > after && matches!(end.how, How::Answered(_)));
        let mut found: Vec<_> = self.transfers.values().filter(was_answered).filter(|t| is_one(t)).cloned().collect();
        found.sort_by_key(|t| std::cmp::Reverse(t.end.as_ref().unwrap().at));
        found.truncate(most);
        Ok(found)
    }
}

impl RelayStore for Memory {
    fn log(&self, identity: EntryHash) -> Result<Option<Arc<IdentityLog>>, StoreError> {
        Ok(self.logs.get(&identity).map(|(log, _)| log.clone()))
    }
    fn save_log(&mut self, log: &IdentityLog, recovery: [u8; 32]) -> Result<(), StoreError> {
        *self.logs.get_mut(&log.id()).ok_or(StoreError)? = (Arc::new(log.clone()), recovery);
        Ok(())
    }
    fn identity_with(&self, recovery: [u8; 32]) -> Result<Option<EntryHash>, StoreError> {
        Ok(self.logs.iter().find(|(_, (_, hash))| *hash == recovery).map(|(id, _)| *id))
    }
    fn add_invite(&mut self, code: [u8; 32], expires_at: u64) -> Result<(), StoreError> {
        self.invites.insert(code, expires_at);
        Ok(())
    }
    fn has_invite(&self, code: [u8; 32], now: u64) -> Result<bool, StoreError> {
        Ok(self.invites.get(&code).is_some_and(|end| *end > now))
    }
    fn register(&mut self, code: [u8; 32], now: u64, log: &IdentityLog, recovery: [u8; 32]) -> Result<bool, StoreError> {
        let valid = self.has_invite(code, now)?;
        if valid {
            self.invites.remove(&code);
            self.logs.insert(log.id(), (Arc::new(log.clone()), recovery));
        }
        Ok(valid)
    }
    fn remove_identity(&mut self, identity: EntryHash) -> Result<Vec<TransferId>, StoreError> {
        let theirs: Vec<_> = self.transfers.values().filter(|t| t.preamble.recipient == identity).map(|t| t.preamble.transfer).collect();
        self.transfers.retain(|id, _| !theirs.contains(id));
        self.pushes.retain(|(id, _), _| !theirs.contains(id));
        self.logs.remove(&identity);
        self.prekeys.retain(|whose, _| whose.identity != identity);
        self.tokens.retain(|(owner, _), _| *owner != identity);
        self.people.remove(&identity);
        self.notes.retain(|(id, ..), _| self.drops[id].owner != identity);
        self.drops.retain(|_, drop| drop.owner != identity);
        Ok(theirs)
    }
    fn overwrite_removed(&mut self) -> Result<(), StoreError> {
        Ok(())
    }
    fn transfer(&self, id: TransferId) -> Result<Option<Transfer>, StoreError> {
        Ok(self.transfers.get(&id).cloned())
    }
    fn open_transfers(&self) -> Result<Vec<Transfer>, StoreError> {
        Ok(self.transfers.values().filter(|t| t.end.is_none()).cloned().collect())
    }
    fn answered_from_people(&self, identity: EntryHash, after: u64, most: usize) -> Result<Vec<Transfer>, StoreError> {
        self.answered(|t| t.preamble.recipient == identity && t.preamble.sender.device().is_none(), after, most)
    }
    fn answered_for_any(&self, identity: EntryHash, after: u64, most: usize) -> Result<Vec<Transfer>, StoreError> {
        self.answered(|t| t.preamble.recipient == identity && t.preamble.sender.is_for_any(), after, most)
    }
    fn ended_of(&self, sender: Sender) -> Result<u64, StoreError> {
        Ok(self.transfers.values().filter(|t| t.preamble.sender.bytes() == sender.bytes() && t.end.is_some()).count() as u64)
    }
    fn forget_transfer(&mut self, id: TransferId) -> Result<(), StoreError> {
        self.transfers.remove(&id);
        Ok(())
    }
    fn save_transfer(&mut self, transfer: &Transfer) -> Result<(), StoreError> {
        self.transfers.insert(transfer.preamble.transfer, transfer.clone());
        Ok(())
    }
    fn next_number(&mut self) -> Result<u64, StoreError> {
        self.number += 1;
        Ok(self.number)
    }
    fn forget(&mut self, ended: u64, now: u64) -> Result<(), StoreError> {
        self.transfers.retain(|_, t| t.preamble.expires_at >= now || t.end.as_ref().is_none_or(|end| end.at >= ended));
        self.invites.retain(|_, end| *end > now);
        self.drops.retain(|_, drop| drop.deleted_at.is_none_or(|at| at >= ended));
        Ok(())
    }
    fn save_prekeys(&mut self, whose: &PrekeysOf, prekeys: &Prekeys) -> Result<(), StoreError> {
        self.prekeys.insert(*whose, prekeys.clone());
        Ok(())
    }
    fn prekeys(&self, whose: &PrekeysOf) -> Result<Option<Prekeys>, StoreError> {
        Ok(self.prekeys.get(whose).cloned())
    }
    fn remove_prekeys(&mut self, identity: EntryHash, device: DeviceId) -> Result<(), StoreError> {
        self.prekeys.retain(|whose, _| whose.identity != identity || whose.from != device && whose.sender != device);
        Ok(())
    }
    fn save_push_token(&mut self, identity: EntryHash, device: DeviceId, token: &PushToken) -> Result<(), StoreError> {
        self.tokens.insert((identity, device), token.clone());
        Ok(())
    }
    fn push_token(&self, identity: EntryHash, device: DeviceId) -> Result<Option<PushToken>, StoreError> {
        Ok(self.tokens.get(&(identity, device)).cloned())
    }
    fn remove_push_token(&mut self, identity: EntryHash, device: DeviceId) -> Result<(), StoreError> {
        self.tokens.remove(&(identity, device));
        Ok(())
    }
    fn save_push(&mut self, push: &Push) -> Result<(), StoreError> {
        self.pushes.insert((push.transfer, push.device), *push);
        Ok(())
    }
    fn push(&self, transfer: TransferId, device: DeviceId) -> Result<Option<Push>, StoreError> {
        Ok(self.pushes.get(&(transfer, device)).copied())
    }
    fn next_push(&self, service: Service) -> Result<Option<Push>, StoreError> {
        Ok(self.pushes.values().filter(|push| push.service == service && push.sent_at.is_none()).min_by_key(|push| push.due).copied())
    }
    fn pushes_sent(&self, identity: EntryHash, device: DeviceId, after: u64) -> Result<u64, StoreError> {
        let is_recent = |push: &&Push| (push.identity, push.device) == (identity, device) && push.sent_at.is_some_and(|at| at > after);
        Ok(self.pushes.values().filter(is_recent).count() as u64)
    }
    fn transfers_pushed(&self, sender: Sender, except: TransferId, after: u64) -> Result<u64, StoreError> {
        let is_one = |push: &&Push| {
            let is_theirs = self.transfers.get(&push.transfer).is_some_and(|t| t.preamble.sender == sender);
            is_theirs && push.transfer != except && push.sent_at.is_some_and(|at| at > after)
        };
        let found: std::collections::BTreeSet<_> = self.pushes.values().filter(is_one).map(|push| push.transfer).collect();
        Ok(found.len() as u64)
    }
    fn remove_push(&mut self, transfer: TransferId, device: DeviceId) -> Result<(), StoreError> {
        self.pushes.remove(&(transfer, device));
        Ok(())
    }
    fn forget_pushes(&mut self, saved: u64, sent: u64) -> Result<(), StoreError> {
        self.tokens.retain(|_, token| token.saved_at >= saved);
        self.pushes.retain(|_, push| push.sent_at.is_none_or(|at| at >= sent));
        Ok(())
    }
    fn people_hash(&self, identity: EntryHash) -> Result<Option<[u8; 32]>, StoreError> {
        Ok(self.people.get(&identity).map(|(hash, _)| *hash))
    }
    fn people(&self, identity: EntryHash) -> Result<Option<Vec<u8>>, StoreError> {
        Ok(self.people.get(&identity).map(|(_, list)| list.clone()))
    }
    fn save_people(&mut self, identity: EntryHash, hash: [u8; 32], list: &[u8]) -> Result<(), StoreError> {
        self.people.insert(identity, (hash, list.into()));
        Ok(())
    }
    fn drop_box(&self, id: DropId) -> Result<Option<DropBox>, StoreError> {
        Ok(self.drops.get(&id).cloned())
    }
    fn drops_of(&self, identity: EntryHash) -> Result<Vec<DropBox>, StoreError> {
        Ok(self.drops.values().filter(|drop| drop.owner == identity && drop.deleted_at.is_none()).cloned().collect())
    }
    fn save_drop(&mut self, drop: &DropBox) -> Result<(), StoreError> {
        if drop.deleted_at.is_some() {
            self.notes.retain(|(id, ..), _| *id != drop.id);
        }
        self.drops.insert(drop.id, drop.clone());
        Ok(())
    }
    fn notes(&self, drop: DropId) -> Result<Vec<Note>, StoreError> {
        let mut notes: Vec<_> = self.notes.iter().filter(|((id, ..), _)| *id == drop).map(|(_, (note, _))| *note).collect();
        notes.sort_by_key(|note| note.slot);
        Ok(notes)
    }
    fn note_bytes(&self) -> Result<Vec<(EntryHash, DropId, u64)>, StoreError> {
        Ok(self.notes.iter().map(|((id, ..), (note, _))| (self.drops[id].owner, *id, note.bytes)).collect())
    }
    fn note(&self, drop: DropId, is_owners: bool, slot: NoteSlot) -> Result<Option<Vec<u8>>, StoreError> {
        Ok(self.notes.get(&(drop, is_owners, slot)).map(|(_, sealed)| sealed.clone()))
    }
    fn save_note(&mut self, drop: DropId, note: &Note, sealed: &[u8]) -> Result<(), StoreError> {
        self.drops.get_mut(&drop).ok_or(StoreError)?.newest = note.number;
        self.notes.insert((drop, note.is_owners, note.slot), (*note, sealed.into()));
        Ok(())
    }
}

/// A disk that only counts.
#[derive(Clone)]
pub struct Disk(pub Rc<RefCell<(u64, Vec<TransferId>)>>);

impl PartStore for Disk {
    fn free_bytes(&self) -> Result<u64, StoreError> {
        Ok(self.0.borrow().0)
    }
    fn has(&self, transfer: TransferId, _: &Part) -> Result<bool, StoreError> {
        Ok(self.0.borrow().1.contains(&transfer))
    }
    fn remove(&mut self, transfer: TransferId) -> Result<(), StoreError> {
        self.0.borrow_mut().1.retain(|id| *id != transfer);
        Ok(())
    }
    fn transfers(&self) -> Result<Vec<TransferId>, StoreError> {
        Ok(self.0.borrow().1.clone())
    }
}

/// Device `n` has keys 3n, 3n+1 and 3n+2.
pub fn key(n: u8) -> &'static SigningKey<MlDsa65> {
    static KEYS: [OnceLock<SigningKey<MlDsa65>>; 256] = [const { OnceLock::new() }; 256];
    KEYS[usize::from(n)].get_or_init(|| SigningKey::from_seed(&[n; 32].into()))
}
pub fn public(n: u8) -> VerifyingKey {
    VerifyingKey::new(&key(n).verifying_key().encode()).unwrap()
}
pub fn sign_with(n: u8, bytes: &[u8]) -> Signature {
    Signature::new(&key(n).sign(bytes).encode()).unwrap()
}
/// A key to seal for. Nothing is encrypted here, so it only has to be valid: numbers that ML-KEM knows, and
/// any point.
pub fn sealing(n: u8) -> SealingKey {
    sealing_from(n, n)
}
pub fn sealing_from(ml_kem: u8, p256: u8) -> SealingKey {
    // About every second number is the x coordinate of a point.
    let point = |last| {
        let mut compressed = [0; 33];
        (compressed[0], compressed[1], compressed[32]) = (2, p256, last);
        CodeKey::from_compressed(compressed).ok()
    };
    let point = (0..=255).find_map(point).unwrap().to_uncompressed();
    SealingKey::new(&[&[ml_kem, 0, 0].repeat(384)[..], &[ml_kem; 32], &point].concat()).unwrap()
}
pub fn device(n: u8) -> Device {
    Device {
        signing_key: public(3 * n),
        agreement_key: sealing(3 * n + 1),
        admin_key: public(3 * n + 2),
        protection: KeyProtection::Hardware,
        sealed_name: vec![n; 40],
    }
}
pub fn id(n: u8) -> DeviceId {
    device(n).id()
}

/// The drop with key `n`.
pub fn drop_id(n: u8) -> DropId {
    DropId::of(&public(n))
}
/// A request signed with a drop's key, for its header.
pub fn drop_proof(n: u8, time: u64, nonce: [u8; 16], request: (&str, &str, &[u8])) -> Vec<u8> {
    let caller = DropCaller { drop: drop_id(n), time, nonce };
    let request = Request { relay: ADDRESS, method: request.0, path: request.1, body: Sha256::digest(request.2).into() };
    encode_drop_caller(&caller, &sign_with(n, &drop_request_to_sign(&request, &caller)))
}

pub const RECOVERY: u8 = 200;
/// `None` stands for the recovery key.
pub fn entry(log: Option<&IdentityLog>, change: Change, by: &[Option<u8>]) -> Entry {
    let sequence = log.map_or(0, |log| log.entries().len() as u64);
    let previous = log.map_or(EntryHash::NONE, IdentityLog::head);
    let new = if let Change::Create { device, .. } | Change::Enroll { device, .. } = &change { Some(device.id()) } else { None };
    let unsigned = UnsignedEntry::new(EntryContent { sequence, previous, claimed_time: NOW + sequence, change });
    let sign = |by: &Option<u8>| match by {
        Some(n) => Signed { by: Signer::Device(id(*n)), signature: sign_with(3 * n + 2, unsigned.signed_bytes()) },
        None => Signed { by: Signer::Recovery, signature: sign_with(RECOVERY, unsigned.signed_bytes()) },
    };
    // A new device that signs also proves its signing key.
    let proof = by.iter().flatten().find(|n| Some(id(**n)) == new);
    let proof = proof.map(|n| Signed { by: Signer::NewDevice, signature: sign_with(3 * n, &unsigned.device_to_sign()) });
    let signatures = by.iter().map(sign).chain(proof).collect();
    unsigned.with_signatures(signatures)
}
pub fn started(n: u8) -> IdentityLog {
    let recovery = RecoveryKeys { signing_key: public(RECOVERY), agreement_key: sealing(RECOVERY + 1) };
    IdentityLog::start(entry(None, Change::Create { device: device(n), recovery, sealed_secrets: vec![8; 1201] }, &[Some(n), None])).unwrap()
}
pub fn and(log: &IdentityLog, change: Change, by: &[Option<u8>]) -> IdentityLog {
    let mut longer = log.clone();
    longer.append(entry(Some(log), change, by)).unwrap();
    longer
}
pub fn enroll(log: &IdentityLog, n: u8, policy: Policy) -> IdentityLog {
    and(log, Change::Enroll { device: device(n), policy }, &[Some(1), Some(n)])
}
pub fn revoke(log: &IdentityLog, n: u8, by: Option<u8>) -> IdentityLog {
    let sealed_secrets = log.readers_without(&id(n)).map(|to| SealedSecret { to, sealed: vec![9; 1201] }).collect();
    and(log, Change::Revoke { device: id(n), sealed_secrets }, &[by])
}
/// Device 1, and 2 which may do anything.
pub fn two_devices() -> IdentityLog {
    enroll(&started(1), 2, Policy::UNRESTRICTED)
}
/// The entries from this position on.
pub fn entries(log: &IdentityLog, from: usize) -> Vec<u8> {
    encode_log_entries(&LogEntries { first: from as u64, is_last: true, entries: log.entries()[from..].to_vec() })
}

pub type Tested = Relay<Memory, Disk>;

pub fn limits() -> Limits {
    Limits {
        file_bytes: 500 * MIB,
        identity_bytes: 2000 * MIB,
        total_bytes: None,
        free_bytes: 100 * MIB,
        lifetime: 30 * 86400,
        unfinished: 5,
        allows_people: true,
        person_bytes: 500 * MIB,
        people_bytes: 1000 * MIB,
    }
}
pub fn relay_with(limits: Limits) -> (Tested, Disk) {
    let disk = Disk(Rc::new(RefCell::new((10_000 * MIB, vec![]))));
    (Relay::new(Memory::default(), disk.clone(), ADDRESS.into(), limits), disk)
}

pub fn proof(identity: EntryHash, n: u8, time: u64, nonce: u8, request: (&str, &str, &[u8])) -> Vec<u8> {
    long_proof(identity, n, time, [nonce; 16], request)
}
/// The same with a whole nonce.
pub fn long_proof(identity: EntryHash, n: u8, time: u64, nonce: [u8; 16], request: (&str, &str, &[u8])) -> Vec<u8> {
    let caller = Caller { identity, device: id(n), time, nonce };
    let request = Request { relay: ADDRESS, method: request.0, path: request.1, body: Sha256::digest(request.2).into() };
    encode_caller(&caller, &sign_with(3 * n, &request_to_sign(&request, &caller)))
}
/// A request to delete the identity, signed with key `by`. Device `n`'s admin key is 3n+2.
pub fn deletion_proof(identity: EntryHash, n: u8, by: u8, time: u64, nonce: [u8; 16]) -> Vec<u8> {
    let caller = Caller { identity, device: id(n), time, nonce };
    encode_caller(&caller, &sign_with(by, &deletion_to_sign(ADDRESS, &caller)))
}
pub fn register(relay: &mut Tested, log: &IdentityLog, by: u8, code: [u8; 16], nonce: u8) -> Result<Session, Refusal> {
    let body = encode_registration(&code, &encode_log(log.entries()));
    relay.register(&proof(log.id(), by, NOW, nonce, ("POST", "/v2/identities", &body)), "/v2/identities", &body, NOW)
}

/// A relay with this identity, and a session for each of the first two devices.
pub fn with_identity(log: &IdentityLog, limits: Limits) -> (Tested, Disk, Session, Session) {
    let (mut relay, disk) = relay_with(limits);
    relay.invite(&[1; 16], NOW).unwrap();
    let one = register(&mut relay, log, 1, [1; 16], 1).unwrap();
    (relay, disk, one, Session { device: id(2), ..one })
}

/// A transfer that device 1 sends to device 2.
#[derive(Clone)]
pub struct Upload {
    pub preamble: Preamble,
    pub offer: Vec<u8>,
}
impl Upload {
    pub fn new(log: &IdentityLog, n: u8, payload_bytes: u64) -> Self {
        Self::to(log, n, payload_bytes, 2)
    }
    pub fn to(log: &IdentityLog, n: u8, payload_bytes: u64, to: u8) -> Self {
        let preamble = Preamble {
            transfer: TransferId([n; 16]),
            sender: id(1).into(),
            recipient: log.id(),
            expires_at: NOW + 7 * 86400,
            payload_bytes,
            manifest_bytes: 100,
            part_bytes: PART_BYTES,
        };
        Self::with(preamble, to)
    }
    pub fn with(preamble: Preamble, to: u8) -> Self {
        Self::with_keys(preamble, &[to])
    }
    pub fn with_keys(preamble: Preamble, to: &[u8]) -> Self {
        let mut keys: Vec<_> = to.iter().map(|n| WrappedKey { device: id(*n), prekey: PrekeyId([1; 16]), sealed: vec![1; 145] }).collect();
        keys.sort_by_key(|key| key.device);
        let offer = encode_offer(&Offer { preamble: preamble.clone(), keys, manifest: vec![0; 100] });
        Self { preamble, offer }
    }
    /// A file that whoever has key `drop` sends to these devices.
    pub fn from_person(log: &IdentityLog, n: u8, payload_bytes: u64, drop: u8, to: &[u8]) -> Self {
        let preamble = Preamble { sender: Sender::Drop(drop_id(drop)), ..Self::new(log, n, payload_bytes).preamble };
        Self::with_keys(preamble, to)
    }
    /// A file from device 1 for any of its owner's others, of which these can open it.
    pub fn for_any(log: &IdentityLog, n: u8, payload_bytes: u64, to: &[u8]) -> Self {
        let preamble = Preamble { sender: Sender::ForAny(id(1)), ..Self::new(log, n, payload_bytes).preamble };
        Self::with_keys(preamble, to)
    }
    pub fn id(&self) -> TransferId {
        self.preamble.transfer
    }
    pub fn part(&self, number: u64) -> UploadPart {
        let part = PART_BYTES.get();
        let (bytes, hash) = match number {
            0 => (self.offer.len() as u64, Sha256::digest(&self.offer).into()),
            n => ((self.preamble.payload_bytes - (n - 1) * part).min(part), [n as u8; 32]),
        };
        UploadPart { preamble: self.preamble.clone(), number, bytes, hash }
    }
    pub fn header(part: &UploadPart, by: u8) -> Vec<u8> {
        encode_upload_part(part, &sign_with(3 * by, &part_to_sign(part)))
    }
    /// The header for a part from a person.
    pub fn person_header(part: &UploadPart, drop: u8) -> Vec<u8> {
        encode_upload_part(part, &sign_with(drop, &part_to_sign(part)))
    }
    pub fn arrive(&self, relay: &mut Tested, number: u64, now: u64) -> Result<Arrival, Refusal> {
        let part = self.part(number);
        // The drops in these tests have keys from 100 on.
        let drop = (100..120).find(|n| self.preamble.sender == Sender::Drop(drop_id(*n)));
        let header = drop.map_or_else(|| Self::header(&part, 1), |drop| Self::person_header(&part, drop));
        relay.part_arrives(self.id(), number, &header, now)
    }
    pub fn send(&self, relay: &mut Tested, disk: &Disk, number: u64, now: u64) -> Result<Saved, Refusal> {
        let Arrival::Read(ticket) = self.arrive(relay, number, now)? else { panic!("here already") };
        disk.0.borrow_mut().1.push(self.id());
        relay.part_saved(&ticket, (number == 0).then_some(&self.offer), now)
    }
    pub fn send_all(&self, relay: &mut Tested, disk: &Disk) {
        for number in 0..=self.preamble.parts() {
            self.send(relay, disk, number, NOW).unwrap();
        }
    }
    pub fn receipt(&self, outcome: Outcome, by: u8) -> Vec<u8> {
        let offer = Sha256::digest(&self.offer).into();
        let receipt = encode_receipt(&Receipt { transfer: self.id(), offer, outcome, time: NOW, device: id(by) });
        encode_signed_receipt(&receipt, &sign_with(3 * by, &receipt_to_sign(&receipt)))
    }
}

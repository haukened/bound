//! Everything Bound keeps on this device: keys with the system, secrets sealed by it, and the rest in SQLite.
//! `Vault.swift` does the same on Apple's devices.
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use bound_ffi::*;

use crate::{
    failure::{Done, Failure},
    log::{Detail, Log},
    platform::{Keys, Platform, Safe, System},
    push::Record,
    secrets::Secrets,
    settings::Settings,
};

/// Lets the core prove to the owner's other devices that it runs on this one.
struct Signer(Arc<dyn Keys>, Log);
impl DeviceSigner for Signer {
    fn sign(&self, message: Vec<u8>) -> Option<Vec<u8>> {
        timed(&self.1, "Signed, in ms", || self.0.sign(&message)).ok()
    }
}

/// From asking the owner until what they confirmed is over, whichever way. Nothing signs for the owner without one, and
/// the system hears when it's gone.
pub struct Asking {
    safe: Arc<dyn Safe>,
    is_over: Arc<AtomicBool>,
}

impl Asking {
    /// Tells when it's over, and the system has heard so.
    pub fn is_over(&self) -> Arc<AtomicBool> {
        self.is_over.clone()
    }

    fn sign(&self, keys: &dyn Keys, bytes: &[u8]) -> Done<Vec<u8>> {
        keys.sign_as_admin(bytes)
    }
}

impl Drop for Asking {
    fn drop(&mut self) {
        self.safe.admin_done();
        self.is_over.store(true, Ordering::Release);
    }
}

/// How long this takes differs between devices.
fn timed<T>(log: &Log, what: &'static str, work: impl FnOnce() -> T) -> T {
    let start = Instant::now();
    let result = work();
    log.add("keys", what, &[Detail::Number(start.elapsed().as_millis() as u64)]);
    result
}

pub struct Vault {
    folder: PathBuf,
    safe: Arc<dyn Safe>,
    system: Arc<dyn System>,
    pub log: Log,
    secrets: Secrets,
    pub settings: Settings,
    keys: Option<Arc<dyn Keys>>,
    /// This device's keys while it joins an identity, with their name. They're saved once it has.
    joining: Option<(String, Arc<dyn Keys>)>,
    store: Option<Arc<BoundStore>>,
    transfers: Option<Arc<Transfers>>,
    identity: Option<Arc<Identity>>,
}

/// The name that the system knows the keys by.
const KEYS: &str = "device-keys";
const SECRET: &str = "owner-secret-";
const WORDS: &str = "recovery-words-";
const PREKEYS: &str = "prekeys-";
const FALLBACK: &str = "fallback";
const FAREWELLS: &str = "farewells";
const PUSH: &str = "push";
/// The note that the identity is being erased. Bound goes on with that if it was stopped.
const ERASING: &str = "erasing";

/// Far more than any device needs.
const MOST_BATCHES: usize = 50;
/// Other devices use a one-time prekey for 30 days, and what they send lasts for 30 more. The rest is for clocks
/// that differ.
const LONGEST_BATCH: u64 = 90 * 24 * 60 * 60;
const LONGEST_TRANSFER: u64 = 30 * 24 * 60 * 60;

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

pub fn unhex(digits: &str) -> Option<Vec<u8>> {
    (0..digits.len()).step_by(2).map(|at| u8::from_str_radix(digits.get(at..at + 2)?, 16).ok()).collect()
}

pub fn random_name() -> Done<String> {
    let mut bytes = [0; 16];
    getrandom::fill(&mut bytes)?;
    Ok(hex(&bytes))
}

pub fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |since| since.as_secs())
}

const NOT_SET_UP: Failure = Failure::Bound(BoundError::Unavailable);

impl Vault {
    /// Uses this folder, and makes it.
    pub fn new(folder: &Path, platform: &Platform) -> Done<Self> {
        fs::create_dir_all(folder)?;
        delete_old(folder)?;
        Ok(Self {
            folder: folder.into(),
            safe: platform.safe.clone(),
            system: platform.system.clone(),
            log: Log::new(folder.join("debug-log")),
            secrets: Secrets::new(folder.join("secrets"), platform.safe.clone()),
            settings: Settings::open(folder.join("settings")),
            keys: None,
            joining: None,
            store: None,
            transfers: None,
            identity: None,
        })
    }

    // MARK: Opening

    /// What this device is set up as, read again. `None` if it isn't.
    pub fn open(&mut self) -> Done<Option<Arc<Identity>>> {
        if self.settings.is_on(ERASING) {
            self.erase()?;
        }
        self.identity = None;
        // Without keys, any data came from another device and is of no use to this one.
        let Some(keys) = self.saved_keys()? else { return Ok(None) };
        let mut secrets = vec![];
        for name in self.secrets.names(SECRET)? {
            secrets.extend(self.secrets.read(&name)?);
        }
        self.identity = self.store()?.identity(public(&*keys)?, secrets)?;
        Ok(self.identity.clone())
    }

    fn saved_keys(&mut self) -> Done<Option<Arc<dyn Keys>>> {
        if self.keys.is_none() {
            let Some(name) = self.secrets.read(KEYS)? else { return Ok(None) };
            self.keys = Some(self.safe.open_keys(&self.key_folder(), &String::from_utf8_lossy(&name))?);
        }
        Ok(self.keys.clone())
    }

    fn key_folder(&self) -> PathBuf {
        self.folder.join("keys")
    }

    /// The identity as it was last opened or changed.
    pub fn identity(&self) -> Done<Arc<Identity>> {
        self.identity.clone().ok_or(NOT_SET_UP)
    }

    fn own_keys(&self) -> Done<Arc<dyn Keys>> {
        self.keys.clone().ok_or(NOT_SET_UP)
    }

    pub fn signer(&self) -> Done<Arc<dyn DeviceSigner>> {
        Ok(Arc::new(Signer(self.own_keys()?, self.log.clone())))
    }

    /// Where the keys are, for the owner to read.
    pub fn key_place(&self) -> String {
        self.keys.as_ref().map_or_else(String::new, |keys| keys.place())
    }

    pub fn store(&mut self) -> Done<Arc<BoundStore>> {
        if let Some(store) = &self.store {
            return Ok(store.clone());
        }
        // Whatever still goes on after everything was deleted mustn't bring anything back.
        if self.secrets.read(KEYS)?.is_none() {
            return Err(NOT_SET_UP);
        }
        fs::create_dir_all(self.data())?;
        let store = BoundStore::open(text(&self.data().join("bound.sqlite")))?;
        self.store = Some(store.clone());
        Ok(store)
    }

    fn data(&self) -> PathBuf {
        self.folder.join("data")
    }

    /// Every file on its way to or from this device.
    pub fn transfers(&mut self) -> Done<Arc<Transfers>> {
        if let Some(transfers) = &self.transfers {
            return Ok(transfers.clone());
        }
        let transfers = Transfers::new(self.store()?, &text(&self.data()))?;
        self.transfers = Some(transfers.clone());
        Ok(transfers)
    }

    /// Only call this to ask the owner.
    pub fn asking(&self, number: u32) -> Arc<Asking> {
        self.safe.admin_asked(number);
        Arc::new(Asking { safe: self.safe.clone(), is_over: Arc::default() })
    }

    // MARK: Setting up

    /// Creates an identity with this device as its first, and returns its recovery words.
    pub fn create(&mut self, asking: &Asking, name: &str) -> Done<Vec<String>> {
        self.start_over()?;
        let (key_name, keys) = self.make_keys()?;
        let new = new_identity(public(&*keys)?, name.into(), now(), Arc::new(Signer(keys.clone(), self.log.clone())))?;
        let signature = asking.sign(&*keys, &new.change.to_sign())?;
        // The log comes last. If anything before it fails, this device isn't set up.
        self.keep_keys(&key_name, keys)?;
        if let Some(secret) = new.change.new_secret() {
            self.keep_secret(&secret)?;
        }
        self.keep_words(&new)?;
        self.identity = Some(new.change.finish(&*self.store()?, signature)?);
        Ok(new.words)
    }

    /// Makes keys for a device that's about to join an identity.
    pub fn prepare_to_join(&mut self, name: &str) -> Done<Arc<PairingParty>> {
        self.start_over()?;
        let (key_name, keys) = self.make_keys()?;
        let party = PairingParty::new_device(public(&*keys)?, name.into(), Arc::new(Signer(keys.clone(), self.log.clone())))?;
        self.joining = Some((key_name, keys));
        Ok(party)
    }

    /// Adds this device to an identity that the recovery key found, and removes the devices that are lost.
    /// Returns whether all of them could be removed.
    pub fn rejoin(&mut self, asking: &Asking, found: &FoundIdentity, name: &str, lost: Vec<Vec<u8>>) -> Done<bool> {
        self.start_over()?;
        let (key_name, keys) = self.make_keys()?;
        let new = found.join(public(&*keys)?, name.into(), now(), Arc::new(Signer(keys.clone(), self.log.clone())))?;
        let signature = asking.sign(&*keys, &new.change.to_sign())?;
        self.keep_keys(&key_name, keys)?;
        for secret in &new.secrets {
            self.keep_secret(secret)?;
        }
        self.identity = Some(new.change.finish(&*self.store()?, signature)?);
        let mut all = true;
        for device in lost {
            if let Err(error) = self.remove(asking, device) {
                self.log.add("storage", "Not removed", &[Detail::Error(&error)]);
                all = false;
            }
        }
        Ok(all)
    }

    fn make_keys(&self) -> Done<(String, Arc<dyn Keys>)> {
        let name = random_name()?;
        // Before they're made, so that they're deleted if Bound is stopped here.
        self.secrets.save(&format!("{MADE}{name}"), b"made")?;
        let keys = self.safe.make_keys(&self.key_folder(), &name)?;
        Ok((name, keys))
    }

    fn keep_keys(&mut self, name: &str, keys: Arc<dyn Keys>) -> Done {
        self.secrets.save(KEYS, name.as_bytes())?;
        self.keys = Some(keys);
        Ok(())
    }

    /// Saves what both devices agreed on, and returns what to do next.
    pub fn finish_pairing(&mut self, pairing: &Pairing, secrets: &[NewSecret]) -> Done<Vec<PairingStep>> {
        // As in setup, the log comes last.
        if let Some((name, keys)) = self.joining.take() {
            self.keep_keys(&name, keys)?;
        }
        for secret in secrets {
            self.keep_secret(secret)?;
        }
        Ok(pairing.save(&*self.store()?)?)
    }

    /// Signs a change to the owner's devices.
    pub fn sign_change(&self, asking: &Asking, bytes: &[u8]) -> Done<Vec<u8>> {
        let keys = self.joining.as_ref().map(|(_, keys)| keys.clone()).or(self.keys.clone()).ok_or(NOT_SET_UP)?;
        asking.sign(&*keys, bytes)
    }

    /// Signs the same way on another thread. What the owner confirmed isn't over while this is there.
    pub fn admin_signer(&self, asking: Arc<Asking>) -> Done<impl Fn(&[u8]) -> Done<Vec<u8>> + Send + 'static> {
        let keys = self.own_keys()?;
        Ok(move |bytes: &[u8]| asking.sign(&*keys, bytes))
    }

    // MARK: Changing the owner's devices

    /// Makes a change that the owner has confirmed.
    pub fn change(&mut self, asking: &Asking, change: &PendingChange) -> Done {
        let signature = asking.sign(&*self.own_keys()?, &change.to_sign())?;
        if let Some(secret) = change.new_secret() {
            self.keep_secret(&secret)?;
        }
        self.identity = Some(change.finish(&*self.store()?, signature)?);
        Ok(())
    }

    /// Removes one of the owner's other devices, and replaces the secret it knew. Whoever that device had added
    /// stays, since the owner has confirmed anyway.
    pub fn remove(&mut self, asking: &Asking, device: Vec<u8>) -> Done {
        let change = self.identity()?.remove_device(device, now())?;
        self.change(asking, &change)?;
        // If this fails, the list of people offers it again.
        self.keep_people(asking);
        Ok(())
    }

    /// Changes what one of the owner's devices may do.
    pub fn limit(&mut self, asking: &Asking, device: Vec<u8>, rules: DeviceRules) -> Done {
        let change = self.identity()?.set_rules(device, rules, now())?;
        self.change(asking, &change)?;
        self.keep_people(asking);
        Ok(())
    }

    /// Does something with the owner's people.
    pub fn with_people<T>(&mut self, act: impl FnOnce(&Identity, &BoundStore, Arc<dyn DeviceSigner>) -> Result<T, BoundError>) -> Done<T> {
        let (identity, store, signer) = (self.identity()?, self.store()?, self.signer()?);
        Ok(act(&identity, &store, signer)?)
    }

    /// This device's side of adding a person. Every attempt needs a new one.
    pub fn person_party(&mut self) -> Done<Arc<PairingParty>> {
        Ok(PairingParty::person(self.identity()?, &*self.store()?, self.signer()?)?)
    }

    /// Whether the owner has to confirm somebody again.
    pub fn needs_approval(&mut self) -> Done<bool> {
        self.with_people(|identity, store, signer| Ok(identity.approve_people(store, signer)?.is_some()))
    }

    /// Whoever a device had added stays, since the owner is confirming anyway.
    fn keep_people(&mut self, asking: &Asking) {
        if let Err(error) = self.approve_people(asking) {
            // The list of people offers it again.
            self.log.add("storage", "People not approved", &[Detail::Error(&error)]);
        }
    }

    /// Confirms everybody who was added by a device that's removed or has a limit now.
    pub fn approve_people(&mut self, asking: &Asking) -> Done {
        let (identity, store, signer) = (self.identity()?, self.store()?, self.signer()?);
        let Some(pending) = identity.approve_people(&store, signer)? else { return Ok(()) };
        let keys = self.own_keys()?;
        let signatures = pending.to_sign().iter().map(|bytes| asking.sign(&*keys, bytes)).collect::<Result<_, _>>()?;
        Ok(pending.finish(&store, signatures)?)
    }

    /// Replaces the recovery key, given its current words, and returns the new ones.
    pub fn replace_recovery_key(&mut self, asking: &Asking, words: &str) -> Done<Vec<String>> {
        let new = self.identity()?.replace_recovery_key(words, now())?;
        self.keep_words(&new)?;
        self.change(asking, &new.change)?;
        Ok(new.words)
    }

    /// Words from a change that never finished have another ID, so they're never shown.
    fn words_name(&self) -> Done<String> {
        Ok(format!("{WORDS}{}", self.identity()?.recovery_key_id()))
    }

    /// Keeps the words until the owner has saved them.
    fn keep_words(&self, new: &NewRecoveryKey) -> Done {
        self.secrets.save(&format!("{WORDS}{}", new.key_id), new.words.join(" ").as_bytes())
    }

    pub fn is_recovery_key_saved(&self) -> Done<bool> {
        Ok(!self.secrets.names(WORDS)?.contains(&self.words_name()?))
    }

    /// The recovery words, if the owner hasn't saved them yet.
    pub fn recovery_words(&self) -> Done<Option<Vec<String>>> {
        let words = self.secrets.read(&self.words_name()?)?;
        Ok(words.map(|words| String::from_utf8_lossy(&words).split(' ').map(Into::into).collect()))
    }

    /// Also those from a change that never finished.
    pub fn forget_recovery_words(&self) -> Done {
        self.secrets.names(WORDS)?.iter().try_for_each(|name| self.secrets.delete(name))
    }

    /// Chooses which version of the device list to keep, given the recovery words.
    pub fn settle(&mut self, keep_this: bool, words: &str) -> Done {
        let settlement = self.identity()?.settle(keep_this, words)?;
        self.keep_sealed(&settlement.sealed_secrets())?;
        settlement.finish(&*self.store()?)?;
        self.open()?.map(|_| ()).ok_or(Failure::Bound(BoundError::Damaged))
    }

    // MARK: The relay

    /// Tells all the owner's devices to use a relay that already let the owner in.
    pub fn use_relay(&mut self, asking: &Asking, code: &RelayCode) -> Done {
        let change = code.use_relay(&*self.identity()?, now())?;
        self.change(asking, &change)
    }

    /// Tells all the owner's devices to stop using the relay.
    pub fn stop_using_relay(&mut self, asking: &Asking) -> Done {
        let change = self.identity()?.stop_using_relay(now())?;
        self.change(asking, &change)
    }

    /// When to tell each relay that the owner left it, in seconds since 1970. Each is named by its address and
    /// that of the one that's used instead, so they're sealed.
    pub fn farewells(&self) -> Done<BTreeMap<String, u64>> {
        let text = self.secrets.read(FAREWELLS)?.unwrap_or_default();
        let text = String::from_utf8_lossy(&text);
        Ok(text.lines().filter_map(|line| line.split_once('\t')).filter_map(|(mark, due)| Some((mark.into(), due.parse().ok()?))).collect())
    }

    pub fn keep_farewells(&self, due: &BTreeMap<String, u64>) -> Done {
        let text: String = due.iter().map(|(mark, due)| format!("{mark}\t{due}\n")).collect();
        self.secrets.save(FAREWELLS, text.as_bytes())
    }

    /// Which relay may have which ID of this phone. That's sealed too, as it names the relay.
    pub fn push_record(&self) -> Option<Record> {
        let text = String::from_utf8(self.secrets.read(PUSH).ok()??).ok()?;
        let mut lines = text.lines().map(String::from);
        Some(Record { relay: lines.next()?, id: lines.next()?, since: lines.next()?.parse().ok()? })
    }

    pub fn keep_push_record(&self, record: Option<&Record>) -> Done {
        match record {
            Some(Record { relay, id, since }) => self.secrets.save(PUSH, format!("{relay}\n{id}\n{since}").as_bytes()),
            None => self.secrets.delete(PUSH),
        }
    }

    // MARK: Secrets

    fn keep_secret(&self, secret: &NewSecret) -> Done {
        // Zeros keep the names in order.
        self.secrets.save(&format!("{SECRET}{:08}", secret.number), &secret.bytes)
    }

    /// Opens and saves owner secrets from the device list. A thief can remove a device with rubbish in place of a
    /// secret. The list must still be followed, or this device would never hear that the thief was removed. So
    /// something random takes the secret's place until the next removal.
    pub fn keep_sealed(&self, secrets: &[SealedOwnerSecret]) -> Done {
        for secret in secrets {
            let opened = self.unseal(SealedFor::OwnerSecret, &secret.encapsulated_key, &secret.ciphertext, &[])?;
            let mut bytes = opened.filter(|bytes| bytes.len() == 32).unwrap_or_default();
            if bytes.is_empty() {
                bytes = vec![0; 32];
                getrandom::fill(&mut bytes)?;
            }
            self.keep_secret(&NewSecret { number: secret.number, bytes })?;
        }
        Ok(())
    }

    /// Each private key does its part here, and the core joins the two results. Returns nothing if this wasn't
    /// sealed for this device, or somebody altered it. Fails if the system refuses.
    fn unseal(&self, purpose: SealedFor, share: &[u8], ciphertext: &[u8], context: &[u8]) -> Done<Option<Vec<u8>>> {
        let keys = self.own_keys()?;
        let Some((for_ml_kem, for_p256)) = share.split_at_checked(1088) else { return Ok(None) };
        let parts = || -> Done<_> {
            let Some(other) = keys.agree(for_p256)? else { return Ok(None) };
            Ok(Some((keys.decapsulate(for_ml_kem)?, other)))
        };
        let Some((one, other)) = timed(&self.log, "Opened, in ms", parts)? else { return Ok(None) };
        Ok(open_sealed(purpose, share.into(), ciphertext.into(), context.into(), one, other, keys.point()?))
    }

    // MARK: Keys for files

    /// Saves the private halves before anybody gets the public ones. Returns whether there was room: a device
    /// that keeps asking gets no more.
    pub fn keep_prekeys(&self, batches: &[NewPrekeySecrets], most: usize) -> Done<bool> {
        for batch in batches {
            let from = format!("{PREKEYS}{}-", hex(&batch.sender));
            if self.secrets.names(&from)?.len() >= most {
                return Ok(false);
            }
            let kind = if batch.is_fallback { FALLBACK } else { "once" };
            // Two batches can be made in the same second, so each name ends differently.
            self.secrets.save(&format!("{from}{}-{kind}-{}", batch.time, random_name()?), &batch.keys)?;
        }
        Ok(true)
    }

    /// For devices nearby there's always room. A relay says how many are left, and it could lie.
    pub const MOST_NEARBY: usize = MOST_BATCHES;
    pub const MOST_THROUGH_RELAY: usize = MOST_BATCHES - 20;

    /// Returns nothing if the prekey is gone. Fails if the system refuses, and the file must wait.
    pub fn open_file_key(&self, key: &SealedFileKey) -> Done<Option<OpenedFileKey>> {
        let open = || {
            let inner = self.unseal(SealedFor::FileKey, &key.encapsulated_key, &key.ciphertext, &key.context)?;
            inner.ok_or(Failure::Bound(BoundError::Damaged))
        };
        // The core has the prekeys for people.
        if key.is_from_person {
            return Ok(Some(OpenedFileKey { inner: open()?, prekey: vec![] }));
        }
        for name in self.secrets.names(&format!("{PREKEYS}{}-", hex(&key.sender)))? {
            let Some(batch) = self.secrets.read(&name)? else { continue };
            let Some(place) = find_prekey(&batch, &key.prekey) else { continue };
            let Some(prekey) = batch.chunks(32).nth(place as usize) else { continue };
            return Ok(Some(OpenedFileKey { inner: open()?, prekey: prekey.to_vec() }));
        }
        Ok(None)
    }

    /// Opens the key of a note that a person's device left. It's sealed for each of the owner's devices, and the
    /// others can't be told apart from it. Returns nothing if none is for this one.
    pub fn open_note_key(&self, keys: &[SealedNoteKey], context: &[u8]) -> Done<Option<Vec<u8>>> {
        for key in keys {
            if let Some(opened) = self.unseal(SealedFor::NoteKey, &key.encapsulated_key, &key.ciphertext, context)? {
                return Ok(Some(opened));
            }
        }
        Ok(None)
    }

    /// Destroys the private halves of prekeys that have done their work, so that nobody who gets into this
    /// device later can open those files again. A device that was off for long must first see what waits for it, so
    /// fallbacks go only after that.
    pub fn destroy_spent_prekeys(&mut self, also_fallbacks: bool) -> Done {
        let (transfers, identity) = (self.transfers()?, self.identity()?);
        for spent in transfers.spent_prekeys(&identity)? {
            for name in self.secrets.names(&format!("{PREKEYS}{}-", hex(&spent.sender)))? {
                if name.contains(FALLBACK) {
                    continue;
                }
                let Some(mut batch) = self.secrets.read(&name)? else { continue };
                let Some(place) = find_prekey(&batch, &spent.prekey) else { continue };
                let start = place as usize * 32;
                batch.drain(start..(start + 32).min(batch.len()));
                if batch.is_empty() { self.secrets.delete(&name)? } else { self.secrets.save(&name, &batch)? }
            }
            transfers.prekey_destroyed(spent.transfer)?;
        }
        // Settling a conflict can bring a device back.
        if identity.conflict().is_some() { Ok(()) } else { self.destroy_old_prekeys(&identity, also_fallbacks) }
    }

    /// Destroys prekeys of devices that were removed, and fallbacks that were replaced so long ago that nothing
    /// sent with them can still be on its way.
    fn destroy_old_prekeys(&self, identity: &Identity, also_fallbacks: bool) -> Done {
        let devices: Vec<_> = identity.devices().iter().map(|device| format!("{PREKEYS}{}-", hex(&device.id))).collect();
        let names = self.secrets.names(PREKEYS)?;
        for name in names.iter().filter(|name| !devices.iter().any(|device| name.starts_with(device))) {
            self.secrets.delete(name)?;
        }
        if !also_fallbacks {
            return Ok(());
        }
        for device in &devices {
            let times = names.iter().filter_map(|name| Some((name.strip_prefix(device)?.split('-').next()?.parse::<u64>().ok()?, name)));
            let (mut fallbacks, once): (Vec<_>, Vec<_>) = times.partition(|(_, name)| name.contains(FALLBACK));
            // One for a file that never came, perhaps because a relay kept it, must not last forever.
            for (_, name) in once.iter().filter(|(time, _)| time + LONGEST_BATCH < now()) {
                self.secrets.delete(name)?;
            }
            fallbacks.sort();
            for ((_, old), (replaced, _)) in fallbacks.iter().zip(fallbacks.iter().skip(1)) {
                if replaced + LONGEST_TRANSFER < now() {
                    self.secrets.delete(old)?;
                }
            }
        }
        Ok(())
    }

    // MARK: Leaving

    /// Clears what an unfinished setup left behind, or an identity this device was removed from. Never touches a
    /// working one.
    fn start_over(&mut self) -> Done {
        if self.open()?.is_some_and(|identity| !identity.is_removed()) {
            return Err(Failure::Bound(BoundError::Changed));
        }
        self.clear()
    }

    /// Lets go of everything until it's opened again.
    pub fn close(&mut self) {
        (self.keys, self.joining, self.store, self.transfers, self.identity) = (None, None, None, None, None);
    }

    /// Deletes the keys, then everything else that's kept for an identity, but not the files that were saved.
    pub fn clear(&mut self) -> Done {
        let store = self.store.as_ref().map(Arc::downgrade);
        self.close();
        // Connections that were just ended let go of it on other threads, and Windows renames no folder before that.
        for _ in 0..100 {
            if store.as_ref().is_none_or(|store| store.strong_count() == 0) {
                break;
            }
            thread::sleep(Duration::from_millis(20));
        }
        for made in self.secrets.names(MADE)? {
            self.safe.destroy_keys(&self.key_folder(), made.trim_start_matches(MADE))?;
        }
        self.secrets.delete_all()?;
        // Something may still have a file open, and Windows doesn't delete those. Under another name, nothing new
        // gets in, and the next start takes the rest.
        if self.data().exists() {
            fs::rename(self.data(), self.folder.join(format!("{OLD}{}", random_name()?)))?;
        }
        delete_old(&self.folder)
    }

    /// Deletes everything about the owner on this device, but not the files that were saved.
    pub fn erase(&mut self) -> Done {
        self.settings.turn(ERASING, true)?;
        self.clear()?;
        self.settings.forget_all()
    }

    pub fn free_space(&self) -> Option<u64> {
        self.system.free_space(&self.folder)
    }
}

/// Keys that were made, whether or not they came to be used.
const MADE: &str = "made-";
const OLD: &str = "before-";

/// Deletes what couldn't be deleted before because something had it open.
fn delete_old(folder: &Path) -> Done {
    for entry in fs::read_dir(folder)?.flatten() {
        if entry.file_name().to_string_lossy().starts_with(OLD) {
            let _ = fs::remove_dir_all(entry.path());
        }
    }
    Ok(())
}

pub fn text(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

fn public(keys: &dyn Keys) -> Done<DeviceKeys> {
    let agreement = [keys.ml_kem_public()?, keys.point()?].concat();
    Ok(DeviceKeys { signing: keys.signing_public()?, agreement, admin: keys.admin_public()?, in_hardware: keys.in_hardware() })
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn what_could_not_be_deleted_goes_at_the_next_start() {
        let folder = std::env::temp_dir().join(format!("bound-vault-{}", std::process::id()));
        fs::create_dir_all(folder.join("before-1/files")).unwrap();
        fs::write(folder.join("before-1/files/a"), "a").unwrap();
        fs::create_dir_all(folder.join("data")).unwrap();
        let _vault = Vault::new(&folder, &crate::tests::platform()).unwrap();
        assert!(!folder.join("before-1").exists() && folder.join("data").exists());
        fs::remove_dir_all(folder).unwrap();
    }
}

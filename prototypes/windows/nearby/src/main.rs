//! What a Windows app does below its screens: it holds the keys, finds the owner's devices on the network, adds
//! one with eight typed digits, and sends files both ways.
//!
//! It's for trying that out, not for use. It asks nothing, and keeps some secrets in plain files.
#[cfg_attr(windows, path = "keys_windows.rs")]
#[cfg_attr(not(windows), path = "keys_elsewhere.rs")]
mod keys;
mod net;

use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
    process::exit,
    sync::Arc,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use bound_ffi::*;
use keys::Keys;
use net::{Event, Net};

const HELP: &str = "bound-windows-nearby FOLDER setup NAME     start an identity
bound-windows-nearby FOLDER join NAME      show digits, and join the device that types them
bound-windows-nearby FOLDER add DIGITS     add the device that shows these digits
bound-windows-nearby FOLDER send FILE      send a file to the other device, and wait until it's there
bound-windows-nearby FOLDER receive        wait for a file, and save it";

struct Signer(Arc<Keys>);
impl DeviceSigner for Signer {
    fn sign(&self, message: Vec<u8>) -> Option<Vec<u8>> {
        self.0.sign(&message).map_err(|reason| println!("Not signed: {reason}")).ok()
    }
}

struct Silent;
impl SealingProgress for Silent {
    fn sealed(&self, _: u64) -> bool {
        true
    }
}

/// This device: its folder, its keys and what Bound saved.
struct Device {
    folder: PathBuf,
    keys: Arc<Keys>,
    public: DeviceKeys,
    store: Arc<BoundStore>,
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).expect("it's after 1970").as_secs()
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

impl Device {
    fn open(folder: &Path) -> Self {
        for part in ["prekeys", "transfers", "Received"] {
            fs::create_dir_all(folder.join(part)).expect("the folder can be made");
        }
        let folder = folder.canonicalize().expect("the folder is there");
        let keys = Arc::new(Keys::open(&folder).unwrap_or_else(|reason| fail(&format!("No keys: {reason}"))));
        println!("Keys are {}.", keys.place());
        let agreement = [keys.ml_kem_public(), keys.point()].concat();
        let public = DeviceKeys { signing: keys.signing_public(), agreement, admin: keys.admin_public(), in_hardware: false };
        let store = BoundStore::open(folder.join("bound.sqlite").to_str().expect("the path is text").into()).expect("the data opens");
        Self { folder, keys, public, store }
    }

    fn signer(&self) -> Arc<dyn DeviceSigner> {
        Arc::new(Signer(self.keys.clone()))
    }

    fn sign_as_admin(&self, bytes: &[u8]) -> Vec<u8> {
        self.keys.sign_as_admin(bytes).unwrap_or_else(|reason| fail(&reason))
    }

    fn keep_secret(&self, number: u32, bytes: &[u8]) {
        fs::write(self.folder.join(format!("secret-{number}")), bytes).expect("the secret is saved");
    }

    fn identity(&self) -> Option<Arc<Identity>> {
        let secrets = (0..).map_while(|number| fs::read(self.folder.join(format!("secret-{number}"))).ok()).collect();
        self.store.identity(self.public.clone(), secrets).expect("the identity loads")
    }

    /// One step with each private key, and the rest is Bound's.
    fn unseal(&self, purpose: SealedFor, share: &[u8], ciphertext: &[u8], context: &[u8]) -> Option<Vec<u8>> {
        let (for_ml_kem, for_p256) = share.split_at_checked(1088)?;
        let halves = self.keys.decapsulate(for_ml_kem).and_then(|first| Ok((first, self.keys.agree(for_p256)?)));
        let (first, second) = halves.map_err(|reason| println!("Not opened: {reason}")).ok()?;
        open_sealed(purpose, share.into(), ciphertext.into(), context.into(), first, second, self.keys.point())
    }

    fn keep_prekeys(&self, new: &NewPrekeySecrets) {
        let name = format!("{}-{}-{}", hex(&new.sender), new.time, new.is_fallback);
        fs::write(self.folder.join("prekeys").join(name), &new.keys).expect("the prekeys are saved");
    }

    fn open_file_key(&self, key: &SealedFileKey) -> Option<OpenedFileKey> {
        let inner = self.unseal(SealedFor::FileKey, &key.encapsulated_key, &key.ciphertext, &key.context)?;
        for file in fs::read_dir(self.folder.join("prekeys")).ok()?.flatten() {
            let keys = fs::read(file.path()).ok()?;
            if let Some(place) = find_prekey(&keys, &key.prekey) {
                return Some(OpenedFileKey { inner, prekey: keys.chunks(32).nth(place as usize)?.to_vec() });
            }
        }
        None
    }
}

fn fail(reason: &str) -> ! {
    println!("{reason}");
    exit(1)
}

fn main() {
    let arguments: Vec<_> = std::env::args().skip(1).collect();
    let arguments: Vec<_> = arguments.iter().map(String::as_str).collect();
    match arguments[..] {
        [folder, "setup", name] => set_up(&Device::open(Path::new(folder)), name),
        [folder, "join", name] => {
            let device = Device::open(Path::new(folder));
            let party = PairingParty::new_device(device.public.clone(), name.into(), device.signer()).expect("the name is valid");
            pair(&device, &Pairing::show_digits(&party, vec![], vec![]).expect("it starts"), true);
        }
        [folder, "add", digits] => {
            let device = Device::open(Path::new(folder));
            let party = PairingParty::existing(device.identity().unwrap_or_else(|| fail("Set it up first."))).expect("it has a name");
            pair(&device, &Pairing::typed(&party, digits, None).unwrap_or_else(|error| fail(&format!("{error}"))), false);
        }
        [folder, "send", file] => exchange(&Device::open(Path::new(folder)), Some(Path::new(file))),
        [folder, "receive"] => exchange(&Device::open(Path::new(folder)), None),
        _ => fail(HELP),
    }
}

fn set_up(device: &Device, name: &str) {
    let new = new_identity(device.public.clone(), name.into(), now(), device.signer()).unwrap_or_else(|error| fail(&format!("{error}")));
    let secret = new.change.new_secret().expect("a new identity has a secret");
    device.keep_secret(secret.number, &secret.bytes);
    new.change.finish(&device.store, device.sign_as_admin(&new.change.to_sign())).unwrap_or_else(|error| fail(&format!("Not set up: {error}")));
    println!("Set up as {name}.");
}

/// Adds this device to another, or the reverse. Whoever runs this has agreed to it.
fn pair(device: &Device, pairing: &Pairing, is_shown: bool) {
    const SERVICE: &str = "_bound-pair._tcp";
    // Bound in a simulator puts something before every name.
    let mark = std::env::var("BOUND_MARK").unwrap_or_default();
    let mut net = Net::new();
    if is_shown {
        net.listen(SERVICE, &(mark.clone() + &pairing.service_name().expect("a code is shown")));
        println!("Digits: {}", pairing.digits().expect("a code is shown"));
    } else {
        net.browse(SERVICE);
    }
    let (mut places, mut is_open, mut is_finished, mut last_tick) = (BTreeMap::new(), false, None::<Instant>, Instant::now());
    loop {
        let mut steps = match net.arriving.recv_timeout(Duration::from_millis(200)) {
            Ok(Event::Found(name, at)) => {
                if name.strip_prefix(&mark).is_some_and(|name| pairing.may_be_other(name)) {
                    places.insert(name, at);
                }
                vec![]
            }
            Ok(Event::Accepted(stream)) => pairing.opened(net.start(stream)),
            Ok(Event::Received(number, bytes)) => pairing.received(number, &bytes),
            Ok(Event::Closed(number)) => {
                pairing.closed(number);
                is_open = false;
                if is_finished.is_some() {
                    break;
                }
                vec![]
            }
            Ok(Event::Drained(_)) | Err(_) => vec![],
        };
        if last_tick.elapsed() > Duration::from_secs(1) {
            last_tick = Instant::now();
            steps.extend(pairing.tick());
            if !is_shown && !is_open && is_finished.is_none() {
                for at in places.values() {
                    if let Some(number) = net.connect(at) {
                        is_open = true;
                        steps.extend(pairing.opened(number));
                    }
                }
            }
        }
        let mut steps = std::collections::VecDeque::from(steps);
        while let Some(step) = steps.pop_front() {
            let more = match step {
                PairingStep::Send { connection, bytes } => {
                    net.send(connection, bytes);
                    continue;
                }
                PairingStep::Close { connection } => {
                    net.close(connection);
                    continue;
                }
                PairingStep::AskToAdd { name, .. } | PairingStep::AskToJoin { name } => {
                    println!("Agreed to {name}.");
                    pairing.accept(now())
                }
                PairingStep::Sign { bytes } => pairing.signed(device.sign_as_admin(&bytes)),
                PairingStep::Save { secrets } => {
                    for secret in secrets {
                        device.keep_secret(secret.number, &secret.bytes);
                    }
                    pairing.save(&device.store).unwrap_or_else(|error| fail(&format!("Not saved: {error}")))
                }
                PairingStep::Finished => {
                    println!("Added.");
                    is_finished = Some(Instant::now());
                    continue;
                }
                PairingStep::Ended { ending } => fail(&format!("Not added: {ending:?}")),
                PairingStep::HideCode | PairingStep::WaitFor { .. } | PairingStep::AskToAddPerson { .. } => continue,
            };
            // What a step leads to comes before the steps after it.
            for step in more.into_iter().rev() {
                steps.push_front(step);
            }
        }
        if is_finished.is_some_and(|since| since.elapsed() > Duration::from_secs(5)) {
            break;
        }
    }
    net.stop();
    let identity = device.identity().expect("it's saved");
    println!("Devices: {}", identity.devices().iter().filter_map(|device| device.name.clone()).collect::<Vec<_>>().join(", "));
}

/// Sends one file or receives one, to or from any of the owner's devices nearby.
fn exchange(device: &Device, file: Option<&Path>) {
    const SERVICE: &str = "_bound._tcp";
    let mut identity = device.identity().unwrap_or_else(|| fail("Set it up first."));
    let transfers =
        Transfers::new(device.store.clone(), device.folder.join("transfers").to_str().expect("the path is text")).expect("the folder is there");
    let mut net = Net::new();
    let own_name = identity.advertised_name(now()).expect("it has a secret");
    net.listen(SERVICE, &own_name);
    net.browse(SERVICE);
    let (mut connections, mut tried, mut others) = (BTreeMap::<u64, Arc<NearbyConnection>>::new(), BTreeSet::new(), BTreeSet::new());
    let (mut last_tick, mut sending, mut is_saved, mut started) = (Instant::now(), None::<Vec<u8>>, None::<Instant>, None::<Instant>);
    let give_up = Instant::now() + Duration::from_secs(180);
    loop {
        let mut steps: Vec<(u64, NearbyStep)> = vec![];
        let mut add = |number: u64, more: Vec<NearbyStep>| steps.extend(more.into_iter().map(|step| (number, step)));
        match net.arriving.recv_timeout(Duration::from_millis(200)) {
            Ok(Event::Found(name, places)) => {
                if name != own_name && !tried.contains(&name) {
                    if let Some(secret) = identity.recognize(&name, now()) {
                        if let Some(number) = net.connect(&places) {
                            tried.insert(name);
                            let connection = NearbyConnection::connecting(&identity, device.signer(), secret, transfers.clone()).expect("it starts");
                            add(number, connection.opened());
                            connections.insert(number, connection);
                        }
                    }
                }
            }
            Ok(Event::Accepted(stream)) => {
                let number = net.start(stream);
                let connection = NearbyConnection::accepting(&identity, device.signer(), transfers.clone(), None).expect("it starts");
                add(number, connection.opened());
                connections.insert(number, connection);
            }
            Ok(Event::Received(number, bytes)) => {
                if let Some(connection) = connections.get(&number) {
                    add(number, connection.received(&bytes));
                }
            }
            Ok(Event::Drained(number)) => {
                if let Some(connection) = connections.get(&number) {
                    add(number, connection.send_more());
                }
            }
            Ok(Event::Closed(number)) => {
                if let Some(connection) = connections.remove(&number) {
                    connection.close();
                }
            }
            Err(_) => {}
        }
        if last_tick.elapsed() > Duration::from_secs(1) {
            last_tick = Instant::now();
            for (number, connection) in &connections {
                add(*number, connection.tick());
            }
            if let (Some(file), None, Some(other)) = (file, &sending, others.first()) {
                sending = start_sending(device, &identity, &transfers, file, Vec::clone(other));
                if sending.is_some() {
                    for (number, connection) in &connections {
                        add(*number, connection.update_transfers().unwrap_or_default());
                    }
                }
            }
            if let Some(id) = &sending {
                let all = transfers.list(&identity, now()).expect("the list loads");
                match all.iter().find(|one| one.is_sending && one.id == *id).map(|one| &one.status) {
                    Some(TransferStatus::Delivered) => {
                        println!("Delivered.");
                        break;
                    }
                    Some(TransferStatus::Waiting | TransferStatus::Accepted) => {}
                    other => fail(&format!("Not delivered: {other:?}")),
                }
            }
        }
        let mut steps = std::collections::VecDeque::from(steps);
        while let Some((number, step)) = steps.pop_front() {
            let Some(connection) = connections.get(&number).cloned() else { continue };
            let more = match step {
                NearbyStep::Send { bytes } => {
                    net.send(number, bytes);
                    continue;
                }
                NearbyStep::Close => {
                    net.close(number);
                    connection.close();
                    connections.remove(&number);
                    continue;
                }
                NearbyStep::Save { secrets } => {
                    for secret in secrets {
                        let opened = device.unseal(SealedFor::OwnerSecret, &secret.encapsulated_key, &secret.ciphertext, &[]);
                        device.keep_secret(secret.number, &opened.unwrap_or_else(|| fail("A secret can't be opened.")));
                    }
                    let steps = connection.save(&device.store);
                    identity = device.identity().expect("it's saved");
                    steps
                }
                NearbyStep::Ready { device: other } => {
                    println!("Connected to {}.", name_of(&identity, &other));
                    others.insert(other);
                    let _ = connection.note_contact(&device.store, now());
                    let steps = connection.say_prekeys_left(&device.store).and_then(|mut steps| {
                        steps.extend(connection.exchange_people(&device.store, &identity)?);
                        steps.extend(connection.update_transfers()?);
                        Ok(steps)
                    });
                    steps
                }
                NearbyStep::OtherIsCurrent => connection.note_contact(&device.store, now()).map(|()| vec![]),
                NearbyStep::SavePrekeys { secrets } => {
                    secrets.iter().for_each(|new| device.keep_prekeys(new));
                    Ok(connection.send_prekeys())
                }
                NearbyStep::KeepPrekeys => connection.keep_prekeys(&device.store).map(|()| vec![]),
                NearbyStep::PeopleArrived => connection.exchange_people(&device.store, &identity),
                NearbyStep::OpenFileKey { key } => connection.file_key_opened(key.transfer.clone(), device.open_file_key(&key), true),
                NearbyStep::Started { .. } => {
                    started = Some(Instant::now());
                    continue;
                }
                NearbyStep::SendMore => {
                    net.say_when_drained(number);
                    continue;
                }
                NearbyStep::PlaceFile { path, name, .. } => {
                    let size = fs::metadata(&path).map_or(0, |file| file.len());
                    let took = started.map_or(0.0, |since| since.elapsed().as_secs_f64());
                    let placed = place_file(&path, device.folder.join("Received").to_str().expect("the path is text"), &name);
                    let placed = placed.unwrap_or_else(|error| fail(&format!("Not saved: {error}")));
                    println!("Saved {placed}: {size} bytes in {took:.2} s, {:.0} MB/s.", size as f64 / 1e6 / took.max(0.001));
                    is_saved = Some(Instant::now());
                    connection.placed(PlaceResult::Done)
                }
                NearbyStep::Conflict | NearbyStep::OtherRemoved | NearbyStep::ThisRemoved => {
                    fail("The devices don't agree on who belongs to the owner.")
                }
                _ => continue,
            };
            let more = more.unwrap_or_else(|error| {
                println!("Not done: {error}");
                vec![]
            });
            for step in more.into_iter().rev() {
                steps.push_front((number, step));
            }
        }
        // The other device still has to hear that it's here.
        if file.is_none() && is_saved.is_some_and(|since| since.elapsed() > Duration::from_secs(3)) {
            break;
        }
        if Instant::now() > give_up {
            fail("Nothing happened for three minutes.");
        }
    }
    for number in connections.into_keys() {
        net.close(number);
    }
    std::thread::sleep(Duration::from_millis(500));
    net.stop();
}

fn name_of(identity: &Identity, id: &[u8]) -> String {
    identity.devices().into_iter().find(|device| device.id == id).and_then(|device| device.name).unwrap_or_default()
}

/// Encrypts the file. Until the other device has left keys here, there's nothing to encrypt it with.
fn start_sending(device: &Device, identity: &Identity, transfers: &Transfers, file: &Path, other: Vec<u8>) -> Option<Vec<u8>> {
    let begun = Instant::now();
    let name = file.file_name().unwrap_or_else(|| fail("That's not a file.")).to_string_lossy().into_owned();
    let path = file.to_str().expect("the path is text").into();
    let new = FileToSend { path, name, media_type: "application/octet-stream".into(), thumbnail: None, expires_at: now() + 86_400 };
    match transfers.send(identity, other, new, now(), device.signer(), Arc::new(Silent)) {
        Ok(sent) => {
            println!("Encrypted {} bytes in {:.2} s.", sent.size, begun.elapsed().as_secs_f64());
            Some(sent.id)
        }
        Err(BoundError::NoPrekeys) => None,
        Err(error) => fail(&format!("Not sent: {error}")),
    }
}

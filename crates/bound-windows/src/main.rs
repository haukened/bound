//! Uses the engine without a window. It agrees to everything.
use std::{
    path::Path,
    process::exit,
    sync::{
        Arc,
        mpsc::{Receiver, Sender, channel},
    },
    time::{Duration, Instant},
};

use bound_windows::{
    Act, AddingRelayStep, AddingStep, Deletion, Engine, Entry, Notice, Picked, Presence, ReceiverKind, RecoveryStep, RelayState, Screen, Shown,
    ShownDevice, ShownFile, ShownPerson, ShownRelay, Stage, start,
};

const HELP: &str = "bound-engine FOLDER setup NAME     start an identity
bound-engine FOLDER setup NAME FILE  the same, and write the recovery words to a file
bound-engine FOLDER join NAME      show digits, and join the device that types them
bound-engine FOLDER add DIGITS     add the device that shows these digits
bound-engine FOLDER send FILE      send a file to the other device, and wait until it's there
bound-engine FOLDER receive        wait for a file, and save it
bound-engine FOLDER relay          use the relay whose code comes from standard input
bound-engine FOLDER no-relay       stop using the relay
bound-engine FOLDER until STATUS   wait until the relay has this status, such as \"Online\" or \"No relay\"
bound-engine FOLDER recover NAME ADDRESS [LOST]
                                   join the identity that a relay has, with the words from standard input, and
                                   remove the device that's called LOST
bound-engine FOLDER leave FILE     leave a file for the other device at the relay, which may be off
bound-engine FOLDER look           say what's known once the relay has answered

bound-engine FOLDER meet NAME            be called NAME, show digits, and add the person who types them
bound-engine FOLDER meet NAME DIGITS     add the person who shows these digits
bound-engine FOLDER give person|any FILE send a file to the only person or to any own device, and wait for the answer
bound-engine FOLDER take|refuse          wait for a file that asks, and say yes or no
bound-engine FOLDER post FILE            leave a file for the only person at their relay
bound-engine FOLDER status NAME STATUS   wait until the file with this name has this status
bound-engine FOLDER cancel NAME          cancel a file
bound-engine FOLDER keep                 after recovering, keep the people that the relay had
bound-engine FOLDER part                 remove the only person

bound-engine FOLDER limit          take the relay from the other device
bound-engine FOLDER settle FILE    wait for a conflict, and keep this device's version, with the words in the file
bound-engine FOLDER settled        wait until the other device's version is kept
bound-engine FOLDER delete         delete the identity";

struct Bell(Sender<()>);
impl Screen for Bell {
    fn changed(&self) {
        let _ = self.0.send(());
    }
    fn tell(&self, _: Notice) {}
    fn take_back(&self, _: Vec<u8>) {}
}

/// Waits until something is shown, and confirms whatever the owner would.
fn wait<T>(engine: &Engine, changes: &Receiver<()>, seconds: u64, is_there: impl Fn(&Shown) -> Option<T>) -> T {
    let (end, mut confirmed) = (Instant::now() + Duration::from_secs(seconds), 0);
    loop {
        let shown = engine.shown();
        if let Some(asks) = shown.asks_owner.as_ref().filter(|asks| asks.number != confirmed) {
            confirmed = asks.number;
            engine.act(Act::Confirm { number: asks.number, presence: Presence::Confirmed });
        }
        if let Some(found) = is_there(&shown) {
            return found;
        }
        if let Some(problem) = shown.problem {
            fail(&format!("{problem:?}"));
        }
        if let Some(AddingStep::Warning { .. } | AddingStep::Ended { .. }) = step(&shown) {
            fail(&format!("{:?}", shown.adding));
        }
        let left = end.checked_duration_since(Instant::now()).unwrap_or_else(|| fail(&format!("Time ran out. Shown: {:?}", engine.shown())));
        let _ = changes.recv_timeout(left);
    }
}

fn step(shown: &Shown) -> Option<AddingStep> {
    shown.adding.as_ref().map(|adding| adding.step.clone())
}

fn devices(shown: &Shown) -> &[ShownDevice] {
    shown.home.as_ref().map_or(&[], |home| &home.devices)
}

fn people(shown: &Shown) -> &[ShownPerson] {
    shown.home.as_ref().map_or(&[], |home| &home.people.all)
}

fn files(shown: &Shown) -> &[ShownFile] {
    shown.home.as_ref().map_or(&[], |home| &home.files)
}

fn fail(reason: &str) -> ! {
    println!("{reason}");
    exit(1)
}

fn main() {
    let arguments: Vec<_> = std::env::args().skip(1).collect();
    let arguments: Vec<_> = arguments.iter().map(String::as_str).collect();
    let [folder, action, ref rest @ ..] = arguments[..] else { fail(HELP) };
    let (bell, changes) = channel();
    let received = Path::new(folder).join("Received").to_string_lossy().into_owned();
    let engine = start(folder.into(), received, Arc::new(Bell(bell))).unwrap_or_else(|error| fail(&error.to_string()));
    let stage = wait(&engine, &changes, 10, |shown| (shown.stage != Stage::Loading).then_some(shown.stage));
    // Tests print it if something goes wrong.
    if !engine.shown().choices.is_logging {
        engine.act(Act::StartLog { version: "Bound".into() });
    }
    if let Some(home) = engine.shown().home {
        println!("Keys are {}.", home.key_place);
    }
    match (action, rest) {
        ("setup", [name, file @ ..]) if stage == Stage::New => {
            engine.act(Act::SetUp { name: (*name).into() });
            let words = wait(&engine, &changes, 20, |shown| shown.words.clone().filter(|_| shown.home.is_some()));
            println!("Set up as {name}, with {} recovery words.", words.len());
            if let [file] = file {
                std::fs::write(file, words.join(" ")).unwrap_or_else(|error| fail(&error.to_string()));
            }
            engine.act(Act::WordsSaved);
            wait(&engine, &changes, 10, |shown| shown.home.as_ref().filter(|home| home.recovery_key_saved).map(|_| ()));
        }
        ("join", [name]) if stage == Stage::New => {
            engine.act(Act::Join { name: (*name).into() });
            wait(&engine, &changes, 20, |shown| if let Some(AddingStep::Code { .. }) = step(shown) { Some(()) } else { None });
            engine.act(Act::ChooseEntry { entry: Entry::ShowDigits });
            let digits = wait(&engine, &changes, 10, |shown| if let Some(AddingStep::Digits { digits }) = step(shown) { Some(digits) } else { None });
            println!("Digits: {digits}");
            agree(&engine, &changes);
        }
        ("add", [digits]) => {
            engine.act(Act::AddDevice);
            engine.act(Act::ChooseEntry { entry: Entry::Type });
            engine.act(Act::TypeDigits { digits: (*digits).into() });
            agree(&engine, &changes);
        }
        ("send", [file]) => {
            let path = Path::new(file).canonicalize().unwrap_or_else(|error| fail(&error.to_string()));
            let device = wait(&engine, &changes, 60, |shown| devices(shown).iter().find(|device| device.is_nearby).cloned());
            println!("{} is nearby.", device.name);
            // The other device's keys come right after that.
            std::thread::sleep(Duration::from_secs(1));
            let begun = Instant::now();
            let had = files(&engine.shown()).to_vec();
            engine.act(Act::Pick {
                files: vec![Picked { path: path.to_string_lossy().into(), thumbnail: None, copied_to: None }],
                receiver: Some(device.id.clone()),
            });
            let pick = wait(&engine, &changes, 30, |shown| Some(shown.to_send.as_ref()?.pick));
            engine.act(Act::Send { receiver: device.id, hours: 24, number: pick });
            let sent =
                wait(&engine, &changes, 120, |shown| files(shown).iter().find(|one| one.is_over && had.iter().all(|old| old.id != one.id)).cloned());
            println!("{}, {} in {:.2} s.", sent.status, sent.size, begun.elapsed().as_secs_f64());
        }
        ("receive", []) => {
            let had: Vec<_> = files(&engine.shown()).iter().filter_map(|one| one.place.clone()).collect();
            engine.act(Act::SaveAutomatically { on: true });
            let place = wait(&engine, &changes, 180, |shown| files(shown).iter().filter_map(|one| one.place.clone()).find(|one| !had.contains(one)));
            println!("Saved {}.", Path::new(&place).file_name().unwrap_or_default().to_string_lossy());
            // The other device still has to hear that.
            std::thread::sleep(Duration::from_secs(3));
        }
        ("relay", []) => {
            let code = input();
            engine.act(Act::AddRelay);
            engine.act(Act::TakeRelayCode { text: code });
            let title = wait(&engine, &changes, 10, |shown| match &shown.adding_relay.as_ref()?.step {
                AddingRelayStep::Asking { title, .. } => Some(title.clone()),
                AddingRelayStep::Code { problem: Some(problem) } => fail(problem),
                _ => None,
            });
            println!("{title} Yes.");
            engine.act(Act::AnswerRelay { yes: true });
            wait(&engine, &changes, 60, |shown| matches!(shown.adding_relay.as_ref()?.step, AddingRelayStep::Added { .. }).then_some(()));
            engine.act(Act::StopAddingRelay);
            println!("Relay: {}", online(&engine, &changes).status);
        }
        ("no-relay", []) => {
            online(&engine, &changes);
            engine.act(Act::RemoveRelay);
            wait(&engine, &changes, 20, |shown| shown.home.as_ref()?.relay.is_none().then_some(()));
            // The relay still has to hear that.
            std::thread::sleep(Duration::from_secs(5));
        }
        ("recover", [name, address, lost @ ..]) if stage == Stage::New => {
            engine.act(Act::FindDevices { words: input(), address: (*address).into() });
            let devices = wait(&engine, &changes, 60, |shown| match shown.recovery.clone()? {
                RecoveryStep::Found { devices } => Some(devices),
                RecoveryStep::Asking { address_problem: Some(problem) } => fail(&problem),
                _ => None,
            });
            println!("Found {}.", devices.iter().map(|device| device.name.as_str()).collect::<Vec<_>>().join(", "));
            let lost = devices.into_iter().filter(|device| lost.contains(&device.name.as_str())).map(|device| device.id).collect();
            engine.act(Act::Recover { name: (*name).into(), lost });
            wait(&engine, &changes, 60, |shown| (shown.recovery == Some(RecoveryStep::Recovered) && shown.home.is_some()).then_some(()));
            engine.act(Act::StopRecovering);
            look(&engine, &changes);
        }
        ("leave", [file]) => {
            let path = Path::new(file).canonicalize().unwrap_or_else(|error| fail(&error.to_string()));
            online(&engine, &changes);
            // The relay also has the other device, if that's new, and its keys.
            std::thread::sleep(Duration::from_secs(3));
            let device = wait(&engine, &changes, 30, |shown| devices(shown).iter().find(|device| !device.is_this_device).cloned());
            let known = engine.shown().home.map_or(0, |home| home.files.len());
            engine.act(Act::Pick {
                files: vec![Picked { path: path.to_string_lossy().into(), thumbnail: None, copied_to: None }],
                receiver: Some(device.id.clone()),
            });
            let pick = wait(&engine, &changes, 30, |shown| Some(shown.to_send.as_ref()?.pick));
            engine.act(Act::Send { receiver: device.id, hours: 24, number: pick });
            let status = wait(&engine, &changes, 120, |shown| {
                let files = &shown.home.as_ref()?.files;
                let newest = files.first().filter(|one| files.len() > known && one.is_sending)?;
                ["Sent", "Delivered"].contains(&newest.status.as_str()).then(|| newest.status.clone())
            });
            println!("{status}.");
        }
        ("until", [status]) => wait(&engine, &changes, 60, |shown| {
            let relay = shown.home.as_ref()?.relay.as_ref();
            (relay.map_or("No relay", |relay| relay.status.as_str()) == *status).then_some(())
        }),
        ("look", []) => look(&engine, &changes),
        _ => with_people(&engine, &changes, action, rest),
    }
    engine.stop();
}

/// Whatever shouldn't be seen in a list of programs that run.
fn input() -> String {
    std::io::read_to_string(std::io::stdin()).unwrap_or_else(|error| fail(&error.to_string()))
}

fn online(engine: &Engine, changes: &Receiver<()>) -> ShownRelay {
    wait(engine, changes, 60, |shown| shown.home.as_ref()?.relay.clone().filter(|relay| relay.state == RelayState::Online))
}

/// Says everything once there's been time to hear it.
fn look(engine: &Engine, changes: &Receiver<()>) {
    wait(engine, changes, 60, |shown| {
        let is_online = || shown.home.as_ref()?.relay.as_ref().filter(|relay| relay.state == RelayState::Online);
        is_online().map(|_| ())
    });
    engine.act(Act::AskRelayUsage);
    std::thread::sleep(Duration::from_secs(5));
    let shown = engine.shown();
    println!("Stage: {:?}", shown.stage);
    println!("Devices: {}", devices(&shown).iter().map(|device| device.name.as_str()).collect::<Vec<_>>().join(", "));
    let Some(home) = shown.home else { return };
    if let Some(relay) = home.relay {
        println!("Relay: {}, {}", relay.status, relay.storage.unwrap_or_default());
    }
    for file in home.files {
        println!("{}: {}", file.name, file.status);
    }
}

/// What concerns other people, and what ends things.
fn with_people(engine: &Engine, changes: &Receiver<()>, action: &str, rest: &[&str]) {
    match (action, rest) {
        ("meet", [name, digits @ ..]) => {
            engine.act(Act::AddPerson);
            let asks = |shown: &Shown| shown.home.as_ref().is_some_and(|home| home.people.asks_own_name);
            if wait(engine, changes, 10, |shown| if asks(shown) { Some(true) } else { step(shown).map(|_| false) }) {
                engine.act(Act::SetOwnName { name: (*name).into() });
                wait(engine, changes, 10, step);
            }
            if let [digits] = digits {
                engine.act(Act::ChooseEntry { entry: Entry::Type });
                engine.act(Act::TypeDigits { digits: (*digits).into() });
            } else {
                engine.act(Act::ChooseEntry { entry: Entry::ShowDigits });
                let digits =
                    wait(engine, changes, 10, |shown| if let Some(AddingStep::Digits { digits }) = step(shown) { Some(digits) } else { None });
                println!("Digits: {digits}");
            }
            let title = wait(engine, changes, 60, |shown| if let Some(AddingStep::Asking { title, .. }) = step(shown) { Some(title) } else { None });
            println!("{title} Yes.");
            engine.act(Act::Answer { yes: true });
            let added = wait(engine, changes, 60, |shown| shown.home.as_ref()?.people.just_added.clone().filter(|_| shown.adding.is_none()));
            println!("Added {}.", added.name);
            engine.act(Act::FinishAddingPerson);
            std::thread::sleep(Duration::from_secs(3));
        }
        ("give", [whom, file]) => {
            let kind = if *whom == "any" { ReceiverKind::Any } else { ReceiverKind::Person };
            let path = Path::new(file).canonicalize().unwrap_or_else(|error| fail(&error.to_string()));
            let earlier: Vec<_> = files(&engine.shown()).iter().map(|file| file.id.clone()).collect();
            engine.act(Act::Pick { files: vec![Picked { path: path.to_string_lossy().into(), thumbnail: None, copied_to: None }], receiver: None });
            let to_send = wait(engine, changes, 30, |shown| shown.to_send.clone());
            let Some(receiver) = to_send.receivers.into_iter().find(|one| one.kind == kind) else { fail("There's nobody to send to.") };
            engine.act(Act::Send { receiver: receiver.id, hours: 24, number: to_send.pick });
            let status = wait(engine, changes, 120, |shown| {
                files(shown).iter().find(|one| one.is_sending && one.is_over && !earlier.contains(&one.id)).map(|one| one.status.clone())
            });
            println!("To {}: {status}", receiver.name);
        }
        ("take" | "refuse", []) => {
            // What a person sends asks all the same.
            engine.act(Act::SaveAutomatically { on: true });
            let file = wait(engine, changes, 120, |shown| files(shown).iter().find(|one| one.asks).cloned());
            println!("{} from {}: {}", file.name, file.other, file.status);
            if file.place.is_some() {
                fail("It was saved without asking.");
            }
            engine.act(if action == "take" { Act::Save { file: file.id.clone() } } else { Act::Decline { file: file.id.clone() } });
            let status =
                wait(engine, changes, 120, |shown| files(shown).iter().find(|one| one.id == file.id && one.is_over).map(|one| one.status.clone()));
            println!("{status}");
            std::thread::sleep(Duration::from_secs(3));
        }
        // Files and people at relays, while nobody is near.
        ("post", [file]) => {
            let path = Path::new(file).canonicalize().unwrap_or_else(|error| fail(&error.to_string()));
            let person = wait(engine, changes, 10, |shown| people(shown).first().cloned());
            let earlier: Vec<_> = files(&engine.shown()).iter().map(|file| file.id.clone()).collect();
            let picked = Picked { path: path.to_string_lossy().into(), thumbnail: None, copied_to: None };
            engine.act(Act::Pick { files: vec![picked], receiver: Some(person.id.clone()) });
            let pick = wait(engine, changes, 30, |shown| Some(shown.to_send.as_ref()?.pick));
            engine.act(Act::Send { receiver: person.id, hours: 24, number: pick });
            let status = wait(engine, changes, 120, |shown| {
                let file = files(shown).iter().find(|one| one.is_sending && !earlier.contains(&one.id))?;
                let is_moving = file.status == "Sending" || file.status.ends_with("not nearby") || file.status.contains("waiting for");
                (!is_moving).then(|| file.status.clone())
            });
            println!("{status}.");
        }
        ("status", [name, status]) => {
            let is_it = |file: &&ShownFile| file.name == *name && file.status == *status;
            let file = wait(engine, changes, 120, |shown| files(shown).iter().find(is_it).cloned());
            println!("{}: {} {}", file.name, file.status, file.detail.unwrap_or_default());
        }
        ("cancel", [name]) => {
            let is_it = |file: &&ShownFile| file.name == *name && file.can_cancel;
            let file = wait(engine, changes, 10, |shown| files(shown).iter().find(is_it).cloned());
            engine.act(Act::Cancel { file: file.id });
        }
        ("keep", []) => {
            let all = wait(engine, changes, 60, |shown| {
                let all = &shown.home.as_ref()?.people;
                all.all.first().filter(|_| all.needs_check)?;
                Some(all.all.clone())
            });
            for person in all {
                println!("{}: {}", person.name, person.paused.map_or("Ready".into(), |paused| paused.title));
            }
            engine.act(Act::KeepPeople);
            wait(engine, changes, 20, |shown| shown.home.as_ref().filter(|home| !home.people.needs_check).map(|_| ()));
            println!("Kept.");
            // The relay still has to hear that.
            std::thread::sleep(Duration::from_secs(5));
        }
        ("part", []) => {
            let person = wait(engine, changes, 10, |shown| people(shown).first().cloned());
            println!("{}", person.if_removed);
            engine.act(Act::RemovePerson { person: person.id });
            wait(engine, changes, 10, |shown| (shown.home.is_some() && people(shown).is_empty()).then_some(()));
            println!("Removed {}.", person.name);
        }
        ("limit", []) => {
            let other = |shown: &Shown| devices(shown).iter().find(|device| !device.is_this_device).cloned();
            let device = wait(engine, changes, 10, other).id;
            engine.act(Act::Limit { device, sends: true, receives: true, uses_relay: false });
            wait(engine, changes, 10, |shown| other(shown).filter(|device| !device.uses_relay).map(|_| ()));
        }
        ("settle", [file]) => {
            let words = std::fs::read_to_string(file).unwrap_or_else(|error| fail(&error.to_string()));
            let conflict = wait(engine, changes, 60, |shown| shown.home.as_ref()?.conflict.clone());
            for (whose, version) in [("This", conflict.this_device), ("Other", conflict.other)] {
                let all: Vec<_> = version.changes.iter().map(|change| format!("{} ({})", change.title, change.origin.text)).collect();
                println!("{whose}: {}", all.join(", "));
            }
            engine.act(Act::Settle { keep_this: true, words });
            wait(engine, changes, 20, |shown| shown.home.as_ref().filter(|home| !home.is_in_conflict).map(|_| ()));
            wait(engine, changes, 60, |shown| devices(shown).iter().find(|device| device.is_nearby).map(|_| ()));
            println!("Settled.");
            std::thread::sleep(Duration::from_secs(5));
        }
        ("settled", []) => {
            wait(engine, changes, 90, |shown| {
                let is_limited = devices(shown).iter().any(|device| device.is_this_device && !device.uses_relay);
                shown.home.as_ref().filter(|home| is_limited && !home.is_in_conflict).map(|_| ())
            });
            println!("The other device's version is here.");
            // The other device waits until this one is nearby, and may not have seen it yet.
            std::thread::sleep(Duration::from_secs(5));
        }
        ("delete", []) => {
            engine.act(Act::DeleteIdentity);
            wait(engine, changes, 60, |shown| match &shown.deletion {
                Some(Deletion::Stopped { left }) if !left.is_empty() => {
                    fail(&left.iter().map(|relay| format!("{}: {}", relay.name, relay.why)).collect::<Vec<_>>().join(", "))
                }
                _ => (shown.stage == Stage::New).then_some(()),
            });
            println!("Deleted.");
        }
        _ => fail(HELP),
    }
}

/// Says yes to the other device, and waits until it's added.
fn agree(engine: &Engine, changes: &Receiver<()>) {
    let title = wait(engine, changes, 60, |shown| if let Some(AddingStep::Asking { title, .. }) = step(shown) { Some(title) } else { None });
    println!("{title} Yes.");
    engine.act(Act::Answer { yes: true });
    let all = wait(engine, changes, 60, |shown| {
        let names: Vec<_> = devices(shown).iter().map(|device| device.name.clone()).collect();
        (matches!(step(shown), None | Some(AddingStep::Added { .. })) && names.len() > 1).then(|| names.join(", "))
    });
    println!("Devices: {all}");
    // The other device may not have finished.
    std::thread::sleep(Duration::from_secs(3));
}

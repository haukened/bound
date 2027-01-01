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
    Act, AddingRelayStep, AddingStep, Engine, Entry, Picked, Presence, RecoveryStep, RelayState, Screen, Shown, ShownDevice, ShownRelay, Stage,
};

const HELP: &str = "bound-engine FOLDER setup NAME     start an identity; with a file as well, write the recovery words there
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
bound-engine FOLDER look           say what's known once the relay has answered";

struct Bell(Sender<()>);
impl Screen for Bell {
    fn changed(&self) {
        let _ = self.0.send(());
    }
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
    let engine = Engine::start(folder.into(), received, Arc::new(Bell(bell))).unwrap_or_else(|error| fail(&error.to_string()));
    let stage = wait(&engine, &changes, 10, |shown| (shown.stage != Stage::Loading).then_some(shown.stage));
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
            engine.act(Act::Pick { files: vec![Picked { path: path.to_string_lossy().into(), thumbnail: None }], receiver: Some(device.id.clone()) });
            wait(&engine, &changes, 30, |shown| shown.to_send.clone());
            engine.act(Act::Send { receiver: device.id, days: 1 });
            let size = wait(&engine, &changes, 120, |shown| {
                shown.home.as_ref()?.files.iter().find(|one| one.is_sending && one.status == "Delivered").map(|one| one.size.clone())
            });
            println!("Encrypted, sent and saved {size} in {:.2} s.", begun.elapsed().as_secs_f64());
        }
        ("receive", []) => {
            let places = |shown: &Shown| -> Vec<_> { shown.home.iter().flat_map(|home| &home.files).filter_map(|one| one.place.clone()).collect() };
            let before = places(&engine.shown());
            engine.act(Act::SaveAutomatically { on: true });
            let place = wait(&engine, &changes, 180, |shown| places(shown).into_iter().find(|place| !before.contains(place)));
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
            engine.act(Act::Pick { files: vec![Picked { path: path.to_string_lossy().into(), thumbnail: None }], receiver: Some(device.id.clone()) });
            wait(&engine, &changes, 30, |shown| shown.to_send.clone());
            engine.act(Act::Send { receiver: device.id, days: 1 });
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
        _ => fail(HELP),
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

/// Says yes to the other device, and waits until it's added.
fn agree(engine: &Engine, changes: &Receiver<()>) {
    let title = wait(engine, changes, 60, |shown| if let Some(AddingStep::Asking { title, .. }) = step(shown) { Some(title) } else { None });
    println!("{title} Yes.");
    engine.act(Act::Answer { yes: true });
    let all = wait(engine, changes, 60, |shown| {
        let names: Vec<_> = devices(shown).iter().map(|device| device.name.clone()).collect();
        (shown.adding.is_none() && names.len() > 1).then(|| names.join(", "))
    });
    println!("Devices: {all}");
    // The other device may not have finished.
    std::thread::sleep(Duration::from_secs(3));
}

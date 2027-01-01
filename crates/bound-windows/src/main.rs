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

use bound_windows::{Act, AddingStep, Engine, Entry, Picked, Presence, Screen, Shown, ShownDevice, ShownFile, Stage};

const HELP: &str = "bound-engine FOLDER setup NAME     start an identity
bound-engine FOLDER join NAME      show digits, and join the device that types them
bound-engine FOLDER add DIGITS     add the device that shows these digits
bound-engine FOLDER send FILE      send a file to the other device, and wait until it's there
bound-engine FOLDER receive        wait for a file, and save it";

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

fn files(shown: &Shown) -> Vec<ShownFile> {
    shown.home.as_ref().map_or_else(Vec::new, |home| home.files.clone())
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
        ("setup", [name]) if stage == Stage::New => {
            engine.act(Act::SetUp { name: (*name).into() });
            let words = wait(&engine, &changes, 20, |shown| shown.words.clone().filter(|_| shown.home.is_some()));
            println!("Set up as {name}, with {} recovery words.", words.len());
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
            let had = files(&engine.shown());
            engine.act(Act::Pick { files: vec![Picked { path: path.to_string_lossy().into(), thumbnail: None }], receiver: Some(device.id.clone()) });
            wait(&engine, &changes, 30, |shown| shown.to_send.clone());
            engine.act(Act::Send { receiver: device.id, hours: 24 });
            let sent =
                wait(&engine, &changes, 120, |shown| files(shown).into_iter().find(|one| one.is_over && had.iter().all(|old| old.id != one.id)));
            println!("{}, {} in {:.2} s.", sent.status, sent.size, begun.elapsed().as_secs_f64());
        }
        ("receive", []) => {
            let had: Vec<_> = files(&engine.shown()).into_iter().filter_map(|one| one.place).collect();
            engine.act(Act::SaveAutomatically { on: true });
            let place = wait(&engine, &changes, 180, |shown| files(shown).into_iter().filter_map(|one| one.place).find(|one| !had.contains(one)));
            println!("Saved {}.", Path::new(&place).file_name().unwrap_or_default().to_string_lossy());
            // The other device still has to hear that.
            std::thread::sleep(Duration::from_secs(3));
        }
        _ => fail(HELP),
    }
    engine.stop();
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

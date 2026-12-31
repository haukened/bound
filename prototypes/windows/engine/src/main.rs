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

use bound_windows_engine::{Adding, Engine, FileState, Screen, Shown};

const HELP: &str = "bound-windows-engine FOLDER setup NAME     start an identity
bound-windows-engine FOLDER join NAME      show digits, and join the device that types them
bound-windows-engine FOLDER add DIGITS     add the device that shows these digits
bound-windows-engine FOLDER send FILE      send a file to the other device, and wait until it's there
bound-windows-engine FOLDER receive        wait for a file, and save it";

struct Bell(Sender<()>);
impl Screen for Bell {
    fn changed(&self) {
        let _ = self.0.send(());
    }
}

/// Waits until something is shown.
fn wait<T>(engine: &Engine, changes: &Receiver<()>, seconds: u64, is_there: impl Fn(&Shown) -> Option<T>) -> T {
    let end = Instant::now() + Duration::from_secs(seconds);
    loop {
        let shown = engine.shown();
        if let Some(found) = is_there(&shown) {
            return found;
        }
        if let Some(problem) = shown.problem {
            fail(&problem);
        }
        let left = end.checked_duration_since(Instant::now()).unwrap_or_else(|| fail(&format!("Time ran out. Shown: {:?}", engine.shown())));
        let _ = changes.recv_timeout(left);
    }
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
    let engine = Engine::start(folder.into(), Arc::new(Bell(bell))).unwrap_or_else(|error| fail(&error.to_string()));
    println!("Keys are {}.", engine.shown().key_place);
    match (action, rest) {
        ("setup", [name]) => {
            engine.set_up((*name).into());
            wait(&engine, &changes, 10, |shown| shown.is_set_up.then_some(()));
            println!("Set up as {name}.");
        }
        ("join", [name]) => {
            engine.show_digits((*name).into());
            let digits =
                wait(&engine, &changes, 10, |shown| if let Some(Adding::Digits { digits }) = &shown.adding { Some(digits.clone()) } else { None });
            println!("Digits: {digits}");
            agree(&engine, &changes);
        }
        ("add", [digits]) => {
            engine.type_digits((*digits).into(), String::new());
            agree(&engine, &changes);
        }
        ("send", [file]) => {
            let path = Path::new(file).canonicalize().unwrap_or_else(|error| fail(&error.to_string()));
            let device = wait(&engine, &changes, 60, |shown| shown.devices.iter().find(|device| device.is_nearby).cloned());
            println!("{} is nearby.", device.name);
            // The other device's keys come right after that.
            std::thread::sleep(Duration::from_secs(1));
            let begun = Instant::now();
            engine.send(device.id, path.to_string_lossy().into());
            let sent = |shown: &Shown| shown.files.iter().find(|one| one.is_sending && one.state == FileState::Done).map(|one| one.size);
            let size = wait(&engine, &changes, 120, sent);
            let took = begun.elapsed().as_secs_f64();
            println!("Encrypted, sent and saved {size} bytes in {took:.2} s, {:.0} MB/s.", size as f64 / 1e6 / took);
        }
        ("receive", []) => {
            let saved = |shown: &Shown| shown.files.iter().find(|one| !one.is_sending && one.state == FileState::Done).map(|one| one.name.clone());
            let name = wait(&engine, &changes, 180, saved);
            println!("Saved {name}.");
            // The other device still has to hear that.
            std::thread::sleep(Duration::from_secs(3));
        }
        _ => fail(HELP),
    }
    engine.stop();
}

/// Says yes to the other device, and waits until it's added.
fn agree(engine: &Engine, changes: &Receiver<()>) {
    let name = wait(engine, changes, 60, |shown| if let Some(Adding::Asking { name }) = &shown.adding { Some(name.clone()) } else { None });
    println!("Agreed to {name}.");
    engine.answer(true);
    let names = |shown: &Shown| shown.devices.iter().map(|device| device.name.clone()).collect::<Vec<_>>().join(", ");
    let all = wait(engine, changes, 60, |shown| (shown.adding.is_none() && shown.devices.len() > 1).then(|| names(shown)));
    println!("Devices: {all}");
    // The other device may not have finished.
    std::thread::sleep(Duration::from_secs(3));
}

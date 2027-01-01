//! What the owner sees after an error in Bound itself, and that they never wait for the network.
use std::sync::mpsc::{Sender, channel};

use super::*;
use crate::{Engine, Notice};

struct Nobody;
impl Screen for Nobody {
    fn changed(&self) {}
    fn tell(&self, _: Notice) {}
    fn take_back(&self, _: Vec<u8>) {}
}

fn say<T>(to: &Sender<T>, what: T) -> Done {
    let _ = to.send(what);
    Ok(())
}

struct Pc(PathBuf, Arc<Engine>);

impl Pc {
    fn new(name: &str) -> Self {
        let folder = std::env::temp_dir().join(format!("bound-work-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        let path = |folder: PathBuf| folder.to_string_lossy().into_owned();
        let engine = Engine::start(path(folder.clone()), path(folder.join("Received")), Arc::new(Nobody), crate::tests::platform()).unwrap();
        Self(folder, engine)
    }

    fn set_up(name: &str) -> Self {
        let pc = Self::new(name);
        pc.1.act(Act::SetUp { name: "PC".into() });
        pc.until(|shown| shown.asks_owner.is_some());
        pc.1.act(Act::Confirm { number: 1, presence: Presence::Confirmed });
        pc.until(|shown| shown.words.is_some());
        pc
    }

    fn has(&self, act: impl FnOnce(&mut Work) -> Done + Send + 'static) {
        assert!(self.1.events.send(Event::Own(Own::Then(Box::new(act)))).is_ok());
    }

    fn until(&self, is_so: impl Fn(&Shown) -> bool) {
        let begun = Instant::now();
        while !is_so(&self.1.shown()) {
            assert!(begun.elapsed() < Duration::from_secs(20), "{:?}", self.1.shown());
            thread::sleep(Duration::from_millis(10));
        }
    }
}

impl Drop for Pc {
    fn drop(&mut self) {
        self.1.stop();
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn after_an_error_in_bound_the_owner_can_try_again() {
    let pc = Pc::set_up("error");
    let errors: [fn(&mut Work) -> Done; 3] = [
        |_| panic!("here"),
        |work| {
            work.after(Duration::ZERO, |_| panic!("later"));
            Ok(())
        },
        |work| {
            work.job(|| panic!("on another thread"), |_, ()| Ok(()));
            Ok(())
        },
    ];
    for error in errors {
        pc.has(error);
        pc.until(|shown| shown.stage == Stage::Failed && shown.home.is_none() && shown.words.is_none() && !shown.is_busy);
        pc.1.act(Act::OpenAgain);
        pc.until(|shown| shown.stage == Stage::Ready && shown.home.is_some());
    }
}

/// A job from before the error comes back to nothing that it knows.
#[test]
fn what_began_before_an_error_changes_nothing() {
    let pc = Pc::new("before");
    let (go_on, waits) = channel::<()>();
    let (tell, told) = channel();
    pc.has(move |work| {
        work.job(move || waits.recv(), move |_, _| say(&tell, ()));
        Ok(())
    });
    pc.has(|_| panic!("here"));
    pc.until(|shown| shown.stage == Stage::Failed);
    go_on.send(()).unwrap();
    assert!(told.recv_timeout(Duration::from_secs(5)).is_err());
}

#[test]
fn a_screen_never_waits() {
    let pc = Pc::new("waits");
    let (go_on, waits) = channel::<()>();
    pc.has(move |_| {
        let _ = waits.recv();
        Ok(())
    });
    // As many as there's room for, as if they came from the network.
    while pc.1.events.try_send(Event::Own(Own::Then(Box::new(|_| Ok(()))))).is_ok() {}
    let begun = Instant::now();
    pc.1.act(Act::SetUp { name: "PC".into() });
    (0..1000).for_each(|_| pc.1.act(Act::SawProblem));
    assert!(begun.elapsed() < Duration::from_secs(1));
    // Quitting waits a little, and not for long.
    pc.1.stop();
    assert!(begun.elapsed() < crate::LONGEST_GOODBYE + Duration::from_secs(1));
    go_on.send(()).unwrap();
}

#[test]
fn deleting_everything_while_a_file_is_saved_leaves_no_note_of_it() {
    let pc = Pc::set_up("erased");
    let (tell, told) = channel();
    let files = ["one", "two"].map(|name| pc.0.join(name));
    files.iter().for_each(|file| std::fs::write(file, "Hello").unwrap());
    pc.has(move |work| {
        let [one, two] = files.map(|file| file.to_string_lossy().into_owned());
        let also = tell.clone();
        work.place(vec![1; 16], one, "One.txt".into(), move |_, result| say(&tell, result));
        work.vault.erase()?;
        // Nobody can say any more whether this was a folder.
        work.place(vec![2; 16], two, "Two.txt".into(), move |_, result| say(&also, result));
        Ok(())
    });
    let mut results = [told.recv().unwrap(), told.recv().unwrap()];
    results.sort_by_key(|result| *result == PlaceResult::Done);
    assert!(results == [PlaceResult::Unavailable, PlaceResult::Done]);
    assert!(pc.0.join("Received/One.txt").exists() && !pc.0.join("Received/Two.txt").exists());
    assert!(!std::fs::read_to_string(pc.0.join("settings")).unwrap_or_default().contains("One.txt"));
}

#[test]
fn only_notices_since_the_start_are_its_own() {
    let (before, now) = (Pc::new("notices"), Pc::new("notices-again"));
    let (tell, told) = channel();
    now.has(move |work| say(&tell, work.notices.proof.clone()));
    let proof = told.recv().unwrap();
    assert!(now.1.is_own(proof.clone()) && !before.1.is_own(proof));
    assert!(!now.1.is_own(String::new()));
}

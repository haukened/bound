//! What the owner sees after an error in Bound itself, and that they never wait for the network.
use std::sync::mpsc::channel;

use super::*;
use crate::{Engine, Notice};

struct Nobody;
impl Screen for Nobody {
    fn changed(&self) {}
    fn tell(&self, _: Notice) {}
    fn take_back(&self, _: Vec<u8>) {}
}

struct Pc(PathBuf, Arc<Engine>);

impl Pc {
    fn new(name: &str) -> Self {
        let folder = std::env::temp_dir().join(format!("bound-work-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        let path = |folder: PathBuf| folder.to_string_lossy().into_owned();
        let engine = Engine::start(path(folder.clone()), path(folder.join("Received")), Arc::new(Nobody)).unwrap();
        Self(folder, engine)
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
    let pc = Pc::new("error");
    pc.1.act(Act::SetUp { name: "PC".into() });
    pc.until(|shown| shown.asks_owner.is_some());
    pc.1.act(Act::Confirm { number: 1, presence: Presence::Confirmed });
    pc.until(|shown| shown.words.is_some());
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
        work.job(move || waits.recv(), move |_, _| Ok(tell.send(()).unwrap_or_default()));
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
    pc.has(move |_| Ok(waits.recv().unwrap_or_default()));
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

//! What the owner sees after an error in Bound itself, and that they never wait for the network.
use std::sync::mpsc::{Sender, channel};

use super::*;
use crate::{
    Engine, Notice,
    photos::Arrived,
    platform::Phone,
    tests::{Opening, Trouble, platform},
};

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

struct Pc(PathBuf, Arc<Engine>, Opening);

impl Pc {
    fn new(name: &str) -> Self {
        Self::with(name, None)
    }

    fn with(name: &str, phone: Option<Phone>) -> Self {
        let folder = std::env::temp_dir().join(format!("bound-work-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        let path = |folder: PathBuf| folder.to_string_lossy().into_owned();
        let mut platform = Platform { phone, ..platform() };
        let safe = Opening::new(&mut platform);
        let engine = Engine::start(path(folder.clone()), path(folder.join("Received")), Arc::new(Nobody), platform).unwrap();
        Self(folder, engine, safe)
    }

    fn set_up(name: &str) -> Self {
        Self::new(name).ready()
    }

    fn ready(self) -> Self {
        let pc = self;
        pc.1.act(Act::SetUp { name: "PC".into() });
        pc.say_yes(1);
        pc.until(|shown| shown.words.is_some());
        pc
    }

    /// Waits until the owner is asked for this time.
    fn is_asked(&self, number: u32) {
        self.until(|shown| shown.asks_owner.as_ref().is_some_and(|asks| asks.number == number));
        // The safe has heard of each, and that what was before is over.
        let mut order: Vec<_> = (1..=number).flat_map(|number| [Some(number), None]).collect();
        order.pop();
        assert_eq!(self.2.counts().order, order);
    }

    /// Opens the key first, as a phone does.
    fn say_yes(&self, number: u32) {
        self.is_asked(number);
        self.2.open_key();
        self.1.act(Act::Confirm { number, presence: Presence::Confirmed });
    }

    /// Waits until so many things were over, and returns how often the key signed.
    fn ended(&self, ends: u32) -> u32 {
        let begun = Instant::now();
        while self.2.counts().ends < ends {
            assert!(begun.elapsed() < Duration::from_secs(20), "{:?}", self.1.shown());
            thread::sleep(Duration::from_millis(10));
        }
        let counts = self.2.counts();
        assert_eq!(counts.ends, ends);
        let order: Vec<_> = (1..=ends).flat_map(|number| [Some(number), None]).collect();
        assert!(counts.order.starts_with(&order), "{:?}", counts.order);
        counts.signed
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

#[test]
fn each_yes_is_for_one_thing_and_ends_with_it() {
    let pc = Pc::set_up("yes");
    assert_eq!(pc.ended(1), 1);
    let words = pc.1.shown().words.unwrap().join(" ");
    let replace = |words: &str| pc.1.act(Act::ReplaceRecoveryKey { words: words.into() });

    replace(&words);
    pc.is_asked(2);
    pc.1.act(Act::Confirm { number: 2, presence: Presence::Refused });
    assert_eq!(pc.ended(2), 1);
    replace(&words);
    pc.is_asked(3);
    pc.1.act(Act::Confirm { number: 3, presence: Presence::NoPin });
    pc.until(|shown| shown.problem.is_some());
    assert_eq!(pc.ended(3), 1);
    pc.1.act(Act::SawProblem);

    // It fails.
    replace("Something else");
    pc.say_yes(4);
    pc.until(|shown| shown.problem.as_ref().is_some_and(|problem| problem.title == "Wrong words"));
    assert_eq!(pc.ended(4), 1);
    pc.1.act(Act::SawProblem);

    // The system says that the key isn't open. That's as if they said no, and nothing has changed.
    replace(&words);
    pc.is_asked(5);
    pc.1.act(Act::Confirm { number: 5, presence: Presence::Confirmed });
    assert_eq!(pc.ended(5), 1);
    assert_eq!(std::mem::take(&mut pc.2.counts().refused), 1);
    pc.until(|shown| shown.asks_owner.is_none() && shown.problem.is_none());
    replace(&words);
    pc.say_yes(6);
    pc.until(|shown| shown.words.as_ref().is_some_and(|new| new.join(" ") != words));
    assert_eq!(pc.ended(6), 2);

    // Something to show signs nothing.
    pc.1.act(Act::ShowWords);
    pc.say_yes(7);
    assert_eq!(pc.ended(7), 2);
    assert_eq!(pc.2.counts().refused, 0);
}

#[test]
fn setup_can_be_tried_again_if_the_key_was_not_open() {
    let pc = Pc::new("closed");
    pc.1.act(Act::SetUp { name: "PC".into() });
    pc.is_asked(1);
    pc.1.act(Act::Confirm { number: 1, presence: Presence::Confirmed });
    assert_eq!((pc.ended(1), pc.2.counts().refused), (0, 1));
    pc.until(|shown| shown.stage == Stage::New && shown.asks_owner.is_none() && shown.words.is_none() && shown.problem.is_none());
    pc.1.act(Act::SetUp { name: "PC".into() });
    pc.say_yes(2);
    pc.until(|shown| shown.stage == Stage::Ready && shown.words.is_some());
    assert_eq!(pc.ended(2), 1);
}

#[test]
fn what_the_owner_was_asked_ends_whatever_happens() {
    let pc = Pc::set_up("whatever");
    let ask = |work: &mut Work| work.confirm("do this", "Not done", |_, _| Ok(()));
    // An error in Bound, before they answer and after.
    pc.has(move |work| {
        ask(work);
        Ok(())
    });
    pc.is_asked(2);
    pc.has(|_| panic!("here"));
    pc.ended(2);
    pc.until(|shown| shown.stage == Stage::Failed);
    pc.has(|work| {
        work.confirm("break", "Not done", |_, _| panic!("there"));
        Ok(())
    });
    pc.say_yes(3);
    pc.ended(3);
    pc.1.act(Act::OpenAgain);
    pc.until(|shown| shown.stage == Stage::Ready && shown.home.is_some());

    // Adding something else takes the place of what was asked, and it ends with adding.
    pc.has(move |work| {
        ask(work);
        Ok(())
    });
    pc.is_asked(4);
    pc.has(|work| {
        work.confirm_adding("add this".into(), |_, _| Ok(()));
        Ok(())
    });
    pc.is_asked(5);
    pc.has(|work| {
        work.forget_confirming_adding();
        Ok(())
    });
    pc.ended(5);

    // Nobody answers before Bound ends.
    pc.has(move |work| {
        ask(work);
        Ok(())
    });
    pc.is_asked(6);
    pc.1.stop();
    pc.ended(6);
}

#[test]
fn nothing_else_is_asked_while_another_thread_still_signs() {
    let pc = Pc::set_up("signs");
    let (go_on, waits) = channel::<()>();
    let (tell, told) = channel();
    pc.has(move |work| {
        work.confirm("sign", "Not signed", move |work, asking| {
            let sign = work.vault.admin_signer(asking.clone())?;
            let signs = move || {
                let _ = waits.recv();
                (sign(b"one").is_ok(), sign(b"two").is_ok())
            };
            work.job(signs, move |_, signed| say(&tell, signed));
            Ok(())
        });
        Ok(())
    });
    pc.say_yes(2);
    pc.until(|shown| shown.asks_owner.is_none());
    let (also, asked) = channel();
    pc.has(move |work| {
        work.confirm("something else", "Not done", |_, _| Ok(()));
        work.confirm_adding("add this".into(), |_, _| Ok(()));
        say(&also, work.pending.is_some())
    });
    assert!(!asked.recv().unwrap());
    assert_eq!(pc.ended(1), 1);
    assert_eq!(pc.2.counts().order, [Some(1), None, Some(2)], "nobody was asked anything else");
    go_on.send(()).unwrap();
    assert_eq!(told.recv().unwrap(), (true, true));
    assert_eq!(pc.ended(2), 3);
    pc.1.act(Act::ShowWords);
    pc.say_yes(3);
    assert_eq!((pc.ended(3), pc.2.counts().refused), (3, 0));
}

/// The folder can be Downloads, where everything else is too.
#[test]
fn touches_nothing_else_in_the_folder_for_files() {
    let pc = Pc::set_up("others");
    let received = pc.0.join("Received");
    let (other, own) = (received.join(".bound-folder-0102"), received.join(".bound-folder-0304"));
    for folder in [&other, &own] {
        std::fs::create_dir_all(folder.join("unpacked")).unwrap();
    }
    std::fs::write(received.join("Lease.pdf"), "theirs").unwrap();
    let folder = received.to_string_lossy().into_owned();
    let (tell, told) = channel();
    pc.has(move |work| {
        work.vault.settings.set("unpacks-0304", Some(&folder))?;
        work.settle_leftovers();
        say(&tell, work.vault.settings.all("unpacks-").count())
    });
    assert_eq!(told.recv().unwrap(), 0);
    assert!(other.join("unpacked").is_dir() && !own.exists());
    assert_eq!(std::fs::read(received.join("Lease.pdf")).unwrap(), b"theirs");

    // A name that's taken stays taken.
    let arrived = pc.0.join("arrived");
    std::fs::write(&arrived, "ours").unwrap();
    let (tell, told) = channel();
    let path = arrived.to_string_lossy().into_owned();
    pc.has(move |work| {
        work.place(vec![5; 16], path, "Lease.pdf".into(), move |_, result| say(&tell, result));
        Ok(())
    });
    assert_eq!(told.recv().unwrap(), PlaceResult::Done);
    assert_eq!(std::fs::read(received.join("Lease.pdf")).unwrap(), b"theirs");
    assert_eq!(std::fs::read(received.join("Lease (2).pdf")).unwrap(), b"ours");
}

#[test]
fn makes_the_usual_folder_or_says_that_it_is_missing() {
    let pc = Pc::set_up("missing");
    let (received, arrived) = (pc.0.join("Received"), pc.0.join("arrived"));
    let _ = std::fs::remove_dir_all(&received);
    let place = |number: u8| {
        std::fs::write(&arrived, "ours").unwrap();
        let (tell, told) = channel();
        let path = arrived.to_string_lossy().into_owned();
        pc.has(move |work| {
            work.place(vec![number; 16], path, "a.pdf".into(), move |work, result| say(&tell, (result, work.choices().has_folder)));
            Ok(())
        });
        told.recv().unwrap()
    };
    assert_eq!(place(1), (PlaceResult::Done, true));
    assert!(received.join("a.pdf").is_file());
    // Something is in its way, as if the disk was gone.
    std::fs::remove_dir_all(&received).unwrap();
    std::fs::write(&received, "").unwrap();
    assert_eq!(place(2), (PlaceResult::Unavailable, false));
    std::fs::remove_file(&received).unwrap();
    assert_eq!(place(3), (PlaceResult::Done, true));
}

/// Saves a photo that arrived, and returns what came of it and where it's shown to be.
fn save_photo(phone: &Pc, number: u8) -> (PlaceResult, Option<(String, bool)>) {
    save(phone, number, "image/jpeg")
}

fn save(phone: &Pc, number: u8, media_type: &'static str) -> (PlaceResult, Option<(String, bool)>) {
    let arrived = phone.0.join("arrived");
    std::fs::write(&arrived, "a photo").unwrap();
    let (tell, told) = channel();
    let path = arrived.to_string_lossy().into_owned();
    phone.has(move |work| {
        let status = TransferStatus::Accepted;
        let known = TransferInfo { id: vec![number; 16], media_type: media_type.into(), ..crate::files::tests::file(false, 2, None, status) };
        let file = Arrived { transfer: known.id.clone(), path, name: known.name.clone() };
        work.place_known(Ok(Some(known.clone())), file, move |work, result| {
            work.files.all = vec![TransferInfo { status: TransferStatus::Delivered, ..known }];
            let shown = work.shown_files(&*work.vault.identity()?).remove(0);
            work.files.all.clear();
            say(&tell, (result, shown.place.map(|place| (place, shown.is_in_photos))))
        });
        Ok(())
    });
    told.recv().unwrap()
}

/// The names of what Bound noted.
fn notes(pc: &Pc, beginning: &'static str) -> Vec<String> {
    let (tell, told) = channel();
    pc.has(move |work| say(&tell, work.vault.settings.all(beginning).map(|(name, _)| name.to_owned()).collect()));
    told.recv().unwrap()
}

/// Waits until Bound has settled what it noted.
fn open_again(pc: &Pc, beginning: &'static str) {
    assert!(!notes(pc, beginning).is_empty());
    pc.1.act(Act::OpenAgain);
    let begun = Instant::now();
    while !notes(pc, beginning).is_empty() {
        assert!(begun.elapsed() < Duration::from_secs(20));
        thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn a_phone_copies_files_to_its_folder_once() {
    let phone = Pc::with("copies", Some(crate::tests::phone(true).0)).ready();
    let received = phone.0.join("Received");
    let save = |number| save(&phone, number, "application/pdf");
    let there = |name: &str| (PlaceResult::Done, Some((received.join(name).to_string_lossy().into_owned(), false)));
    let names = || {
        let mut names: Vec<_> = std::fs::read_dir(&received).unwrap().map(|entry| entry.unwrap().file_name().into_string().unwrap()).collect();
        names.sort();
        names
    };
    assert_eq!(save(1), there("a.jpg"));
    assert!(phone.0.join("arrived").exists(), "The core deletes it");
    // Bound stopped after it left, and before that was noted.
    let note = |number: u8, copy: PathBuf| {
        let copy = copy.to_string_lossy().into_owned();
        phone.has(move |work| {
            work.vault.settings.set(&format!("saved-{}", hex(&[number; 16])), None)?;
            work.vault.settings.set(&format!("copies-{}", hex(&[number; 16])), Some(&copy))
        });
    };
    note(1, received.join(".bound-gone"));
    assert_eq!(save(1), there("a.jpg"));
    assert_eq!(names(), ["a.jpg"]);
    // It stopped halfway.
    std::fs::write(received.join(".bound-half"), "a ph").unwrap();
    note(2, received.join(".bound-half"));
    assert_eq!(save(2), there("a (2).jpg"));
    assert_eq!(names(), ["a (2).jpg", "a.jpg"]);
    assert_eq!(notes(&phone, "copies-"), Vec::<String>::new());
    // The same, but that one doesn't come any more, and another can't even be deleted.
    std::fs::write(received.join(".bound-half"), "a ph").unwrap();
    std::fs::create_dir(received.join(".bound-stays")).unwrap();
    note(3, received.join(".bound-half"));
    note(4, received.join(".bound-stays"));
    open_again(&phone, "copies-");
    assert_eq!(names(), [".bound-stays", "a (2).jpg", "a.jpg"]);
}

#[test]
fn a_photo_goes_to_the_library_of_a_phone_once() {
    let (phone, library) = crate::tests::phone(true);
    let phone = Pc::with("photos", Some(phone)).ready();
    let received = phone.0.join("Received");
    assert!(phone.1.shown().choices.has_chosen_folder);
    phone.1.act(Act::UseFolder { folder: phone.0.to_string_lossy().into_owned() });
    let there = |number: usize| (PlaceResult::Done, Some((format!("content://{number}"), true)));
    let whole = Some((b"a photo".to_vec(), true));
    assert_eq!(save_photo(&phone, 1), there(0));
    // Bound stopped before the core knew.
    assert_eq!(save_photo(&phone, 1), there(0));
    library.shelf().trouble = Trouble::LosesAnswer;
    assert_eq!(save_photo(&phone, 2), there(1));
    assert_eq!(library.shelf().entries, [whole.clone(), whole.clone()]);

    // It waits, and leaves nothing unfinished behind.
    library.shelf().trouble = Trouble::IsLocked;
    assert_eq!(save_photo(&phone, 3), (PlaceResult::Unavailable, None));
    library.shelf().trouble = Trouble::IsFull;
    assert_eq!(save_photo(&phone, 3), (PlaceResult::DiskFull, None));
    assert_eq!(library.shelf().entries.last(), Some(&None));
    library.shelf().trouble = Trouble::None;
    assert_eq!(save_photo(&phone, 3), there(3));

    // What the library doesn't want goes to the folder for files, also if the owner tried to choose another.
    for (number, trouble) in [(4, Trouble::TakesNoSuchFile), (5, Trouble::CannotShowIt)] {
        library.shelf().trouble = trouble;
        let place = received.join(if number == 4 { "a.jpg" } else { "a (2).jpg" });
        assert_eq!(save_photo(&phone, number), (PlaceResult::Done, Some((place.to_string_lossy().into_owned(), false))));
        assert_eq!(std::fs::read(place).unwrap(), b"a photo");
    }
    assert_eq!(library.shelf().entries.get(4..), Some(&[None][..]));
    assert_eq!(notes(&phone, "saving-"), Vec::<String>::new());
}

#[test]
fn a_photo_is_saved_once_if_bound_is_stopped() {
    let (phone, library) = crate::tests::phone(true);
    let phone = Pc::with("stopped", Some(phone)).ready();
    library.shelf().entries = vec![Some((b"a photo".to_vec(), true)), Some((b"a".to_vec(), false)), None, Some((b"a".to_vec(), false))];
    phone.has(|work| {
        (1..=4_u8)
            .try_for_each(|number| work.vault.settings.set(&format!("saving-{}", hex(&[number; 16])), Some(&format!("content://{}", number - 1))))
    });
    for (number, place) in [(1, 0), (2, 4), (3, 5)] {
        assert_eq!(save_photo(&phone, number), (PlaceResult::Done, Some((format!("content://{place}"), true))));
    }
    assert_eq!(library.shelf().entries.get(1), Some(&None));
    // The last one doesn't come any more.
    open_again(&phone, "saving-");
    assert_eq!(library.shelf().entries.get(3), Some(&None));
    assert_eq!(library.shelf().entries.iter().flatten().filter(|entry| entry.1).count(), 3);
}

#[test]
fn a_pc_has_no_photo_library() {
    let pc = Pc::set_up("no-photos");
    assert!(!pc.1.shown().choices.has_chosen_folder);
    let place = pc.0.join("Received").join("a.jpg").to_string_lossy().into_owned();
    assert_eq!(save_photo(&pc, 1), (PlaceResult::Done, Some((place, false))));
}

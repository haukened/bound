//! People who add each other, and whose devices share the list.
use std::sync::Arc;

use super::*;

/// The first device of somebody who's called this by others.
pub fn person(test: &str, first_key: u8, name: &str) -> App {
    person_and_words(test, first_key, name).0
}
/// The same, with their recovery words.
pub fn person_and_words(test: &str, first_key: u8, name: &str) -> (App, String) {
    let (store, _) = store(test);
    let new = new_identity(keys(first_key), "iPhone".into(), 100).unwrap();
    let secret = new.change.new_secret().unwrap().bytes;
    new.change.finish(&store, sign(first_key, &new.change)).unwrap();
    let app = App::new(first_key, store, vec![secret]);
    app.identity().set_own_name(&app.store, signer(&app), format!(" {name}\n")).unwrap();
    (app, new.words.join(" "))
}
pub fn another(test: &str, first_key: u8, phone: &mut App) -> App {
    let mut new = App::new(first_key, store(test).0, vec![]);
    pair(phone, &mut new, "Mac");
    new
}
pub fn signer(app: &App) -> Arc<TestSigner> {
    Arc::new(TestSigner(app.first_key))
}
pub fn people(app: &App) -> People {
    app.identity().people(&app.store, signer(app)).unwrap()
}
pub fn names(app: &App) -> Vec<String> {
    people(app).people.into_iter().map(|person| person.name).collect()
}
pub fn party(app: &App) -> Arc<PairingParty> {
    PairingParty::person(app.identity(), &app.store, signer(app)).unwrap()
}

/// What an app keeps in its settings, on a device that never restarts.
#[derive(Default)]
pub struct Settings(pub std::sync::Mutex<Vec<u8>>);
impl WrongCodeCount for Settings {
    fn kept(&self) -> Vec<u8> {
        self.0.lock().unwrap().clone()
    }
    fn keep(&self, count: Vec<u8>) {
        *self.0.lock().unwrap() = count;
    }
    fn uptime(&self) -> Uptime {
        Uptime { restart: "one".into(), seconds: 1_000 }
    }
}

/// The first scans the second's code, or types their digits.
pub fn add(one: &mut App, two: &mut App, with_digits: bool) {
    if with_digits {
        return add_counting(one, two, Arc::new(Settings::default()));
    }
    let shown = Pairing::show_code(&party(two)).unwrap();
    let scanned = Pairing::scanned(&party(one), &shown.code_text(vec![]).unwrap()).unwrap();
    add_with(one, two, scanned, shown);
}
/// The first types the second's digits, and counts wrong ones here.
pub fn add_counting(one: &mut App, two: &mut App, count: Arc<Settings>) {
    let shown = Pairing::show_digits(&party(two), vec![], vec![]).unwrap();
    let typed = Pairing::typed(&party(one), &shown.digits().unwrap(), count, None).unwrap();
    add_with(one, two, typed, shown);
}
fn add_with(one: &mut App, two: &mut App, scanned: Arc<Pairing>, shown: Arc<Pairing>) {
    (one.pairing, two.pairing) = (Some(scanned), Some(shown));
    (one.finished, two.finished) = (false, false);
    assert_eq!(one.pairing().added_person(), None);
    let mut to_one = two.carry_out(two.pairing().opened(1));
    let mut to_two = one.carry_out(one.pairing().opened(1));
    while !to_one.is_empty() || !to_two.is_empty() {
        let from_one = one.carry_out(one.pairing().received(1, &std::mem::take(&mut to_one)));
        to_one = two.carry_out(two.pairing().received(1, &std::mem::take(&mut to_two)));
        to_two = from_one;
    }
    assert!(one.finished && two.finished);
}

/// Two devices of one owner meet. Returns how often each app was told that the people changed.
pub fn share(one: &App, two: &App) -> [usize; 2] {
    let apps = [one, two];
    let name = two.identity().advertised_name(1_000).unwrap();
    let secret = one.identity().recognize(&name, 1_100).unwrap();
    let sides = [
        NearbyConnection::connecting(&one.identity(), signer(one), secret, no_transfers(&one.store)).unwrap(),
        NearbyConnection::accepting(&two.identity(), signer(two), no_transfers(&two.store), None).unwrap(),
    ];
    let mut waiting = sides.each_ref().map(|side| side.opened());
    let mut changed = [0, 0];
    while let Some(from) = waiting.iter().position(|steps| !steps.is_empty()) {
        match waiting[from].remove(0) {
            NearbyStep::Send { bytes } => waiting[1 - from].extend(sides[1 - from].received(&bytes)),
            NearbyStep::Save { secrets } => {
                assert_eq!(secrets, []);
                waiting[from].extend(sides[from].save(&apps[from].store).unwrap());
            }
            NearbyStep::Ready { .. } | NearbyStep::PeopleArrived => {
                waiting[from].extend(sides[from].exchange_people(&apps[from].store, &apps[from].identity()).unwrap());
            }
            NearbyStep::PeopleChanged => changed[from] += 1,
            _ => {}
        }
    }
    assert!(sides.iter().all(|side| !side.is_other_too_old_for_people()));
    changed
}

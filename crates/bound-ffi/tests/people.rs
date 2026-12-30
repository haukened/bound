//! Adding people and sharing the list, called the way an app calls it.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

// Files aren't sent here.
#[allow(dead_code)]
mod common;

use std::sync::Arc;

use bound_ffi::*;
use common::*;

/// The first device of somebody who's called this by others.
fn person(test: &str, first_key: u8, name: &str) -> App {
    let (store, _) = store(test);
    let new = new_identity(keys(first_key), "iPhone".into(), 100).unwrap();
    let secret = new.change.new_secret().unwrap().bytes;
    new.change.finish(&store, sign(first_key, &new.change)).unwrap();
    let app = App::new(first_key, store, vec![secret]);
    app.identity().set_own_name(&app.store, signer(&app), format!(" {name}\n")).unwrap();
    app
}
fn another(test: &str, first_key: u8, phone: &mut App) -> App {
    let mut new = App::new(first_key, store(test).0, vec![]);
    pair(phone, &mut new, "Mac");
    new
}
fn signer(app: &App) -> Arc<TestSigner> {
    Arc::new(TestSigner(app.first_key))
}
fn people(app: &App) -> People {
    app.identity().people(&app.store, signer(app)).unwrap()
}
fn names(app: &App) -> Vec<String> {
    people(app).people.into_iter().map(|person| person.name).collect()
}
fn party(app: &App) -> Arc<PairingParty> {
    PairingParty::person(app.identity(), &app.store, signer(app)).unwrap()
}

/// The first scans the second's code, or types their digits.
fn add(one: &mut App, two: &mut App, with_digits: bool) {
    let (scanned, shown) = if with_digits {
        let shown = Pairing::show_digits(&party(two)).unwrap();
        (Pairing::typed(&party(one), &shown.digits().unwrap()).unwrap(), shown)
    } else {
        let shown = Pairing::show_code(&party(two)).unwrap();
        (Pairing::scanned(&party(one), &shown.code_text(vec![]).unwrap()).unwrap(), shown)
    };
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
fn share(one: &App, two: &App) -> [usize; 2] {
    let apps = [one, two];
    let name = two.identity().advertised_name(1_000).unwrap();
    let secret = one.identity().recognize(&name, 1_100).unwrap();
    let sides = [
        NearbyConnection::connecting(&one.identity(), signer(one), secret, no_transfers(&one.store)).unwrap(),
        NearbyConnection::accepting(&two.identity(), signer(two), no_transfers(&two.store)).unwrap(),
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
    changed
}

#[test]
fn two_people_add_each_other_and_all_their_devices_know() {
    let (mut ana, mut sam) = (person("people-ana", 1, "Ana"), person("people-sam", 11, "Sam"));
    let mac = another("people-mac", 4, &mut ana);
    assert_eq!(people(&ana), People { own_name: Some("Ana".into()), people: vec![], devices_not_updated: vec![] });

    add(&mut ana, &mut sam, false);
    let added = ana.pairing().added_person().unwrap();
    assert_eq!(added, AddedPerson { id: sam.identity().id(), name: "Sam".into(), same_name: vec![] });
    let [info] = people(&ana).people.try_into().unwrap();
    assert_eq!((&info.id, info.name.as_str(), info.their_name.as_str(), &info.new_name), (&added.id, "Sam", "Sam", &None));
    assert_eq!((info.status, &info.relay, info.devices, &info.changes), (PersonStatus::Ready, &None, 1, &vec![]));
    assert_eq!(info.last_contact, Some(info.added));
    let [info] = people(&sam).people.try_into().unwrap();
    assert_eq!((info.name.as_str(), info.devices, info.changes[0].kind), ("Ana", 2, PersonDeviceChangeKind::Added));

    assert_eq!(names(&mac), [""; 0]);
    assert!(share(&ana, &mac).iter().all(|changed| *changed > 0));
    assert_eq!(names(&mac), ["Sam"]);
    assert_eq!(people(&mac).own_name.as_deref(), Some("Ana"));
    assert_eq!(people(&mac).people[0].last_contact, None, "that's about this device");

    // Somebody else with that name, over digits this time.
    let mut other = person("people-other", 21, "Sam");
    add(&mut other, &mut ana, true);
    assert_eq!(ana.pairing().added_person().unwrap().same_name, [added.id]);
}

#[test]
fn people_are_renamed_and_removed_on_any_device() {
    let (mut ana, mut sam) = (person("change-ana", 1, "Ana"), person("change-sam", 11, "Sam"));
    let mac = another("change-mac", 4, &mut ana);
    add(&mut ana, &mut sam, true);
    share(&ana, &mac);
    let id = sam.identity().id();

    let macs = mac.identity();
    macs.rename_person(&mac.store, signer(&mac), id.clone(), Some(" Sammy ".into())).unwrap();
    share(&mac, &ana);
    assert_eq!((people(&ana).people[0].name.as_str(), people(&ana).people[0].their_name.as_str()), ("Sammy", "Sam"));
    assert_eq!(macs.rename_person(&mac.store, signer(&mac), id.clone(), Some("\n".into())), Err(BoundError::Invalid));
    ana.identity().use_new_name(&ana.store, signer(&ana), id.clone()).unwrap();
    assert_eq!(names(&ana), ["Sam"]);

    assert!(people(&ana).devices_not_updated.is_empty());
    ana.identity().remove_person(&ana.store, signer(&ana), id.clone()).unwrap();
    assert_eq!(names(&ana), [""; 0]);
    assert_eq!(ana.identity().remove_person(&ana.store, signer(&ana), id.clone()), Err(BoundError::Invalid));
    assert_eq!(people(&ana).devices_not_updated, [ana.identity().devices().last().unwrap().id.clone()]);
    share(&ana, &mac);
    assert_eq!(names(&mac), [""; 0]);
    assert!(people(&ana).devices_not_updated.is_empty());
}

#[test]
fn whoever_a_removed_device_added_waits_for_the_owner() {
    let (mut ana, mut sam) = (person("wait-ana", 1, "Ana"), person("wait-sam", 11, "Sam"));
    let mut mac = another("wait-mac", 4, &mut ana);
    share(&ana, &mac);
    add(&mut mac, &mut sam, false);
    share(&ana, &mac);
    assert!(ana.identity().approve_people(&ana.store, signer(&ana)).unwrap().is_none());

    let removal = ana.identity().remove_device(mac.identity().devices()[0].id.clone(), 300).unwrap();
    ana.secrets.push(removal.new_secret().unwrap().bytes);
    let after = removal.finish(&ana.store, sign(1, &removal)).unwrap();
    assert_eq!(people(&ana).people[0].status, PersonStatus::NeedsApproval);

    let pending = after.approve_people(&ana.store, signer(&ana)).unwrap().unwrap();
    let signatures: Vec<_> = pending.to_sign().iter().map(|bytes| sign_bytes(1, bytes)).collect();
    pending.finish(&ana.store, signatures.clone()).unwrap();
    assert_eq!(pending.finish(&ana.store, signatures), Err(BoundError::Finished));
    assert_eq!(people(&ana).people[0].status, PersonStatus::Ready);

    // The removed Mac can't add anybody once it knows.
    meet((&after, 1, &ana.store), (&mac.identity(), 4, &mac.store));
    assert_eq!(PairingParty::person(mac.identity(), &mac.store, signer(&mac)).err(), Some(BoundError::NotAllowed));
}

#[test]
fn codes_say_what_they_are_for() {
    let ana = person("codes-ana", 1, "Ana");
    let person_code = Pairing::show_code(&party(&ana)).unwrap().code_text(vec![]).unwrap();
    let device = PairingParty::existing(ana.identity()).unwrap();
    let device_code = Pairing::show_code(&device).unwrap().code_text(vec![]).unwrap();
    assert_eq!(Pairing::scanned(&device, &person_code).err(), Some(CodeError::ForPerson));
    assert_eq!(Pairing::scanned(&party(&ana), &device_code).err(), Some(CodeError::ForDevice));
    assert_eq!(Pairing::scanned(&party(&ana), "https://example.com").err(), Some(CodeError::NotBound));

    let (store, _) = store("codes-new");
    let new = new_identity(keys(31), "iPhone".into(), 100).unwrap();
    let identity = new.change.finish(&store, sign(31, &new.change)).unwrap();
    assert_eq!(PairingParty::person(identity, &store, Arc::new(TestSigner(31))).err(), Some(BoundError::Invalid), "no name yet");
}

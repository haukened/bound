//! Adding people and sharing the list, called the way an app calls it.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

// Files aren't sent here.
#[allow(dead_code)]
mod common;

use std::sync::Arc;

use bound_ffi::*;
use common::{people::*, *};

#[test]
fn two_people_add_each_other_and_all_their_devices_know() {
    let (mut ana, mut sam) = (person("people-ana", 1, "Ana"), person("people-sam", 11, "Sam"));
    let mac = another("people-mac", 4, &mut ana);
    assert_eq!(people(&ana), People { own_name: Some("Ana".into()), people: vec![], devices_not_updated: vec![], needs_check: false });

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

/// Carries messages between somebody who types and somebody who shows, until neither says anything.
fn exchange_steps(typed: &Pairing, shown: &Pairing) -> Vec<PairingStep> {
    let (mut to_typed, mut to_shown) = (shown.opened(1), typed.opened(1));
    let mut seen = vec![];
    while !to_typed.is_empty() || !to_shown.is_empty() {
        let (from_shown, from_typed) = (std::mem::take(&mut to_typed), std::mem::take(&mut to_shown));
        for step in from_shown {
            if let PairingStep::Send { bytes, .. } = step {
                to_shown.extend(typed.received(1, &bytes));
            }
        }
        for step in from_typed {
            if let PairingStep::Send { bytes, .. } = &step {
                to_typed.extend(shown.received(1, bytes));
            }
            seen.push(step);
        }
    }
    seen
}

#[test]
fn after_five_wrong_codes_only_a_scan_works() {
    let (mut ana, mut sam) = (person("wrong-ana", 1, "Ana"), person("wrong-sam", 11, "Sam"));
    let settings = Arc::new(Settings::default());
    let show = |sam: &App| Pairing::show_digits(&party(sam), vec![], vec![]).unwrap();
    let wrong = |shown: &Pairing| {
        let mut digits = shown.digits().unwrap().into_bytes();
        digits[7] = if digits[7] == b'0' { b'1' } else { b'0' };
        String::from_utf8(digits).unwrap()
    };
    let try_wrong = |ana: &App, sam: &App, settings: &Arc<Settings>| {
        let shown = show(sam);
        let typed = Pairing::typed(&party(ana), &wrong(&shown), settings.clone(), None).unwrap();
        assert_eq!(exchange_steps(&typed, &shown).last(), Some(&PairingStep::Ended { ending: PairingEnding::WrongCode }));
    };
    for _ in 0..4 {
        try_wrong(&ana, &sam, &settings);
    }
    let four = settings.kept();

    // Silence isn't counted, and neither is a right code, even if nobody is added in the end.
    let shown = show(&sam);
    let typed = Pairing::typed(&party(&ana), &wrong(&shown), settings.clone(), None).unwrap();
    typed.opened(1);
    typed.closed(1);
    assert_eq!(typed.cancel(), [PairingStep::Ended { ending: PairingEnding::Cancelled }]);
    let typed = Pairing::typed(&party(&ana), &shown.digits().unwrap(), settings.clone(), None).unwrap();
    assert!(exchange_steps(&typed, &shown).iter().any(|step| matches!(step, PairingStep::AskToAddPerson { .. } | PairingStep::WaitFor { .. })));
    typed.cancel();
    assert_eq!(settings.kept(), four);

    // One that began before the fifth doesn't get a sixth.
    let shown = show(&sam);
    let late = Pairing::typed(&party(&ana), &wrong(&shown), settings.clone(), None).unwrap();
    try_wrong(&ana, &sam, &settings);
    let ended = exchange_steps(&late, &shown);
    assert_eq!(ended.last(), Some(&PairingStep::Ended { ending: PairingEnding::TooManyWrongCodes }));

    // Bound was closed in between.
    let settings = Arc::new(Settings(settings.kept().into()));
    let refused = Pairing::typed(&party(&ana), &show(&sam).digits().unwrap(), settings.clone(), None);
    assert_eq!(refused.err(), Some(CodeError::TooManyWrongCodes));
    add(&mut ana, &mut sam, false);
    assert_eq!(names(&ana), ["Sam"]);
}

#[test]
fn a_right_code_starts_the_count_again() {
    let (mut ana, mut sam) = (person("right-ana", 1, "Ana"), person("right-sam", 11, "Sam"));
    let settings = Arc::new(Settings::default());
    let shown = Pairing::show_digits(&party(&sam), vec![], vec![]).unwrap();
    let digits = shown.digits().unwrap();
    let other = if digits.ends_with('0') { "1" } else { "0" };
    let typed = Pairing::typed(&party(&ana), &format!("{}{other}", &digits[..7]), settings.clone(), None).unwrap();
    exchange_steps(&typed, &shown);
    assert!(!settings.kept().is_empty());
    add_counting(&mut ana, &mut sam, settings.clone());
    assert!(settings.kept().is_empty());
}

//! Following what changes at the other end: devices, names, relays, and lists with two histories.
use super::{common::relay::TestRelay, far::*, *};

fn only(device: &Device) -> PersonInfo {
    let [person] = people(&device.app).people.try_into().unwrap();
    person
}
fn change(app: &App, change: &PendingChange) {
    change.finish(&app.store, sign(app.first_key, change)).unwrap();
}
/// Something that this device alone says about the owner's first device.
fn change_apart(device: &Device) {
    let identity = device.app.identity();
    let other = identity.devices().into_iter().find(|other| !other.is_this_device).unwrap();
    let rules = DeviceRules { sends: true, receives: true, uses_relay: true };
    change(&device.app, &identity.set_rules(other.id, rules, now()).unwrap());
}
/// The owner's devices meet and find that both changed the list.
fn find_out(one: &Device, two: &Device) {
    let told = meet((&one.app.identity(), one.app.first_key, &one.app.store), (&two.app.identity(), two.app.first_key, &two.app.store));
    assert!(told[0].contains(&NearbyStep::Conflict));
}
fn settle(device: &Device, words: &str) {
    device.app.identity().settle(true, words).unwrap().finish(&device.app.store).unwrap();
}
/// Ana, and Sam with a phone and a Mac that added her.
fn with_words(test: &str, relay: Option<&TestRelay>) -> ([Device; 3], String) {
    let tests = ["ana", "sam", "mac"].map(|who| format!("{test}-{who}"));
    let mut ana = somebody(&tests[0], 1, "Ana");
    let (mut sam, words) = person_and_words(&tests[1], 11, "Sam");
    sam.now = now();
    if let Some(relay) = relay {
        use_relay(&sam, relay);
    }
    add(&mut ana, &mut sam, false);
    let mut phone = Device::new(sam, &tests[1]);
    let mac = with_another(&tests[2], 14, &mut phone);
    ([Device::new(ana, &tests[0]), phone, mac], words)
}
/// Whether this device could still tell that the other one is near.
fn could_find(device: &Device, other: &Device) -> bool {
    device.finds(&other.advertised(now()), now()).is_some()
}

/// One hears of the other's removal, then gives out new keys, then hears that they arrived.
fn exchange_keys(one: &Device, other: &Device) {
    for _ in 0..3 {
        link(one, other);
    }
}

#[test]
fn a_new_device_is_shown_with_its_date_and_gets_the_next_file() {
    let [ana, mut sam] = friends("added");
    let mac = with_another("added-mac", 14, &mut sam);
    link(&sam, &ana);
    let [added] = only(&ana).changes.try_into().unwrap();
    assert_eq!((added.kind, added.time), (PersonDeviceChangeKind::Added, sam.app.now));
    // It doesn't come again.
    link(&mac, &ana);
    assert_eq!((only(&ana).changes.len(), only(&ana).devices), (1, 2));

    ana.send(&sam, "One.txt", b"one").unwrap();
    let mut to_mac = link(&ana, &mac);
    mac.accept();
    to_mac.update([&ana, &mac]);
    assert_eq!(mac.inbox(), [("One.txt".into(), b"one".to_vec())]);
}

/// Sam removes his Mac. Once both sides know, it can't tell any more that Ana is near.
#[test]
fn a_removed_device_no_longer_recognizes_anybody() {
    let [ana, mut sam] = friends("blind");
    let mac = with_another("blind-mac", 14, &mut sam);
    link(&mac, &ana);
    assert!(could_find(&mac, &ana));
    remove(&mut sam, &mac);
    exchange_keys(&sam, &ana);
    assert_eq!(only(&ana).changes.last().map(|change| change.kind), Some(PersonDeviceChangeKind::Removed));
    assert!(!could_find(&mac, &ana));
    assert!(could_find(&sam, &ana) && could_find(&ana, &sam));
}

/// Ana removes her own Mac, which knows how to find her people.
#[test]
fn removing_an_own_device_changes_the_keys_of_everybody() {
    let [mut ana, sam] = friends("own-keys");
    let mut kim = somebody("own-keys-kim", 21, "Kim");
    add(&mut ana.app, &mut kim, false);
    let kim = Device::new(kim, "own-keys-kim");
    let mac = with_another("own-keys-mac", 4, &mut ana);
    assert!(could_find(&mac, &sam) && could_find(&mac, &kim));
    remove(&mut ana, &mac);
    for person in [&sam, &kim] {
        exchange_keys(&ana, person);
        assert!(!could_find(&mac, person));
        assert!(could_find(&ana, person) && could_find(person, &ana));
    }
}

/// Sam's relay shows Ana only what it had before. Any of his devices tells her.
#[test]
fn a_relay_cannot_hide_a_removal_for_good() {
    let (relay, [ana, mut phone, mac]) = sams_devices("hidden");
    let mut tablet = with_another("hidden-tablet", 17, &mut phone);
    remove(&mut tablet, &mac);
    sync(&tablet, &relay);
    let hide = |request: &RelayRequest, (status, body): (u16, Vec<u8>)| {
        if request.method != "GET" || !request.url.contains("?after=") {
            return (status, body);
        }
        let there = bound_wire::decode_drop_status(&body).unwrap();
        (status, bound_wire::encode_drop_status(&bound_wire::DropStatus { notes: vec![], ..there }))
    };
    ana.send(&phone, "One.txt", b"one").unwrap();
    visit_with(&ana, &relay, &hide);
    assert_eq!(only(&ana).devices, 2);
    link(&ana, &tablet);
    assert_eq!((only(&ana).devices, only(&ana).changes.last().map(|change| change.kind)), (2, Some(PersonDeviceChangeKind::Removed)));
    let sent = ana.send(&phone, "Two.txt", b"two").unwrap().id;
    let offer = ana.data().offer(Direction::Sending, TransferId(sent.try_into().unwrap())).unwrap().unwrap();
    assert!(decode_person_offer(&offer).unwrap().keys.len() <= 2);
}

#[test]
fn a_new_name_waits_for_the_owner() {
    let [ana, sam] = friends("name");
    let shown = |device: &Device| (only(device).name, only(device).new_name);
    let rename = |name: &str| sam.app.identity().set_own_name(&sam.app.store, sam.signer(), name.into());
    rename("Sam\u{202e}uel\u{7}").unwrap();
    link(&sam, &ana);
    assert_eq!(shown(&ana), ("Sam".into(), Some("Samuel".into())), "without what can't be seen");
    let anas = ana.app.identity();
    anas.use_new_name(&ana.app.store, ana.signer(), sam.id()).unwrap();
    assert_eq!(shown(&ana), ("Samuel".into(), None));

    anas.rename_person(&ana.app.store, ana.signer(), sam.id(), Some("Sammy".into())).unwrap();
    rename("Mallory").unwrap();
    link(&sam, &ana);
    assert_eq!(only(&ana).name, "Sammy");
    assert_eq!(only(&ana).their_name, "Samuel");
}

#[test]
fn two_histories_stop_only_that_person_until_the_recovery_key_settles_it() {
    let ([mut ana, phone, mac], words) = with_words("histories", None);
    let mut kim = somebody("histories-kim", 21, "Kim");
    add(&mut ana.app, &mut kim, false);
    let kim = Device::new(kim, "histories-kim");
    let sams = |device: &Device| people(&device.app).people.into_iter().find(|person| person.id == phone.id()).unwrap();
    link(&ana, &phone);
    link(&ana, &mac);
    change_apart(&phone);
    change_apart(&mac);
    link(&ana, &phone);
    assert_eq!(sams(&ana).status, PersonStatus::Ready);
    phone.send(&ana, "From Sam.txt", b"secret").unwrap();
    let with_mac = link(&ana, &mac);
    assert_eq!(with_mac.is_closed(), [true, false]);
    assert_eq!(sams(&ana).status, PersonStatus::ChangedTwice);
    let knew = own_people(&ana).listened_to()[&hash(&phone.id())].details.content().clone();

    assert_eq!(ana.send(&phone, "No.txt", b"no").err(), Some(BoundError::NotAllowed));
    let with_phone = link(&ana, &phone);
    assert!(!with_phone.is_ready()[0] && ana.list().is_empty());
    ana.send(&kim, "Yes.txt", b"yes").unwrap();
    link(&ana, &kim);
    assert_eq!(kim.statuses(), [TransferStatus::Waiting], "the others aren't affected");

    find_out(&phone, &mac);
    settle(&phone, &words);
    let mut with_phone = link(&ana, &phone);
    assert_eq!((sams(&ana).status, with_phone.is_ready()), (PersonStatus::Ready, [true, true]));
    // The other history may have been a thief's, who knew these.
    let knows = own_people(&ana).reachable()[&hash(&phone.id())].details.clone();
    assert!(knew.nearby.last() != knows.nearby.last() && knew.drops.last() != knows.drops.last());
    ana.send(&phone, "Again.txt", b"again").unwrap();
    with_phone.update([&ana, &phone]);
    assert!(phone.list().iter().any(|file| file.name == "Again.txt"));
    assert!(ana.list().iter().any(|file| file.name == "From Sam.txt"));
}

#[test]
fn two_histories_can_be_settled_through_the_relay() {
    let relay = TestRelay::named("far-settled", "sams");
    let ([ana, phone, mac], words) = with_words("far-histories", Some(&relay));
    sync(&phone, &relay);
    sync(&mac, &relay);
    ana.send(&phone, "One.txt", b"one").unwrap();
    visit(&ana, &relay);
    change_apart(&mac);
    change_apart(&phone);
    sync(&phone, &relay);
    phone.accept();
    link(&ana, &mac);
    visit(&ana, &relay);
    assert_eq!(only(&ana).status, PersonStatus::ChangedTwice);
    sync(&phone, &relay);
    assert_eq!(phone.inbox().len(), 1);
    // The answer is from a device that may not be Sam's, so it doesn't count yet.
    visit(&ana, &relay);
    assert_eq!((ana.statuses(), ana.list()[0].refusal), (vec![TransferStatus::Waiting], None));

    find_out(&phone, &mac);
    settle(&phone, &words);
    sync(&phone, &relay);
    visit(&ana, &relay);
    assert_eq!(only(&ana).status, PersonStatus::Ready);
    assert_eq!(ana.statuses(), [TransferStatus::Delivered]);
    ana.send(&phone, "Two.txt", b"two").unwrap();
    visit(&ana, &relay);
    sync(&phone, &relay);
    assert!(phone.list().iter().any(|file| file.name == "Two.txt"));
}

#[test]
fn two_histories_with_the_recovery_key_need_adding_again() {
    let ([mut ana, mut phone, mac], words) = with_words("for-good", None);
    change_apart(&phone);
    change_apart(&mac);
    find_out(&phone, &mac);
    settle(&phone, &words);
    settle(&mac, &words);
    link(&ana, &phone);
    link(&ana, &mac);
    assert_eq!(only(&ana).status, PersonStatus::ChangedForGood);
    assert_eq!(ana.send(&phone, "No.txt", b"no").err(), Some(BoundError::NotAllowed));

    ana.app.identity().remove_person(&ana.app.store, ana.signer(), phone.id()).unwrap();
    add(&mut ana.app, &mut phone.app, false);
    assert_eq!(only(&ana).status, PersonStatus::Ready);
}

/// Sam lost everything and starts over.
#[test]
fn somebody_who_started_over_can_replace_the_old_entry() {
    let [mut ana, old] = friends("over");
    ana.app.now = now() + 24 * 60 * 60;
    let mut sam = somebody("over-new", 31, "Sam");
    add(&mut ana.app, &mut sam, false);
    let added = ana.app.pairing().added_person().unwrap();
    assert_eq!(added.same_name, [old.id()]);
    let both = people(&ana.app).people;
    let date = |id: &[u8]| both.iter().find(|person| person.id == id).unwrap().added;
    assert!(both.len() == 2 && date(&old.id()) < date(&added.id));

    ana.app.identity().remove_person(&ana.app.store, ana.signer(), old.id()).unwrap();
    assert_eq!(only(&ana).id, added.id);
    assert_eq!(ana.send(&old, "No.txt", b"no").err(), Some(BoundError::NotAllowed));
}

/// Changes the relay, now.
fn move_to(app: &App, relay: Option<&TestRelay>) {
    let Some(relay) = relay else { return change(app, &app.identity().stop_using_relay(now()).unwrap()) };
    let code = relay.invite(app.first_key);
    let (status, body) = relay.ask(&code.registration(&app.identity(), signer(app)).unwrap());
    assert_eq!(registration_problem(status, &body), None);
    change(app, &code.use_relay(&app.identity(), now()).unwrap());
}
/// Tells the old relay what an app tells it, and returns how that ended.
fn say_farewell(device: &Device, old: &TestRelay, status: Option<u16>) -> RelayStep {
    let left = device.app.identity().relays_left(now());
    let before = left.iter().find(|before| before.relay().is_some_and(|relay| old.address.ends_with(&relay))).unwrap();
    let connection = RelayConnection::leave(before, &device.app.identity(), device.signer(), device.transfers.clone()).unwrap();
    let mut steps = connection.start();
    loop {
        let [RelayStep::Ask { request }] = steps.as_slice() else { panic!("{}", steps.len()) };
        let (answer, body) = old.ask(request);
        let answer = status.filter(|_| request.url.contains("/notes/")).unwrap_or(answer);
        steps = connection.answered(request.number, answer, &body);
        steps.retain(|step| !matches!(step, RelayStep::Ask { request } if request.waits > 0));
        if let [step @ (RelayStep::Connected | RelayStep::Ended { .. })] = steps.as_slice() {
            connection.close();
            return step.clone();
        }
    }
}
fn relay_of(device: &Device) -> Option<String> {
    only(device).relay
}

#[test]
fn people_read_the_new_address_at_the_old_relay() {
    let (old, new) = (TestRelay::named("far-moves-old", "old"), TestRelay::named("far-moves-new", "new"));
    let [ana, sam] = friends_at("moves", None, Some(&old));
    sync(&sam, &old);
    ana.send(&sam, "Before.txt", b"before").unwrap();
    visit(&ana, &old);
    assert!(sam.app.identity().relays_left(now()).is_empty());

    // Sam's app does this in two steps, and may go to the new relay first.
    move_to(&sam.app, None);
    move_to(&sam.app, Some(&new));
    sync(&sam, &new);
    let left = sam.app.identity().relays_left(now());
    assert_eq!(left.iter().map(|before| before.relay().unwrap()).collect::<Vec<_>>(), ["old.example"]);
    assert!(sam.app.identity().relays_left(now() + 31 * 24 * 60 * 60).is_empty());
    let notes = "note WHERE is_owners = 1";
    let before = old.count(notes);
    assert!(say_farewell(&sam, &old, None) == RelayStep::Connected);
    assert!(old.count(notes) > before);
    assert_eq!(new.count(notes), 1);

    // Ana has no relay and they don't meet.
    assert_eq!(relay_of(&ana).as_deref(), Some("old.example"));
    visit(&ana, &old);
    assert_eq!(relay_of(&ana).as_deref(), Some("new.example"));
    // The first file stays where it is. The next goes to the new one.
    ana.send(&sam, "After.txt", b"after").unwrap();
    visit(&ana, &new);
    assert_eq!((old.count("transfer"), new.count("transfer")), (1, 1));
    visit(&ana, &old);
    assert!(ana.list().iter().all(|file| (file.status, file.relay_copy) == (TransferStatus::Waiting, RelayCopy::Everything)));
    sync(&sam, &new);
    assert_eq!(sam.list().iter().map(|file| file.name.as_str()).collect::<Vec<_>>(), ["After.txt"]);
    sam.accept();
    sync(&sam, &new);
    visit(&ana, &new);
    let states: Vec<_> = ana.list().into_iter().map(|file| (file.name, file.status)).collect();
    assert_eq!(states, [("After.txt".into(), TransferStatus::Delivered), ("Before.txt".into(), TransferStatus::Waiting)]);
    // It can still go directly.
    let mut near = link(&ana, &sam);
    let id = sam.list().into_iter().find(|file| file.name == "Before.txt").unwrap().id;
    sam.transfers.accept(id).unwrap();
    near.update([&ana, &sam]);
    visit(&ana, &old);
    near.tick([&ana, &sam]);
    assert_eq!(sam.inbox().len(), 2);
}

/// Ana only knows the first relay, and Sam has left two by the time she looks there.
#[test]
fn people_who_missed_a_change_read_the_last_address() {
    let [first, second, third] = ["first", "second", "third"].map(|name| TestRelay::named(&format!("far-missed-{name}"), name));
    let [ana, sam] = friends_at("missed", None, Some(&first));
    sync(&sam, &first);
    for (relay, left) in [(&second, vec![&first]), (&third, vec![&second, &first])] {
        move_to(&sam.app, Some(relay));
        sync(&sam, relay);
        for old in left {
            assert!(say_farewell(&sam, old, None) == RelayStep::Connected);
        }
    }
    assert_eq!(relay_of(&ana).as_deref(), Some("first.example"));
    assert!(could_find(&ana, &sam) && could_find(&sam, &ana));
    visit(&ana, &first);
    assert_eq!(relay_of(&ana).as_deref(), Some("third.example"));
    ana.send(&sam, "One.txt", b"one").unwrap();
    visit(&ana, &third);
    sync(&sam, &third);
    assert_eq!(sam.statuses(), [TransferStatus::Waiting]);
}

#[test]
fn a_farewell_that_fails_is_said_again() {
    let old = TestRelay::named("far-fails", "old");
    let [ana, sam] = friends_at("fails", None, Some(&old));
    sync(&sam, &old);
    move_to(&sam.app, None);
    let offline = RelayStep::Ended { problem: RelayProblem::Offline };
    assert!(say_farewell(&sam, &old, Some(503)) == offline);
    let made = sam.data().person_prekeys(hash(&ana.id())).unwrap().len();
    assert!(say_farewell(&sam, &old, None) == offline, "not again so soon");
    assert_eq!(sam.data().person_prekeys(hash(&ana.id())).unwrap().len(), made);
    // Another start of the app.
    let sam = Device {
        prekeys: Mutex::default(),
        transfers: Transfers::new(sam.app.store.clone(), sam.folder.to_str().unwrap()).unwrap(),
        app: App::new(11, sam.app.store.clone(), sam.app.secrets.clone()),
        folder: sam.folder.clone(),
    };
    assert!(say_farewell(&sam, &old, None) == RelayStep::Connected);
    let notes = old.count("note WHERE is_owners = 1");
    assert!(say_farewell(&sam, &old, None) == RelayStep::Connected, "it's safe to repeat");
    assert_eq!(old.count("note WHERE is_owners = 1"), notes);
    visit(&ana, &old);
    assert_eq!(relay_of(&ana), None);
}

#[test]
fn a_relay_without_people_can_still_be_left() {
    let mut old = TestRelay::named("far-left-old", "old");
    old.is_old = true;
    let [_ana, sam] = friends_at("left-old", None, Some(&old));
    sync(&sam, &old);
    move_to(&sam.app, None);
    assert!(say_farewell(&sam, &old, None) == RelayStep::Connected);
}

/// Sam's old relay is gone, but Ana has one.
#[test]
fn the_new_address_comes_to_the_senders_relay() {
    let anas = TestRelay::named("far-lost-ana", "anas");
    let (old, new) = (TestRelay::named("far-lost-old", "old"), TestRelay::named("far-lost-new", "new"));
    let [ana, sam] = friends_at("lost", Some(&anas), Some(&old));
    sync(&ana, &anas);
    sync(&sam, &old);
    drop(old);
    move_to(&sam.app, Some(&new));
    sync(&sam, &new);
    visit(&sam, &anas);
    assert_eq!(relay_of(&ana).as_deref(), Some("old.example"));
    assert!(sync(&ana, &anas).contains(&RelayStep::PeopleChanged));
    assert_eq!(relay_of(&ana).as_deref(), Some("new.example"));
    ana.send(&sam, "One.txt", b"one").unwrap();
    visit(&ana, &new);
    sync(&sam, &new);
    assert_eq!(sam.statuses(), [TransferStatus::Waiting]);
}

#[test]
fn somebody_without_a_relay_any_more_is_only_reached_nearby() {
    let old = TestRelay::named("far-none", "old");
    let [ana, sam] = friends_at("none", None, Some(&old));
    sync(&sam, &old);
    move_to(&sam.app, None);
    assert!(say_farewell(&sam, &old, None) == RelayStep::Connected);
    visit(&ana, &old);
    assert_eq!(relay_of(&ana), None);
    ana.send(&sam, "One.txt", b"one").unwrap();
    assert!(ana.transfers.relays_to_ask(&ana.app.identity(), now()).unwrap().is_empty());
    assert_eq!((ana.statuses(), ana.list()[0].relay_copy), (vec![TransferStatus::Waiting], RelayCopy::Nothing));
    let mut near = link(&ana, &sam);
    sam.accept();
    near.update([&ana, &sam]);
    assert_eq!(ana.statuses(), [TransferStatus::Delivered]);
}

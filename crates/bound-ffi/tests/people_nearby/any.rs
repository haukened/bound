//! Files for any of the owner's devices, nearby and through the owner's relay. Every device here would save
//! by itself what's for it alone.
use std::{sync::Barrier, thread};

use super::{common::relay::TestRelay, far::*, *};

const GONE: [TransferStatus; 1] = [TransferStatus::Cancelled];

/// Ana's phone, Mac and tablet, which have met, so each has the others' keys.
fn devices(test: &str, relay: Option<&TestRelay>) -> [Device; 3] {
    let tests = ["phone", "mac", "tablet"].map(|name| format!("any-{test}-{name}"));
    let mut phone = somebody(&tests[0], 1, "Ana");
    if let Some(relay) = relay {
        use_relay(&phone, relay);
    }
    let mac = another(&tests[1], 4, &mut phone);
    let tablet = another(&tests[2], 7, &mut phone);
    let devices = [Device::new(phone, &tests[0]), Device::new(mac, &tests[1]), Device::new(tablet, &tests[2])];
    // The Mac has yet to hear of the tablet.
    for _ in 0..2 {
        for (one, two) in [(0, 1), (0, 2), (1, 2)] {
            near(&devices[one], &devices[two]);
        }
        for device in &devices {
            relay.map(|relay| sync(device, relay));
        }
    }
    devices
}
/// Connects two of the owner's devices until they have nothing to say.
fn near(one: &Device, two: &Device) -> Link {
    let mut link = Link::at_home(one, two);
    link.run([one, two]);
    link
}
fn send(from: &Device, name: &str, content: &[u8]) -> Result<TransferInfo, BoundError> {
    let file = from.original(name, content);
    from.transfers.send_to_any(&from.app.identity(), file, now(), from.signer(), Arc::new(Patient))
}
/// What it says about its newest file.
fn newest(device: &Device) -> (TransferStatus, Option<(Vec<u8>, ElsewhereState)>) {
    let file = device.list().remove(0);
    assert!(file.is_for_any);
    (file.status, file.elsewhere.map(|elsewhere| (elsewhere.device, elsewhere.state)))
}
fn by(device: &Device, state: ElsewhereState) -> Option<(Vec<u8>, ElsewhereState)> {
    Some((device.id_of_device(), state))
}
/// How many keys for files that are over it could still open.
fn spent(device: &Device) -> usize {
    device.transfers.spent_prekeys(&device.app.identity()).unwrap().len()
}

impl Device {
    fn id_of_device(&self) -> Vec<u8> {
        DeviceId::of(&public(self.app.first_key)).0.into()
    }
    fn keys_in_offer(&self) -> usize {
        let id = TransferId(self.list()[0].id.clone().try_into().unwrap());
        bound_client::decode_offer_for_any(&self.data().offer(Direction::Sending, id).unwrap().unwrap()).unwrap().keys.len()
    }
}

#[test]
fn all_nearby_ask_and_one_gets_it() {
    let [phone, mac, tablet] = devices("nearby", None);
    assert!(phone.app.identity().can_send_to_any());
    let sent = send(&phone, "One.txt", b"one").unwrap();
    assert!(sent.is_for_any && sent.device.is_empty() && sent.person.is_none());
    let (mut to_mac, mut to_tablet) = (near(&phone, &mac), near(&phone, &tablet));
    for device in [&mac, &tablet] {
        assert_eq!((newest(device), device.inbox().len()), ((TransferStatus::Waiting, None), 0), "nothing saves it by itself");
        assert_eq!(device.list()[0].device, phone.id_of_device());
        assert_eq!(spent(device), 0);
    }

    mac.accept();
    to_mac.update([&phone, &mac]);
    assert_eq!(mac.inbox(), [("One.txt".into(), b"one".into())]);
    assert_eq!(newest(&phone), (TransferStatus::Delivered, by(&mac, ElsewhereState::Saved)));
    // Nobody but a second has to go by.
    to_tablet.tick([&phone, &tablet]);
    assert_eq!(newest(&tablet), (GONE[0], by(&mac, ElsewhereState::Saved)));
    assert_eq!((newest(&mac).0, tablet.inbox().len()), (TransferStatus::Delivered, 0));
    assert_eq!((spent(&mac), spent(&tablet)), (1, 1), "both destroy their keys");
    for device in [&mac, &tablet] {
        let one = device.transfers.spent_prekeys(&device.app.identity()).unwrap().remove(0);
        assert_eq!(one.sender, phone.id_of_device());
        device.transfers.prekey_destroyed(one.transfer).unwrap();
        assert_eq!(spent(device), 0);
    }
    // And a file for one of them is saved as always.
    let file = phone.original("Two.txt", b"two");
    phone.transfers.send(&phone.app.identity(), tablet.id_of_device(), file, now(), phone.signer(), Arc::new(Patient)).unwrap();
    to_tablet.update([&phone, &tablet]);
    assert_eq!(tablet.inbox(), [("Two.txt".into(), b"two".into())]);
}

#[test]
fn a_folder_goes_to_one_of_them_as_well() {
    let [phone, mac, tablet] = devices("folder", None);
    let top = phone.folder.join("Holiday");
    std::fs::create_dir_all(top.join("empty")).unwrap();
    std::fs::write(top.join("a"), "sand").unwrap();
    let send = |folder: &Arc<FolderToSend>| {
        phone.transfers.send_folder_to_any(&phone.app.identity(), folder.clone(), now() + 1000, now(), phone.signer(), Arc::new(Patient))
    };
    let folder = FolderToSend::find(top.to_str().unwrap()).unwrap();
    let sent = send(&folder).unwrap();
    assert_eq!((sent.name.as_str(), sent.is_folder, sent.is_for_any), ("Holiday", true, true));
    std::os::unix::fs::symlink("/etc", top.join("out")).unwrap();
    assert_eq!(send(&folder), Err(BoundError::Changed), "nobody was told that something is left out");

    let (mut to_mac, mut to_tablet) = (near(&phone, &mac), near(&phone, &tablet));
    for device in [&mac, &tablet] {
        let [asks] = device.list().try_into().unwrap();
        assert_eq!((asks.name.as_str(), asks.is_folder, asks.status), ("Holiday", true, TransferStatus::Waiting));
    }
    mac.accept();
    to_mac.update([&phone, &mac]);
    to_tablet.tick([&phone, &tablet]);
    assert_eq!(newest(&phone), (TransferStatus::Delivered, by(&mac, ElsewhereState::Saved)));
    assert_eq!((newest(&tablet).0, tablet.inbox().len()), (GONE[0], 0));
    let [(name, _)] = mac.inbox().try_into().unwrap();
    let (packed, private) = (mac.folder.join("Inbox").join(name), mac.folder.join("private"));
    unpack_folder(packed.to_str().unwrap(), "Holiday", private.to_str().unwrap(), None).unwrap();
    let there = leave_private(private.to_str().unwrap(), mac.folder.to_str().unwrap(), "Holiday").unwrap();
    assert_eq!(there.name, "Holiday");
    assert_eq!(std::fs::read(mac.folder.join("Holiday/a")).unwrap(), b"sand");
    assert!(mac.folder.join("Holiday/empty").is_dir());
}

/// Both connections really run at the same moment.
#[test]
fn one_of_two_that_say_yes_at_once_gets_it_1000_times() {
    // Mostly it waits for the disk, so four homes do it side by side.
    let wins = thread::scope(|scope| {
        let homes = [0, 1, 2, 3].map(|home| scope.spawn(move || race(&format!("race-{home}"), 250)));
        homes.map(|home| home.join().unwrap())
    });
    assert!([0, 1].iter().all(|side| wins.iter().any(|wins| wins[*side] > 0)), "it wasn't a race: {wins:?}");
}
/// Returns how often each of the two got the file.
fn race(test: &str, rounds: usize) -> [usize; 2] {
    let [phone, mac, tablet] = devices(test, None);
    let mut links = [near(&phone, &mac), near(&phone, &tablet)];
    let mut wins = [0, 0];
    for round in 0..rounds {
        let name = format!("{round}.txt");
        send(&phone, &name, &[7; 3]).unwrap();
        for (link, device) in links.iter_mut().zip([&mac, &tablet]) {
            link.update([&phone, device]);
            assert_eq!(newest(device).0, TransferStatus::Waiting);
            device.accept();
        }
        let start = Barrier::new(2);
        thread::scope(|scope| {
            for (link, device) in links.iter_mut().zip([&mac, &tablet]) {
                let (start, phone) = (&start, &phone);
                scope.spawn(move || {
                    start.wait();
                    link.update([phone, device]);
                });
            }
        });
        for (link, device) in links.iter_mut().zip([&mac, &tablet]) {
            link.tick([&phone, device]);
        }
        let has = [&mac, &tablet].map(|device| device.folder.join("Inbox").join(&name).exists());
        let winner = has.iter().position(|has| *has).unwrap();
        assert!(has[winner] && !has[1 - winner], "{round}: {has:?}");
        wins[winner] += 1;
        let (winner, other) = if winner == 0 { (&mac, &tablet) } else { (&tablet, &mac) };
        assert_eq!(newest(&phone), (TransferStatus::Delivered, by(winner, ElsewhereState::Saved)));
        assert_eq!(newest(other), (GONE[0], by(winner, ElsewhereState::Saved)));
        assert_eq!(newest(winner).0, TransferStatus::Delivered);
        for device in [&phone, &mac, &tablet] {
            device.transfers.forget(device.list()[0].id.clone(), std::ptr::eq(device, &phone)).unwrap();
        }
    }
    wins
}

#[test]
fn others_hear_who_is_getting_it() {
    let [phone, mac, tablet] = devices("halfway", None);
    send(&phone, "Big.bin", &vec![7; 3 * CHUNK_BYTES as usize]).unwrap();
    let (mut to_mac, mut to_tablet) = (near(&phone, &mac), near(&phone, &tablet));
    mac.accept();
    to_mac.waiting[1].extend(to_mac.sides[1].update_transfers().unwrap());
    assert!(!to_mac.run_for([&phone, &mac], 2));
    to_tablet.tick([&phone, &tablet]);
    assert_eq!(newest(&phone), (TransferStatus::Waiting, by(&mac, ElsewhereState::Saving)));
    assert_eq!(newest(&tablet), (TransferStatus::Waiting, by(&mac, ElsewhereState::Saving)));
    // It says yes too, and no, which changes nothing for the Mac.
    tablet.accept();
    to_tablet.update([&phone, &tablet]);
    assert!(tablet.list()[0].is_taken && tablet.inbox().is_empty());
    tablet.decline();
    to_tablet.update([&phone, &tablet]);
    assert_eq!(phone.statuses(), WAITING);
    // Its connection breaks. Within a minute the Mac can come back for it, and nobody else.
    for side in &to_mac.sides {
        side.close();
    }
    drop(to_mac);
    to_tablet.tick([&phone, &tablet]);
    assert_eq!(newest(&phone), (TransferStatus::Waiting, by(&mac, ElsewhereState::Saving)));
    near(&phone, &mac);
    assert_eq!((mac.inbox().len(), newest(&phone)), (1, (TransferStatus::Delivered, by(&mac, ElsewhereState::Saved))));
}

#[test]
fn a_no_on_one_device_counts_for_all() {
    let [phone, mac, tablet] = devices("no", None);
    send(&phone, "One.txt", b"one").unwrap();
    let (mut to_mac, mut to_tablet) = (near(&phone, &mac), near(&phone, &tablet));
    mac.decline();
    to_mac.update([&phone, &mac]);
    to_tablet.tick([&phone, &tablet]);
    assert_eq!(newest(&phone), (TransferStatus::Declined, by(&mac, ElsewhereState::Declined)));
    assert_eq!(newest(&tablet), (GONE[0], by(&mac, ElsewhereState::Declined)));
    assert_eq!((spent(&mac), spent(&tablet)), (1, 1));
}

#[test]
fn a_cancelled_file_is_gone_everywhere() {
    let [phone, mac, tablet] = devices("cancel", None);
    let id = send(&phone, "One.txt", b"one").unwrap().id;
    let mut to_mac = near(&phone, &mac);
    assert_eq!(mac.statuses(), [TransferStatus::Waiting]);
    phone.transfers.cancel(id).unwrap();
    to_mac.update([&phone, &mac]);
    assert_eq!((phone.statuses(), newest(&mac), spent(&mac)), (GONE.into(), (GONE[0], None), 1));
    // The tablet was off.
    near(&phone, &tablet);
    assert!(tablet.list().is_empty());
}

/// The Mac's keys were lost, so the file is still for the tablet.
#[test]
fn what_one_device_cannot_open_another_can_still_save() {
    let [phone, mac, tablet] = devices("lost-keys", None);
    mac.prekeys.lock().unwrap().clear();
    send(&phone, "One.txt", b"one").unwrap();
    near(&phone, &mac);
    assert_eq!(phone.statuses(), [TransferStatus::Waiting]);
    let mut to_tablet = near(&phone, &tablet);
    tablet.accept();
    to_tablet.update([&phone, &tablet]);
    assert_eq!((tablet.inbox().len(), newest(&phone)), (1, (TransferStatus::Delivered, by(&tablet, ElsewhereState::Saved))));
}

/// The Mac's disk is full, so the tablet can have it after all, without waiting a minute.
#[test]
fn a_device_without_space_leaves_it_to_the_others() {
    let [phone, mac, tablet] = devices("full", None);
    send(&phone, "One.txt", b"one").unwrap();
    let (mut to_mac, mut to_tablet) = (near(&phone, &mac), near(&phone, &tablet));
    mac.accept();
    for (side, waiting) in to_mac.sides.iter().zip(&mut to_mac.waiting) {
        waiting.extend(side.update_transfers().unwrap());
    }
    while !matches!(to_mac.next().map(|side| &to_mac.waiting[side][0]), Some(NearbyStep::PlaceFile { .. })) {
        to_mac.step([&phone, &mac]);
    }
    to_mac.waiting[1].remove(0);
    let steps = to_mac.sides[1].placed(PlaceResult::DiskFull).unwrap();
    to_mac.waiting[1].extend(steps);
    to_mac.run([&phone, &mac]);
    assert_eq!(newest(&mac).0, TransferStatus::Failed { problem: TransferProblem::NoSpace });
    assert_eq!(phone.statuses(), WAITING);
    to_tablet.tick([&phone, &tablet]);
    tablet.accept();
    to_tablet.update([&phone, &tablet]);
    assert_eq!((tablet.inbox().len(), newest(&phone)), (1, (TransferStatus::Delivered, by(&tablet, ElsewhereState::Saved))));
}

#[test]
fn it_is_encrypted_for_those_that_left_keys_and_are_still_the_owners() {
    let [mut phone, mac, mut tablet] = devices("who", None);
    // One that nobody but the phone has met, and that hasn't given it keys.
    let late = Device::new(another("any-who-late", 21, &mut phone.app), "any-who-late");
    send(&phone, "One.txt", b"one").unwrap();
    assert_eq!(phone.keys_in_offer(), 2);
    near(&phone, &late);
    assert!(late.list().is_empty(), "it can't open it, so it doesn't show it");
    phone.transfers.cancel(phone.list()[0].id.clone()).unwrap();

    send(&phone, "Two.txt", b"two").unwrap();
    assert_eq!(phone.keys_in_offer(), 3);
    remove(&mut phone, &mac);
    let mut to_mac = Link::at_home(&phone, &mac);
    to_mac.run([&phone, &mac]);
    assert!(mac.list().is_empty(), "it was removed");
    remove(&mut phone, &late);
    // There's no choice left, but what was sent still asks.
    assert!(!phone.app.identity().can_send_to_any());
    near(&phone, &tablet);
    tablet.app.secrets = phone.app.secrets.clone();
    near(&phone, &tablet);
    assert_eq!((newest(&tablet), tablet.inbox().len()), ((TransferStatus::Waiting, None), 0));
}

#[test]
fn without_keys_nothing_is_sent() {
    let mut phone = somebody("any-alone-phone", 1, "Ana");
    let _mac = another("any-alone-mac", 4, &mut phone);
    let _tablet = another("any-alone-tablet", 7, &mut phone);
    let phone = Device::new(phone, "any-alone-phone");
    assert!(phone.app.identity().can_send_to_any());
    assert_eq!(send(&phone, "One.txt", b"one").unwrap_err(), BoundError::NoPrekeys);
    assert!(phone.list().is_empty());
}

fn at_relay(test: &str) -> (TestRelay, [Device; 3]) {
    let relay = TestRelay::named(&format!("any-{test}"), "anas");
    let devices = devices(test, Some(&relay));
    (relay, devices)
}

#[test]
fn the_relay_keeps_it_for_all_and_one_gets_it() {
    let (relay, [phone, mac, tablet]) = at_relay("relay");
    send(&phone, "One.txt", b"one").unwrap();
    sync(&phone, &relay);
    assert_eq!((relay.count("transfer"), phone.list()[0].relay_copy), (1, RelayCopy::Everything));
    for device in [&mac, &tablet] {
        sync(device, &relay);
        assert_eq!((newest(device), device.inbox().len()), ((TransferStatus::Waiting, None), 0));
        device.accept();
    }
    let mut at_mac = Visit::home(&mac, &relay);
    at_mac.run_until(|step| matches!(step, RelayStep::Download { .. }));
    let mut at_tablet = Visit::home(&tablet, &relay);
    assert!(at_tablet.run_for(usize::MAX));
    assert_eq!(newest(&tablet), (TransferStatus::Accepted, by(&mac, ElsewhereState::Saving)));

    // The Mac is gone, and its turn is over.
    drop(at_mac);
    relay.records().execute("UPDATE transfer SET claimed_until = 1", []).unwrap();
    at_tablet.waiting = at_tablet.connection.start();
    assert!(at_tablet.run_for(usize::MAX));
    drop(at_tablet);
    assert_eq!((tablet.inbox().len(), newest(&tablet).0), (1, TransferStatus::Delivered));
    sync(&mac, &relay);
    assert_eq!((mac.inbox().len(), newest(&mac)), (0, (GONE[0], by(&tablet, ElsewhereState::Saved))));
    sync(&phone, &relay);
    assert_eq!(newest(&phone), (TransferStatus::Delivered, by(&tablet, ElsewhereState::Saved)));
    assert_eq!((spent(&mac), spent(&tablet)), (1, 1));
}

#[test]
fn a_no_at_the_relay_counts_unless_another_has_it() {
    let (relay, [phone, mac, tablet]) = at_relay("relay-no");
    for is_claimed in [true, false] {
        send(&phone, "One.txt", b"one").unwrap();
        sync(&phone, &relay);
        sync(&mac, &relay);
        sync(&tablet, &relay);
        let mut at_mac = Visit::home(&mac, &relay);
        if is_claimed {
            mac.accept();
            at_mac.run_until(|step| matches!(step, RelayStep::Download { .. }));
        }
        tablet.decline();
        sync(&tablet, &relay);
        assert!(at_mac.run_for(usize::MAX));
        drop(at_mac);
        sync(&mac, &relay);
        sync(&phone, &relay);
        let expected = if is_claimed { by(&mac, ElsewhereState::Saved) } else { by(&tablet, ElsewhereState::Declined) };
        assert_eq!(newest(&phone).1, expected);
        assert_eq!(newest(&mac).0, if is_claimed { TransferStatus::Delivered } else { TransferStatus::Cancelled });
        assert_eq!(mac.inbox().len(), 1);
    }
}

#[test]
fn a_cancelled_file_leaves_the_relay_unless_somebody_has_it() {
    let (relay, [phone, mac, tablet]) = at_relay("relay-cancel");
    let id = send(&phone, "One.txt", b"one").unwrap().id;
    sync(&phone, &relay);
    sync(&mac, &relay);
    phone.transfers.cancel(id).unwrap();
    sync(&phone, &relay);
    sync(&mac, &relay);
    sync(&tablet, &relay);
    assert_eq!((relay.parts(), tablet.list().len()), (0, 0));

    let id = send(&phone, "Two.txt", b"two").unwrap().id;
    sync(&phone, &relay);
    sync(&mac, &relay);
    mac.accept();
    let mut at_mac = Visit::home(&mac, &relay);
    at_mac.run_until(|step| matches!(step, RelayStep::Download { .. }));
    phone.transfers.cancel(id.clone()).unwrap();
    let too_late = RelayStep::TooLate { transfer: id };
    assert!(sync(&phone, &relay).contains(&too_late));
    // Once is enough, however often it connects until then.
    assert!(!sync(&phone, &relay).contains(&too_late));
    assert!(at_mac.run_for(usize::MAX));
    assert_eq!(mac.inbox().len(), 1);
    drop(at_mac);
    sync(&phone, &relay);
    assert_eq!(newest(&phone), (TransferStatus::Delivered, by(&mac, ElsewhereState::Saved)));
}

/// It waits at the relay while the tablet is near the phone. The phone asks the relay first.
#[test]
fn it_is_not_given_directly_and_through_the_relay() {
    let (relay, [phone, mac, tablet]) = at_relay("twice");
    let with_tablet = [&phone, &tablet];
    for is_claimed in [true, false] {
        send(&phone, "One.txt", b"one").unwrap();
        sync(&phone, &relay);
        sync(&mac, &relay);
        let mut link = near(&phone, &tablet);
        let mut at_mac = Visit::home(&mac, &relay);
        if is_claimed {
            mac.accept();
            at_mac.run_until(|step| matches!(step, RelayStep::Download { .. }));
        }
        tablet.accept();
        link.update(with_tablet);
        assert!(link.told[0].contains(&NearbyStep::AskOwnRelay));
        assert_eq!(tablet.inbox().len(), 0);
        sync(&phone, &relay);
        link.tick(with_tablet);
        assert_eq!((tablet.list()[0].is_taken, tablet.inbox().len()), (is_claimed, usize::from(!is_claimed)));
        if is_claimed {
            assert!(at_mac.run_for(usize::MAX));
            sync(&tablet, &relay);
        }
        drop(at_mac);
        sync(&phone, &relay);
        assert_eq!((newest(&phone).0, phone.list()[0].relay_copy), (TransferStatus::Delivered, RelayCopy::Over));
        sync(&mac, &relay);
        assert_eq!(mac.inbox().len(), 1, "the relay hasn't got it any more");
    }
}

/// The phone has no internet, so it can't know that the Mac got the file from the relay.
#[test]
fn without_internet_two_can_save_it_and_it_is_delivered_once() {
    let (relay, [phone, mac, tablet]) = at_relay("offline");
    send(&phone, "One.txt", b"one").unwrap();
    sync(&phone, &relay);
    let mut link = near(&phone, &tablet);
    sync(&mac, &relay);
    mac.accept();
    sync(&mac, &relay);
    tablet.accept();
    link.update([&phone, &tablet]);
    link.tick([&phone, &tablet]);
    assert!(tablet.inbox().is_empty(), "the relay has a few seconds to answer");
    thread::sleep(Duration::from_secs(5));
    link.tick([&phone, &tablet]);
    assert_eq!([&mac, &tablet].map(Device::inbox), [(); 2].map(|_| vec![("One.txt".into(), b"one".to_vec())]));
    assert_eq!(phone.statuses(), DELIVERED);
    for device in [&phone, &mac, &tablet] {
        sync(device, &relay);
        near(&phone, if device.app.first_key == 4 { &mac } else { &tablet });
        assert_eq!(device.statuses(), DELIVERED);
    }
}

#[test]
fn an_older_relay_is_noticed_before_anything_goes_there() {
    let (mut relay, [phone, mac, tablet]) = at_relay("older");
    relay.is_before_any = true;
    relay.take_asked();
    let id = send(&phone, "One.txt", b"one").unwrap().id;
    let is_refusal = |step: &&RelayStep| **step == RelayStep::NotTaken { transfer: id.clone(), refusal: RelayRefusal::TooOld };
    assert_eq!(sync(&phone, &relay).iter().filter(is_refusal).count(), 1);
    assert_eq!((phone.list()[0].refusal, phone.list()[0].relay_copy), (Some(RelayRefusal::TooOld), RelayCopy::Nothing));
    let asked = relay.take_asked();
    assert!(asked.iter().all(|(what, status)| *status < 300 && !what.contains("/v1/transfers")), "{asked:?}");
    assert_eq!(relay.count("transfer"), 0);

    // It still goes directly.
    let mut link = near(&phone, &mac);
    mac.accept();
    link.update([&phone, &mac]);
    assert_eq!((phone.statuses(), mac.inbox().len()), (DELIVERED.into(), 1));
    assert_eq!(phone.list()[0].refusal, None);

    // The next one waits until the relay is updated.
    send(&phone, "Two.txt", b"two").unwrap();
    sync(&phone, &relay);
    assert_eq!(phone.list()[0].refusal, Some(RelayRefusal::TooOld));
    relay.is_before_any = false;
    sync(&phone, &relay);
    assert_eq!((phone.list()[0].refusal, phone.list()[0].relay_copy), (None, RelayCopy::Everything));
    sync(&tablet, &relay);
    assert_eq!(newest(&tablet).0, TransferStatus::Waiting);
}

/// What the system gets to upload.
fn with_system(device: &Device, relay: &TestRelay) -> Vec<(Vec<u8>, RelayUpload)> {
    let connection = RelayConnection::open(&device.app.identity(), device.signer(), device.transfers.clone()).unwrap();
    connection.use_system_uploads(vec![]);
    let mut visit = Visit::new(device, relay, connection);
    assert!(visit.run_for(usize::MAX));
    std::mem::take(&mut visit.uploads)
}

/// The systems upload and download by themselves, as on an iPhone.
#[test]
fn the_system_only_gets_what_the_relay_takes_and_the_owner_wants() {
    let (mut relay, [phone, mac, tablet]) = at_relay("system");
    relay.is_before_any = true;
    let id = send(&phone, "One.txt", b"one").unwrap().id;
    assert_eq!(with_system(&phone, &relay).len(), 0);
    let takes_any = |relay: &TestRelay| {
        let mut visit = Visit::home(&tablet, relay);
        let before = visit.connection.takes_files_for_any();
        assert!(visit.run_for(usize::MAX));
        [before, visit.connection.takes_files_for_any()]
    };
    assert_eq!(takes_any(&relay)[1], Some(false));
    relay.is_before_any = false;
    assert_eq!([takes_any(&relay), takes_any(&relay)], [[None, Some(true)], [Some(true); 2]]);
    let uploads = with_system(&phone, &relay);
    assert!(!uploads.is_empty());
    for (_, upload) in &uploads {
        assert!(relay.upload(upload).0 < 300);
    }

    // As the app leaves the screen, there's no time to ask. The relay has said before what it takes.
    let second = send(&phone, "Two.txt", b"two").unwrap().id;
    let leaving = RelayConnection::open(&phone.app.identity(), phone.signer(), phone.transfers.clone()).unwrap();
    leaving.use_system_uploads(vec![id.clone()]);
    let steps = leaving.update_transfers(vec![]);
    assert!(steps.iter().any(|step| matches!(step, RelayStep::HandOver { transfer, .. } if *transfer == second)));
    leaving.close();
    phone.transfers.cancel(second.clone()).unwrap();

    // A notification came to the Mac while its app was closed. Its process has little memory.
    let connection = RelayConnection::open(&mac.app.identity(), mac.signer(), mac.transfers.clone()).unwrap();
    connection.use_system_downloads(vec![]);
    let mut lit = Visit::new(&mac, &relay, connection);
    lit.waiting = lit.connection.start_with(id.clone());
    assert!(lit.run_for(usize::MAX));
    let shown = mac.transfers.received(id.clone()).unwrap().unwrap();
    assert_eq!((shown.status, shown.is_for_any, lit.downloads.len()), (TransferStatus::Waiting, true, 0));
    // "Save", there and then.
    mac.transfers.accept(id).unwrap();
    lit.update();
    assert!(!lit.downloads.is_empty());

    // The tablet hears that the Mac has it for as long as its system needs.
    sync(&tablet, &relay);
    tablet.accept();
    let mut at_tablet = Visit::home(&tablet, &relay);
    assert!(at_tablet.run_for(usize::MAX));
    assert_eq!((newest(&tablet), tablet.inbox().len()), ((TransferStatus::Accepted, by(&mac, ElsewhereState::Saving)), 0));
    for (transfer, download) in std::mem::take(&mut lit.downloads) {
        let (status, body) = relay.fetch(&download);
        std::fs::write(&download.path, body).unwrap();
        let more = lit.connection.system_downloaded(transfer, download.part, Some(status), 0);
        lit.waiting.extend(more);
        assert!(lit.run_for(usize::MAX));
    }
    drop((lit, at_tablet));
    sync(&mac, &relay);
    sync(&tablet, &relay);
    assert_eq!((mac.inbox().len(), newest(&tablet)), (1, (GONE[0], by(&mac, ElsewhereState::Saved))));
}

#[test]
fn a_removed_device_gets_it_from_nobody() {
    let (relay, [mut phone, mac, mut tablet]) = at_relay("removed");
    send(&phone, "One.txt", b"one").unwrap();
    sync(&phone, &relay);
    remove(&mut phone, &mac);
    sync(&phone, &relay);
    assert!(sync_refused(&mac, &relay), "the relay doesn't know it any more");
    assert!(mac.list().is_empty());
    Link::at_home(&phone, &mac).run([&phone, &mac]);
    assert!(mac.list().is_empty());
    near(&phone, &tablet);
    tablet.app.secrets = phone.app.secrets.clone();
    sync(&tablet, &relay);
    tablet.accept();
    sync(&tablet, &relay);
    assert_eq!(tablet.inbox().len(), 1);
}
fn sync_refused(device: &Device, relay: &TestRelay) -> bool {
    Visit::home(device, relay).run().iter().any(|step| matches!(step, RelayStep::Ended { problem: RelayProblem::Refused }))
}

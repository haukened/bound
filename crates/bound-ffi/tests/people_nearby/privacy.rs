//! What a relay must not know of people and their files.
use std::collections::HashSet;

use bound_wire::{Invite, write_header, write_relay_code};

use super::{
    common::{privacy::*, relay::TestRelay},
    far::*,
    *,
};

const CONTENT: &[u8] = b"The tangerine ledger is under the third floorboard.\n";
const NAME: &str = "Holiday.mov";
const PUSH_TOKEN: &[u8] = b"a token that Apple gave a phone.";

/// What the owner of this device and the person know of each other. An identity's ID says who they are.
fn known(device: &Device, other: &Device) -> Vec<(String, Vec<u8>)> {
    let person = own_people(device).reachable()[&hash(&other.id())].details.clone();
    let who = names(&device.app)[0].clone();
    let mut known = vec![(format!("{who}'s name"), who.clone().into_bytes())];
    known.extend(person.drops.iter().map(|drop| (format!("key of {who}'s drop"), drop.seed.0.to_vec())));
    known.push((format!("key of the drop at {who}'s"), person.their_drop.seed.0.to_vec()));
    let nearby = person.nearby.iter().map(|made| &made.key).chain(&person.their_nearby);
    known.extend(nearby.map(|nearby| ("nearby key".into(), nearby.key.0.to_vec())));
    known
}

/// Runs in the other process: Quillon has a phone, a Mac and the relay. Zebulon has a phone, a Mac and
/// another relay. He sends Quillon three files and takes one back, and then Quillon removes him. The relay
/// tells the phone about each file through Apple.
#[test]
fn people_to_search_for() {
    let Some(folder) = folder() else { return };
    let relay = TestRelay::named("far-privacy", "quillons");
    let (mut zebulon, mut quillon) = (somebody("privacy-zebulon", 1, "Zebulon"), somebody("privacy-quillon", 11, "Quillon"));
    use_relay(&quillon, &relay);
    // Nobody needs to run this one, and its log would be in the same place.
    let invite = Invite { relay: "https://zebulons.example".into(), code: [1; 16] };
    let zebulons = RelayCode::read(&write_relay_code(&invite)).unwrap();
    change(&zebulon, &zebulons.use_relay(&zebulon.identity(), 200).unwrap());
    add(&mut zebulon, &mut quillon, false);
    let (mut zebulon, mut phone) = (Device::new(zebulon, "privacy-zebulon"), Device::new(quillon, "privacy-quillon"));
    let mac = with_another("privacy-mac", 14, &mut phone);
    let zebulons_mac = with_another("privacy-zebulons-mac", 4, &mut zebulon);
    let rename = Some("Marmaduke".into());
    phone.app.identity().rename_person(&phone.app.store, phone.signer(), zebulon.id(), rename).unwrap();
    for device in [&phone, &mac] {
        sync(device, &relay);
    }
    for device in [&zebulon, &zebulons_mac] {
        visit(device, &relay);
    }
    let transfers = phone.transfers.clone();
    let connection = RelayConnection::open(&phone.app.identity(), phone.signer(), transfers).unwrap();
    let steps = connection.save_push_token(PUSH_TOKEN).unwrap();
    let [RelayStep::Ask { request }] = steps.as_slice() else { panic!() };
    assert_eq!(relay.ask(request).0, 204);
    relay.copy_to(&folder.join("added"));

    let mut sent = vec![];
    for is_wanted in [true, false] {
        sent.push(zebulon.send(&phone, NAME, &CONTENT.repeat(400)).unwrap().id);
        visit(&zebulon, &relay);
        relay.copy_pushes(sent.len(), &folder);
        sync(&phone, &relay);
        sync(&mac, &relay);
        relay.copy_to(&folder.join(if is_wanted { "stored" } else { "asked" }));
        if is_wanted {
            mac.accept()
        } else {
            mac.decline()
        }
        for device in [&mac, &phone] {
            sync(device, &relay);
        }
        visit(&zebulon, &relay);
    }
    assert_eq!((zebulon.statuses(), mac.inbox().len()), (vec![TransferStatus::Declined, TransferStatus::Delivered], 1));
    let cancelled = zebulons_mac.send(&phone, NAME, &CONTENT.repeat(400)).unwrap();
    visit(&zebulons_mac, &relay);
    assert!(relay.parts() > 0);
    sent.push(cancelled.id.clone());
    relay.copy_pushes(sent.len(), &folder);
    zebulons_mac.transfers.cancel(cancelled.id).unwrap();
    visit(&zebulons_mac, &relay);
    assert_eq!(relay.parts(), 0);
    relay.copy_to(&folder.join("cancelled"));

    let device = |key: u8| DeviceId::of(&public(key)).0.to_vec();
    let mut secrets: Vec<(String, Vec<u8>)> = vec![
        ("file's content".into(), CONTENT.into()),
        ("file's name".into(), NAME.into()),
        ("file's type".into(), b"image/heic".into()),
        ("Zebulon's identity".into(), zebulon.id()),
        ("Zebulon's device".into(), device(1)),
        ("Zebulon's Mac".into(), device(4)),
        ("Zebulon's name".into(), b"Zebulon".into()),
        ("Zebulon's relay".into(), b"zebulons.example".into()),
        ("owner secret".into(), phone.app.secrets[0].clone()),
    ];
    secrets.extend((1..=6).map(|n| (format!("Zebulon's public key {n}"), public(n).as_bytes().to_vec())));
    let sides = [(&zebulon, &phone), (&zebulons_mac, &phone), (&phone, &zebulon)];
    secrets.extend(sides.into_iter().flat_map(|(one, other)| known(one, other)));
    secrets.extend((1..=6).chain(11..=16).map(|n| (format!("private key {n}"), vec![n; 32])));
    assert!(secrets.iter().any(|(_, secret)| secret == b"Marmaduke") && secrets.iter().any(|(_, secret)| secret == b"Quillon"));

    phone.app.identity().remove_person(&phone.app.store, phone.signer(), zebulon.id()).unwrap();
    sync(&phone, &relay);
    assert_eq!(relay.count("drop_box WHERE deleted_at IS NULL"), 0);
    visit_later(&zebulon, &relay, 25 * 60 * 60);
    if std::env::var_os(PLANT).is_some() {
        relay.records().execute("UPDATE people SET list = ?1", [zebulon.id()]).unwrap();
        println!("{{\"event\":\"planted\",\"person\":\"marmaduke\"}}");
    }
    relay.copy_to(&folder.join("removed"));
    if std::env::var_os(PLANT).is_some() {
        std::fs::write(folder.join("removed.metrics"), format!("bound_transfers{{device=\"{}\"}} 1\n", hex(&device(4)))).unwrap();
    }
    if std::env::var_os(PLANT).is_some() {
        let pushes = folder.join(PUSHES);
        let planted = format!("{{\"from\":\"{}\"}}", write_header(&zebulon.id()));
        std::fs::write(&pushes, [std::fs::read(&pushes).unwrap(), planted.into()].concat()).unwrap();
    }
    // The relay is meant to know these, and to tell Apple the last ones, so the search must find them.
    secrets.push(("(owner's device)".into(), device(14)));
    secrets.push(("(push token)".into(), PUSH_TOKEN.into()));
    secrets.extend(sent.into_iter().map(|id| ("(transfer)".into(), id)));
    leave(&folder, &secrets);
}

fn search_with(plant: bool) -> Vec<String> {
    let logged = ["\"event\":\"request\"", "/v2/drops/{id}/notes/{slot}", "/v2/people", "/v2/transfers/{id}/receipt"];
    search("privacy::people_to_search_for", plant, 2 * 400 * CONTENT.len(), &logged)
}

#[test]
fn a_relay_never_knows_who_the_people_are() {
    let mut found = search_with(false);
    found.dedup();
    let device = ["(owner's device) in the volume", "(owner's device) in the database"];
    let token = ["(push token) in the volume", "(push token) in the database", "(push token) in the pushes"];
    let transfer = ["(transfer) in the volume", "(transfer) in the database", "(transfer) in the pushes"];
    assert_eq!(found, [&device[..], &token, &transfer, &transfer, &transfer].concat());
}

#[test]
fn the_search_finds_people_that_are_planted() {
    let found = search_with(true);
    for planted in
        ["Zebulon's identity in the database", "Marmaduke's name in the log", "Zebulon's Mac in the metrics", "Zebulon's identity in the pushes"]
    {
        assert!(found.iter().any(|found| found == planted), "{found:?}");
    }
}

/// All that a relay stores, except for numbers: those are sizes and times.
fn stored(relay: &TestRelay) -> Vec<Vec<u8>> {
    let parts = files(&relay.folder.join("transfers"));
    let names = parts.iter().map(|path| path.to_str().unwrap().as_bytes().to_vec());
    let contents = parts.iter().map(|path| std::fs::read(path).unwrap());
    let mut all: Vec<_> = values(&relay.folder.join("relay.sqlite")).into_iter().chain(names).chain(contents).collect();
    all.sort();
    all
}

#[test]
fn the_senders_own_relay_has_no_part_in_it() {
    let (anas, sams) = (TestRelay::named("far-apart-ana", "anas"), TestRelay::named("far-apart", "sams"));
    let [ana, sam] = friends_at("apart", Some(&anas), Some(&sams));
    for (one, home) in [(&sam, &sams), (&ana, &anas)] {
        sync(one, home);
    }
    visit(&ana, &sams);
    visit(&sam, &anas);
    sync(&ana, &anas);
    let before = stored(&anas);
    anas.take_asked();
    for is_wanted in [true, false] {
        ana.send(&sam, "Lake.heic", CONTENT).unwrap();
        visit(&ana, &sams);
        if is_wanted {
            sync(&sam, &sams);
            sam.accept();
            sync(&sam, &sams);
        } else {
            ana.transfers.cancel(ana.list()[0].id.clone()).unwrap();
        }
        visit(&ana, &sams);
    }
    assert_eq!(sam.inbox().len(), 1);
    assert_eq!(anas.take_asked(), []);
    // Ana's app goes there as always, and leaves nothing new.
    sync(&ana, &anas);
    assert!(stored(&anas) == before);
    assert_eq!(anas.count("transfer"), 0);
}

#[test]
fn two_drops_of_one_sender_have_nothing_in_common() {
    let (sams, kims) = (TestRelay::named("far-drops-sam", "sams"), TestRelay::named("far-drops-kim", "kims"));
    let (mut ana, mut sam, mut kim) = (somebody("drops-ana", 1, "Ana"), somebody("drops-sam", 11, "Sam"), somebody("drops-kim", 21, "Kim"));
    use_relay(&sam, &sams);
    use_relay(&kim, &kims);
    add(&mut ana, &mut sam, false);
    add(&mut ana, &mut kim, false);
    let [ana, sam, kim] = [(ana, "drops-ana"), (sam, "drops-sam"), (kim, "drops-kim")].map(|(app, test)| Device::new(app, test));
    // A relay does see the size and the time. The same of both would look like a link.
    for (person, relay, length) in [(&sam, &sams, 400), (&kim, &kims, 500)] {
        sync(person, relay);
        ana.send(person, "Lake.heic", &CONTENT.repeat(length)).unwrap();
        visit(&ana, relay);
        sync(person, relay);
        assert_eq!((relay.count("drop_box"), relay.count("transfer"), relay.count("note WHERE is_owners = 0")), (1, 1, 1));
    }
    // The rest is the form around sizes and empty fields, which is full of zeros.
    let pieces = |relay: &TestRelay| -> HashSet<Vec<u8>> {
        let folder = relay.folder.to_str().unwrap().to_owned();
        let all = stored(relay).into_iter().map(|bytes| match bytes.strip_prefix(folder.as_bytes()) {
            Some(name) => name.to_vec(),
            None => bytes,
        });
        all.flat_map(|bytes| bytes.windows(16).map(<[u8]>::to_vec).collect::<Vec<_>>())
            .filter(|piece| piece.iter().filter(|byte| **byte == 0).count() < 4)
            .collect()
    };
    let (at_sams, at_kims) = (pieces(&sams), pieces(&kims));
    assert!(at_sams.len() > 400 * CONTENT.len() && at_kims.len() > 400 * CONTENT.len());
    let same: Vec<_> = at_sams.intersection(&at_kims).map(|bytes| hex(bytes)).collect();
    assert!(same.is_empty(), "{same:?}");
}

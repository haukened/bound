//! What a relay must not know of people and their files.
use super::{
    common::{privacy::*, relay::TestRelay},
    far::*,
    *,
};

const CONTENT: &[u8] = b"The tangerine ledger is under the third floorboard.\n";
const NAME: &str = "Holiday.mov";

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

/// Runs in the other process: Quillon has a phone, a Mac and the relay. Zebulon sends him two files.
#[test]
fn people_to_search_for() {
    let Some(folder) = folder() else { return };
    let relay = TestRelay::named("far-privacy", "quillons");
    let (mut zebulon, mut quillon) = (somebody("privacy-zebulon", 1, "Zebulon"), somebody("privacy-quillon", 11, "Quillon"));
    use_relay(&quillon, &relay);
    add(&mut zebulon, &mut quillon, false);
    let (zebulon, mut phone) = (Device::new(zebulon, "privacy-zebulon"), Device::new(quillon, "privacy-quillon"));
    let mac = with_another("privacy-mac", 14, &mut phone);
    let rename = Some("Marmaduke".into());
    phone.app.identity().rename_person(&phone.app.store, phone.signer(), zebulon.id(), rename).unwrap();
    for device in [&phone, &mac] {
        sync(device, &relay);
    }
    visit(&zebulon, &relay);

    for is_wanted in [true, false] {
        zebulon.send(&phone, NAME, &CONTENT.repeat(400)).unwrap();
        visit(&zebulon, &relay);
        sync(&phone, &relay);
        sync(&mac, &relay);
        copy(&relay.folder, &folder.join(if is_wanted { "stored" } else { "asked" }));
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

    let device = |key: u8| DeviceId::of(&public(key)).0.to_vec();
    let mut secrets: Vec<(String, Vec<u8>)> = vec![
        ("file's content".into(), CONTENT.into()),
        ("file's name".into(), NAME.into()),
        ("file's type".into(), b"image/heic".into()),
        ("Zebulon's identity".into(), zebulon.id()),
        ("Zebulon's device".into(), device(1)),
        ("Zebulon's signing key".into(), public(1).as_bytes().to_vec()),
        ("Zebulon's name".into(), b"Zebulon".into()),
        ("owner secret".into(), phone.app.secrets[0].clone()),
    ];
    secrets.extend([&zebulon, &phone].into_iter().zip([&phone, &zebulon]).flat_map(|(one, other)| known(one, other)));
    secrets.extend([1, 2, 3, 11, 12, 13, 14, 15, 16].map(|n| (format!("private key {n}"), vec![n; 32])));
    assert!(secrets.iter().any(|(_, secret)| secret == b"Marmaduke") && secrets.iter().any(|(_, secret)| secret == b"Quillon"));
    if std::env::var_os(PLANT).is_some() {
        relay.records().execute("UPDATE note SET sealed = ?1", [zebulon.id()]).unwrap();
        println!("{{\"event\":\"planted\",\"person\":\"marmaduke\"}}");
    }
    copy(&relay.folder, &folder.join("ended"));
    // The relay is meant to know this, so the search must find it.
    secrets.push(("(owner's device)".into(), device(14)));
    leave(&folder, &secrets);
}

fn search_with(plant: bool) -> Vec<String> {
    let logged = ["\"event\":\"request\"", "/v1/drops/{id}/notes/{slot}", "/v1/people", "/v1/transfers/{id}/receipt"];
    search("privacy::people_to_search_for", plant, 2 * 400 * CONTENT.len(), &logged)
}

#[test]
fn a_relay_never_knows_who_the_people_are() {
    let mut found = search_with(false);
    found.dedup();
    assert_eq!(found, ["(owner's device) in the volume", "(owner's device) in the database"]);
}

#[test]
fn the_search_finds_people_that_are_planted() {
    let found = search_with(true);
    for planted in ["Zebulon's identity in the database", "Marmaduke's name in the log"] {
        assert!(found.iter().any(|found| found == planted), "{found:?}");
    }
}

//! What a relay must not know of files between own devices.
use bound_client::{FileKey, PrekeySecret, open_manifest, unwrap_key, wrapped_for};
use bound_domain::{DeviceId, PublicKey, TransferId};
use bound_wire::{decode_offer, decode_offer_for_any, encode_preamble, write_header};

use super::{common::privacy::*, *};

const NAME: &str = "Holiday.mov";
const CONTENT: &[u8] = b"The tangerine ledger is under the third floorboard.\n";
const MEDIA_TYPE: &str = "video/x-tangerine";
const PUSH_TOKEN: &[u8] = b"a token that Apple gave the Mac.";
const THUMBNAIL: &[u8] = b"\xff\xd8 a small tangerine picture \xff\xd9";

/// Without a device, the file is for any of them.
fn send(outbox: &Outbox, phone: &App, mac: Option<&App>) -> Vec<u8> {
    let path = outbox.folder.join(NAME);
    std::fs::write(&path, CONTENT.repeat(4000)).unwrap();
    let file = FileToSend {
        path: path.to_str().unwrap().into(),
        name: NAME.into(),
        media_type: MEDIA_TYPE.into(),
        thumbnail: Some(THUMBNAIL.into()),
        expires_at: http::now() + 3600,
    };
    let (identity, signer, quiet) = (phone.identity(), Arc::new(TestSigner(1)), Arc::new(Quiet));
    let sent = match mac.map(|mac| mac.identity().devices().remove(0).id) {
        Some(device) => outbox.transfers.send(&identity, device, file, http::now(), signer, quiet),
        None => outbox.transfers.send_to_any(&identity, file, http::now(), signer, quiet),
    };
    sent.unwrap().id
}

/// Opens a waiting transfer as the Mac would, from what the relay has. Returns the keys that this
/// takes, and the hash of the file.
fn keys_of(relay: &TestRelay, mac: &Mac, transfer: &[u8]) -> Vec<(String, Vec<u8>)> {
    let id = TransferId(transfer.try_into().unwrap());
    let offers = files(&relay.folder.join("transfers")).into_iter().filter_map(|path| {
        let bytes = std::fs::read(path).unwrap();
        decode_offer(&bytes).or_else(|_| decode_offer_for_any(&bytes)).ok()
    });
    let offer = offers.into_iter().find(|offer| offer.preamble.transfer == id).unwrap();
    let me = PublicKey::from_uncompressed(&keys(4).signing.try_into().unwrap()).unwrap();
    let (prekey, sealed) = wrapped_for(&offer, DeviceId::of(&me)).unwrap();
    let key = SealedFileKey {
        transfer: transfer.into(),
        sender: offer.preamble.sender.bytes().into(),
        prekey: prekey.0.into(),
        encapsulated_key: sealed[..65].into(),
        ciphertext: sealed[65..].into(),
        context: encode_preamble(&offer.preamble),
        is_from_person: false,
    };
    let opened = open_file_key(4, &mac.prekeys, &key).unwrap();
    let file_key = unwrap_key(&opened.inner, &offer.preamble, &PrekeySecret(opened.prekey.clone().try_into().unwrap())).unwrap();
    let sender = PublicKey::from_uncompressed(&keys(1).signing.try_into().unwrap()).unwrap();
    let manifest = open_manifest(&file_key, &offer.preamble, &offer.keys, &sender, &offer.manifest).unwrap();
    assert_eq!(manifest.name, NAME);
    let FileKey(file_key) = file_key;
    vec![("file key".into(), file_key.into()), ("prekey".into(), opened.prekey), ("file's hash".into(), manifest.hash.into())]
}

/// Runs in the other process: one file that's delivered, and one for any device that's declined.
#[test]
fn transfers_to_search_for() {
    let Some(folder) = folder() else { return };
    let relay = TestRelay::new("privacy");
    let (phone, outbox, mut mac) = ready(&relay, "privacy");
    let visit = || drop(relay.visit_with(&phone, &outbox.transfers, vec![], usize::MAX));
    let mut secrets: Vec<(String, Vec<u8>)> = vec![
        ("file's content".into(), CONTENT.into()),
        ("file's name".into(), NAME.into()),
        ("file's type".into(), MEDIA_TYPE.into()),
        ("thumbnail".into(), THUMBNAIL.into()),
        ("phone's name".into(), b"My iPhone".into()),
        ("Mac's name".into(), b"My Mac".into()),
        ("owner secret".into(), phone.secrets[0].clone()),
    ];
    secrets.extend((1..=6).map(|n| (format!("private key {n}"), vec![n; 32])));

    // The Mac wants to be told through Apple.
    let connection = RelayConnection::open(&mac.app.identity(), Arc::new(TestSigner(4)), no_transfers(&mac.app.store)).unwrap();
    let steps = connection.save_push_token(PUSH_TOKEN).unwrap();
    let [RelayStep::Ask { request }] = steps.as_slice() else { panic!() };
    assert_eq!(relay.ask(request).0, 204);

    let delivered = send(&outbox, &phone, Some(&mac.app));
    visit();
    relay.copy_pushes(1, &folder);
    secrets.extend(keys_of(&relay, &mac, &delivered));
    relay.copy_to(&folder.join("stored"));
    assert!(mac.visit(usize::MAX, 0).0 == [CONTENT.repeat(4000)]);
    visit();

    mac.saves_automatically = false;
    let declined = send(&outbox, &phone, None);
    visit();
    relay.copy_pushes(2, &folder);
    secrets.extend(keys_of(&relay, &mac, &declined));
    mac.visit(usize::MAX, 0);
    relay.copy_to(&folder.join("asked"));
    mac.inbox.transfers.decline(&mac.app.identity(), Arc::new(TestSigner(4)), declined.clone(), http::now()).unwrap();
    mac.visit(usize::MAX, 0);
    visit();

    if std::env::var_os(PLANT).is_some() {
        let file_key = &secrets.iter().rfind(|(what, _)| what == "file key").unwrap().1;
        std::fs::write(relay.folder.join("transfers/planted"), [b"some bytes", CONTENT, file_key].concat()).unwrap();
        let records = rusqlite::Connection::open(relay.folder.join("relay.sqlite")).unwrap();
        assert!(records.execute("UPDATE transfer SET receipt = CAST(?1 AS BLOB)", [NAME.to_uppercase()]).unwrap() > 0);
        println!("{{\"event\":\"planted\",\"header\":\"{}\"}}", write_header(b"??My iPhone"));
    }
    relay.copy_to(&folder.join("ended"));
    // The relay is meant to know these, and to tell Apple, so the search must find them.
    secrets.extend([("(transfer)".into(), delivered), ("(transfer)".into(), declined), ("(push token)".into(), PUSH_TOKEN.into())]);
    leave(&folder, &secrets);
}

fn search_with(plant: bool) -> Vec<String> {
    let logged = ["\"event\":\"request\"", "/v1/transfers/{id}/parts/{number}", "/v1/transfers/{id}/receipt"];
    search("privacy::transfers_to_search_for", plant, 2 * 4000 * CONTENT.len(), &logged)
}

const EXPECTED: [&str; 9] = [
    "(transfer) in the volume",
    "(transfer) in the database",
    "(transfer) in the pushes",
    "(transfer) in the volume",
    "(transfer) in the database",
    "(transfer) in the pushes",
    "(push token) in the volume",
    "(push token) in the database",
    "(push token) in the pushes",
];

#[test]
fn a_relay_never_has_what_it_could_read_files_with() {
    assert_eq!(search_with(false), EXPECTED);
}

#[test]
fn the_search_finds_what_is_planted() {
    let planted = [
        "file's content in the volume",
        "file's name in the volume",
        "file's name in the database",
        "phone's name in the log",
        "file key in the volume",
    ];
    assert_eq!(search_with(true), [&planted[..], &EXPECTED].concat());
}

#[test]
fn the_search_knows_every_form() {
    let secret = b"tangerine";
    let forms = [b"xTangerinex".to_vec(), b"x74616E676572696E65".to_vec()];
    let base64 = ["", "?", "??"].map(|before| write_header(&[before.as_bytes(), secret, b"???"].concat()).into_bytes());
    for form in forms.into_iter().chain(base64) {
        assert!(finds(&form, &form.to_ascii_lowercase(), secret), "{}", String::from_utf8_lossy(&form));
    }
    assert!(!finds(b"tangerin", b"tangerin", secret));
}

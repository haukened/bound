//! Searches everything that a relay stores and logs for what only the owner's devices may know.
//!
//! The relay runs in a process of its own, because only then can its log be read as an operator sees
//! it. That process leaves copies of the data folder, and a list of what must not be in them.
use std::{path::Path, process::Command};

use bound_client::{FileKey, PrekeySecret, open_manifest, unwrap_key, wrapped_for};
use bound_domain::{DeviceId, PublicKey, TransferId};
use bound_wire::{decode_offer, encode_preamble, write_header};

use super::*;

const FOLDER: &str = "BOUND_PRIVACY_FOLDER";
const PLANT: &str = "BOUND_PRIVACY_PLANT";
const NAME: &str = "Holiday.mov";
const CONTENT: &[u8] = b"The tangerine ledger is under the third floorboard.\n";
const MEDIA_TYPE: &str = "video/x-tangerine";
const PUSH_TOKEN: &[u8] = b"a token that Apple gave the Mac.";
const THUMBNAIL: &[u8] = b"\xff\xd8 a small tangerine picture \xff\xd9";

fn copy(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let to = to.join(entry.file_name());
        if entry.path().is_dir() {
            copy(&entry.path(), &to);
        } else {
            std::fs::copy(entry.path(), to).unwrap();
        }
    }
}

fn files(folder: &Path) -> Vec<PathBuf> {
    let entries = std::fs::read_dir(folder).unwrap().map(|entry| entry.unwrap().path());
    entries.flat_map(|path| if path.is_dir() { files(&path) } else { vec![path] }).collect()
}

fn send(outbox: &Outbox, phone: &App, mac: &App) -> Vec<u8> {
    let path = outbox.folder.join(NAME);
    std::fs::write(&path, CONTENT.repeat(4000)).unwrap();
    let file = FileToSend {
        path: path.to_str().unwrap().into(),
        name: NAME.into(),
        media_type: MEDIA_TYPE.into(),
        thumbnail: Some(THUMBNAIL.into()),
        expires_at: http::now() + 3600,
    };
    let device = mac.identity().devices().remove(0).id;
    outbox.transfers.send(&phone.identity(), device, file, http::now(), Arc::new(TestSigner(1)), Arc::new(Quiet)).unwrap().id
}

/// Opens a waiting transfer as the Mac would, from what the relay has. Returns the keys that this
/// takes, and the hash of the file.
fn keys_of(relay: &TestRelay, mac: &Mac, transfer: &[u8]) -> Vec<(String, Vec<u8>)> {
    let id = TransferId(transfer.try_into().unwrap());
    let offers = files(&relay.folder.join("transfers")).into_iter().filter_map(|path| decode_offer(&std::fs::read(path).unwrap()).ok());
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

/// Runs in the other process: one file that's delivered, and one that's declined.
#[test]
fn transfers_to_search_for() {
    let Some(folder) = std::env::var_os(FOLDER).map(PathBuf::from) else { return };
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

    let delivered = send(&outbox, &phone, &mac.app);
    visit();
    secrets.extend(keys_of(&relay, &mac, &delivered));
    copy(&relay.folder, &folder.join("stored"));
    assert!(mac.visit(usize::MAX, 0).0 == [CONTENT.repeat(4000)]);
    visit();

    mac.saves_automatically = false;
    let declined = send(&outbox, &phone, &mac.app);
    visit();
    secrets.extend(keys_of(&relay, &mac, &declined));
    mac.visit(usize::MAX, 0);
    copy(&relay.folder, &folder.join("asked"));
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
    copy(&relay.folder, &folder.join("ended"));
    // The relay is meant to know these, so the search must find them.
    secrets.extend([("(transfer)".into(), delivered), ("(transfer)".into(), declined), ("(push token)".into(), PUSH_TOKEN.into())]);
    let list: Vec<_> = secrets.iter().map(|(what, bytes)| format!("{what}={}", hex(bytes))).collect();
    std::fs::write(folder.join("secrets"), list.join("\n")).unwrap();
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn contains(all: &[u8], part: &[u8]) -> bool {
    all.windows(part.len()).any(|some| some[0] == part[0] && some == part)
}

/// Whether these bytes are there as they are, in hexadecimal or in base64. Capitals don't matter
/// in the first two. Base64 looks different depending on how many bytes come before.
fn finds(all: &[u8], lowercase: &[u8], secret: &[u8]) -> bool {
    let base64 = (0..3).flat_map(|skipped| {
        let whole = &secret[skipped..];
        let text = write_header(&whole[..whole.len() / 3 * 3]);
        [text.replace('-', "+").replace('_', "/"), text]
    });
    contains(lowercase, &secret.to_ascii_lowercase())
        || contains(lowercase, hex(secret).as_bytes())
        // Fewer characters could be there by chance.
        || base64.filter(|text| text.len() >= 8).any(|text| contains(all, text.as_bytes()))
}

/// Every value in the relay's database, because SQLite can split one between pages of its file.
fn values(path: &Path) -> Vec<u8> {
    let records = rusqlite::Connection::open(path).unwrap();
    let mut tables = records.prepare("SELECT name FROM sqlite_master WHERE type = 'table'").unwrap();
    let tables: Vec<String> = tables.query_map([], |row| row.get(0)).unwrap().map(Result::unwrap).collect();
    let mut all = vec![];
    for table in tables {
        let mut query = records.prepare(&format!("SELECT * FROM {table}")).unwrap();
        let columns = query.column_count();
        let mut rows = query.query([]).unwrap();
        while let Some(row) = rows.next().unwrap() {
            for column in 0..columns {
                if let rusqlite::types::ValueRef::Blob(bytes) | rusqlite::types::ValueRef::Text(bytes) = row.get_ref(column).unwrap() {
                    all.extend([bytes, b"\n"].concat());
                }
            }
        }
    }
    all
}

/// Runs the transfers, and says what was found where.
fn search(test: &str, plant: bool) -> Vec<String> {
    let folder = std::env::temp_dir().join(format!("bound-ffi-privacy-{test}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&folder);
    std::fs::create_dir_all(&folder).unwrap();
    let mut relay = Command::new(std::env::current_exe().unwrap());
    relay.args(["--exact", "privacy::transfers_to_search_for", "--nocapture"]).env(FOLDER, &folder);
    if plant {
        relay.env(PLANT, "1");
    }
    let output = relay.output().unwrap();
    let log = [output.stdout, output.stderr].concat();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&log));
    for expected in ["\"event\":\"request\"", "/v1/transfers/{id}/parts/{number}", "/v1/transfers/{id}/receipt"] {
        assert!(contains(&log, expected.as_bytes()), "the relay didn't log {expected}");
    }

    let (mut volume, mut database) = (vec![], vec![]);
    for copy in ["stored", "asked", "ended"].map(|name| folder.join(name)) {
        for path in files(&copy) {
            volume.extend([path.strip_prefix(&copy).unwrap().to_str().unwrap().as_bytes(), b"\n", &std::fs::read(&path).unwrap(), b"\n"].concat());
        }
        database.extend(values(&copy.join("relay.sqlite")));
    }
    assert!(volume.len() > 2 * 4000 * CONTENT.len(), "both files were at the relay");
    let places = [("volume", volume), ("database", database), ("log", log)];
    let places = places.map(|(place, bytes)| (place, bytes.to_ascii_lowercase(), bytes));

    let mut found = vec![];
    for line in std::fs::read_to_string(folder.join("secrets")).unwrap().lines() {
        let (what, digits) = line.split_once('=').unwrap();
        let secret: Vec<u8> = (0..digits.len()).step_by(2).map(|at| u8::from_str_radix(&digits[at..at + 2], 16).unwrap()).collect();
        for (place, lowercase, bytes) in &places {
            if finds(bytes, lowercase, &secret) {
                found.push(format!("{what} in the {place}"));
            }
        }
    }
    std::fs::remove_dir_all(&folder).unwrap();
    found
}

const EXPECTED: [&str; 6] = [
    "(transfer) in the volume",
    "(transfer) in the database",
    "(transfer) in the volume",
    "(transfer) in the database",
    "(push token) in the volume",
    "(push token) in the database",
];

#[test]
fn a_relay_never_has_what_it_could_read_files_with() {
    assert_eq!(search("honest", false), EXPECTED);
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
    assert_eq!(search("planted", true), [&planted[..], &EXPECTED].concat());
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

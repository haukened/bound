//! Searches everything that a relay stores, logs and tells Apple for what only the owner's devices may know.
//!
//! The relay runs in a process of its own, because only then can its log be read as an operator sees
//! it. That process leaves copies of the data folder, and a list of what must not be in them.
use std::{
    path::{Path, PathBuf},
    process::Command,
};

use bound_wire::write_header;

pub const FOLDER: &str = "BOUND_PRIVACY_FOLDER";
pub const PLANT: &str = "BOUND_PRIVACY_PLANT";
/// The file with all that Apple got.
pub const PUSHES: &str = "pushes";

pub fn copy(from: &Path, to: &Path) {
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

pub fn files(folder: &Path) -> Vec<PathBuf> {
    let entries = std::fs::read_dir(folder).unwrap().map(|entry| entry.unwrap().path());
    entries.flat_map(|path| if path.is_dir() { files(&path) } else { vec![path] }).collect()
}

/// Where the other process leaves what it has, if this is that process.
pub fn folder() -> Option<PathBuf> {
    std::env::var_os(FOLDER).map(PathBuf::from)
}

/// Leaves the list of what must not be found.
pub fn leave(folder: &Path, secrets: &[(String, Vec<u8>)]) {
    let list: Vec<_> = secrets.iter().map(|(what, bytes)| format!("{what}={}", hex(bytes))).collect();
    std::fs::write(folder.join("secrets"), list.join("\n")).unwrap();
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

pub fn unhex(digits: &str) -> Vec<u8> {
    (0..digits.len()).step_by(2).map(|at| u8::from_str_radix(&digits[at..at + 2], 16).unwrap()).collect()
}

pub fn contains(all: &[u8], part: &[u8]) -> bool {
    all.windows(part.len()).any(|some| some[0] == part[0] && some == part)
}

/// Whether these bytes are there as they are, in hexadecimal or in base64. Capitals don't matter
/// in the first two. Base64 looks different depending on how many bytes come before.
pub fn finds(all: &[u8], lowercase: &[u8], secret: &[u8]) -> bool {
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
pub fn values(path: &Path) -> Vec<Vec<u8>> {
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
                    all.push(bytes.to_vec());
                }
            }
        }
    }
    all
}

/// Runs this test in the other process, and says what was found where. The files there take up this much
/// together, and the log has these words.
pub fn search(test: &str, plant: bool, bytes: usize, logged: &[&str]) -> Vec<String> {
    let folder = std::env::temp_dir().join(format!("bound-ffi-search-{}-{plant}-{}", test.replace(':', ""), std::process::id()));
    let _ = std::fs::remove_dir_all(&folder);
    std::fs::create_dir_all(&folder).unwrap();
    let mut relay = Command::new(std::env::current_exe().unwrap());
    relay.args(["--exact", test, "--nocapture"]).env(FOLDER, &folder);
    if plant {
        relay.env(PLANT, "1");
    }
    let output = relay.output().unwrap();
    let log = [output.stdout, output.stderr].concat();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&log));
    for expected in logged {
        assert!(contains(&log, expected.as_bytes()), "the relay didn't log {expected}");
    }

    let (mut volume, mut database, mut metrics) = (vec![], vec![], vec![]);
    let copies = std::fs::read_dir(&folder).unwrap().map(|entry| entry.unwrap().path());
    for copy in copies.filter(|path| path.is_dir()) {
        metrics.extend(std::fs::read(copy.with_extension("metrics")).unwrap());
        for path in files(&copy) {
            volume.extend([path.strip_prefix(&copy).unwrap().to_str().unwrap().as_bytes(), b"\n", &std::fs::read(&path).unwrap(), b"\n"].concat());
        }
        database.extend(values(&copy.join("relay.sqlite")).join(&b'\n'));
        database.push(b'\n');
    }
    assert!(contains(&metrics, b"bound_transfers{"));
    assert!(volume.len() > bytes, "the files were at the relay");
    let pushes = std::fs::read(folder.join(PUSHES)).unwrap();
    assert!(contains(&pushes, b"A file is waiting"));
    let places = [("volume", volume), ("database", database), ("log", log), ("metrics", metrics), ("pushes", pushes)];
    let places = places.map(|(place, bytes)| (place, bytes.to_ascii_lowercase(), bytes));

    let mut found = vec![];
    for line in std::fs::read_to_string(folder.join("secrets")).unwrap().lines() {
        let (what, digits) = line.split_once('=').unwrap();
        let secret = unhex(digits);
        for (place, lowercase, bytes) in &places {
            if finds(bytes, lowercase, &secret) {
                found.push(format!("{what} in the {place}"));
            }
        }
    }
    std::fs::remove_dir_all(&folder).unwrap();
    found
}

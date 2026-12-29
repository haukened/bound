//! What an operator does now and then: back up, restore, list and remove.
use std::{
    fs,
    io::{Read, Write},
    path::Path,
};

use bound_domain::EntryHash;
use bound_relay_core::PartStore as _;

use crate::{
    hex,
    parts::DiskParts,
    store::{Resident, SqliteStore, copy_before_upgrade},
};

/// Where the records are in the data folder.
pub const RECORDS: &str = "relay.sqlite";
/// How much of an ID is needed to name an identity.
const SHORTEST_ID: usize = 8;

fn text(error: std::io::Error) -> String {
    error.kind().to_string()
}

/// Writes the identity logs and nothing else. The relay can be running.
pub fn back_up(data: &Path, out: &mut impl Write) -> Result<(), String> {
    let records = data.join(RECORDS);
    if !records.exists() {
        return Err("there's nothing to back up yet".into());
    }
    let copy = data.join(format!("backup.{}.new", std::process::id()));
    let result = SqliteStore::open(&records).and_then(|store| store.back_up(&copy)).and_then(|()| {
        let mut file = fs::File::open(&copy).map_err(text)?;
        std::io::copy(&mut file, out).map_err(text)?;
        out.flush().map_err(text)
    });
    let _ = fs::remove_file(&copy);
    result
}

/// Reads a backup into a data folder that has no relay yet. Returns how many identities it has.
pub fn restore(data: &Path, from: &mut impl Read) -> Result<usize, String> {
    let records = data.join(RECORDS);
    if records.exists() {
        return Err("there's already a relay in this data folder. Use an empty one".into());
    }
    fs::create_dir_all(data).map_err(text)?;
    let new = data.join("restore.new");
    let ending = |ending: &str| data.join(format!("restore.new{ending}"));
    let clean = || ["", "-wal", "-shm"].iter().for_each(|which| drop(fs::remove_file(ending(which))));
    clean();
    let result = fs::File::create_new(&new).map_err(text).and_then(|mut file| {
        std::io::copy(from, &mut file).map_err(text)?;
        let count = SqliteStore::check(&new)?;
        file.sync_all().map_err(text)?;
        // What another relay left here would be read as part of this one.
        for which in ["-wal", "-shm"] {
            let _ = fs::remove_file(data.join(format!("{RECORDS}{which}")));
        }
        fs::rename(&new, &records).map_err(text)?;
        fs::File::open(data).and_then(|folder| folder.sync_all()).map_err(text)?;
        Ok(count)
    });
    clean();
    result
}

/// Everyone who may use the relay.
pub fn list(data: &Path) -> Result<Vec<Resident>, String> {
    let records = data.join(RECORDS);
    if !records.exists() {
        return Ok(Vec::new());
    }
    SqliteStore::open(&records)?.residents().map_err(|_| "the database can't be read".into())
}

/// Deletes everything about an identity, given its ID or the start of it. The relay can be running.
/// Returns the whole ID.
pub fn remove(data: &Path, id: &str) -> Result<EntryHash, String> {
    let id = id.to_lowercase();
    if id.len() < SHORTEST_ID {
        return Err(format!("give at least the first {SHORTEST_ID} characters of the ID"));
    }
    let found: Vec<_> = list(data)?.into_iter().map(|resident| resident.id).filter(|one| hex(&one.0).starts_with(&id)).collect();
    let [identity] = found.as_slice() else {
        return Err(if found.is_empty() { "there's no such identity" } else { "that's the start of more than one ID" }.into());
    };
    let records = data.join(RECORDS);
    let gone = SqliteStore::open(&records)?.remove(*identity).map_err(|_| "the database can't be changed")?;
    let mut parts = DiskParts::open_beside(&data.join("transfers"));
    for transfer in gone {
        parts.remove(transfer).map_err(|_| "some files couldn't be deleted. The relay deletes them when it starts")?;
    }
    // It's in there too.
    match fs::remove_file(copy_before_upgrade(&records)) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
            Err(format!("the copy from before the last upgrade couldn't be deleted: {}", text(error)))
        }
        _ => Ok(*identity),
    }
}

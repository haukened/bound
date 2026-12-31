//! The SQLite store keeps every rule for stores, and what only matters for data on disk.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use std::{
    path::{Path, PathBuf},
    process::Command,
    sync::atomic::{AtomicU32, Ordering},
    thread,
};

use bound_client::{IdentityStore, NewPrekeys, SavedLog, StoreError, store_tests};
use bound_domain::{DeviceId, EntryHash};
use bound_store::SqliteStore;

/// A folder that's deleted when the test ends.
struct Folder(PathBuf);
impl Folder {
    fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let name = format!("bound-store-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed));
        let path = std::env::temp_dir().join(name);
        std::fs::create_dir(&path).unwrap();
        Self(path)
    }
    fn file(&self) -> PathBuf {
        self.0.join("bound.sqlite")
    }
}
impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn number(n: u32) -> SavedLog {
    let mut head = [0; 32];
    head[..4].copy_from_slice(&n.to_le_bytes());
    SavedLog { head: EntryHash(head), bytes: vec![7; 50_000] }
}

#[test]
fn it_keeps_the_rules_for_stores() {
    store_tests::check(&mut SqliteStore::open(&Folder::new().file()).unwrap());
    store_tests::check_contacts(&mut SqliteStore::open(&Folder::new().file()).unwrap());
    store_tests::check_removals(&mut SqliteStore::open(&Folder::new().file()).unwrap());
    store_tests::check_conflicts(&mut SqliteStore::open(&Folder::new().file()).unwrap());
    store_tests::check_transfers(&mut SqliteStore::open(&Folder::new().file()).unwrap());
    let secrets = NewPrekeys::one_time(DeviceId([1; 32]), DeviceId([2; 32]), 1, &mut rand_core::UnwrapErr(getrandom::SysRng)).unwrap().secrets;
    let prekeys: Vec<_> = secrets.iter().take(5).map(|secret| secret.public().unwrap()).collect();
    store_tests::check_prekeys(&mut SqliteStore::open(&Folder::new().file()).unwrap(), prekeys.as_slice().try_into().unwrap());
    store_tests::check_people(&mut SqliteStore::open(&Folder::new().file()).unwrap(), prekeys[0].clone());
}

#[test]
fn data_is_there_after_reopening() {
    let folder = Folder::new();
    SqliteStore::open(&folder.file()).unwrap().save(None, store_tests::sample(1)).unwrap();
    for _ in 0..2 {
        assert_eq!(SqliteStore::open(&folder.file()).unwrap().load(), Ok(Some(store_tests::sample(1))));
    }
}

#[test]
fn only_one_of_many_wins() {
    let folder = Folder::new();
    SqliteStore::open(&folder.file()).unwrap().save(None, number(0)).unwrap();
    let results: Vec<_> = thread::scope(|scope| {
        let savers: Vec<_> = (1..=8)
            .map(|n| {
                let file = folder.file();
                scope.spawn(move || SqliteStore::open(&file).unwrap().save(Some(number(0).head), number(n)))
            })
            .collect();
        savers.into_iter().map(|s| s.join().unwrap()).collect()
    });
    assert_eq!(results.iter().filter(|r| r.is_ok()).count(), 1, "{results:?}");
    assert!(results.iter().all(|r| matches!(r, Ok(()) | Err(StoreError::Changed))), "{results:?}");
}

#[test]
fn files_it_must_not_touch_are_refused() {
    let folder = Folder::new();
    std::fs::write(folder.file(), "not a database, but long enough to look at".repeat(20)).unwrap();
    assert_eq!(SqliteStore::open(&folder.file()).err(), Some(StoreError::Damaged));

    // Made by a newer Bound, then by another program.
    for (version, application) in [(99, 0x426e_6431), (1, 5)] {
        let folder = Folder::new();
        let db = rusqlite::Connection::open(folder.file()).unwrap();
        // As every Bound leaves it.
        db.pragma_update_and_check(None, "journal_mode", "wal", |_| Ok(())).unwrap();
        db.pragma_update(None, "user_version", version).unwrap();
        db.pragma_update(None, "application_id", application).unwrap();
        drop(db);
        let before = std::fs::read(folder.file()).unwrap();
        assert_eq!(SqliteStore::open(&folder.file()).err(), Some(StoreError::Damaged));
        assert!(std::fs::read(folder.file()).unwrap() == before);
    }
    assert_eq!(SqliteStore::open(Path::new("/no/such/folder/file")).err(), Some(StoreError::Unavailable));
}

#[test]
fn the_sqlite_version_has_the_fixes_we_need() {
    // Earlier ones can corrupt a file in WAL mode when two processes use it.
    assert!(rusqlite::version_number() >= 3_051_003, "{}", rusqlite::version());
}

/// Run by the next test in a process of its own, which is killed while it saves.
#[test]
fn child_that_never_stops_saving() {
    let Some(file) = std::env::var_os("BOUND_TEST_FILE") else { return };
    let mut store = SqliteStore::open(Path::new(&file)).unwrap();
    let mut before = store.load().unwrap().map(|log| log.head);
    for n in 1..=u32::MAX {
        // Says so only after saving.
        store.save(before, number(n)).unwrap();
        std::fs::write(Path::new(&file).with_extension("saved"), n.to_string()).unwrap();
        before = Some(number(n).head);
    }
}

#[test]
fn a_killed_process_leaves_whole_data() {
    let folder = Folder::new();
    for round in 0..5 {
        let _ = std::fs::remove_file(folder.file().with_extension("saved"));
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "child_that_never_stops_saving"])
            .env("BOUND_TEST_FILE", folder.file())
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap();
        let said = folder.file().with_extension("saved");
        while !said.exists() {
            assert!(child.try_wait().unwrap().is_none(), "the child stopped by itself");
            thread::sleep(std::time::Duration::from_millis(5));
        }
        thread::sleep(std::time::Duration::from_millis(20 + 17 * round));
        child.kill().unwrap();
        child.wait().unwrap();

        // The kill may have come while that small file was being written, which leaves it empty.
        let said: u32 = std::fs::read_to_string(said).unwrap().parse().unwrap_or(0);
        let saved = SqliteStore::open(&folder.file()).unwrap().load().unwrap().unwrap();
        let found = u32::from_le_bytes(saved.head.0[..4].try_into().unwrap());
        assert!(found >= said, "said {said} was saved, but found {found}");
        assert_eq!(saved, number(found));
    }
}

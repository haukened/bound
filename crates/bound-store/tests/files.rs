//! Encrypting files on disk, and collecting them again.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use std::{
    fs,
    path::PathBuf,
    sync::atomic::{AtomicU32, Ordering},
};

use bound_client::{Sealing, Unsealing, store_tests};
use bound_store::{FileError, PartialFile, measure_part, part_of, place_file, read_sealed_chunk, seal_file};
use sha2::{Digest, Sha256};

const MIB: usize = 1024 * 1024;

/// A folder that's deleted when the test ends.
struct Folder(PathBuf);
impl Folder {
    fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let path = std::env::temp_dir().join(format!("bound-files-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
        fs::create_dir(&path).unwrap();
        Self(path)
    }
    fn at(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
}
impl Drop for Folder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn content(size: usize) -> Vec<u8> {
    (0..size).map(|i| (i % 251) as u8).collect()
}
/// The same key every time, as when a transfer goes on after a restart.
fn pair(content: &[u8]) -> (Sealing, Unsealing) {
    store_tests::sealing(content.len() as u64, Sha256::digest(content).into())
}

#[test]
fn files_of_every_length_arrive_whole() {
    let folder = Folder::new();
    for size in [0, 1, MIB, MIB + 1, 3 * MIB] {
        let content = content(size);
        fs::write(folder.at("original"), &content).unwrap();
        let (mut sealing, unsealing) = pair(&content);
        let mut heard = Vec::new();
        let progress = |done| {
            heard.push(done);
            true
        };
        seal_file(&folder.at("original"), &folder.at("sealed"), &mut sealing, progress).unwrap();
        assert_eq!(heard.last(), Some(&(size as u64)));

        let mut partial = PartialFile::open(&folder.at("partial"), unsealing).unwrap();
        while !partial.is_complete() {
            let chunk = read_sealed_chunk(&folder.at("sealed"), partial.next_chunk()).unwrap();
            partial.append(&chunk).unwrap();
        }
        assert!(read_sealed_chunk(&folder.at("sealed"), partial.next_chunk()).is_err());
        partial.finish().unwrap();
        assert!(fs::read(folder.at("partial")).unwrap() == content);
        PartialFile::delete(&folder.at("partial"));
        assert_eq!(fs::read_dir(&folder.0).unwrap().count(), 2, "nothing else is left");
        fs::remove_dir_all(folder.at("sealed")).unwrap();
    }
}

#[test]
fn a_large_file_is_in_parts() {
    let folder = Folder::new();
    let content = content(70 * MIB + 3);
    fs::write(folder.at("original"), &content).unwrap();
    let (mut sealing, unsealing) = pair(&content);
    seal_file(&folder.at("original"), &folder.at("sealed"), &mut sealing, |_| true).unwrap();
    let parts = [1, 2].map(|number| fs::read(part_of(&folder.at("sealed"), number)).unwrap());
    assert_eq!(parts.each_ref().map(Vec::len), [64 * MIB, 6 * MIB + 3 + 71 * 16]);
    assert_eq!(measure_part(&folder.at("sealed"), 2), Ok((parts[1].len() as u64, Sha256::digest(&parts[1]).into())));
    assert_eq!(fs::read_dir(folder.at("sealed")).unwrap().count(), 2);

    let mut partial = PartialFile::open(&folder.at("partial"), unsealing).unwrap();
    while !partial.is_complete() {
        // One of them lies in both parts.
        partial.append(&read_sealed_chunk(&folder.at("sealed"), partial.next_chunk()).unwrap()).unwrap();
    }
    partial.finish().unwrap();
    assert!(fs::read(folder.at("partial")).unwrap() == content);
}

#[test]
fn a_file_goes_on_where_it_stopped() {
    let folder = Folder::new();
    let content = content(4 * MIB + 5);
    fs::write(folder.at("original"), &content).unwrap();
    seal_file(&folder.at("original"), &folder.at("sealed"), &mut pair(&content).0, |_| true).unwrap();
    let chunk = |n| read_sealed_chunk(&folder.at("sealed"), n).unwrap();
    let open = || PartialFile::open(&folder.at("partial"), pair(&content).1).unwrap();
    let hashes = folder.at("partial.hashes");

    let mut partial = open();
    (0..3).for_each(|n| partial.append(&chunk(n)).unwrap());
    assert_eq!(partial.append(&chunk(1)), Err(FileError::Damaged), "out of order");
    drop(partial);
    assert_eq!(open().next_chunk(), 3);

    // Whatever was cut off or damaged is needed again, and everything after it.
    fs::OpenOptions::new().write(true).open(folder.at("partial")).unwrap().set_len(2 * MIB as u64 + 9).unwrap();
    assert_eq!(open().next_chunk(), 2);
    let mut damaged = fs::read(folder.at("partial")).unwrap();
    damaged[MIB + 7] ^= 1;
    fs::write(folder.at("partial"), damaged).unwrap();
    assert_eq!(open().next_chunk(), 1);
    let mut partial = open();
    partial.append(&chunk(1)).unwrap();
    drop(partial);
    fs::write(&hashes, &fs::read(&hashes).unwrap()[..40]).unwrap();
    let mut partial = open();
    assert_eq!(partial.next_chunk(), 1);

    (1..5).for_each(|n| partial.append(&chunk(n)).unwrap());
    drop(partial);
    // Even one that was complete.
    let partial = open();
    assert!(partial.is_complete());
    partial.finish().unwrap();
    assert!(fs::read(folder.at("partial")).unwrap() == content);
}

#[test]
fn the_wrong_file_is_deleted() {
    let folder = Folder::new();
    let content = content(10);
    fs::write(folder.at("original"), &content).unwrap();
    seal_file(&folder.at("original"), &folder.at("sealed"), &mut pair(&content).0, |_| true).unwrap();
    let (_, unsealing) = store_tests::sealing(10, [0; 32]);
    let mut partial = PartialFile::open(&folder.at("partial"), unsealing).unwrap();
    partial.append(&read_sealed_chunk(&folder.at("sealed"), 0).unwrap()).unwrap();
    assert_eq!(partial.finish(), Err(FileError::Damaged));
    assert!(!folder.at("partial").exists() && !folder.at("partial.hashes").exists());
}

#[test]
fn a_file_that_changes_or_is_stopped_leaves_nothing() {
    let folder = Folder::new();
    fs::write(folder.at("original"), content(MIB + 5)).unwrap();
    for size in [MIB, MIB + 4, MIB + 6, 2 * MIB + 5] {
        let sealed = seal_file(&folder.at("original"), &folder.at("sealed"), &mut pair(&content(size)).0, |_| true);
        assert_eq!(sealed, Err(FileError::Damaged), "{size}");
        assert!(!folder.at("sealed").exists());
    }
    let stopped = seal_file(&folder.at("original"), &folder.at("sealed"), &mut pair(&content(MIB + 5)).0, |_| false);
    assert!(stopped.is_err() && !folder.at("sealed").exists());
    assert_eq!(seal_file(&folder.at("missing"), &folder.at("sealed"), &mut pair(&[]).0, |_| true), Err(FileError::Unavailable));
}

#[test]
fn a_file_never_replaces_another() {
    let folder = Folder::new();
    fs::create_dir(folder.at("inbox")).unwrap();
    for (n, expected) in ["Photo.heic", "Photo (2).heic", "Photo (3).heic"].into_iter().enumerate() {
        fs::write(folder.at("partial"), [n as u8]).unwrap();
        let place = place_file(&folder.at("partial"), &folder.at("inbox"), "Photo.heic").unwrap();
        assert_eq!(place, folder.at("inbox").join(expected));
        assert_eq!(fs::read(place).unwrap(), [n as u8]);
    }
    assert!(place_file(&folder.at("missing"), &folder.at("inbox"), "x").is_err() && !folder.at("inbox/x").exists());
    fs::write(folder.at("partial"), []).unwrap();
    assert!(place_file(&folder.at("partial"), &folder.at("nowhere"), "x").is_err() && folder.at("partial").exists());
}

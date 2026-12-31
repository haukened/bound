//! Folders on Windows, where some names lead elsewhere and links need special rights.
#![cfg(windows)]
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use std::{
    fs,
    path::PathBuf,
    sync::atomic::{AtomicU32, Ordering},
};

use bound_client::{FolderPacker, PackStep};
use bound_domain::{Folder, FolderItem, ItemKind};
use bound_store::{FoundFolder, SavedAs, leave_private, settle_private, unpack_folder};

/// The disk of a test, which goes at the end.
struct Disk(PathBuf);

impl Disk {
    fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let path = std::env::temp_dir().join(format!("bound-folders-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
        fs::create_dir_all(path.join("inbox")).unwrap();
        Self(path)
    }
    fn at(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
    /// Unpacks and saves what arrived, as an app does.
    fn save(&self, zip: &[u8]) -> (String, SavedAs) {
        let private = self.at("inbox/.bound-1");
        fs::write(self.at("arrived"), zip).unwrap();
        unpack_folder(&self.at("arrived"), "Holiday", &private, |_| true).unwrap();
        let saved = leave_private(&private, &self.at("inbox"), "Holiday").unwrap();
        assert_eq!(settle_private(&private, &self.at("inbox")), Some(saved.clone()));
        fs::remove_dir_all(private).unwrap();
        saved
    }
    fn names(&self, folder: &str) -> Vec<String> {
        let mut names: Vec<_> = fs::read_dir(self.at(folder)).unwrap().map(|entry| entry.unwrap().file_name().into_string().unwrap()).collect();
        names.sort();
        names
    }
}

impl Drop for Disk {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// The ZIP of a folder "Holiday" with these files, which all hold "sand", in these folders, with these links.
fn pack(folders: &[&str], files: &[&str], links: &[&str]) -> Vec<u8> {
    let item = |path: &&str, kind: ItemKind| FolderItem { path: format!("Holiday/{path}"), kind };
    let mut items = vec![FolderItem { path: "Holiday".into(), kind: ItemKind::Folder }];
    items.extend(folders.iter().map(|path| item(path, ItemKind::Folder)));
    items.extend(files.iter().map(|path| item(path, ItemKind::File { bytes: 4, program: false })));
    items.extend(links.iter().map(|path| item(path, ItemKind::Link { target: "a".into() })));
    let (folder, _) = Folder::found(items).unwrap();
    let (mut packer, mut zip) = (FolderPacker::new(&folder).unwrap(), vec![]);
    while let Some(step) = packer.next().unwrap() {
        match step {
            PackStep::Bytes(bytes) => zip.extend(bytes),
            PackStep::File(_) => {
                packer.content(b"sand").unwrap();
                zip.extend(b"sand");
            }
        }
    }
    zip
}

#[test]
fn a_folder_arrives_as_it_was_and_replaces_nothing() {
    let (disk, zip) = (Disk::new(), pack(&["Straße 🏖️", "empty"], &["Straße 🏖️/Größe.txt", ".hidden"], &[]));
    fs::create_dir(disk.at("inbox/Holiday")).unwrap();
    fs::write(disk.at("inbox/Holiday (2)"), "a file").unwrap();
    assert_eq!(disk.save(&zip), ("Holiday (3)".into(), SavedAs::Folder));
    assert_eq!(disk.names("inbox/Holiday (3)"), [".hidden", "Straße 🏖️", "empty"]);
    assert_eq!(fs::read(disk.at("inbox/Holiday (3)/Straße 🏖️/Größe.txt")).unwrap(), b"sand");
    assert_eq!(fs::read(disk.at("inbox/Holiday (2)")).unwrap(), b"a file");
    assert!(disk.names("inbox/Holiday").is_empty());
}

#[test]
fn what_windows_cant_hold_stays_a_zip() {
    for file in ["nul", "Con.txt", "a:b", "C:evil", "..\\..\\evil", "\\evil", "a.", "a ", "a?"] {
        let (disk, zip) = (Disk::new(), pack(&[], &["fine", file], &[]));
        assert_eq!(disk.save(&zip), ("Holiday.zip".into(), SavedAs::Zip), "{file:?}");
        assert_eq!(fs::read(disk.at("inbox/Holiday.zip")).unwrap(), zip);
        assert_eq!((disk.names("."), disk.names("inbox")), (vec!["arrived".into(), "inbox".into()], vec!["Holiday.zip".into()]), "{file:?}");
    }
    let (disk, zip) = (Disk::new(), pack(&[], &["a"], &["link"]));
    assert_eq!(disk.save(&zip).1, SavedAs::Zip);
    let (disk, zip) = (Disk::new(), pack(&[], &["same", "SAME"], &[]));
    assert_eq!(disk.save(&zip).1, SavedAs::Zip);
}

#[test]
fn a_change_is_noticed_and_links_out_are_left_out() {
    let disk = Disk::new();
    let top = disk.at("Holiday");
    fs::create_dir(&top).unwrap();
    fs::write(top.join("a"), "sand").unwrap();
    std::os::windows::fs::symlink_dir(disk.at("inbox"), top.join("out")).unwrap();
    let look = || FoundFolder::look(&top, "Holiday").unwrap();
    let before = look();
    assert_eq!((before.files(), before.left_out()), (1, 1));
    assert_eq!(look(), before);
    std::thread::sleep(std::time::Duration::from_millis(20));
    fs::write(top.join("a"), "seas").unwrap();
    assert_ne!(look(), before);
}

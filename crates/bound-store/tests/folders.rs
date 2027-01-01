//! Folders on disk: whatever arrives, and wherever Bound is stopped, nothing outside is touched.
//! How Windows differs is in `windows_folders.rs`.
#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use std::{
    collections::BTreeMap,
    fs,
    os::unix::fs::{PermissionsExt, symlink},
    panic::{AssertUnwindSafe, catch_unwind},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU32, Ordering},
};

use bound_client::{FolderPacker, PackStep, store_tests};
use bound_domain::{Folder, FolderItem, ItemKind};
use bound_store::{
    CannotPack, FileError, FoundFolder, PartialFile, SavedAs, leave_private, read_sealed_chunk, seal_folder, settle_private, unpack_folder,
};

/// The disk of a test, which goes at the end: what arrived, the inbox, and something that must stay as it is.
struct Disk(PathBuf);

impl Disk {
    fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let path = std::env::temp_dir().join(format!("bound-folders-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
        fs::create_dir_all(path.join("inbox")).unwrap();
        fs::create_dir(path.join("outside")).unwrap();
        fs::write(path.join("outside/kept"), "as it was").unwrap();
        Self(path)
    }
    fn at(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
    fn inbox(&self) -> PathBuf {
        self.at("inbox")
    }
    fn private(&self) -> PathBuf {
        self.at("inbox/.bound-1")
    }
    fn arrives(&self, zip: &[u8]) {
        fs::write(self.at("arrived"), zip).unwrap();
    }
    fn unpack(&self) -> Result<SavedAs, FileError> {
        unpack_folder(&self.at("arrived"), "Holiday", &self.private(), |_| true)
    }
    fn leave(&self) -> Result<(String, SavedAs), FileError> {
        leave_private(&self.private(), &self.inbox(), "Holiday")
    }
    /// What an app does with a folder, also after it was stopped.
    fn save(&self) -> Result<(String, SavedAs), FileError> {
        let saved = match settle_private(&self.private(), &self.inbox()) {
            Some(saved) => saved,
            None => {
                self.unpack()?;
                self.leave()?
            }
        };
        fs::remove_dir_all(self.private()).unwrap();
        Ok(saved)
    }
    fn is_untouched(&self) {
        assert_eq!(found(&self.at("outside")), BTreeMap::from([(String::new(), Found::Folder), ("/kept".into(), file("as it was"))]));
    }
    fn names(&self) -> Vec<String> {
        let mut names: Vec<_> = fs::read_dir(self.inbox()).unwrap().map(|entry| entry.unwrap().file_name().into_string().unwrap()).collect();
        names.sort();
        names
    }
}
impl Drop for Disk {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Found {
    Folder,
    File(Vec<u8>, bool),
    Link(PathBuf),
}
fn file(content: &str) -> Found {
    Found::File(content.into(), false)
}
fn program(content: &str) -> Found {
    Found::File(content.into(), true)
}
fn link(target: &str) -> Found {
    Found::Link(target.into())
}

/// Everything in a folder, by its path in there.
fn found(top: &Path) -> BTreeMap<String, Found> {
    let mut all = BTreeMap::from([(String::new(), Found::Folder)]);
    for entry in fs::read_dir(top).unwrap() {
        let entry = entry.unwrap();
        let (path, name) = (entry.path(), entry.file_name().into_string().unwrap());
        let about = fs::symlink_metadata(&path).unwrap();
        if about.is_dir() {
            all.extend(found(&path).into_iter().map(|(below, item)| (format!("/{name}{below}"), item)));
        } else {
            let mode = about.permissions().mode() & 0o7777;
            let item =
                if about.is_symlink() { Found::Link(fs::read_link(&path).unwrap()) } else { Found::File(fs::read(&path).unwrap(), mode == 0o755) };
            assert!(about.is_symlink() || [0o644, 0o755].contains(&mode), "{mode:o}");
            all.insert(format!("/{name}"), item);
        }
    }
    all
}

fn holiday() -> Vec<(&'static str, Found)> {
    vec![
        ("", Found::Folder),
        ("/.hidden", file("")),
        ("/Straße 🏖️", Found::Folder),
        ("/Straße 🏖️/Größe.txt", file("groß")),
        ("/empty", Found::Folder),
        ("/latest", link("Straße 🏖️")),
        ("/through", link("latest/Größe.txt")),
        ("/tool", program("#!/bin/sh")),
    ]
}
fn all(items: Vec<(&str, Found)>) -> BTreeMap<String, Found> {
    items.into_iter().map(|(path, item)| (path.into(), item)).collect()
}

/// The ZIP of a folder "Holiday".
fn pack(items: Vec<(&str, Found)>) -> Vec<u8> {
    let items = all(items);
    let kind = |item: &Found| match item {
        Found::Folder => ItemKind::Folder,
        Found::File(content, program) => ItemKind::File { bytes: content.len() as u64, program: *program },
        Found::Link(target) => ItemKind::Link { target: target.to_str().unwrap().into() },
    };
    let listed = items.iter().map(|(path, item)| FolderItem { path: format!("Holiday{path}"), kind: kind(item) }).collect();
    let (folder, left_out) = Folder::found(listed).unwrap();
    assert_eq!(left_out, 0);
    let (mut packer, mut zip) = (FolderPacker::new(&folder).unwrap(), vec![]);
    while let Some(step) = packer.next().unwrap() {
        match step {
            PackStep::Bytes(bytes) => zip.extend(bytes),
            PackStep::File(index) => {
                let Found::File(content, _) = &items[folder.items()[index].path.strip_prefix("Holiday").unwrap()] else { unreachable!() };
                packer.content(content).unwrap();
                zip.extend(content);
            }
        }
    }
    zip
}

fn replace(zip: &[u8], old: &[u8], new: &[u8]) -> Vec<u8> {
    assert_eq!(old.len(), new.len());
    let mut zip = zip.to_vec();
    let places: Vec<_> = (0..=zip.len() - old.len()).filter(|at| zip[*at..].starts_with(old)).collect();
    assert!(!places.is_empty());
    places.into_iter().for_each(|at| zip[at..at + new.len()].copy_from_slice(new));
    zip
}

fn crc(bytes: &[u8]) -> [u8; 4] {
    let step = |crc: u32, _| if crc & 1 == 1 { crc >> 1 ^ 0xedb8_8320 } else { crc >> 1 };
    (!bytes.iter().fold(!0_u32, |crc, byte| (0..8).fold(crc ^ u32::from(*byte), step))).to_le_bytes()
}

#[test]
fn a_folder_arrives_as_it_was() {
    let disk = Disk::new();
    disk.arrives(&pack(holiday()));
    let mut heard = vec![];
    let made = |path: &Path| {
        // Nothing can be followed while there's still something to write.
        assert!(found(&disk.private().join("folder")).values().all(|item| !matches!(item, Found::Link(_))));
        heard.push(path.strip_prefix(disk.private().join("folder")).unwrap().to_str().unwrap().to_owned());
        true
    };
    assert_eq!(unpack_folder(&disk.at("arrived"), "Holiday", &disk.private(), made), Ok(SavedAs::Folder));
    assert_eq!(heard, ["", ".hidden", "Straße 🏖️", "Straße 🏖️/Größe.txt", "empty", "tool"]);
    assert_eq!(fs::metadata(disk.private()).unwrap().permissions().mode() & 0o777, 0o700);
    assert_eq!(disk.names(), [".bound-1"], "nobody sees it before it's whole");

    assert_eq!(disk.leave(), Ok(("Holiday".into(), SavedAs::Folder)));
    assert_eq!(found(&disk.at("inbox/Holiday")), all(holiday()));
    assert!(disk.at("arrived").exists(), "that's up to whoever writes down that it was saved");
}

#[test]
fn nothing_is_merged_or_replaced() {
    let disk = Disk::new();
    disk.arrives(&pack(holiday()));
    fs::create_dir(disk.at("inbox/Holiday")).unwrap();
    symlink(disk.at("outside"), disk.at("inbox/Holiday (2)")).unwrap();
    symlink("nowhere", disk.at("inbox/Holiday (3)")).unwrap();
    fs::write(disk.at("inbox/Holiday (4)"), "a file").unwrap();
    assert_eq!(disk.save(), Ok(("Holiday (5)".into(), SavedAs::Folder)));
    assert_eq!(found(&disk.at("inbox/Holiday")).len(), 1);
    assert_eq!(found(&disk.at("inbox/Holiday (5)")), all(holiday()));
    disk.is_untouched();
}

#[test]
fn what_leads_out_is_refused_before_anything_is_written() {
    let good = pack(vec![("", Found::Folder), ("/aa", Found::Folder), ("/aa/b", file("evil")), ("/to", link("aa/b")), ("/up", link("aa"))]);
    let target = |old: &[u8], new: &[u8]| replace(&replace(&good, old, new), &crc(old), &crc(new));
    // The path in the link comes right after its name.
    let to = |new: &[u8]| {
        let bad = replace(&good, b"Holiday/toaa/b", &[b"Holiday/to", new].concat());
        replace(&bad, &crc(b"aa/b"), &crc(new))
    };
    let bad = [
        replace(&good, b"Holiday/aa/b", b"Holiday/../b"),
        replace(&good, b"Holiday/aa/b", b"/etc/aa/aa/b"),
        // A file "inside" a link.
        replace(&good, b"Holiday/aa/b", b"Holiday/up/b"),
        to(b"../b"),
        to(b"/etc"),
        to(b"to/b"),
        to(b"up/x"),
        to(b"aa/c"),
        target(b"evil", b"live")[1..].to_vec(),
        // The content isn't the one that the checksum is for.
        replace(&good, b"evil", b"live"),
    ];
    for zip in bad {
        let disk = Disk::new();
        disk.arrives(&zip);
        assert_eq!(disk.save(), Err(FileError::Damaged));
        assert_eq!(disk.names(), [""; 0]);
        disk.is_untouched();
    }
    // The same way of changing it, without harm.
    let disk = Disk::new();
    disk.arrives(&to(b"up/b"));
    assert_eq!(disk.save(), Ok(("Holiday".into(), SavedAs::Folder)));
}

#[test]
fn only_the_folder_that_the_owner_saw_is_unpacked() {
    let disk = Disk::new();
    disk.arrives(&pack(holiday()));
    assert_eq!(unpack_folder(&disk.at("arrived"), "Work", &disk.private(), |_| true), Err(FileError::Damaged));
    assert_eq!(disk.names(), [""; 0]);
}

/// "a" next to "A" is one name on most Macs. Where it isn't, the folder arrives as it was.
#[test]
fn what_the_disk_cannot_hold_stays_a_zip() {
    let same: [Vec<(&str, Found)>; 4] = [
        vec![("", Found::Folder), ("/A", file("one")), ("/a", file("two"))],
        vec![("", Found::Folder), ("/A", Found::Folder), ("/A/b", file("one")), ("/a", Found::Folder), ("/a/b", file("two"))],
        // Written through this link, the file would land elsewhere.
        vec![("", Found::Folder), ("/A", link("c")), ("/a", Found::Folder), ("/a/b", file("two")), ("/c", Found::Folder)],
        // One "ü" and two of its forms.
        vec![("", Found::Folder), ("/u\u{308}", file("one")), ("/\u{fc}", file("two"))],
    ];
    for items in same {
        let disk = Disk::new();
        let zip = pack(items.clone());
        disk.arrives(&zip);
        fs::write(disk.at("Probe"), "").unwrap();
        if !disk.at("probe").exists() {
            assert_eq!(disk.save(), Ok(("Holiday".into(), SavedAs::Folder)));
            assert_eq!(found(&disk.at("inbox/Holiday")), all(items));
            continue;
        }
        fs::write(disk.at("inbox/Holiday.zip"), "an older one").unwrap();
        assert_eq!(disk.save(), Ok(("Holiday (2).zip".into(), SavedAs::Zip)));
        assert_eq!(fs::read(disk.at("inbox/Holiday (2).zip")).unwrap(), zip);
        assert_eq!(fs::read(disk.at("inbox/Holiday.zip")).unwrap(), b"an older one");
        assert_eq!(disk.names(), ["Holiday (2).zip", "Holiday.zip"]);
        disk.is_untouched();
    }
}

#[test]
fn what_is_in_the_way_stays() {
    // In the place of the private folder.
    let disk = Disk::new();
    disk.arrives(&pack(holiday()));
    symlink(disk.at("outside"), disk.private()).unwrap();
    assert_eq!(disk.unpack(), Err(FileError::Unavailable));
    disk.is_untouched();
    fs::remove_file(disk.private()).unwrap();

    // Somebody puts something in it meanwhile. It's never written through or replaced.
    for in_the_way in ["Straße 🏖️", "Straße 🏖️/Größe.txt", "tool", "latest"] {
        let place = disk.private().join("folder").join(in_the_way);
        let outside = disk.at("outside/kept");
        let made = |_: &Path| {
            if !place.exists() && place.parent().unwrap().exists() {
                symlink(&outside, &place).unwrap();
            }
            true
        };
        assert_eq!(unpack_folder(&disk.at("arrived"), "Holiday", &disk.private(), made), Ok(SavedAs::Zip), "{in_the_way}");
        disk.is_untouched();
        assert_eq!(settle_private(&disk.private(), &disk.inbox()), None);
        assert_eq!(disk.names(), [""; 0]);
    }
}

#[test]
fn a_problem_leaves_nothing() {
    let disk = Disk::new();
    disk.arrives(&pack(holiday()));
    for last in 0..6 {
        let mut count = 0;
        let made = |_: &Path| {
            count += 1;
            count <= last
        };
        assert_eq!(unpack_folder(&disk.at("arrived"), "Holiday", &disk.private(), made), Err(FileError::Unavailable));
        assert_eq!(disk.names(), [""; 0]);
    }

    // The inbox goes after the folder was unpacked, or while it is.
    disk.unpack().unwrap();
    assert_eq!(leave_private(&disk.private(), &disk.at("gone"), "Holiday"), Err(FileError::Unavailable));
    assert_eq!(disk.names(), [""; 0]);
    let made = |_: &Path| fs::remove_dir_all(disk.inbox()).is_ok();
    assert_eq!(unpack_folder(&disk.at("arrived"), "Holiday", &disk.private(), made), Err(FileError::Unavailable));
    assert!(disk.at("arrived").exists());
    fs::create_dir(disk.inbox()).unwrap();
    assert_eq!(disk.save(), Ok(("Holiday".into(), SavedAs::Folder)));
}

/// Leaves everything as it is then, like the end of a program.
#[test]
fn stopped_anywhere_there_is_one_whole_folder_afterwards() {
    let (disk, zip) = (Disk::new(), pack(holiday()));
    let one = |disk: &Disk| {
        assert_eq!(disk.save(), Ok(("Holiday".into(), SavedAs::Folder)));
        assert_eq!(disk.names(), ["Holiday"]);
        assert_eq!(found(&disk.at("inbox/Holiday")), all(holiday()));
        disk.is_untouched();
        fs::remove_dir_all(disk.at("inbox/Holiday")).unwrap();
    };
    disk.arrives(&zip);
    for last in 0..6 {
        let mut count = 0;
        let made = |_: &Path| {
            count += 1;
            assert!(count <= last, "stopped");
            true
        };
        let stopped = catch_unwind(AssertUnwindSafe(|| unpack_folder(&disk.at("arrived"), "Holiday", &disk.private(), made)));
        assert!(stopped.is_err() && disk.private().exists());
        one(&disk);
    }
    // Before a name was chosen, and after it was written down.
    disk.unpack().unwrap();
    one(&disk);
    disk.unpack().unwrap();
    fs::write(disk.private().join("folder.name"), "Holiday").unwrap();
    one(&disk);
    // While an empty folder held its place. What somebody put in there meanwhile stays.
    if cfg!(unix) {
        for has_more in [false, true] {
            disk.unpack().unwrap();
            fs::write(disk.private().join("folder.name"), "Holiday").unwrap();
            fs::create_dir(disk.at("inbox/Holiday")).unwrap();
            if has_more {
                fs::write(disk.at("inbox/Holiday/theirs"), "").unwrap();
                assert_eq!(disk.save(), Ok(("Holiday (2)".into(), SavedAs::Folder)));
                assert!(disk.at("inbox/Holiday/theirs").exists());
                disk.names().iter().for_each(|name| fs::remove_dir_all(disk.at("inbox").join(name)).unwrap());
            } else {
                one(&disk);
            }
        }
    }
    // After it left. If it's deleted or renamed meanwhile, it still doesn't come again.
    disk.unpack().unwrap();
    disk.leave().unwrap();
    one(&disk);
    disk.unpack().unwrap();
    disk.leave().unwrap();
    fs::rename(disk.at("inbox/Holiday"), disk.at("inbox/Mine")).unwrap();
    assert_eq!(disk.save(), Ok(("Holiday".into(), SavedAs::Folder)));
    assert_eq!(disk.names(), ["Mine"]);
}

#[test]
fn a_zip_is_there_only_once_too() {
    let disk = Disk::new();
    disk.arrives(&pack(vec![("", Found::Folder), ("/a", file("one"))]));
    let unpack_as_zip = || {
        let made = |path: &Path| path.ends_with("zip") || fs::write(disk.private().join("folder/a"), "in the way").is_ok();
        assert_eq!(unpack_folder(&disk.at("arrived"), "Holiday", &disk.private(), made), Ok(SavedAs::Zip));
    };
    // Stopped while an empty file held its place, and after it left.
    unpack_as_zip();
    fs::write(disk.private().join("zip.name"), "Holiday.zip").unwrap();
    fs::write(disk.at("inbox/Holiday.zip"), "").unwrap();
    assert_eq!(settle_private(&disk.private(), &disk.inbox()), None);
    assert_eq!(disk.names(), [""; 0]);
    unpack_as_zip();
    assert_eq!(disk.leave(), Ok(("Holiday.zip".into(), SavedAs::Zip)));
    assert_eq!(disk.save(), Ok(("Holiday.zip".into(), SavedAs::Zip)));
    assert_eq!(disk.names(), ["Holiday.zip"]);
}

#[test]
fn a_note_only_names_what_is_in_the_folder() {
    let disk = Disk::new();
    fs::write(disk.at("outside/empty"), "").unwrap();
    for name in ["../outside/empty", "/etc", "..", ".", "", "a/b", "a/"] {
        // As if its content had left, and as if it was stopped before.
        for is_there in [false, true] {
            fs::create_dir_all(disk.private()).unwrap();
            for what in ["folder", "zip"] {
                fs::write(disk.private().join(format!("{what}.name")), name).unwrap();
                if is_there {
                    fs::write(disk.private().join(what), "").unwrap();
                }
            }
            assert_eq!(settle_private(&disk.private(), &disk.inbox()), None, "{name}");
            assert!(disk.at("outside/empty").exists() && !disk.private().exists());
        }
    }
}

#[test]
fn deleting_does_not_follow_links() {
    let disk = Disk::new();
    fs::create_dir_all(disk.private().join("folder")).unwrap();
    symlink(disk.at("outside"), disk.private().join("folder/out")).unwrap();
    symlink(disk.at("outside/kept"), disk.private().join("folder.name")).unwrap();
    assert_eq!(settle_private(&disk.private(), &disk.inbox()), None);
    assert_eq!(disk.names(), [""; 0]);
    disk.is_untouched();
}

/// Makes these on the disk, to send them.
fn make(top: &Path, items: &[(&str, Found)]) {
    for (path, item) in items {
        let path = top.join(path.trim_start_matches('/'));
        match item {
            Found::Folder => fs::create_dir(&path).unwrap(),
            Found::Link(target) => symlink(target, &path).unwrap(),
            Found::File(content, program) => {
                fs::write(&path, content).unwrap();
                fs::set_permissions(&path, fs::Permissions::from_mode(if *program { 0o755 } else { 0o600 })).unwrap();
            }
        }
    }
}

/// Packs a folder into `sealed` and opens it again as `arrived`. `meanwhile` hears of each chunk.
fn send(disk: &Disk, found: &FoundFolder, mut meanwhile: impl FnMut()) -> Result<(), FileError> {
    let (mut sealing, unsealing) = store_tests::sealing(found.bytes(), [0; 32]);
    let sealed = disk.at("sealed");
    let result = seal_folder(found, &sealed, &mut sealing, |_| {
        meanwhile();
        true
    });
    if result.is_err() {
        assert!(!sealed.exists(), "some of it is left");
        return result;
    }
    let mut partial = PartialFile::open(&disk.at("arrived"), unsealing).unwrap();
    while !partial.is_complete() {
        partial.append(&read_sealed_chunk(&sealed, partial.next_chunk()).unwrap()).unwrap();
    }
    fs::remove_dir_all(sealed).unwrap();
    Ok(())
}

#[test]
fn a_folder_goes_from_one_disk_to_another() {
    let disk = Disk::new();
    make(&disk.at("My folder"), &holiday());
    let found = FoundFolder::look(&disk.at("My folder"), "Holiday").unwrap();
    assert_eq!((found.files(), found.left_out(), found.bytes()), (3, 0, pack(holiday()).len() as u64));
    send(&disk, &found, || {}).unwrap();
    assert!(fs::read(disk.at("arrived")).unwrap() == pack(holiday()));
    assert_eq!(disk.save(), Ok(("Holiday".into(), SavedAs::Folder)));
    assert_eq!(self::found(&disk.at("inbox/Holiday")), all(holiday()));

    // Around the size of a chunk, and over several.
    for size in [(1 << 20) - 400, (1 << 20) - 1, 1 << 20, (3 << 20) + 5] {
        let disk = Disk::new();
        let content: String = "bound".chars().cycle().take(size).collect();
        let items = vec![("", Found::Folder), ("/a", file(&content)), ("/b", file("small"))];
        make(&disk.at("My folder"), &items);
        send(&disk, &FoundFolder::look(&disk.at("My folder"), "Holiday").unwrap(), || {}).unwrap();
        assert!(fs::read(disk.at("arrived")).unwrap() == pack(items));
    }
}

#[test]
fn a_packed_folder_can_end_with_a_chunk() {
    let disk = Disk::new();
    let items = |size| vec![("", Found::Folder), ("/a", file(&"a".repeat(size)))];
    let around = pack(items(0)).len();
    let items = items((2 << 20) - around);
    make(&disk.at("My folder"), &items);
    let found = FoundFolder::look(&disk.at("My folder"), "Holiday").unwrap();
    assert_eq!(found.bytes(), 2 << 20);
    send(&disk, &found, || {}).unwrap();
    assert!(fs::read(disk.at("arrived")).unwrap() == pack(items));
}

#[test]
fn what_cannot_go_is_left_out_and_counted() {
    let disk = Disk::new();
    let top = disk.at("Holiday");
    make(&top, &holiday());
    symlink(disk.at("outside"), top.join("absolute")).unwrap();
    symlink("../outside", top.join("up")).unwrap();
    symlink("circle", top.join("circle")).unwrap();
    symlink("nowhere", top.join("nowhere")).unwrap();
    let _socket = std::os::unix::net::UnixListener::bind(top.join("s")).unwrap();
    let found = FoundFolder::look(&top, "Holiday").unwrap();
    assert_eq!((found.files(), found.left_out()), (3, 5));
    send(&disk, &found, || {}).unwrap();
    assert!(fs::read(disk.at("arrived")).unwrap() == pack(holiday()));

    // The folder itself is no link either.
    symlink(&top, disk.at("link")).unwrap();
    assert_eq!(FoundFolder::look(&disk.at("link"), "Holiday"), Err(CannotPack::Unreadable));
}

#[test]
fn what_is_too_much_or_unreadable_is_not_sent() {
    let disk = Disk::new();
    let top = disk.at("Holiday");
    make(&top, &holiday());
    assert_eq!(FoundFolder::look(&disk.at("gone"), "Holiday"), Err(CannotPack::Unreadable));

    fs::set_permissions(top.join("empty"), fs::Permissions::from_mode(0o0)).unwrap();
    assert_eq!(FoundFolder::look(&top, "Holiday"), Err(CannotPack::Unreadable));
    fs::set_permissions(top.join("empty"), fs::Permissions::from_mode(0o755)).unwrap();
    let found = FoundFolder::look(&top, "Holiday").unwrap();
    fs::set_permissions(top.join("tool"), fs::Permissions::from_mode(0o100)).unwrap();
    assert_eq!(send(&disk, &found, || {}), Err(FileError::Unavailable));

    let deep = (0..64).fold(top.clone(), |path, _| path.join("a"));
    fs::create_dir_all(&deep).unwrap();
    assert_eq!(FoundFolder::look(&top, "Holiday"), Err(CannotPack::PathTooLong));
}

/// Whatever happens to the folder while it's encrypted, nothing is sent.
#[test]
fn a_change_meanwhile_is_noticed() {
    type Change = fn(&Path);
    let changes: [(&str, Change); 14] = [
        ("another length", |top| fs::write(top.join("z"), "longer than before").unwrap()),
        ("the same length", |top| fs::write(top.join("z"), "after!").unwrap()),
        ("the same length, already read", |top| fs::write(top.join("a"), "after!").unwrap()),
        ("replaced", |top| {
            fs::write(top.join("new"), "before").unwrap();
            fs::rename(top.join("new"), top.join("z")).unwrap();
        }),
        ("gone", |top| fs::remove_file(top.join("z")).unwrap()),
        ("gone, already read", |top| fs::remove_file(top.join("a")).unwrap()),
        ("come", |top| fs::write(top.join("new"), "").unwrap()),
        ("a new folder", |top| fs::create_dir(top.join("new")).unwrap()),
        ("a new link", |top| symlink("a", top.join("new")).unwrap()),
        ("renamed", |top| fs::rename(top.join("a"), top.join("b")).unwrap()),
        ("a program", |top| fs::set_permissions(top.join("a"), fs::Permissions::from_mode(0o755)).unwrap()),
        ("all gone", |top| fs::remove_dir_all(top).unwrap()),
        ("a link to a file outside", |top| {
            fs::remove_file(top.join("z")).unwrap();
            symlink("../outside/kept", top.join("z")).unwrap();
        }),
        ("a link to a folder outside", |top| {
            fs::rename(top.join("y"), top.parent().unwrap().join("moved")).unwrap();
            symlink("../elsewhere", top.join("y")).unwrap();
        }),
    ];
    for (what, change) in changes {
        let disk = Disk::new();
        let top = disk.at("Holiday");
        let large = "large".repeat(300_000);
        let items = [
            ("", Found::Folder),
            ("/a", file("before")),
            ("/m", file(&large)),
            ("/y", Found::Folder),
            ("/y/in", file("before")),
            ("/z", file("before")),
        ];
        make(&top, &items);
        make(&disk.at("elsewhere"), &[("", Found::Folder), ("/in", file("before"))]);
        let found = FoundFolder::look(&top, "Holiday").unwrap();
        let mut is_first = true;
        let result = send(&disk, &found, || {
            if std::mem::take(&mut is_first) {
                change(&top);
            }
        });
        assert_eq!(result, Err(FileError::Damaged), "{what}");
    }
}

#[test]
fn a_pipe_in_place_of_a_file_is_not_waited_for() {
    let disk = Disk::new();
    let top = disk.at("Holiday");
    make(&top, &[("", Found::Folder), ("/a", file(""))]);
    let found = FoundFolder::look(&top, "Holiday").unwrap();
    fs::remove_file(top.join("a")).unwrap();
    assert!(std::process::Command::new("mkfifo").arg(top.join("a")).status().unwrap().success());
    assert_eq!(send(&disk, &found, || {}), Err(FileError::Damaged));
}

/// A small disk of another kind.
#[cfg(target_os = "macos")]
struct Image(PathBuf);

#[cfg(target_os = "macos")]
impl Image {
    fn new(disk: &Disk, kind: &str) -> Self {
        let (image, place) = (disk.at("disk.dmg"), disk.at("volume"));
        fs::create_dir(&place).unwrap();
        let run = |arguments: &[&str]| {
            let result = std::process::Command::new("hdiutil").args(arguments).output().unwrap();
            assert!(result.status.success(), "{}", String::from_utf8_lossy(&result.stderr));
        };
        run(&["create", "-size", "20m", "-fs", kind, "-volname", "Bound test", image.to_str().unwrap()]);
        run(&["attach", "-nobrowse", "-mountpoint", place.to_str().unwrap(), image.to_str().unwrap()]);
        Self(place)
    }
    fn save(&self, disk: &Disk) -> Result<(String, SavedAs), FileError> {
        let private = self.0.join(".bound-1");
        unpack_folder(&disk.at("arrived"), "Holiday", &private, |_| true)?;
        let saved = leave_private(&private, &self.0, "Holiday");
        let _ = fs::remove_dir_all(private);
        saved
    }
    fn names(&self) -> Vec<String> {
        let names = fs::read_dir(&self.0).unwrap().map(|entry| entry.unwrap().file_name().into_string().unwrap());
        // macOS keeps things of its own there.
        names.filter(|name| name.contains("Holiday") || name.contains("bound")).collect()
    }
}

#[cfg(target_os = "macos")]
impl Drop for Image {
    fn drop(&mut self) {
        let _ = std::process::Command::new("hdiutil").args(["detach", "-force", self.0.to_str().unwrap()]).output();
    }
}

#[cfg(target_os = "macos")]
#[test]
fn a_full_disk_gets_nothing() {
    let disk = Disk::new();
    let image = Image::new(&disk, "HFS+");
    let large = "a".repeat(12 << 20);
    disk.arrives(&pack(vec![("", Found::Folder), ("/a", file(&large)), ("/b", Found::Folder), ("/b/c", file(&large))]));
    assert_eq!(image.save(&disk), Err(FileError::NoSpace));
    assert_eq!(image.names(), [""; 0]);
    disk.arrives(&pack(vec![("", Found::Folder), ("/a", file(&large))]));
    assert_eq!(image.save(&disk), Ok(("Holiday".into(), SavedAs::Folder)));
}

#[cfg(target_os = "macos")]
#[test]
fn a_disk_with_other_rules_gets_the_folder_or_the_zip() {
    for kind in ["ExFAT", "MS-DOS", "Case-sensitive HFS+"] {
        let disk = Disk::new();
        let image = Image::new(&disk, kind);
        for items in [holiday(), vec![("", Found::Folder), ("/a", file("one"))], vec![("", Found::Folder), ("/A", file("one")), ("/a", file("two"))]]
        {
            let zip = pack(items.clone());
            disk.arrives(&zip);
            let (name, what) = image.save(&disk).unwrap();
            println!("{kind}: {name}");
            match what {
                SavedAs::Zip => assert!(fs::read(image.0.join(name)).unwrap() == zip),
                SavedAs::Folder => assert_eq!(names(&image.0.join(name)), items.iter().map(|(path, _)| String::from(*path)).collect::<Vec<_>>()),
            }
        }
        assert!(!image.names().iter().any(|name| name.starts_with('.')), "{:?}", image.names());
    }
}

#[cfg(target_os = "macos")]
fn names(top: &Path) -> Vec<String> {
    let mut all = vec![String::new()];
    for entry in fs::read_dir(top).unwrap() {
        let entry = entry.unwrap();
        let name = entry.file_name().into_string().unwrap();
        if entry.file_type().unwrap().is_dir() {
            all.extend(names(&entry.path()).into_iter().map(|below| format!("/{name}{below}")));
        } else {
            all.push(format!("/{name}"));
        }
    }
    all.sort();
    all
}

//! Real folders: packed, unpacked and compared, and links judged against what the system does with them.
//! How this unpacks is only good enough for a test.
#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use std::{
    fs,
    os::unix::fs::{PermissionsExt, symlink},
    path::{Path, PathBuf},
};

use bound_domain::{Folder, FolderItem, ItemKind, RefusedFolder};
use bound_wire::{FolderPacker, PackStep, read_folder};

/// Everything in a folder, in the order that the disk gives it.
fn scan(top: &Path) -> Vec<FolderItem> {
    fn look(at: &Path, path: String, items: &mut Vec<FolderItem>) {
        let about = fs::symlink_metadata(at).unwrap();
        let kind = if about.is_dir() {
            for entry in fs::read_dir(at).unwrap() {
                let entry = entry.unwrap();
                look(&entry.path(), format!("{path}/{}", entry.file_name().to_str().unwrap()), items);
            }
            ItemKind::Folder
        } else if about.is_symlink() {
            ItemKind::Link { target: fs::read_link(at).unwrap().to_str().unwrap().into() }
        } else {
            ItemKind::File { bytes: about.len(), program: about.permissions().mode() & 0o100 != 0 }
        };
        items.push(FolderItem { path, kind });
    }
    let mut items = vec![];
    look(top, top.file_name().unwrap().to_str().unwrap().into(), &mut items);
    items
}

fn pack(folder: &Folder, beside: &Path) -> Vec<u8> {
    let mut packer = FolderPacker::new(folder).unwrap();
    let mut zip = vec![];
    while let Some(step) = packer.next().unwrap() {
        match step {
            PackStep::Bytes(bytes) => zip.extend(bytes),
            PackStep::File(index) => {
                let content = fs::read(beside.join(&folder.items()[index].path)).unwrap();
                packer.content(&content).unwrap();
                zip.extend(content);
            }
        }
    }
    zip
}

fn unpack(zip: &[u8], to: &Path) {
    let packed = read_folder(zip.len() as u64, |at, length| Ok::<_, RefusedFolder>(zip[at as usize..at as usize + length].into())).unwrap();
    let mut links = vec![];
    for (index, item) in packed.folder().items().iter().enumerate() {
        let path = to.join(&item.path);
        match &item.kind {
            ItemKind::Folder => fs::create_dir(&path).unwrap(),
            ItemKind::Link { target } => links.push((target, path)),
            ItemKind::File { program, .. } => {
                let mut file = packed.file(index).unwrap();
                let content = &zip[file.at as usize..(file.at + file.bytes) as usize];
                file.content(content).unwrap();
                assert!(file.is_whole());
                fs::write(&path, content).unwrap();
                fs::set_permissions(&path, fs::Permissions::from_mode(if *program { 0o755 } else { 0o644 })).unwrap();
            }
        }
    }
    links.iter().for_each(|(target, path)| symlink(target, path).unwrap());
}

/// A new place on the disk, which goes at the end.
struct Place(PathBuf);

impl Place {
    fn new(name: &str) -> Self {
        let path = std::env::temp_dir().join(format!("bound-folder-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir(&path).unwrap();
        Self(path.canonicalize().unwrap())
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn a_folder_is_the_same_after_the_trip() {
    let place = Place::new("trip");
    let top = place.0.join("Ünï 🎉");
    fs::create_dir_all(top.join("app/Versions/A")).unwrap();
    fs::create_dir(top.join("empty")).unwrap();
    for (name, content) in
        [(".hidden", "h"), ("nothing", ""), ("ä.txt", "ä"), ("a\u{308}2.txt", "nfd"), ("app/Versions/A/awk", "#!/bin/sh\necho works\n")]
    {
        fs::write(top.join(name), content).unwrap();
    }
    fs::write(top.join("large"), (0..3_000_000_u32).map(|n| (n % 251) as u8).collect::<Vec<_>>()).unwrap();
    // More than Bound keeps: only whether it's a program.
    fs::set_permissions(top.join("app/Versions/A/awk"), fs::Permissions::from_mode(0o4711)).unwrap();
    fs::set_permissions(top.join(".hidden"), fs::Permissions::from_mode(0o600)).unwrap();
    symlink("A", top.join("app/Versions/Current")).unwrap();
    symlink("Versions/Current/awk", top.join("app/awk")).unwrap();
    symlink("/etc", top.join("absolute")).unwrap();
    symlink("../..", top.join("app/up")).unwrap();

    let (folder, left_out) = Folder::found(scan(&top)).unwrap();
    assert_eq!(left_out, 2);
    let zip = pack(&folder, &place.0);
    let arrived = place.0.join("arrived");
    fs::create_dir(&arrived).unwrap();
    unpack(&zip, &arrived);

    let there = arrived.join("Ünï 🎉");
    assert_eq!(Folder::found(scan(&there)).unwrap(), (folder.clone(), 0));
    assert_eq!(pack(&folder, &arrived), zip, "packed again, it's the same");
    let mode = |name: &str| fs::metadata(there.join(name)).unwrap().permissions().mode() & 0o7777;
    assert_eq!((mode("app/awk"), mode(".hidden")), (0o755, 0o644));
    assert_eq!(std::process::Command::new(there.join("app/awk")).output().unwrap().stdout, b"works\n");
}

/// Random trees of links. What Bound keeps must really lead inside, and what it leaves out must not.
#[test]
fn links_lead_where_the_system_says() {
    let place = Place::new("links");
    let mut state = 5_u64;
    let mut below = |end: usize| {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        (state >> 16) as usize % end
    };
    let (mut kept, mut left) = (0, 0);
    for round in 0..800 {
        let beside = place.0.join(round.to_string());
        let top = beside.join("top");
        fs::create_dir_all(&top).unwrap();
        fs::write(beside.join("a"), "outside").unwrap();
        let mut folders = vec![String::from("top")];
        let mut links = vec![];
        for _ in 0..12 {
            let path = format!("{}/{}", folders[below(folders.len())], ["a", "b", "c", "d"][below(4)]);
            let at = beside.join(&path);
            if fs::symlink_metadata(&at).is_ok() {
                continue;
            }
            match below(5) {
                0 => {
                    fs::create_dir(&at).unwrap();
                    folders.push(path);
                }
                1 => fs::write(&at, "inside").unwrap(),
                _ => {
                    let names: Vec<_> = (0..=below(4)).map(|_| ["a", "b", "c", "d", "..", ".", "a", ""][below(8)]).collect();
                    let target = names.join("/");
                    if !target.is_empty() && !target.starts_with('/') {
                        symlink(&target, &at).unwrap();
                        links.push((path, target));
                    }
                }
            }
        }
        let folder = Folder::found(scan(&top)).unwrap().0;
        // None of them names "top", so none can leave the folder and come back, which the system wouldn't tell.
        for (path, target) in &links {
            let at = beside.join(path);
            // On a Mac, only the first of these refuses to go through a file.
            let real = fs::metadata(&at).is_ok() && at.canonicalize().is_ok_and(|end| end.starts_with(&top));
            let keeps = folder.items().iter().any(|item| item.path == *path);
            assert_eq!(keeps, real, "round {round}: {path} -> {target} in {links:?}");
            if keeps { kept += 1 } else { left += 1 }
        }
        fs::remove_dir_all(&beside).unwrap();
    }
    assert!(kept > 300 && left > 300, "{kept} {left}");
}

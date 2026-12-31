//! Folders as a ZIP. `forged` writes the same form a second time, for ZIPs that Bound wouldn't write.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use bound_domain::{Folder, FolderItem, ItemKind, RefusedFolder};
use bound_wire::{FolderChanged, FolderPacker, PackStep, PackedFolder, read_folder};

const FILE: u32 = 0o100_644 << 16;
const PROGRAM: u32 = 0o100_755 << 16;
const LINK: u32 = 0o120_777 << 16;
const FOLDER: u32 = 0o040_755 << 16 | 16;

type Item<'a> = (&'a str, u32, &'a [u8]);

fn item(&(path, permissions, content): &Item) -> FolderItem {
    let kind = match permissions {
        FOLDER => ItemKind::Folder,
        LINK => ItemKind::Link { target: String::from_utf8(content.into()).unwrap() },
        _ => ItemKind::File { bytes: content.len() as u64, program: permissions == PROGRAM },
    };
    FolderItem { path: path.into(), kind }
}

/// Everything that a folder can have, in order.
const SAMPLE: [Item; 14] = [
    ("Höliday", FOLDER, b""),
    ("Höliday/.hidden", FILE, b"h"),
    ("Höliday/a b.txt", FILE, b"hello"),
    ("Höliday/app", FOLDER, b""),
    ("Höliday/app/Versions", FOLDER, b""),
    ("Höliday/app/Versions/A", FOLDER, b""),
    ("Höliday/app/Versions/A/awk", PROGRAM, b"#!/bin/sh\necho works\n"),
    ("Höliday/app/Versions/Current", LINK, b"A"),
    ("Höliday/app/awk", LINK, b"Versions/Current/awk"),
    ("Höliday/empty", FOLDER, b""),
    ("Höliday/leer.txt", FILE, b""),
    ("Höliday/nfd-u\u{308}", FILE, b"nfd"),
    ("Höliday/zip.bin", FILE, b"PK\x07\x08PK\x03\x04PK\x01\x02PK\x05\x06"),
    ("Höliday/über 🎉.txt", FILE, "ü".as_bytes()),
];

/// A ZIP whose files can have many zeros in them, without keeping those.
#[derive(Default)]
struct Zip {
    pieces: Vec<(u64, Piece)>,
    length: u64,
}

enum Piece {
    Bytes(Vec<u8>),
    Zeros(u64),
}

impl Zip {
    fn add(&mut self, piece: Piece) {
        let at = self.length;
        self.length += match &piece {
            Piece::Bytes(bytes) => bytes.len() as u64,
            Piece::Zeros(count) => *count,
        };
        self.pieces.push((at, piece));
    }

    fn read(&self, at: u64, length: usize) -> Vec<u8> {
        let mut found = Vec::new();
        let first = self.pieces.partition_point(|(start, _)| *start <= at).saturating_sub(1);
        for (start, piece) in &self.pieces[first..] {
            let left = length - found.len();
            let from = usize::try_from(at + found.len() as u64 - start).unwrap();
            match piece {
                Piece::Bytes(bytes) => found.extend(bytes.iter().skip(from).take(left)),
                Piece::Zeros(count) => found.resize(found.len() + left.min(*count as usize - from), 0),
            }
            if found.len() == length {
                break;
            }
        }
        found
    }
}

/// Packs a folder with these contents.
fn pack(folder: &Folder, content: impl Fn(&str) -> Vec<u8>) -> Vec<u8> {
    let mut packer = FolderPacker::new(folder).unwrap();
    let (mut zip, bytes) = (vec![], packer.bytes());
    while let Some(step) = packer.next().unwrap() {
        match step {
            PackStep::Bytes(bytes) => zip.extend(bytes),
            PackStep::File(index) => {
                let content = content(&folder.items()[index].path);
                content.chunks(7).for_each(|piece| packer.content(piece).unwrap());
                zip.extend(content);
            }
        }
    }
    assert_eq!(zip.len() as u64, bytes, "the length is known before");
    zip
}

fn pack_items(items: &[Item]) -> Vec<u8> {
    let (folder, left_out) = Folder::found(items.iter().map(item).collect()).unwrap();
    assert_eq!(left_out, 0);
    pack(&folder, |path| items.iter().find(|item| item.0 == path).unwrap().2.into())
}

/// Reads all of it, also what's in the files.
fn read(zip: &[u8]) -> Result<(PackedFolder, Vec<Vec<u8>>), RefusedFolder> {
    let packed = read_folder(zip.len() as u64, |at, length| {
        assert!(length <= 256 * 1024);
        let at = usize::try_from(at).unwrap();
        Ok::<_, RefusedFolder>(zip[at..at + length].into())
    })?;
    let mut contents = vec![];
    for index in 0..packed.folder().items().len() {
        let Some(mut file) = packed.file(index) else {
            contents.push(vec![]);
            continue;
        };
        let content = &zip[file.at as usize..(file.at + file.bytes) as usize];
        content.chunks(5).try_for_each(|piece| file.content(piece))?;
        if !file.is_whole() {
            return Err(RefusedFolder::NotOurs);
        }
        contents.push(content.into());
    }
    Ok((packed, contents))
}

fn crc(bytes: &[u8]) -> u32 {
    !bytes.iter().fold(!0, |crc, byte| (0..8).fold(crc ^ u32::from(*byte), |crc, _| crc >> 1 ^ if crc & 1 == 1 { 0xedb8_8320 } else { 0 }))
}

fn le16(numbers: &[u16]) -> Vec<u8> {
    numbers.iter().flat_map(|n| n.to_le_bytes()).collect()
}
fn le32(numbers: &[u32]) -> Vec<u8> {
    numbers.iter().flat_map(|n| n.to_le_bytes()).collect()
}

/// Writes a small folder in Bound's form, whatever is in it. Folders' names end with a slash here.
fn forged(items: &[(&[u8], u32, &[u8])]) -> Vec<u8> {
    let (mut zip, mut directory) = (vec![], vec![]);
    for (name, permissions, content) in items {
        let (at, size, crc, names) = (zip.len() as u32, content.len() as u32, crc(content), name.len() as u16);
        let after = permissions >> 28 == 0o10;
        let flags = if after { 0x808 } else { 0x800 };
        let front = [le16(&[20, flags, 0, 0, 0x21]), le32(&[if after { 0 } else { crc }, size, size]), le16(&[names, 0])].concat();
        zip.extend([b"PK\x03\x04", front.as_slice(), name, content].concat());
        if after {
            zip.extend([b"PK\x07\x08".to_vec(), le32(&[crc, size, size])].concat());
        }
        let listed = [le16(&[0x32d, 20, flags, 0, 0, 0x21]), le32(&[crc, size, size]), le16(&[names, 0, 0, 0, 0]), le32(&[*permissions, at])];
        directory.extend([b"PK\x01\x02", listed.concat().as_slice(), name].concat());
    }
    let (at, count) = (zip.len() as u32, items.len() as u16);
    zip.extend(&directory);
    zip.extend([b"PK\x05\x06".to_vec(), le16(&[0, 0, count, count]), le32(&[directory.len() as u32, at]), vec![0, 0]].concat());
    zip
}

fn forged_items(items: &[Item]) -> Vec<u8> {
    let names: Vec<_> = items.iter().map(|(path, kind, _)| format!("{path}{}", if *kind == FOLDER { "/" } else { "" })).collect();
    forged(&items.iter().zip(&names).map(|((_, kind, content), name)| (name.as_bytes(), *kind, *content)).collect::<Vec<_>>())
}

/// Repeatable, and different enough.
struct Random(u64);

impl Random {
    fn below(&mut self, end: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 16) as usize % end
    }
}

#[test]
fn a_folder_comes_out_as_it_went_in() {
    let zip = pack_items(&SAMPLE);
    let mut other_way = SAMPLE;
    other_way.reverse();
    assert_eq!(pack_items(&other_way), zip, "the same folder is always the same ZIP");
    assert_eq!(forged_items(&SAMPLE), zip, "written from the description alone");
    let (packed, contents) = read(&zip).unwrap();
    assert_eq!(packed.folder().items(), SAMPLE.iter().map(item).collect::<Vec<_>>());
    for ((path, kind, content), found) in SAMPLE.iter().zip(&contents) {
        assert_eq!(if *kind == LINK { b"" } else { *content }, found, "{path}");
    }
    assert!(read(&pack_items(&SAMPLE[..1])).is_ok(), "an empty folder");
}

#[test]
fn a_file_that_changes_its_length_is_noticed() {
    let folder = Folder::found(SAMPLE[..3].iter().map(item).collect()).unwrap().0;
    for (length, too_long) in [(0, false), (4, false), (6, true)] {
        let mut packer = FolderPacker::new(&folder).unwrap();
        while packer.next().unwrap() != Some(PackStep::File(2)) {
            let _ = packer.content(b"h");
        }
        assert_eq!(packer.content(&vec![0; length]).is_err(), too_long);
        if !too_long {
            assert_eq!(packer.next(), Err(FolderChanged));
        }
    }
}

#[test]
fn any_change_is_refused() {
    let zip = pack_items(&SAMPLE);
    for at in 0..zip.len() {
        for change in [1, 0x80, 0xff] {
            let mut changed = zip.clone();
            changed[at] ^= change;
            assert!(read(&changed).is_err(), "byte {at}");
        }
        assert!(read(&zip[..at]).is_err(), "only {at} bytes");
        assert!(read(&zip[at + 1..]).is_err(), "without the first {}", at + 1);
        assert!(read(&[&zip[..at], b"\0", &zip[at..]].concat()).is_err(), "one more at {at}");
    }
    assert!(read(&[zip.as_slice(), b"\0"].concat()).is_err());
    assert!(read(&[zip.as_slice(), &zip].concat()).is_err());
    assert!(read(&[]).is_err());
}

/// The bad folders among the shared test vectors.
fn bad() -> Vec<(&'static str, Vec<u8>, RefusedFolder)> {
    use RefusedFolder::*;
    let good: &[Item] = &[("a", FOLDER, b""), ("a/b", FILE, b"hello"), ("a/c", LINK, b"b")];
    let zip = forged_items(good);
    let directory = zip.windows(4).position(|four| four == b"PK\x01\x02").unwrap();
    let end = zip.len() - 22;
    let with = |at: usize, bytes: &[u8]| [&zip[..at], bytes, &zip[at + bytes.len()..]].concat();
    let one = |item: Item| {
        let mut items = vec![("a", FOLDER, b"".as_slice()), ("a/b", FILE, b"hello"), item];
        items.sort_by(|a, b| a.0.split('/').cmp(b.0.split('/')));
        forged_items(&items)
    };
    let raw = |name: &[u8], kind, content: &[u8]| forged(&[(b"a/", FOLDER, b""), (name, kind, content)]);
    let deep: Vec<_> = (1..=65).map(|n| vec!["d"; n].join("/")).collect();
    vec![
        ("a comment", [&zip[..zip.len() - 2], b"\x02\0hi"].concat(), NotOurs),
        ("something after the end", [zip.as_slice(), b"\0"].concat(), NotOurs),
        ("something before the start", [b"\0", zip.as_slice()].concat(), NotOurs),
        ("something before the directory", [&zip[..directory], b"\0", &zip[directory..]].concat(), NotOurs),
        ("cut off", zip[..zip.len() - 1].into(), NotOurs),
        ("another name in front of the file", with(32 + 30 + 2, b"x"), NotOurs),
        ("another name in the directory", with(directory + 48 + 46 + 2, b"x"), NotOurs),
        ("another checksum after the file", with(32 + 33 + 5 + 4, b"x"), NotOurs),
        ("a date", with(12, b"\x22"), NotOurs),
        ("compressed", with(32 + 8, b"\x08"), NotOurs),
        ("one item less in the end", with(end + 8, &[2, 0, 2, 0]), NotOurs),
        ("other bytes in a file", with(32 + 33, b"H"), NotOurs),
        ("setuid", one(("a/x", 0o104_755 << 16, b"x")), NotOurs),
        ("writable by all", one(("a/x", 0o100_666 << 16, b"x")), NotOurs),
        ("a pipe", one(("a/x", 0o010_644 << 16, b"")), NotOurs),
        ("a folder with content", raw(b"a/b/", FOLDER, b"x"), NotOurs),
        ("a folder without a slash", raw(b"a/b", FOLDER, b""), NotOurs),
        ("a name that isn't UTF-8", raw(b"a/\xff", FILE, b""), NotOurs),
        ("a file with a slash", raw(b"a/b/", FILE, b""), BadName),
        ("an empty name", raw(b"a//b", FILE, b""), NotInFolder),
        ("the name .", raw(b"a/.", FILE, b""), BadName),
        ("the name ..", raw(b"a/..", FILE, b""), BadName),
        ("a way up", raw(b"a/../b", FILE, b""), NotInFolder),
        ("an absolute path", forged(&[(b"/a/", FOLDER, b"")]), NotInFolder),
        ("a zero byte", raw(b"a/b\0", FILE, b""), BadName),
        ("a name of 256 bytes", raw(&[b"a/".as_slice(), &[b'n'; 256]].concat(), FILE, b""), TooLong),
        ("65 levels", forged_items(&deep.iter().map(|path| (path.as_str(), FOLDER, b"".as_slice())).collect::<Vec<_>>()), TooDeep),
        ("the same name twice", one(("a/b", FILE, b"other")), NotInOrder),
        ("not in order", forged_items(&[("a", FOLDER, b""), ("a/c", FILE, b""), ("a/b", FILE, b"")]), NotInOrder),
        ("no top folder", forged_items(&[("a", FILE, b"")]), NotInFolder),
        ("two top folders", forged_items(&[("a", FOLDER, b""), ("b", FOLDER, b"")]), NotInFolder),
        ("nothing", forged(&[]), NotInFolder),
        ("a folder that isn't listed", raw(b"a/b/c", FILE, b""), NotInFolder),
        ("a file in a link", forged_items(&[("a", FOLDER, b""), ("a/b", FOLDER, b""), ("a/l", LINK, b"b"), ("a/l/x", FILE, b"")]), NotInFolder),
        ("a link up and out", one(("a/l", LINK, b"../x")), LeadsOut),
        ("a link out and back", one(("a/l", LINK, b"../a/b")), LeadsOut),
        ("an absolute link", one(("a/l", LINK, b"/etc")), LeadsOut),
        ("a link to nothing", one(("a/l", LINK, b"x")), LeadsOut),
        ("an empty link", one(("a/l", LINK, b"")), LeadsOut),
        ("a link to itself", one(("a/l", LINK, b"l")), LeadsOut),
        ("two links in a circle", forged_items(&[("a", FOLDER, b""), ("a/k", LINK, b"l"), ("a/l", LINK, b"k")]), LeadsOut),
        (
            "links that lead out together",
            forged_items(&[("a", FOLDER, b""), ("a/b", FOLDER, b""), ("a/k", LINK, b"b"), ("a/l", LINK, b"k/../../x")]),
            LeadsOut,
        ),
        ("a link that isn't UTF-8", one(("a/l", LINK, b"\xff")), NotOurs),
        ("a link of 801 bytes", one(("a/l", LINK, &[b"./".repeat(400), b"b".to_vec()].concat())), LeadsOut),
    ]
}

#[test]
fn whatever_bound_would_not_write_is_refused() {
    for (name, zip, why) in bad() {
        assert_eq!(read(&zip).err(), Some(why), "{name}");
    }
    // As other programs write them.
    let old: Vec<_> = [b"PK\x05\x06".as_slice(), &[0; 18]].concat();
    assert!(read(&old).is_err());
}

#[test]
fn numbers_that_make_no_sense_are_refused_without_reading_much() {
    let zip64 = |count: u64, bytes: u64, at: u64| {
        let mut end = b"PK\x06\x06".to_vec();
        end.extend(44_u64.to_le_bytes());
        end.extend([le16(&[0x32d, 45]), le32(&[0, 0])].concat());
        [count, count, bytes, at].iter().for_each(|n| end.extend(n.to_le_bytes()));
        end.extend([b"PK\x06\x07".to_vec(), le32(&[0]), at.wrapping_add(bytes).to_le_bytes().into(), le32(&[1])].concat());
        let (short, old) = (count.min(0xffff) as u16, |n: u64| n.min(u64::from(u32::MAX)) as u32);
        end.extend([b"PK\x05\x06".to_vec(), le16(&[0, 0, short, short]), le32(&[old(bytes), old(at)]), vec![0, 0]].concat());
        end
    };
    for (count, bytes, at) in [
        (100_001, 1 << 33, 1 << 33),
        (100_000, u64::MAX, 1),
        (100_000, 1 << 33, 1 << 33),
        (u64::MAX, u64::MAX, u64::MAX),
        (70_000, 5_000_000, 0),
        (1, 1 << 40, 1 << 40),
    ] {
        let mut zip = Zip::default();
        // As long as it says, if that's possible.
        zip.add(Piece::Zeros(bytes.checked_add(at).filter(|sum| *sum < 1 << 50).unwrap_or(1000)));
        zip.add(Piece::Bytes(zip64(count, bytes, at)));
        let mut asked = 0;
        let result = read_folder(zip.length, |at, length| {
            asked += length;
            Ok::<_, RefusedFolder>(zip.read(at, length))
        });
        assert!(result.is_err() && asked < 1 << 20, "{count} {bytes} {at}: {asked}");
    }
}

#[test]
fn an_error_while_reading_is_passed_on() {
    #[derive(Debug, PartialEq)]
    enum Error {
        Disk,
        Refused(RefusedFolder),
    }
    impl From<RefusedFolder> for Error {
        fn from(why: RefusedFolder) -> Self {
            Self::Refused(why)
        }
    }
    assert_eq!(read_folder(100, |_, _| Err(Error::Disk)), Err(Error::Disk));
    assert_eq!(read_folder(100, |_, _| Ok(vec![])), Err(Error::Refused(RefusedFolder::NotOurs)));
}

/// Random items in the right form. Whatever is accepted must be exactly what Bound writes for it.
#[test]
fn random_folders_are_refused_or_exact() {
    let mut random = Random(7);
    let names = ["a", "b", "c", ".", "..", "", "é"];
    let (mut accepted, mut refused) = (0, 0);
    for _ in 0..30_000 {
        let mut items = vec![("a/".to_string(), FOLDER, vec![])];
        let mut folders = vec!["a".to_string()];
        for _ in 0..random.below(6) {
            // Mostly good names, so that not all of them are refused at once.
            let name = names[if random.below(20) == 0 { random.below(7) } else { random.below(3) }];
            let path = format!("{}/{name}", folders[random.below(folders.len())]);
            let content = (0..random.below(4)).map(|_| names[random.below(5)]).collect::<Vec<_>>().join("/").into_bytes();
            match random.below(4) {
                0 => {
                    folders.push(path.clone());
                    items.push((format!("{path}/"), FOLDER, vec![]));
                }
                1 => items.push((path, LINK, content)),
                2 => items.push((path, PROGRAM, content)),
                _ => items.push((path, FILE, content)),
            }
        }
        items.sort_by(|a, b| a.0.trim_end_matches('/').split('/').cmp(b.0.trim_end_matches('/').split('/')));
        let zip = forged(&items.iter().map(|(name, kind, content)| (name.as_bytes(), *kind, content.as_slice())).collect::<Vec<_>>());
        let Ok((packed, contents)) = read(&zip) else {
            refused += 1;
            continue;
        };
        accepted += 1;
        let folder = packed.folder();
        assert_eq!(pack(folder, |path| contents[folder.items().iter().position(|item| item.path == path).unwrap()].clone()), zip);
    }
    assert!(accepted > 3000 && refused > 3000, "{accepted} {refused}");
}

/// Several changes at once, pieces moved around, and nonsense.
#[test]
fn damaged_folders_are_refused() {
    let zip = pack_items(&SAMPLE);
    let mut random = Random(11);
    for round in 0..60_000 {
        let mut damaged = zip.clone();
        for _ in 0..=random.below(4) {
            let (at, length) = (random.below(damaged.len()), random.below(40));
            let to = random.below(damaged.len());
            let piece: Vec<_> = damaged[at..(at + length).min(damaged.len())].into();
            match random.below(5) {
                0 => damaged[at] = random.below(256) as u8,
                1 => damaged[at] = 0xff,
                2 => damaged.truncate(at.max(1)),
                3 => drop(damaged.splice(to..to, piece)),
                _ => piece.iter().zip(to..damaged.len()).for_each(|(byte, to)| damaged[to] = *byte),
            }
        }
        assert!(damaged == zip || read(&damaged).is_err(), "round {round}");
        let noise: Vec<_> = (0..random.below(300)).map(|_| random.below(256) as u8).collect();
        assert!(read(&noise).is_err());
        // Nonsense with a good end comes further.
        assert!(read(&[noise.as_slice(), &zip[random.below(zip.len() - 1) + 1..]].concat()).is_err());
    }
}

#[test]
fn as_many_items_as_allowed_fit() {
    for count in [0xfffe, 0xffff, 0x10000, 100_000_usize] {
        let paths = (1..count).map(|n| FolderItem { path: format!("m/{n}"), kind: ItemKind::File { bytes: 1, program: n % 2 == 0 } });
        let top = FolderItem { path: "m".into(), kind: ItemKind::Folder };
        let folder = Folder::found([top].into_iter().chain(paths).collect()).unwrap().0;
        let zip = pack(&folder, |path| path.as_bytes()[path.len() - 1..].into());
        let (packed, contents) = read(&zip).unwrap();
        assert_eq!(packed.folder(), &folder);
        assert!(contents.iter().zip(folder.items()).skip(1).all(|(content, item)| item.path.as_bytes().ends_with(content)));
        assert_eq!(zip[zip.len() - 42..].starts_with(b"PK\x06\x07"), count >= 0xffff);
    }
}

/// A folder with a file of so many zeros, a program and a link.
fn with_zeros(zeros: u64) -> Folder {
    let large = FolderItem { path: "B/a".into(), kind: ItemKind::File { bytes: zeros, program: false } };
    let items: [Item; 3] = [("B", FOLDER, b""), ("B/run", PROGRAM, b"ok"), ("B/z", LINK, b"run")];
    Folder::found(items.iter().map(item).chain([large]).collect()).unwrap().0
}

/// More than ZIP could once have. Packed only once, as the checksum takes seconds.
fn large() -> &'static Zip {
    static LARGE: std::sync::OnceLock<Zip> = std::sync::OnceLock::new();
    LARGE.get_or_init(|| {
        let folder = with_zeros(1 << 32);
        let mut packer = FolderPacker::new(&folder).unwrap();
        let mut zip = Zip::default();
        while let Some(step) = packer.next().unwrap() {
            match step {
                PackStep::Bytes(bytes) => zip.add(Piece::Bytes(bytes)),
                PackStep::File(1) => {
                    feed_zeros(1 << 32, |piece| packer.content(piece).unwrap());
                    zip.add(Piece::Zeros(1 << 32));
                }
                PackStep::File(_) => {
                    packer.content(b"ok").unwrap();
                    zip.add(Piece::Bytes(b"ok".into()));
                }
            }
        }
        assert_eq!(zip.length, packer.bytes());
        zip
    })
}

fn feed_zeros(mut count: u64, mut take: impl FnMut(&[u8])) {
    let piece = vec![0; 1 << 20];
    while count > 0 {
        let now = count.min(1 << 20);
        take(&piece[..now as usize]);
        count -= now;
    }
}

/// The zeros are never kept.
#[test]
fn files_over_4_gb_fit() {
    let zip = large();
    let packed = read_folder(zip.length, |at, length| Ok::<_, RefusedFolder>(zip.read(at, length))).unwrap();
    assert_eq!(packed.folder(), &with_zeros(1 << 32));
    let mut file = packed.file(1).unwrap();
    feed_zeros(file.bytes, |piece| file.content(piece).unwrap());
    assert!(file.is_whole());
    let mut program = packed.file(2).unwrap();
    assert_eq!(zip.read(program.at, 2), b"ok");
    program.content(b"ok").unwrap();
    assert!(program.is_whole());
}

/// The largest numbers of the old fields already mean that Zip64 has the real ones.
#[test]
fn zip64_starts_where_the_old_fields_are_full() {
    // How much there is besides the zeros.
    let rest = |zeros: u64| FolderPacker::new(&with_zeros(zeros)).unwrap().bytes() - zeros;
    let none = rest(0);
    // Without the zeros, there are 134 bytes before the link, and 170 before the directory.
    assert_eq!(rest(0xffff_fffe - 170), none);
    assert_eq!(rest(0xffff_ffff - 170), none + 76, "the end");
    assert_eq!(rest(0xffff_fffe - 134), none + 76);
    assert_eq!(rest(0xffff_ffff - 134), none + 76 + 12, "where the link is");
    let front = |zeros| {
        let folder = with_zeros(zeros);
        let mut packer = FolderPacker::new(&folder).unwrap();
        packer.next().unwrap();
        packer.next().unwrap()
    };
    let (Some(PackStep::Bytes(before)), Some(PackStep::Bytes(after))) = (front(0xffff_fffe), front(0xffff_ffff)) else { panic!() };
    assert_eq!((before.len(), after.len()), (33, 53));
    assert_eq!(after[33..], [&[1, 0, 16, 0], [0xff, 0xff, 0xff, 0xff, 0, 0, 0, 0].repeat(2).as_slice()].concat());
}

#[test]
fn more_than_can_be_counted_is_refused() {
    let file = |path: &str, bytes| FolderItem { path: path.into(), kind: ItemKind::File { bytes, program: false } };
    for (a, b) in [(u64::MAX, 0), (u64::MAX - 200, 0), (1 << 63, 1 << 63)] {
        let folder = Folder::received(vec![item(&("a", FOLDER, b"")), file("a/a", a), file("a/b", b)]).unwrap();
        assert_eq!(FolderPacker::new(&folder).err(), Some(RefusedFolder::TooLarge));
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn describe((path, kind, content): &Item) -> String {
    let what = match *kind {
        FOLDER => "\"kind\": \"folder\"".into(),
        LINK => format!("\"kind\": \"link\", \"target\": \"{}\"", str::from_utf8(content).unwrap()),
        kind => format!("\"kind\": \"{}\", \"content\": \"{}\"", if kind == PROGRAM { "program" } else { "file" }, hex(content)),
    };
    format!("       {{\"path\": \"{path}\", {what}}}")
}

/// The file other implementations test against. If the format changes on purpose, run the tests with
/// BOUND_WRITE_VECTORS=1 to write it again.
#[test]
fn shared_vectors_match() {
    let list = |items: &[Item]| items.iter().map(describe).collect::<Vec<_>>().join(",\n");
    let mut cases = vec![];
    for (name, items) in [("an empty folder", &SAMPLE[..1]), ("everything a folder can have", &SAMPLE)] {
        let zip = pack_items(items);
        assert!(read(&zip).is_ok());
        cases.push(format!("    {{\"name\": \"{name}\", \"valid\": true, \"items\": [\n{}],\n     \"zip\": \"{}\"}}", list(items), hex(&zip)));
    }
    let mut parts: Vec<String> = vec![];
    let mut bytes = vec![];
    for (_, piece) in &large().pieces {
        match piece {
            Piece::Bytes(more) => bytes.extend_from_slice(more),
            Piece::Zeros(count) => parts.extend([format!("\"{}\"", hex(&std::mem::take(&mut bytes))), count.to_string()]),
        }
    }
    parts.push(format!("\"{}\"", hex(&bytes)));
    cases.push(format!(
        "    {{\"name\": \"a file that needs Zip64\", \"valid\": true, \"items\": [\n{},\n       {{\"path\": \"B/a\", \"kind\": \"file\", \"zeros\": 4294967296}},\n{}],\n     \"zip_pieces\": [{}]}}",
        list(&[("B", FOLDER, b"")]),
        list(&[("B/run", PROGRAM, b"ok"), ("B/z", LINK, b"run")]),
        parts.join(", ")
    ));

    let found: &[Item] = &[
        ("a/z", LINK, b"in/x"),
        ("a", FOLDER, b""),
        ("a/in.txt", FILE, b""),
        ("a/in", FOLDER, b""),
        ("a/in/x", FILE, b""),
        ("a/in/up", LINK, b"../in.txt"),
        ("a/in/through", LINK, b"../here/in/./x"),
        ("a/here", LINK, b"."),
        ("a/out", LINK, b"../a/in"),
        ("a/out2", LINK, b"in/../out/x"),
        ("a/absolute", LINK, b"/usr"),
        ("a/nothing", LINK, b"In"),
        ("a/file-as-folder", LINK, b"in.txt/"),
        ("a/k", LINK, b"l"),
        ("a/l", LINK, b"in/../k"),
    ];
    let good = Folder::found(found.iter().map(item).collect()).unwrap().0;
    let paths: Vec<_> = good.items().iter().map(|item| format!("\"{}\"", item.path)).collect();
    cases.push(format!("    {{\"name\": \"links to leave out\", \"found\": [\n{}],\n     \"packed\": [{}]}}", list(found), paths.join(", ")));

    for (name, zip, _) in bad() {
        let why = read(&zip).map_or_else(|why| format!("{why:?}"), |_| "accepted".into());
        cases.push(format!("    {{\"name\": \"{name}\", \"valid\": false, \"reason\": \"{why}\",\n     \"zip\": \"{}\"}}", hex(&zip)));
    }
    let json = format!("{{\n  \"format\": \"folder\",\n  \"version\": 1,\n  \"cases\": [\n{}\n  ]\n}}\n", cases.join(",\n"));
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../test-vectors/folder.json");
    if std::env::var_os("BOUND_WRITE_VECTORS").is_some() {
        std::fs::write(path, &json).unwrap();
    }
    assert_eq!(std::fs::read_to_string(path).unwrap(), json);
}

//! A folder as one ZIP, without compression. The same folder always gives the same bytes, and nothing
//! else is read.
//!
//! The checksum of a file comes after it, so that packing reads each file only once. A reader works out
//! what Bound would have written for what it finds, and compares.
use alloc::{string::String, vec::Vec};

use bound_domain::{Folder, FolderItem, ItemKind, MAX_FOLDER_ITEMS, MAX_ITEM_PATH_BYTES, RefusedFolder};

use crate::crc::Crc32;

/// The media type of a packed folder. It only means something from an owner's own device.
pub const FOLDER_MEDIA_TYPE: &str = "application/vnd.bound.folder+zip";

/// Lengths and places from here on are in the Zip64 fields, and this is in the old ones.
const IN_ZIP64: u32 = u32::MAX;
const MANY: u16 = u16::MAX;
const PLAIN_VERSION: u16 = 20;
const ZIP64_VERSION: u16 = 45;
/// Unix, whose permissions say what's a program and what's a link.
const MADE_BY: u16 = 3 << 8 | ZIP64_VERSION;
/// Names are UTF-8.
const UTF8: u16 = 1 << 11;
const CHECKSUM_AFTER: u16 = 1 << 3;
/// 1 January 1980, as ZIP can't leave a date out.
const NO_DATE: u16 = 1 << 5 | 1;

const FILE: u32 = 0o100_644 << 16;
const PROGRAM: u32 = 0o100_755 << 16;
const LINK: u32 = 0o120_777 << 16;
/// With the mark that Windows uses.
const FOLDER: u32 = 0o040_755 << 16 | 1 << 4;

/// An entry in the directory without a name, and the Zip64 fields it can have.
const ENTRY_BYTES: usize = 46;
const MAX_ENTRY_BYTES: usize = ENTRY_BYTES + MAX_ITEM_PATH_BYTES + 1 + 28;
const END_BYTES: usize = 22;
const ZIP64_END_BYTES: usize = 56 + 20;
/// How much of the directory is read at a time.
const PIECE: u64 = 256 * 1024;

fn short(length: usize) -> u16 {
    u16::try_from(length).unwrap_or(MANY)
}

/// A length or place for an old field.
fn old(value: u64) -> u32 {
    u32::try_from(value).unwrap_or(IN_ZIP64)
}

fn is_large(value: u64) -> bool {
    old(value) == IN_ZIP64
}

/// The Zip64 fields, if there are any.
fn extra(fields: &[u64]) -> Vec<u8> {
    if fields.is_empty() {
        return Vec::new();
    }
    let mut bytes = [1_u16, short(fields.len() * 8)].map(u16::to_le_bytes).concat();
    fields.iter().for_each(|field| bytes.extend(field.to_le_bytes()));
    bytes
}

/// Puts numbers of different sizes one after the other.
macro_rules! numbers {
    ($($number:expr),* $(,)?) => {{
        let mut bytes = Vec::new();
        $(bytes.extend($number.to_le_bytes());)*
        bytes
    }};
}

/// How an item is written.
struct Entry<'a> {
    item: &'a FolderItem,
    is_folder: bool,
    size: u64,
    permissions: u32,
    checksum_after: bool,
}

impl<'a> Entry<'a> {
    fn new(item: &'a FolderItem) -> Self {
        let (size, permissions) = match &item.kind {
            ItemKind::Folder => (0, FOLDER),
            ItemKind::File { bytes, program } => (*bytes, if *program { PROGRAM } else { FILE }),
            ItemKind::Link { target } => (target.len() as u64, LINK),
        };
        let checksum_after = matches!(item.kind, ItemKind::File { .. });
        Self { item, is_folder: item.kind == ItemKind::Folder, size, permissions, checksum_after }
    }

    fn name(&self) -> Vec<u8> {
        [self.item.path.as_bytes(), if self.is_folder { b"/" } else { b"" }].concat()
    }

    fn flags(&self) -> u16 {
        if self.checksum_after { UTF8 | CHECKSUM_AFTER } else { UTF8 }
    }

    /// What's before the content. For a link, that's the path in it.
    fn front(&self) -> Vec<u8> {
        let name = self.name();
        let crc = if let ItemKind::Link { target } = &self.item.kind { Crc32::of(target.as_bytes()) } else { 0 };
        let zip64 = if is_large(self.size) { extra(&[self.size; 2]) } else { Vec::new() };
        let version = if zip64.is_empty() { PLAIN_VERSION } else { ZIP64_VERSION };
        let size = old(self.size);
        let fixed = numbers![0x0403_4b50_u32, version, self.flags(), 0_u16, 0_u16, NO_DATE, crc, size, size, short(name.len()), short(zip64.len())];
        [fixed, name, zip64].concat()
    }

    /// What's after the content.
    fn back(&self, crc: u32) -> Vec<u8> {
        const MARK: u32 = 0x0807_4b50;
        match (self.checksum_after, is_large(self.size)) {
            (false, _) => Vec::new(),
            (true, false) => numbers![MARK, crc, old(self.size), old(self.size)],
            (true, true) => numbers![MARK, crc, self.size, self.size],
        }
    }

    /// Everything about the item, as the directory at the end says it.
    fn listed(&self, crc: u32, at: u64) -> Vec<u8> {
        let name = self.name();
        let mut large = Vec::new();
        if is_large(self.size) {
            large.extend([self.size; 2]);
        }
        if is_large(at) {
            large.push(at);
        }
        let zip64 = extra(&large);
        let version = if zip64.is_empty() { PLAIN_VERSION } else { ZIP64_VERSION };
        let size = old(self.size);
        let mut bytes = numbers![0x0201_4b50_u32, MADE_BY, version, self.flags(), 0_u16, 0_u16, NO_DATE, crc, size, size];
        // No comment, and all of it is on one disk.
        bytes.extend(numbers![short(name.len()), short(zip64.len()), 0_u16, 0_u16, 0_u16, self.permissions, old(at)]);
        [bytes, name, zip64].concat()
    }

    /// How much it takes, without what's in the directory.
    fn bytes(&self) -> Option<u64> {
        self.size.checked_add((self.front().len() + self.back(0).len()) as u64)
    }
}

/// What comes last in the ZIP.
fn end(count: usize, directory_at: u64, directory_bytes: u64) -> Vec<u8> {
    let mut bytes = Vec::new();
    if short(count) == MANY || is_large(directory_at) || is_large(directory_bytes) {
        let count = count as u64;
        bytes = numbers![0x0606_4b50_u32, 44_u64, MADE_BY, ZIP64_VERSION, 0_u32, 0_u32, count, count, directory_bytes, directory_at];
        bytes.extend(numbers![0x0706_4b50_u32, 0_u32, directory_at + directory_bytes, 1_u32]);
    }
    let count = short(count);
    bytes.extend(numbers![0x0605_4b50_u32, 0_u16, 0_u16, count, count, old(directory_bytes), old(directory_at), 0_u16]);
    bytes
}

/// A file in the folder isn't as long as it was when the folder was looked at.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FolderChanged;

/// What to add to the ZIP next.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PackStep {
    /// These bytes.
    Bytes(Vec<u8>),
    /// All of the file with this number in [`Folder::items`]. Hand it to [`FolderPacker::content`] too.
    File(usize),
}

#[derive(Clone, Copy)]
enum Next {
    Front(usize),
    Content(usize),
    Back(usize),
    Listed(usize),
    End,
    Nothing,
}

/// Writes a folder as a ZIP, step by step.
pub struct FolderPacker<'a> {
    folder: &'a Folder,
    next: Next,
    left: u64,
    crc: Crc32,
    crcs: Vec<u32>,
    /// Where the item is that the directory names next. At the end, where the directory is.
    at: u64,
    directory_bytes: u64,
    bytes: u64,
}

impl<'a> FolderPacker<'a> {
    /// Starts with a folder that was judged.
    pub fn new(folder: &'a Folder) -> Result<Self, RefusedFolder> {
        let (mut at, mut directory) = (0_u64, 0_u64);
        for item in folder.items() {
            let entry = Entry::new(item);
            directory += entry.listed(0, at).len() as u64;
            at = entry.bytes().and_then(|bytes| at.checked_add(bytes)).ok_or(RefusedFolder::TooLarge)?;
        }
        at.checked_add(directory + (ZIP64_END_BYTES + END_BYTES) as u64).ok_or(RefusedFolder::TooLarge)?;
        let bytes = at + directory + end(folder.items().len(), at, directory).len() as u64;
        Ok(Self { folder, next: Next::Front(0), left: 0, crc: Crc32::default(), crcs: Vec::new(), at: 0, directory_bytes: 0, bytes })
    }

    /// How long the whole ZIP is. It's known before any file is read.
    pub fn bytes(&self) -> u64 {
        self.bytes
    }

    /// Says what comes next, or nothing at the end.
    #[expect(clippy::should_implement_trait, reason = "it can fail, and content comes in between")]
    pub fn next(&mut self) -> Result<Option<PackStep>, FolderChanged> {
        if self.left > 0 {
            return Err(FolderChanged);
        }
        let entry = |index: usize| self.folder.items().get(index).map(Entry::new);
        let step = match self.next {
            Next::Front(index) => {
                let Some(entry) = entry(index) else {
                    self.next = Next::Listed(0);
                    return self.next();
                };
                let mut bytes = entry.front();
                if entry.checksum_after {
                    self.next = Next::Content(index);
                } else {
                    self.next = Next::Front(index + 1);
                    let target = if let ItemKind::Link { target } = &entry.item.kind { target.as_bytes() } else { &[] };
                    bytes.extend(target);
                    self.crcs.push(Crc32::of(target));
                }
                PackStep::Bytes(bytes)
            }
            Next::Content(index) => {
                self.left = entry(index).map_or(0, |entry| entry.size);
                self.crc = Crc32::default();
                self.next = Next::Back(index);
                PackStep::File(index)
            }
            Next::Back(index) => {
                self.crcs.push(self.crc.value());
                self.next = Next::Front(index + 1);
                PackStep::Bytes(entry(index).map_or_else(Vec::new, |entry| entry.back(self.crc.value())))
            }
            Next::Listed(index) => {
                let (Some(entry), Some(crc)) = (entry(index), self.crcs.get(index)) else {
                    self.next = Next::End;
                    return self.next();
                };
                let bytes = entry.listed(*crc, self.at);
                self.at += entry.bytes().unwrap_or(0);
                self.directory_bytes += bytes.len() as u64;
                self.next = Next::Listed(index + 1);
                PackStep::Bytes(bytes)
            }
            Next::End => {
                self.next = Next::Nothing;
                PackStep::Bytes(end(self.crcs.len(), self.at, self.directory_bytes))
            }
            Next::Nothing => return Ok(None),
        };
        Ok(Some(step))
    }

    /// Takes a piece of the file that [`PackStep::File`] named. Too much is refused here, and too little by
    /// the next step.
    pub fn content(&mut self, bytes: &[u8]) -> Result<(), FolderChanged> {
        self.left = self.left.checked_sub(bytes.len() as u64).ok_or(FolderChanged)?;
        self.crc.add(bytes);
        Ok(())
    }
}

/// A ZIP that is what Bound would have written, except that the content of its files wasn't compared
/// with their checksums yet.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PackedFolder {
    folder: Folder,
    /// For each item, its checksum and where its content starts.
    contents: Vec<(u32, u64)>,
}

impl PackedFolder {
    /// What's in it. All names and links were judged.
    pub fn folder(&self) -> &Folder {
        &self.folder
    }

    /// Where in the ZIP the content of the file with this number in [`Folder::items`] is.
    pub fn file(&self, index: usize) -> Option<PackedFile> {
        let ItemKind::File { bytes, .. } = self.folder.items().get(index)?.kind else { return None };
        let (crc, at) = *self.contents.get(index)?;
        Some(PackedFile { at, bytes, left: bytes, expected: crc, crc: Crc32::default() })
    }
}

/// The content of a file in a ZIP, and a check of it.
#[derive(Clone, Debug)]
pub struct PackedFile {
    /// Where it starts.
    pub at: u64,
    /// How long it is.
    pub bytes: u64,
    left: u64,
    expected: u32,
    crc: Crc32,
}

impl PackedFile {
    /// Takes the next piece of what was read.
    pub fn content(&mut self, bytes: &[u8]) -> Result<(), RefusedFolder> {
        self.left = self.left.checked_sub(bytes.len() as u64).ok_or(RefusedFolder::NotOurs)?;
        self.crc.add(bytes);
        Ok(())
    }

    /// Whether that was all of it, with the right checksum. If not, the whole folder is refused.
    pub fn is_whole(&self) -> bool {
        self.left == 0 && self.crc.value() == self.expected
    }
}

fn number<const N: usize>(bytes: &[u8], at: usize) -> Result<[u8; N], RefusedFolder> {
    bytes.get(at..).and_then(|rest| rest.first_chunk()).copied().ok_or(RefusedFolder::NotOurs)
}

fn expect(right: bool) -> Result<(), RefusedFolder> {
    if right { Ok(()) } else { Err(RefusedFolder::NotOurs) }
}

/// Reads what a ZIP of this length says, compares all of it with what Bound would have written, and
/// judges every name and link. Nothing may be written before this. The content of files isn't read.
///
/// `read` gets a place and a length, at most 256 KiB, and returns exactly that much of the ZIP.
pub fn read_folder<E: From<RefusedFolder>>(length: u64, mut read: impl FnMut(u64, usize) -> Result<Vec<u8>, E>) -> Result<PackedFolder, E> {
    let mut read = |at: u64, bytes: usize| {
        let found = read(at, bytes)?;
        expect(found.len() == bytes)?;
        Ok::<_, E>(found)
    };
    let (count, directory_at, directory_bytes) = read_end(length, &mut read)?;
    let mut items = Vec::new();
    let mut contents = Vec::new();
    let (mut from, mut left, mut at) = (directory_at, directory_bytes, 0_u64);
    let mut piece = Vec::new();
    let mut used = 0;
    for _ in 0..count {
        if piece.len() - used < MAX_ENTRY_BYTES && left > 0 {
            piece.drain(..used);
            used = 0;
            let more = left.min(PIECE);
            piece.extend(read(from, more as usize)?);
            (from, left) = (from + more, left - more);
        }
        let rest = piece.get(used..).unwrap_or_default();
        let (item, crc) = read_listed(rest)?;
        let entry = Entry::new(&item);
        let listed = entry.listed(crc, at);
        expect(rest.starts_with(&listed))?;
        used += listed.len();
        contents.push((crc, at + entry.front().len() as u64));
        at = entry.bytes().and_then(|bytes| at.checked_add(bytes)).filter(|at| *at <= directory_at).ok_or(RefusedFolder::NotOurs)?;
        items.push(item);
    }
    expect(left == 0 && used == piece.len() && at == directory_at)?;

    // The end of each file, the front of the next item, and the path if that's a link.
    let (mut at, mut before) = (0, Vec::new());
    for (item, (crc, content_at)) in items.iter_mut().zip(&contents) {
        let from = at - before.len() as u64;
        let size = Entry::new(item).size;
        if let ItemKind::Link { target } = &mut item.kind {
            let path = read(*content_at, target.len())?;
            *target = String::from_utf8(path).map_err(|_| RefusedFolder::NotOurs)?;
            expect(Crc32::of(target.as_bytes()) == *crc)?;
        }
        let entry = Entry::new(item);
        let expected = [before, entry.front()].concat();
        expect(read(from, expected.len())? == expected)?;
        before = entry.back(*crc);
        at = content_at + size + before.len() as u64;
    }
    expect(read(at - before.len() as u64, before.len())? == before)?;
    Ok(PackedFolder { folder: Folder::received(items)?, contents })
}

/// Returns the number of items, and where the directory is and how long.
fn read_end<E: From<RefusedFolder>>(length: u64, read: &mut impl FnMut(u64, usize) -> Result<Vec<u8>, E>) -> Result<(usize, u64, u64), E> {
    let bytes = length.min((ZIP64_END_BYTES + END_BYTES) as u64);
    let last = read(length - bytes, bytes as usize)?;
    let old_end = last.len().checked_sub(END_BYTES).and_then(|at| last.get(at..)).ok_or(RefusedFolder::NotOurs)?;
    let mut count = u64::from(u16::from_le_bytes(number(old_end, 10)?));
    let mut directory_bytes = u64::from(u32::from_le_bytes(number(old_end, 12)?));
    let mut directory_at = u64::from(u32::from_le_bytes(number(old_end, 16)?));
    if count == u64::from(MANY) || is_large(directory_bytes) || is_large(directory_at) {
        count = u64::from_le_bytes(number(&last, 32)?);
        directory_bytes = u64::from_le_bytes(number(&last, 40)?);
        directory_at = u64::from_le_bytes(number(&last, 48)?);
    }
    let count = usize::try_from(count).ok().filter(|count| *count <= MAX_FOLDER_ITEMS).ok_or(RefusedFolder::TooManyItems)?;
    let directory_end = directory_at.checked_add(directory_bytes).filter(|end| *end <= length).ok_or(RefusedFolder::NotOurs)?;
    let expected = end(count, directory_at, directory_bytes);
    expect(last.ends_with(&expected) && length - directory_end == expected.len() as u64)?;
    Ok((count, directory_at, directory_bytes))
}

/// Reads one item of the directory, and its checksum. The path in a link isn't there, so for now it's
/// anything of that length.
fn read_listed(bytes: &[u8]) -> Result<(FolderItem, u32), RefusedFolder> {
    let crc = u32::from_le_bytes(number(bytes, 16)?);
    let mut size = u64::from(u32::from_le_bytes(number(bytes, 24)?));
    let name_bytes = usize::from(u16::from_le_bytes(number(bytes, 28)?));
    if name_bytes > MAX_ITEM_PATH_BYTES + 1 {
        return Err(RefusedFolder::TooLong);
    }
    if is_large(size) {
        size = u64::from_le_bytes(number(bytes, ENTRY_BYTES + name_bytes + 4)?);
    }
    let name = bytes.get(ENTRY_BYTES..ENTRY_BYTES + name_bytes).ok_or(RefusedFolder::NotOurs)?;
    let mut path = core::str::from_utf8(name).map_err(|_| RefusedFolder::NotOurs)?;
    let kind = match u32::from_le_bytes(number(bytes, 38)?) {
        FOLDER => {
            path = path.strip_suffix('/').ok_or(RefusedFolder::NotOurs)?;
            expect(crc == 0)?;
            ItemKind::Folder
        }
        permissions @ (FILE | PROGRAM) => ItemKind::File { bytes: size, program: permissions == PROGRAM },
        LINK => {
            let length = usize::try_from(size).ok().filter(|length| *length <= MAX_ITEM_PATH_BYTES).ok_or(RefusedFolder::LeadsOut)?;
            ItemKind::Link { target: "?".repeat(length) }
        }
        _ => return Err(RefusedFolder::NotOurs),
    };
    Ok((FolderItem { path: path.into(), kind }, crc))
}

//! Files on disk: encrypting one to send it, and collecting one that arrives.
use std::{
    fs::{self, File, OpenOptions},
    io::{self, ErrorKind, Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
};

use bound_client::{Sealing, Unsealing, numbered_file_name};
use bound_domain::{CHUNK_BYTES, CHUNK_OVERHEAD, PART_BYTES};
use sha2::{Digest, Sha256};

/// Why a file couldn't be read, written or checked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileError {
    /// The disk is full.
    NoSpace,
    /// The file changed while it was read, or isn't the one that the sender described.
    Damaged,
    /// The file or folder can't be used now.
    Unavailable,
}

impl From<io::Error> for FileError {
    fn from(error: io::Error) -> Self {
        match error.kind() {
            ErrorKind::StorageFull | ErrorKind::QuotaExceeded => Self::NoSpace,
            _ => Self::Unavailable,
        }
    }
}

/// Where a part of an encrypted file is. Part 0 is the offer, and the file itself starts at part 1.
/// Each part is a file, as iOS only uploads whole files while an app isn't running.
pub fn part_of(folder: &Path, number: u64) -> PathBuf {
    folder.join(number.to_string())
}

/// Writes encrypted chunks to the parts of a new folder.
pub(crate) struct Parts<'a> {
    folder: &'a Path,
    number: u64,
    open: Option<File>,
    left: u64,
}

impl<'a> Parts<'a> {
    pub(crate) fn new(folder: &'a Path) -> io::Result<Self> {
        fs::create_dir(folder)?;
        Ok(Self { folder, number: 0, open: None, left: 0 })
    }

    pub(crate) fn finish(self) -> io::Result<()> {
        self.open.map_or(Ok(()), |last| last.sync_all())
    }

    pub(crate) fn write(&mut self, mut bytes: &[u8]) -> io::Result<()> {
        while !bytes.is_empty() {
            let file = match &mut self.open {
                Some(file) if self.left > 0 => file,
                open => {
                    if let Some(full) = open.take() {
                        full.sync_all()?;
                    }
                    self.number += 1;
                    self.left = PART_BYTES.get();
                    open.insert(File::create(part_of(self.folder, self.number))?)
                }
            };
            let fits = usize::try_from(self.left).unwrap_or(usize::MAX).min(bytes.len());
            let (now, later) = bytes.split_at(fits);
            file.write_all(now)?;
            self.left -= now.len() as u64;
            bytes = later;
        }
        Ok(())
    }
}

/// Encrypts a whole file into the parts of a new folder. If anything goes wrong, nothing is left of
/// the folder. `progress` hears how many bytes are done, and returns whether to go on.
pub fn seal_file(from: &Path, to: &Path, sealing: &mut Sealing, mut progress: impl FnMut(u64) -> bool) -> Result<(), FileError> {
    let mut write = || {
        let mut source = File::open(from)?;
        let mut parts = Parts::new(to)?;
        let mut done = 0;
        while sealing.chunks_left() > 0 {
            let mut plain = Vec::new();
            Read::by_ref(&mut source).take(CHUNK_BYTES).read_to_end(&mut plain)?;
            // A chunk of the wrong length means that the file changed.
            parts.write(&sealing.seal(&plain).map_err(|_| FileError::Damaged)?)?;
            done += plain.len() as u64;
            if !progress(done) {
                return Err(FileError::Unavailable);
            }
        }
        if source.read(&mut [0])? > 0 {
            return Err(FileError::Damaged);
        }
        Ok(parts.finish()?)
    };
    let result = write();
    if result.is_err() {
        let _ = fs::remove_dir_all(to);
    }
    result
}

/// Reads one chunk of an encrypted file, which can lie in two parts.
pub fn read_sealed_chunk(folder: &Path, number: u64) -> Result<Vec<u8>, FileError> {
    let length = CHUNK_BYTES + CHUNK_OVERHEAD;
    let start = number.checked_mul(length).ok_or(FileError::Damaged)?;
    let mut chunk = Vec::new();
    while (chunk.len() as u64) < length {
        let at = start + chunk.len() as u64;
        let mut file = match File::open(part_of(folder, at / PART_BYTES + 1)) {
            // The part before was the last.
            Err(error) if error.kind() == ErrorKind::NotFound && !chunk.is_empty() => break,
            file => file?,
        };
        file.seek(SeekFrom::Start(at % PART_BYTES))?;
        if file.take(length - chunk.len() as u64).read_to_end(&mut chunk)? == 0 {
            break;
        }
    }
    if chunk.is_empty() { Err(FileError::Damaged) } else { Ok(chunk) }
}

/// The length and SHA-256 hash of a part.
pub fn measure_part(folder: &Path, number: u64) -> Result<(u64, [u8; 32]), FileError> {
    let (mut file, mut hasher, mut bytes) = (File::open(part_of(folder, number))?, Sha256::new(), 0);
    loop {
        let mut some = Vec::new();
        if Read::by_ref(&mut file).take(CHUNK_BYTES).read_to_end(&mut some)? == 0 {
            return Ok((bytes, hasher.finalize().into()));
        }
        hasher.update(&some);
        bytes += some.len() as u64;
    }
}

/// Where the encrypted parts of an arriving file are collected, if a system downloads them by itself.
/// They're named like those of a file that's sent.
pub fn parts_folder(arriving: &Path) -> PathBuf {
    arriving.with_added_extension("parts")
}

/// The parts of an encrypted file of this length, and how long each one is.
pub fn parts_in(sealed_bytes: u64) -> impl Iterator<Item = (u64, u64)> {
    (1..=sealed_bytes.div_ceil(PART_BYTES.get())).map(move |number| (number, (sealed_bytes - (number - 1) * PART_BYTES.get()).min(PART_BYTES.get())))
}

/// Whether an arriving file has a downloaded part, and all of it.
pub fn has_part(arriving: &Path, sealed_bytes: u64, number: u64) -> bool {
    let there = fs::metadata(part_of(&parts_folder(arriving), number)).map(|about| about.len());
    parts_in(sealed_bytes).find(|part| part.0 == number).is_some_and(|(_, length)| there.is_ok_and(|there| there == length))
}

/// Whether every chunk of an arriving file with this length has been checked and saved.
pub fn is_here(arriving: &Path, size: u64) -> bool {
    let has = |path: &Path, bytes| fs::metadata(path).is_ok_and(|about| about.len() == bytes);
    has(arriving, size) && has(&hashes_of(arriving), size.div_ceil(CHUNK_BYTES).max(1) * 32)
}

/// A file that's arriving. Next to it is a list of its chunks' hashes, so that after a break only
/// what's really there counts.
pub struct PartialFile {
    path: PathBuf,
    file: File,
    hashes: File,
    unsealing: Unsealing,
    length: u64,
}

impl PartialFile {
    /// Starts, or goes on with what was saved before.
    pub fn open(path: &Path, mut unsealing: Unsealing) -> Result<Self, FileError> {
        let open = |path: &Path| OpenOptions::new().read(true).write(true).create(true).truncate(false).open(path);
        let (mut file, mut hashes) = (open(path)?, open(&hashes_of(path))?);
        let mut good = 0;
        while !unsealing.is_complete() {
            let (mut plain, mut expected) = (Vec::new(), [0; 32]);
            Read::by_ref(&mut file).take(CHUNK_BYTES).read_to_end(&mut plain)?;
            let is_last = plain.len() as u64 != CHUNK_BYTES;
            if hashes.read_exact(&mut expected).is_err() || <[u8; 32]>::from(Sha256::digest(&plain)) != expected {
                break;
            }
            good += plain.len() as u64;
            unsealing.resume(&plain);
            if is_last {
                break;
            }
        }
        file.set_len(good)?;
        file.seek(SeekFrom::End(0))?;
        hashes.set_len(unsealing.next_chunk() * 32)?;
        hashes.seek(SeekFrom::End(0))?;
        Ok(Self { path: path.into(), file, hashes, unsealing, length: good })
    }

    /// Whether the file is still on disk.
    pub fn is_there(&self) -> bool {
        self.path.exists()
    }

    /// The first chunk that's needed.
    pub fn next_chunk(&self) -> u64 {
        self.unsealing.next_chunk()
    }

    /// Whether every chunk is here.
    pub fn is_complete(&self) -> bool {
        self.unsealing.is_complete()
    }

    /// Checks and saves the next chunk.
    pub fn append(&mut self, sealed: &[u8]) -> Result<(), FileError> {
        let plain = self.unsealing.open(sealed).map_err(|_| FileError::Damaged)?;
        self.file.write_all(&plain)?;
        self.length += plain.len() as u64;
        Ok(self.hashes.write_all(&Sha256::digest(&plain))?)
    }

    /// Goes on with the downloaded parts, as far as they're there without a gap, and deletes each one
    /// that's done. The parts with a damaged chunk are deleted too, and this can go on once they've
    /// been downloaded again.
    pub fn take_parts(&mut self, sealed_bytes: u64) -> Result<(), FileError> {
        let folder = parts_folder(&self.path);
        while !self.is_complete() {
            let (start, end) = self.next_sealed(sealed_bytes);
            let (first, last) = (start / PART_BYTES + 1, (end - 1) / PART_BYTES + 1);
            // Whatever was before this chunk was saved, perhaps from somewhere else.
            for (done, _) in parts_in(sealed_bytes).take_while(|part| part.0 < first) {
                let _ = fs::remove_file(part_of(&folder, done));
            }
            if !(first..=last).all(|number| has_part(&self.path, sealed_bytes, number)) {
                return Ok(());
            }
            let result = self.append(&read_sealed_chunk(&folder, self.next_chunk())?);
            if result == Err(FileError::Damaged) {
                (first..=last).for_each(|number| drop(fs::remove_file(part_of(&folder, number))));
            }
            result?;
        }
        let _ = fs::remove_dir_all(folder);
        Ok(())
    }

    /// The parts that are still needed and aren't there, and how long each one is.
    pub fn missing_parts(&self, sealed_bytes: u64) -> Vec<(u64, u64)> {
        let first = self.next_sealed(sealed_bytes).0 / PART_BYTES + 1;
        parts_in(sealed_bytes).filter(|(number, _)| *number >= first && !has_part(&self.path, sealed_bytes, *number)).collect()
    }

    /// Where the next chunk begins and ends in the encrypted file.
    fn next_sealed(&self, sealed_bytes: u64) -> (u64, u64) {
        let length = CHUNK_BYTES + CHUNK_OVERHEAD;
        let start = self.next_chunk().saturating_mul(length).min(sealed_bytes);
        (start, start.saturating_add(length).min(sealed_bytes))
    }

    /// Checks the whole file and makes sure that it's on disk. If it's the wrong one, it's deleted.
    /// Call [`PartialFile::delete`] once it's where it belongs.
    pub fn finish(self) -> Result<(), FileError> {
        // What was checked is what was written. The length shows whether anyone else wrote too.
        if !self.unsealing.is_genuine() || fs::metadata(&self.path)?.len() != self.length {
            Self::delete(&self.path);
            return Err(FileError::Damaged);
        }
        Ok(self.file.sync_all()?)
    }

    /// Deletes whatever is there of an arriving file.
    pub fn delete(path: &Path) {
        for path in [path, &hashes_of(path)] {
            let _ = fs::remove_file(path);
        }
        let _ = fs::remove_dir_all(parts_folder(path));
    }
}

fn hashes_of(path: &Path) -> PathBuf {
    path.with_added_extension("hashes")
}

/// Moves a file to where an empty one holds its place.
fn move_over(file: &Path, place: &Path) -> io::Result<()> {
    match fs::rename(file, place) {
        Err(error) if error.kind() == ErrorKind::CrossesDevices => {
            // Under a hidden name first, so that nobody sees half a file. After a crash, the next
            // try uses the same one.
            let name = file.file_name().unwrap_or_default().to_string_lossy();
            let copy = place.with_file_name(format!(".bound-{name}"));
            let copied = fs::copy(file, &copy).and_then(|_| File::open(&copy)?.sync_all()).and_then(|()| fs::rename(&copy, place));
            if copied.is_err() {
                let _ = fs::remove_file(&copy);
            }
            copied?;
            fs::remove_file(file)
        }
        result => result,
    }
}

/// Copies a finished file to another disk, under a name that nobody has or sees there. [`place_file`] then moves the
/// copy to where it belongs in one step. If this fails, nothing is left of the copy.
pub fn copy_file(file: &Path, copy: &Path) -> Result<(), FileError> {
    let mut from = File::open(file)?;
    let mut to = OpenOptions::new().write(true).create_new(true).open(copy)?;
    // Some disks only say now that they're full.
    let copied = io::copy(&mut from, &mut to).and_then(|_| to.sync_all());
    drop(to);
    Ok(copied.inspect_err(|_| {
        let _ = fs::remove_file(copy);
    })?)
}

/// Finds a file that [`place_file`] moved to this folder, by what's in it.
pub fn find_placed(file: &Path, folder: &Path, name: &str) -> Option<PathBuf> {
    for number in 1..10_000 {
        let place = folder.join(numbered_file_name(name, number));
        match fs::symlink_metadata(&place) {
            Ok(about) if about.is_file() && is_same(file, &place).unwrap_or(false) => return Some(place),
            Ok(_) => {}
            Err(_) => return None,
        }
    }
    None
}

fn is_same(one: &Path, other: &Path) -> io::Result<bool> {
    let (mut one, mut other) = (File::open(one)?, File::open(other)?);
    if one.metadata()?.len() != other.metadata()?.len() {
        return Ok(false);
    }
    loop {
        let (mut piece, mut same) = (Vec::new(), Vec::new());
        Read::by_ref(&mut one).take(CHUNK_BYTES).read_to_end(&mut piece)?;
        Read::by_ref(&mut other).take(CHUNK_BYTES).read_to_end(&mut same)?;
        if piece != same || piece.is_empty() {
            return Ok(piece == same);
        }
    }
}

/// Moves a finished file into a folder, under this name, or a numbered one if
/// it's taken. Never replaces a file. Returns where it is.
pub fn place_file(file: &Path, folder: &Path, name: &str) -> Result<PathBuf, FileError> {
    for number in 1..10_000 {
        let place = folder.join(numbered_file_name(name, number));
        // An empty file holds the name, since not every volume can move without replacing.
        match OpenOptions::new().write(true).create_new(true).open(&place) {
            Ok(_) => {
                return match move_over(file, &place) {
                    Ok(()) => Ok(place),
                    Err(error) => {
                        let _ = fs::remove_file(&place);
                        Err(error.into())
                    }
                };
            }
            Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error.into()),
        }
    }
    Err(FileError::Unavailable)
}

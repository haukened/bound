//! Files on disk: encrypting one to send it, and collecting one that arrives.
use std::{
    fs::{self, File, OpenOptions},
    io::{self, ErrorKind, Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
};

use bound_client::{Sealing, Unsealing, numbered_file_name};
use bound_domain::{CHUNK_BYTES, CHUNK_OVERHEAD};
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

/// Encrypts a whole file into another. If anything goes wrong, nothing is left of the second.
/// `progress` hears how many bytes are done, and returns whether to go on.
pub fn seal_file(from: &Path, to: &Path, sealing: &mut Sealing, mut progress: impl FnMut(u64) -> bool) -> Result<(), FileError> {
    let mut write = || {
        let mut source = File::open(from)?;
        let mut sealed = File::create(to)?;
        let mut done = 0;
        while sealing.chunks_left() > 0 {
            let mut plain = Vec::new();
            Read::by_ref(&mut source).take(CHUNK_BYTES).read_to_end(&mut plain)?;
            // A chunk of the wrong length means that the file changed.
            sealed.write_all(&sealing.seal(&plain).map_err(|_| FileError::Damaged)?)?;
            done += plain.len() as u64;
            if !progress(done) {
                return Err(FileError::Unavailable);
            }
        }
        if source.read(&mut [0])? > 0 {
            return Err(FileError::Damaged);
        }
        Ok(sealed.sync_all()?)
    };
    let result = write();
    if result.is_err() {
        let _ = fs::remove_file(to);
    }
    result
}

/// Reads one chunk of an encrypted file.
pub fn read_sealed_chunk(path: &Path, number: u64) -> Result<Vec<u8>, FileError> {
    let mut file = File::open(path)?;
    let length = CHUNK_BYTES + CHUNK_OVERHEAD;
    file.seek(SeekFrom::Start(number.checked_mul(length).ok_or(FileError::Damaged)?))?;
    let mut chunk = Vec::new();
    file.take(length).read_to_end(&mut chunk)?;
    if chunk.is_empty() { Err(FileError::Damaged) } else { Ok(chunk) }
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

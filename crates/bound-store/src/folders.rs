//! Folders on disk: packing one while it's encrypted, unpacking one that arrived, and putting it where the
//! owner keeps it.
use std::{
    collections::HashMap,
    fs::{self, File, Metadata, OpenOptions},
    io::{self, ErrorKind, Read, Seek, SeekFrom, Write},
    path::{Component, Path, PathBuf},
};

use bound_client::{FolderChanged, FolderPacker, PackStep, PackedFolder, Sealing, numbered_file_name, read_folder, safe_file_name};
use bound_domain::{CHUNK_BYTES, Folder, FolderItem, ItemKind, MAX_FOLDER_ITEMS, RefusedFolder};

use crate::{FileError, disk, files::Parts};

impl From<RefusedFolder> for FileError {
    fn from(_: RefusedFolder) -> Self {
        Self::Damaged
    }
}

impl From<FolderChanged> for FileError {
    fn from(_: FolderChanged) -> Self {
        Self::Damaged
    }
}

/// Why a folder can't be sent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CannotPack {
    /// It has more items than a folder may have.
    TooManyItems,
    /// Something is in too many folders, or its path is too long.
    PathTooLong,
    /// Something in it can't be read.
    Unreadable,
}

impl From<io::Error> for CannotPack {
    fn from(_: io::Error) -> Self {
        Self::Unreadable
    }
}

impl From<RefusedFolder> for CannotPack {
    fn from(refused: RefusedFolder) -> Self {
        match refused {
            RefusedFolder::TooManyItems => Self::TooManyItems,
            RefusedFolder::TooDeep | RefusedFolder::TooLong => Self::PathTooLong,
            _ => Self::Unreadable,
        }
    }
}

/// Tells whether a file is still the one that was found.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Stamp {
    place: (u64, u64),
    bytes: u64,
    modified: (i64, i64),
}

impl Stamp {
    fn of(about: &Metadata) -> Option<Self> {
        let (place, modified) = disk::stamp(about);
        about.is_file().then_some(Self { place, bytes: about.len(), modified })
    }
}

/// A folder on this disk, as it was when somebody looked.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FoundFolder {
    top: PathBuf,
    folder: Folder,
    /// By path in `folder`.
    files: HashMap<String, Stamp>,
    left_out: usize,
}

impl FoundFolder {
    /// Looks at everything in a folder without following a link. It's sent under this name.
    pub fn look(top: &Path, name: &str) -> Result<Self, CannotPack> {
        if !fs::symlink_metadata(top)?.is_dir() {
            return Err(CannotPack::Unreadable);
        }
        let (mut items, mut files, mut left_out) = (vec![FolderItem { path: name.into(), kind: ItemKind::Folder }], HashMap::new(), 0);
        let mut folders = vec![(top.to_path_buf(), String::from(name))];
        while let Some((folder, path)) = folders.pop() {
            for entry in fs::read_dir(&folder)? {
                let entry = entry?;
                let about = fs::symlink_metadata(entry.path())?;
                let path = format!("{path}/{}", entry.file_name().to_str().ok_or(CannotPack::Unreadable)?);
                let kind = if about.is_dir() {
                    folders.push((entry.path(), path.clone()));
                    ItemKind::Folder
                } else if about.is_symlink() {
                    let Some(target) = disk::link_target(fs::read_link(entry.path())?) else {
                        left_out += 1;
                        continue;
                    };
                    ItemKind::Link { target }
                } else if let Some(stamp) = Stamp::of(&about) {
                    files.insert(path.clone(), stamp);
                    ItemKind::File { bytes: stamp.bytes, program: disk::is_program(&about) }
                } else {
                    // Such as a socket of a running program.
                    left_out += 1;
                    continue;
                };
                items.push(FolderItem { path, kind });
                // Somebody may have picked a whole disk.
                if items.len() > 2 * MAX_FOLDER_ITEMS {
                    return Err(CannotPack::TooManyItems);
                }
            }
        }
        let (folder, bad_links) = Folder::found(items)?;
        FolderPacker::new(&folder)?;
        Ok(Self { top: top.into(), folder, files, left_out: left_out + bad_links })
    }

    /// How many files are in it.
    pub fn files(&self) -> usize {
        self.files.len()
    }

    /// How many things won't be sent: links that lead outside, and what isn't a file.
    pub fn left_out(&self) -> usize {
        self.left_out
    }

    /// How long it is once it's packed.
    pub fn bytes(&self) -> u64 {
        FolderPacker::new(&self.folder).map_or(0, |packer| packer.bytes())
    }

    /// Opens a file, unless there's something else now. That can be a link, even in place of a folder above.
    fn open(&self, item: &FolderItem) -> Result<File, FileError> {
        let expected = self.files.get(&item.path);
        let is_same = |about: &Metadata| Stamp::of(about).as_ref() == expected;
        let or_gone = |error: io::Error| if error.kind() == ErrorKind::NotFound { FileError::Damaged } else { error.into() };
        let place = place_in(&self.top, item);
        // Opening something else than a file could wait forever.
        if !is_same(&fs::symlink_metadata(&place).map_err(or_gone)?) {
            return Err(FileError::Damaged);
        }
        let file = File::open(&place).map_err(or_gone)?;
        if is_same(&file.metadata()?) { Ok(file) } else { Err(FileError::Damaged) }
    }
}

/// Where an item is, if this is its top folder.
fn place_in(top: &Path, item: &FolderItem) -> PathBuf {
    item.path.split_once('/').map_or_else(|| top.into(), |(_, rest)| top.join(rest))
}

/// Packs a folder and encrypts it into the parts of a new folder, without a copy that isn't encrypted. If
/// anything goes wrong, nothing is left of the parts. It's [`FileError::Damaged`] if anything in the folder
/// changed since it was found. `progress` hears how many bytes are done, and returns whether to go on.
pub fn seal_folder(from: &FoundFolder, to: &Path, sealing: &mut Sealing, progress: impl FnMut(u64) -> bool) -> Result<(), FileError> {
    let result = pack(from, to, sealing, progress);
    if result.is_err() {
        let _ = fs::remove_dir_all(to);
    }
    result
}

fn pack(from: &FoundFolder, to: &Path, sealing: &mut Sealing, mut progress: impl FnMut(u64) -> bool) -> Result<(), FileError> {
    let (mut parts, mut plain, mut done) = (Parts::new(to)?, Vec::new(), 0);
    let mut seal = |chunk: &[u8]| {
        parts.write(&sealing.seal(chunk).map_err(|_| FileError::Damaged)?)?;
        done += chunk.len() as u64;
        if progress(done) { Ok(()) } else { Err(FileError::Unavailable) }
    };
    let mut add = |bytes: &[u8]| {
        plain.extend_from_slice(bytes);
        while let Some((chunk, rest)) = plain.split_at_checked(CHUNK_BYTES as usize) {
            seal(chunk)?;
            plain = rest.to_vec();
        }
        Ok::<_, FileError>(())
    };
    let mut packer = FolderPacker::new(&from.folder)?;
    while let Some(step) = packer.next()? {
        match step {
            PackStep::Bytes(bytes) => add(&bytes)?,
            PackStep::File(index) => {
                let mut file = from.open(from.folder.items().get(index).ok_or(FileError::Damaged)?)?;
                loop {
                    let mut piece = Vec::new();
                    if Read::by_ref(&mut file).take(CHUNK_BYTES).read_to_end(&mut piece)? == 0 {
                        break;
                    }
                    packer.content(&piece)?;
                    add(&piece)?;
                }
            }
        }
    }
    if !plain.is_empty() {
        seal(&plain)?;
    }
    // Something else may have changed, come or gone while each file was read.
    if FoundFolder::look(&from.top, from.folder.name()).ok().as_ref() != Some(from) || sealing.chunks_left() > 0 {
        return Err(FileError::Damaged);
    }
    Ok(parts.finish()?)
}

/// What's in a private folder, and later where the owner keeps it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SavedAs {
    /// The folder as it was sent.
    Folder,
    /// The ZIP, because this disk can't hold some of its names or links.
    Zip,
}

impl SavedAs {
    const ALL: [Self; 2] = [Self::Folder, Self::Zip];

    fn content(self, private: &Path) -> PathBuf {
        private.join(if self == Self::Folder { "folder" } else { "zip" })
    }

    /// Says under which name the content is about to leave.
    fn note(self, private: &Path) -> PathBuf {
        self.content(private).with_added_extension("name")
    }

    fn is_in(self, private: &Path) -> bool {
        fs::symlink_metadata(self.content(private)).is_ok()
    }
}

/// Why a folder couldn't be unpacked.
enum Stopped {
    Failed(FileError),
    /// The disk refused a name or a link.
    CannotHold,
}

impl<E: Into<FileError>> From<E> for Stopped {
    fn from(error: E) -> Self {
        Self::Failed(error.into())
    }
}

impl Stopped {
    /// For something new that the disk may be unable to hold: a name that's the same as another one to it,
    /// or not allowed.
    fn by_name(error: io::Error) -> Self {
        /// `EILSEQ` on Apple's systems: not a name for this disk.
        const NOT_TEXT: i32 = 92;
        let is_name =
            matches!(error.kind(), ErrorKind::AlreadyExists | ErrorKind::InvalidFilename | ErrorKind::InvalidInput | ErrorKind::Unsupported);
        // Android's shared storage says it like this. The folder is Bound's own, so it isn't about rights.
        let is_name = is_name || cfg!(target_os = "android") && error.kind() == ErrorKind::PermissionDenied;
        if is_name || error.raw_os_error() == Some(NOT_TEXT) { Self::CannotHold } else { error.into() }
    }

    fn by_link(error: io::Error) -> Self {
        // Disks without links say so in different ways.
        if error.kind() == ErrorKind::PermissionDenied { Self::CannotHold } else { Self::by_name(error) }
    }
}

/// Unpacks a folder whose signature and hash were checked into a new private folder, which must be on
/// the disk where it's going. If this disk can't hold it exactly, the ZIP itself is there instead.
/// `name` is what the owner saw. If anything goes wrong, nothing is left of the private folder.
///
/// `made` hears of each folder and file once it's written, before there are any links, and returns
/// whether to go on.
pub fn unpack_folder(packed: &Path, name: &str, private: &Path, mut made: impl FnMut(&Path) -> bool) -> Result<SavedAs, FileError> {
    let mut zip = File::open(packed)?;
    // All names and links are judged here, before anything is written.
    let found = read_folder(zip.metadata()?.len(), |at, bytes| -> Result<_, FileError> {
        let mut piece = vec![0; bytes];
        zip.seek(SeekFrom::Start(at))?;
        zip.read_exact(&mut piece)?;
        Ok(piece)
    })?;
    if safe_file_name(found.folder().name()) != name {
        return Err(FileError::Damaged);
    }
    disk::private_folder(private)?;
    let top = SavedAs::Folder.content(private);
    let unpacked = unpack(&mut zip, &found, &top, &mut made);
    if unpacked.is_err() && fs::remove_dir_all(&top).is_err() {
        remove_by_name(&top, found.folder());
    }
    let result = match unpacked {
        Ok(()) => Ok(SavedAs::Folder),
        Err(Stopped::CannotHold) => keep_zip(packed, private, &mut made).map(|()| SavedAs::Zip),
        Err(Stopped::Failed(error)) => Err(error),
    };
    if result.is_err() {
        discard(private);
    }
    result
}

/// Paths are safe here, although others chose the names: they were judged, everything is made new, and
/// there's no link to follow until nothing more is written.
fn unpack(zip: &mut File, found: &PackedFolder, top: &Path, made: &mut impl FnMut(&Path) -> bool) -> Result<(), Stopped> {
    // Before any path is made of them. The first name is the top folder's, which isn't used here.
    if !found.folder().items().iter().all(|item| item.path.split('/').skip(1).all(disk::takes)) {
        return Err(Stopped::CannotHold);
    }
    let mut go_on = |path: &Path| if made(path) { Ok(()) } else { Err(FileError::Unavailable) };
    for (index, item) in found.folder().items().iter().enumerate() {
        let path = place_in(top, item);
        match item.kind {
            ItemKind::Folder => fs::create_dir(&path).map_err(Stopped::by_name)?,
            ItemKind::File { program, .. } => {
                let mut file = disk::new_file(program).open(&path).map_err(Stopped::by_name)?;
                let mut packed = found.file(index).ok_or(FileError::Damaged)?;
                zip.seek(SeekFrom::Start(packed.at))?;
                let mut content = Read::by_ref(zip).take(packed.bytes);
                loop {
                    let mut piece = Vec::new();
                    if Read::by_ref(&mut content).take(CHUNK_BYTES).read_to_end(&mut piece)? == 0 {
                        break;
                    }
                    packed.content(&piece)?;
                    file.write_all(&piece)?;
                }
                if !packed.is_whole() {
                    return Err(FileError::Damaged.into());
                }
            }
            ItemKind::Link { .. } => continue,
        }
        go_on(&path)?;
    }
    for item in found.folder().items() {
        if let ItemKind::Link { target } = &item.kind {
            disk::symlink(target, place_in(top, item)).map_err(Stopped::by_link)?;
        }
    }
    if holds(top, found.folder()) { Ok(()) } else { Err(Stopped::CannotHold) }
}

/// Whether everything is there under its own name. Some disks take a name and keep another, such as "ü" in
/// its other form. Not every disk knows what's a program, and some have more files than were made.
fn holds(top: &Path, folder: &Folder) -> bool {
    let plain = |item: &FolderItem| match &item.kind {
        ItemKind::File { bytes, .. } => ItemKind::File { bytes: *bytes, program: false },
        kind => kind.clone(),
    };
    FoundFolder::look(top, folder.name()).is_ok_and(|there| {
        let there: HashMap<_, _> = there.folder.items().iter().map(|item| (&item.path, plain(item))).collect();
        folder.items().iter().all(|item| there.get(&item.path) == Some(&plain(item)))
    })
}

fn keep_zip(packed: &Path, private: &Path, made: &mut impl FnMut(&Path) -> bool) -> Result<(), FileError> {
    if SavedAs::Folder.is_in(private) {
        return Err(FileError::Unavailable);
    }
    let zip = SavedAs::Zip.content(private);
    fs::copy(packed, &zip)?;
    if made(&zip) { Ok(()) } else { Err(FileError::Unavailable) }
}

/// Moves what's in a private folder to where the owner keeps it, in one step, under this name, or a
/// numbered one if it's taken. Never replaces anything. Returns its name there. The private folder stays,
/// so that [`settle_private`] knows what happened. If this fails, nothing is left of it.
pub fn leave_private(private: &Path, folder: &Path, name: &str) -> Result<(String, SavedAs), FileError> {
    let result = leave(private, folder, name);
    if result.is_err() {
        discard(private);
    }
    result
}

fn leave(private: &Path, folder: &Path, name: &str) -> Result<(String, SavedAs), FileError> {
    let what = SavedAs::ALL.into_iter().find(|what| what.is_in(private)).ok_or(FileError::Unavailable)?;
    let content = what.content(private);
    let name = if what == SavedAs::Zip { format!("{name}.zip") } else { name.into() };
    for number in 1..10_000 {
        let name = numbered_file_name(&name, number);
        let place = folder.join(&name);
        match fs::symlink_metadata(&place) {
            Ok(_) => continue,
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
        // Written down first, so that there's never a second one.
        let mut note = File::create(what.note(private))?;
        note.write_all(name.as_bytes())?;
        note.sync_all()?;
        // Something can have taken the name just now, and would be replaced: a file, or an empty folder. So an empty
        // one holds the place. Windows never replaces a folder, also not that one.
        let moved = match what {
            SavedAs::Folder if cfg!(windows) => fs::rename(&content, &place),
            SavedAs::Folder => replace_own(&content, &place, |from, to| fs::rename(from, to)),
            SavedAs::Zip => OpenOptions::new().write(true).create_new(true).open(&place).and_then(|_| {
                fs::rename(&content, &place).inspect_err(|_| {
                    let _ = fs::remove_file(&place);
                })
            }),
        };
        match moved {
            Ok(()) => return Ok((name, what)),
            Err(error) if matches!(error.kind(), ErrorKind::AlreadyExists | ErrorKind::DirectoryNotEmpty | ErrorKind::NotADirectory) => {}
            Err(error) => return Err(error.into()),
        }
    }
    Err(FileError::Unavailable)
}

/// Takes a name with an empty folder, and then moves the content over it.
fn replace_own(content: &Path, place: &Path, rename: impl Fn(&Path, &Path) -> io::Result<()>) -> io::Result<()> {
    fs::create_dir(place)?;
    let Err(error) = rename(content, place) else { return Ok(()) };
    // If somebody put something in there meanwhile, it stays.
    let _ = fs::remove_dir(place);
    // Some disks replace no folder, such as shares of other computers. There, nothing can be lost without an empty one.
    // Android's own disk always replaces it, so something else is wrong.
    if cfg!(target_os = "android") { Err(error) } else { rename(content, place) }
}

/// Looks at the private folder of a Bound that was stopped. If the content had left already, returns its
/// name there, and the private folder stays until the caller has noted that. Otherwise everything goes,
/// and the work begins again. A note with anything but a plain name isn't Bound's, and doesn't count.
pub fn settle_private(private: &Path, folder: &Path) -> Option<(String, SavedAs)> {
    for what in SavedAs::ALL {
        let Some(name) = fs::read_to_string(what.note(private)).ok().filter(|name| is_plain(name)) else { continue };
        if !what.is_in(private) {
            return Some((name, what));
        }
        // It may have been stopped while an empty file or folder held the place.
        let place = folder.join(name);
        match (what, fs::symlink_metadata(&place)) {
            (SavedAs::Zip, Ok(about)) if about.is_file() && about.len() == 0 => drop(fs::remove_file(place)),
            // This does nothing if there's something in it.
            (SavedAs::Folder, Ok(about)) if about.is_dir() && !cfg!(windows) => drop(fs::remove_dir(place)),
            _ => {}
        }
    }
    discard(private);
    None
}

/// Whether it names something right in a folder.
fn is_plain(name: &str) -> bool {
    let mut parts = Path::new(name).components();
    matches!((parts.next(), parts.next()), (Some(Component::Normal(only)), None) if only == name)
}

/// Deletes a private folder, without following links.
fn discard(private: &Path) {
    // A note without its content would mean that it had left.
    for what in SavedAs::ALL {
        let _ = fs::remove_file(what.note(private));
    }
    let _ = fs::remove_dir_all(private);
}

/// On a disk with ExFAT, macOS lists "ü" in another form than the one it was made with, and then deletes
/// only the first.
fn remove_by_name(top: &Path, folder: &Folder) {
    let is_folder = |path: &Path| fs::symlink_metadata(path).is_ok_and(|about| about.is_dir());
    for item in folder.items().iter().rev() {
        let path = place_in(top, item);
        // Never through a link.
        if path.ancestors().skip(1).take_while(|above| above.starts_with(top)).all(is_folder) {
            let _ = if is_folder(&path) { fs::remove_dir(path) } else { fs::remove_file(path) };
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    /// A disk that says this for every folder that's there already.
    fn refuses(kind: ErrorKind) -> impl Fn(&Path, &Path) -> io::Result<()> {
        move |from, to| if to.exists() { Err(kind.into()) } else { fs::rename(from, to) }
    }

    #[test]
    fn a_folder_gets_its_name_on_every_disk() {
        let disk = std::env::temp_dir().join(format!("bound-store-replace-{}", std::process::id()));
        let _ = fs::remove_dir_all(&disk);
        let (content, place) = (disk.join("content"), disk.join("Holiday"));
        let again = || {
            let _ = fs::remove_dir_all(&disk);
            fs::create_dir_all(&content).unwrap();
            fs::write(content.join("a"), "sand").unwrap();
        };
        let has_arrived = || fs::read(place.join("a")).unwrap() == b"sand" && !content.exists();
        if cfg!(unix) {
            again();
            replace_own(&content, &place, |from, to| fs::rename(from, to)).unwrap();
            assert!(has_arrived());
        }
        for kind in [ErrorKind::AlreadyExists, ErrorKind::DirectoryNotEmpty, ErrorKind::PermissionDenied] {
            again();
            replace_own(&content, &place, refuses(kind)).unwrap();
            assert!(has_arrived());

            // Somebody was faster, before or after the empty folder was there. Nothing of theirs is lost.
            again();
            fs::create_dir(&place).unwrap();
            assert_eq!(replace_own(&content, &place, refuses(kind)).unwrap_err().kind(), ErrorKind::AlreadyExists);
            assert!(place.exists() && content.join("a").exists());
            again();
            let add = |from: &Path, to: &Path| {
                fs::write(to.join("theirs"), "")?;
                refuses(kind)(from, to)
            };
            assert_eq!(replace_own(&content, &place, add).unwrap_err().kind(), kind);
            assert!(place.join("theirs").exists() && content.join("a").exists());
        }
        // One that refuses everything doesn't leave an empty folder behind.
        again();
        let never = |_: &Path, _: &Path| Err(ErrorKind::ReadOnlyFilesystem.into());
        assert_eq!(replace_own(&content, &place, never).unwrap_err().kind(), ErrorKind::ReadOnlyFilesystem);
        assert!(!place.exists() && content.exists());
        let _ = fs::remove_dir_all(&disk);
    }
}

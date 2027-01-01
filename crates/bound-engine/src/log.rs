//! The log that the owner can turn on, read and share, for finding out what's wrong. It stays on this device unless they
//! do. `Log.swift` writes the same entries, so that what two devices say can be compared.
//!
//! People attach it to public bug reports. So an entry is made of fixed text and details of a few kinds, and there's
//! no way to put in a name, an address or anything else that varies freely.
use std::{
    fmt::Debug,
    fs::{self, File, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::{SystemTime, UNIX_EPOCH},
};

use bound_ffi::*;
use hmac::{Hmac, KeyInit, Mac};
use sha2::Sha256;

use crate::{
    failure::{Done, Failure},
    platform::OwnersKeyState,
    vault::{hex, now, unhex},
};

/// How long it's on, and how long it's kept after that, in seconds.
const LONGEST: u64 = 24 * 3600;
const KEPT: u64 = 7 * 24 * 3600;
const LARGEST: u64 = 5_000_000;
const FILE: &str = "Bound log.txt";
const ABOUT: &str = "about";

/// What an entry can say apart from its fixed text.
pub enum Detail<'a> {
    Number(u64),
    Error(&'a Failure),
    State(&'a dyn State),
    /// What a relay has of a file.
    AtRelay(RelayCopy),
    Device(&'a [u8]),
    Person(&'a [u8]),
    File(&'a [u8]),
}

/// One of a fixed set of cases, without any text from elsewhere.
pub trait State: Debug {}
impl State for OwnersKeyState {}
impl State for RelayProblem {}
impl State for RelayRefusal {}
impl State for TransferStatus {}
impl State for PairingEnding {}
impl State for CodeError {}
impl State for NotDeleted {}

/// Writes to the same log as its clones.
#[derive(Clone)]
pub struct Log(Arc<Mutex<Place>>);

struct Place {
    folder: PathBuf,
    /// Nothing if there's no log.
    about: Option<About>,
}

struct About {
    /// When it ends, or did, in seconds since 1970.
    end: u64,
    /// Gives the same thing another label in every log.
    salt: Vec<u8>,
}

impl Log {
    /// Uses this folder, which has nothing else in it.
    pub fn new(folder: PathBuf) -> Self {
        let mut about = About::read(&folder);
        if about.take_if(|about| about.end + KEPT < now()).is_some() {
            let _ = fs::remove_dir_all(&folder);
        }
        Self(Arc::new(Mutex::new(Place { folder, about })))
    }

    fn place(&self) -> MutexGuard<'_, Place> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn is_on(&self) -> bool {
        self.place().about.as_ref().is_some_and(About::is_on)
    }

    /// The log's file, if there's one. It has everything that would be shared.
    pub fn file(&self) -> Option<PathBuf> {
        let place = self.place();
        place.about.is_some().then(|| place.folder.join(FILE))
    }

    /// Starts a new one, in place of any before. `version` says which Bound and which system this is.
    pub fn start(&self, version: &str) -> Done {
        let mut place = self.place();
        place.forget();
        fs::create_dir_all(&place.folder)?;
        fs::write(place.folder.join(FILE), format!("{version}\n"))?;
        let mut salt = vec![0; 32];
        getrandom::fill(&mut salt)?;
        let about = About { end: now() + LONGEST, salt };
        about.save(&place.folder)?;
        place.about = Some(about);
        Ok(())
    }

    pub fn stop(&self) -> Done {
        let mut place = self.place();
        let folder = place.folder.clone();
        let Some(about) = place.about.as_mut().filter(|about| about.is_on()) else { return Ok(()) };
        about.end = now();
        about.save(&folder)
    }

    /// Deletes it, and turns it off. Times in it still say something about an owner who's gone.
    pub fn forget(&self) {
        self.place().forget();
    }

    /// Adds an entry, if the log is on.
    pub fn add(&self, category: &'static str, what: &'static str, details: &[Detail]) {
        let place = self.place();
        let Some(about) = place.about.as_ref().filter(|about| about.is_on()) else { return };
        let mut line = format!("{} {category} {what}", time());
        for detail in details {
            line = format!("{line} {}", detail.shown(&about.salt));
        }
        let _ = write(&place.folder.join(FILE), &line);
    }
}

impl Place {
    fn forget(&mut self) {
        self.about = None;
        let _ = fs::remove_dir_all(&self.folder);
    }
}

impl About {
    fn is_on(&self) -> bool {
        self.end > now()
    }

    fn read(folder: &Path) -> Option<Self> {
        let text = fs::read_to_string(folder.join(ABOUT)).ok()?;
        let (end, salt) = text.split_once(' ')?;
        Some(Self { end: end.parse().ok()?, salt: unhex(salt)? })
    }

    fn save(&self, folder: &Path) -> Done {
        Ok(fs::write(folder.join(ABOUT), format!("{} {}", self.end, hex(&self.salt)))?)
    }
}

impl Detail<'_> {
    fn shown(&self, salt: &[u8]) -> String {
        match self {
            Self::Number(number) => number.to_string(),
            Self::Error(error) => error.to_string(),
            Self::State(state) => as_swift_says(&format!("{state:?}")),
            Self::AtRelay(copy) => format!("relay:{}", as_swift_says(&format!("{copy:?}"))),
            Self::Device(id) => label("device", id, salt),
            Self::Person(id) => label("person", id, salt),
            Self::File(id) => label("file", id, salt),
        }
    }
}

fn label(what: &str, id: &[u8], salt: &[u8]) -> String {
    let Ok(mut code) = Hmac::<Sha256>::new_from_slice(salt) else { return what.into() };
    code.update(id);
    format!("{what}-{}", hex(code.finalize().into_bytes().get(..3).unwrap_or_default()))
}

/// `Failed { problem: NoSpace }` becomes `failed(problem: noSpace)`.
fn as_swift_says(text: &str) -> String {
    let mut is_start = true;
    let lower = |letter: char| if std::mem::replace(&mut is_start, !letter.is_alphanumeric()) { letter.to_ascii_lowercase() } else { letter };
    text.replace(" { ", "(").replace(" }", ")").chars().map(lower).collect()
}

/// Such as "14:03:59.123", in UTC.
fn time() -> String {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
    let seconds = now.as_secs() % (24 * 3600);
    format!("{:02}:{:02}:{:02}.{:03}", seconds / 3600, seconds / 60 % 60, seconds % 60, now.subsec_millis())
}

/// Once it's full, the beginning is worth more: it has what led to the problem.
fn write(file: &Path, line: &str) -> std::io::Result<()> {
    let mut file: File = OpenOptions::new().append(true).open(file)?;
    if file.metadata()?.len() + line.len() as u64 >= LARGEST { Ok(()) } else { file.write_all(format!("{line}\n").as_bytes()) }
}

#[cfg(test)]
#[allow(clippy::indexing_slicing)]
mod tests {
    use super::*;
    use crate::vault::random_name;

    #[test]
    fn stops_and_starts_afresh() {
        let folder = std::env::temp_dir().join(format!("bound-log-{}", random_name().expect("a name")));
        let (log, id) = (Log::new(folder.clone()), [1, 2, 3]);
        let lines = || {
            let text = fs::read_to_string(log.file().expect("a log")).expect("its text");
            text.lines().map(String::from).collect::<Vec<_>>()
        };
        log.add("test", "Before", &[]);
        assert!(log.file().is_none() && !log.is_on());
        log.start("Bound 1").expect("a start");
        log.add("test", "During", &[Detail::File(&id), Detail::Number(7)]);
        assert!(log.is_on() && Log::new(folder.clone()).is_on());
        log.stop().expect("an end");
        log.add("test", "After", &[]);
        let first = lines();
        assert!(!log.is_on() && first.len() == 2 && first[0] == "Bound 1");
        let (time, rest) = first[1].split_once(' ').expect("a time");
        assert_eq!((time.len(), rest.len()), (12, "test During file-012345 7".len()));
        assert!(rest.starts_with("test During file-") && rest.ends_with(" 7"));

        log.start("Bound 1").expect("another start");
        log.add("test", "During", &[Detail::File(&id), Detail::Number(7)]);
        assert_ne!(lines()[1].split_once(' ').expect("a time").1, rest, "Labels can't be matched across logs");
        log.forget();
        assert!(log.file().is_none() && !folder.exists());
    }

    #[test]
    fn says_it_as_the_other_apps_do() {
        let shown = |detail: Detail| detail.shown(&[]);
        assert_eq!(shown(Detail::State(&RelayProblem::WrongTime)), "wrongTime");
        assert_eq!(shown(Detail::State(&TransferStatus::Failed { problem: TransferProblem::NoSpace })), "failed(problem: noSpace)");
        assert_eq!(shown(Detail::AtRelay(RelayCopy::Everything)), "relay:everything");
        assert_eq!(shown(Detail::Error(&BoundError::NoPrekeys.into())), "BoundError.NoPrekeys");
        assert_eq!(shown(Detail::Error(&std::io::Error::from_raw_os_error(2).into())), "io 2");
        assert_eq!(shown(Detail::Error(&Failure::Other("sign", Some(0x8009_0011)))), "sign 0x80090011");
    }
}

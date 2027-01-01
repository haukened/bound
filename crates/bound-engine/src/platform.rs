//! What Bound needs from the system, and the words for it. The app for each system has these, and hands them over when
//! it starts the engine.
//!
//! The thread that decides everything calls [`Safe`] and [`Keys`], so they answer at once and never ask anybody. To
//! ask the owner is up to the screen: see [`crate::AsksOwner`]. Connections are made and used on threads of their own.
//! Nothing here may panic.
use std::{io, net::TcpStream, path::Path, sync::Arc};

pub use crate::{
    bluetooth::{Inbox, Line, Stream},
    failure::{Done, Failure},
    web::{Head, PIECE, TESTS, Target},
};

/// Everything that an app hands over.
#[derive(Clone)]
pub struct Platform {
    /// What the system's things are called.
    pub wording: Wording,
    /// Where the keys are.
    pub safe: Arc<dyn Safe>,
    /// Files and connections.
    pub system: Arc<dyn System>,
    /// Requests to relays. This is called once, before the first of them.
    pub carrier: MakesCarrier,
    /// Bluetooth.
    pub radio: Arc<dyn Radio>,
    /// What a phone does differently. Nothing on a PC.
    pub phone: Option<Phone>,
}

/// What a phone does differently from a PC.
#[derive(Clone)]
pub struct Phone {
    /// Whether it has a camera for codes. If so, that's the first way to enter one.
    pub scans: bool,
    /// Whether it's on a cellular network now. Later, [`crate::Act::Metered`] says so.
    pub is_metered: bool,
    /// The names of the network interfaces that are cellular now, such as "rmnet_data0". No other device is found there.
    /// It's asked every time, also by the thread that decides, so it answers at once.
    pub cellular: Arc<dyn Fn() -> Vec<String> + Send + Sync>,
    /// How its owner's key can get lost for good, such as "Its screen lock was removed, and the system then deleted the key
    /// for that."
    pub how_key_was_lost: &'static str,
    /// Where photos and videos go. Everything else goes to the folder for files, which the owner doesn't choose on a
    /// phone.
    pub photos: Arc<dyn Photos>,
}

/// The system's photo library. These calls can take long, so they come on threads of their own. Only
/// [`Photos::state`] and [`Photos::discard`] also come on the one that decides, after Bound was stopped.
///
/// An error means that the library can't be used now: the file waits, and is tried again later.
pub trait Photos: Send + Sync {
    /// Makes an empty entry that nobody sees yet, and returns what names it from now on. `None` if the library never
    /// takes such a file, which then goes to the folder for files. Bound may be stopped before it notes the name, so
    /// the system has to delete what stays unfinished.
    fn begin(&self, name: &str, media_type: &str) -> Done<Option<String>>;
    /// Copies a file there, makes sure that all of it is on the disk, and only then shows it. `false` if the library
    /// can't show such a file.
    fn finish(&self, place: &str, file: &str) -> Done<bool>;
    /// What became of an entry.
    fn state(&self, place: &str) -> Done<Kept>;
    /// Deletes an entry that isn't finished. It's fine if it's gone already.
    fn discard(&self, place: &str) -> Done;
}

/// What became of an entry in the photo library.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kept {
    /// It isn't there, or not any more.
    Gone,
    /// Nobody sees it yet.
    Unfinished,
    /// All of it is there.
    There,
}

/// Gets ready to make requests.
pub type MakesCarrier = Arc<dyn Fn() -> io::Result<Box<dyn Carrier>> + Send + Sync>;

/// Words that differ between systems.
#[derive(Clone, Copy, Debug)]
pub struct Wording {
    /// What the owner calls this device, as in "this PC".
    pub device: &'static str,
    /// Why they couldn't confirm something if the system has no way to ask them, such as "no PIN".
    pub nothing_to_confirm_with: &'static str,
    /// What to do about that.
    pub how_to_confirm: &'static str,
}

impl Wording {
    pub(crate) fn restart(self) -> String {
        format!("Restart this {}, then try again.", self.device)
    }

    pub(crate) fn check_clock(self) -> String {
        format!("Check the date and time on this {}.", self.device)
    }
}

/// Makes keys that never leave the system, and seals secrets with it.
pub trait Safe: Send + Sync {
    /// Makes new keys, which belong to this name. The folder is for a system that keeps them in files.
    fn make_keys(&self, folder: &Path, name: &str) -> Done<Arc<dyn Keys>>;
    /// Finds them again.
    fn open_keys(&self, folder: &Path, name: &str) -> Done<Arc<dyn Keys>>;
    /// Deletes them for good, whichever of them are there.
    fn destroy_keys(&self, folder: &Path, name: &str) -> Done;
    /// Encrypts a secret, so that only this app can open it, and only on this device. The name is where Bound keeps it.
    /// It never changes, so a system that can should seal it too. Then no secret can take the place of another.
    fn seal(&self, name: &str, secret: &[u8]) -> Done<Vec<u8>>;
    /// Opens it again. Fails if it was sealed with another name, where the system can tell.
    fn open(&self, name: &str, sealed: &[u8]) -> Done<Vec<u8>>;
    /// The owner is about to be asked to confirm something: the [`crate::AsksOwner`] with this number. This comes exactly
    /// once for each, before the screen can know of it, and then [`Safe::admin_done`] ends it. So if their yes comes late,
    /// when this is over or something else is asked, a safe can refuse it. It comes on the thread that decides.
    fn admin_asked(&self, _number: u32) {}
    /// What the owner was asked to confirm is over: it's done, it failed, they said no, or nobody waits for it any more.
    /// This comes exactly once after each time they're asked, and before they're asked again. [`Keys::sign_as_admin`]
    /// is only called in between. If their yes opened the key, this has to close it. It can come on any thread.
    fn admin_done(&self) {}
    /// How the owner's key is, out of the keys that were made or opened last. This never asks the owner. Only say that it's
    /// lost if that's certain: they're told to set up this device again. Nobody asks on a PC.
    fn owners_key(&self) -> OwnersKeyState {
        OwnersKeyState::There
    }
}

/// What a safe knows of the owner's key.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum OwnersKeyState {
    /// It's there, and the owner can open it. Also if there's none yet and one can be made.
    #[default]
    There,
    /// The phone has no screen lock now, so the owner can't open it, and none can be made.
    NoScreenLock,
    /// It's gone for good, or nothing can ever open it again.
    Lost,
    /// The safe can't tell now. What it said before still counts.
    Unknown,
}

/// This device's keys.
pub trait Keys: Send + Sync {
    /// Where they are, for the owner to read, such as "in Windows, in software".
    fn place(&self) -> String;
    /// Whether they're in secure hardware. The owner's other devices are told.
    fn in_hardware(&self) -> bool;
    /// The public ML-DSA-65 key that proves which device this is.
    fn signing_public(&self) -> Done<Vec<u8>>;
    /// The public ML-DSA-65 key that confirms changes for the owner.
    fn admin_public(&self) -> Done<Vec<u8>>;
    /// The public ML-KEM-768 key.
    fn ml_kem_public(&self) -> Done<Vec<u8>>;
    /// The public P-256 key, as an uncompressed point.
    fn point(&self) -> Done<Vec<u8>>;
    /// Signs for this device.
    fn sign(&self, message: &[u8]) -> Done<Vec<u8>>;
    /// Signs for the owner, who has just confirmed it. Fails with [`Failure::NotConfirmed`] if the key isn't open.
    /// Keys that were made after the owner was asked have to sign too.
    fn sign_as_admin(&self, message: &[u8]) -> Done<Vec<u8>>;
    /// Opens a secret that was made for the ML-KEM key.
    fn decapsulate(&self, share: &[u8]) -> Done<Vec<u8>>;
    /// The secret that the P-256 key shares with this point. Nothing if that isn't a point.
    fn agree(&self, point: &[u8]) -> Done<Option<Vec<u8>>>;
}

/// What the system does with files and connections.
pub trait System: Send + Sync {
    /// How much more the owner may put on the disk that has this folder, if that's known.
    fn free_space(&self, folder: &Path) -> Option<u64>;
    /// Has the system warn before it opens a file that came from elsewhere. Also fine where it can't.
    fn mark_as_downloaded(&self, file: &Path) -> io::Result<()>;
    /// Keeps a folder out of sight. It doesn't matter if that isn't possible.
    fn hide(&self, folder: &Path);
    /// Makes a folder that only the owner can open. Fails if there's one already.
    fn private_folder(&self, folder: &Path) -> io::Result<()>;
    /// Gives something that was moved here, and all that's in it, the rights of the folder that it's in now.
    fn inherit_rights(&self, moved: &Path);
    /// Ends a connection at once, also for threads that wait for it.
    fn cut_off(&self, stream: &TcpStream);
}

/// Makes requests with the system's TLS, certificates and proxy settings. It follows no redirects, and sends no
/// cookies or passwords. Many threads use it at the same time.
pub trait Carrier: Send + Sync {
    /// Begins a request. If the body is short, it's all here. If not, it comes in pieces.
    fn open(&self, head: &Head, body: Vec<u8>) -> io::Result<Box<dyn Exchange>>;
}

/// One request and its answer. Each call waits until it's done.
pub trait Exchange {
    /// What ends this from another thread, whatever it waits for.
    fn wake(&self) -> io::Result<Box<dyn FnOnce() + Send>>;
    /// Sends the head, and the body it was opened with.
    fn send(&mut self) -> io::Result<()>;
    /// Sends the next piece of the body.
    fn write(&mut self, piece: Vec<u8>) -> io::Result<()>;
    /// The status, and how long the body is, if that's known.
    fn answer(&mut self) -> io::Result<(u16, Option<u64>)>;
    /// Some of the body. Nothing once that's over.
    fn read(&mut self) -> io::Result<Vec<u8>>;
}

/// Where a device nearby is. It changes this regularly.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Place {
    /// Its Bluetooth address, or another number that only this device has now.
    pub address: u64,
    /// Which kind of address that is, as the system counts.
    pub kind: i32,
}

/// Hears which services are advertised nearby, and where.
pub type Found = Box<dyn Fn(Place, [u8; 16]) + Send + Sync>;
/// Hears why looking ended by itself.
pub type Failed = Box<dyn Fn(Failure) + Send + Sync>;

/// Looks until it's dropped.
pub trait Watch: Send {}

/// Bluetooth Low Energy, for a device that connects to others. It decides nothing, and its errors never say which device
/// it was. Both calls can take long, and come on threads of their own.
pub trait Radio: Send + Sync {
    /// Says which services are advertised nearby, again and again. Connects to nothing.
    fn look(&self, found: Found, failed: Failed) -> Done<Box<dyn Watch>>;
    /// Connects to a device and listens to its stream. What it says goes to the inbox.
    fn connect(&self, place: &Place, service: [u8; 16], inbox: Arc<Inbox>) -> Done<Box<dyn Line>>;
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use std::fs;

    /// What the system says about who can open this, without its name.
    fn rights(path: &std::path::Path) -> String {
        #[cfg(windows)]
        {
            let said = std::process::Command::new("icacls").arg(path).output().unwrap().stdout;
            String::from_utf8_lossy(&said).replace(&*path.to_string_lossy(), "").split_whitespace().collect::<Vec<_>>().join(" ")
        }
        #[cfg(not(windows))]
        {
            use std::os::unix::fs::PermissionsExt;
            format!("{:o}", fs::metadata(path).unwrap().permissions().mode() & 0o777)
        }
    }

    #[test]
    fn a_private_folder_is_the_owners_until_it_moves() {
        let system = crate::tests::platform().system;
        let here = std::env::temp_dir().join(format!("bound-rights-{}", std::process::id()));
        let (private, moved, usual) = (here.join("private"), here.join("moved"), here.join("usual"));
        fs::create_dir_all(&usual).unwrap();
        fs::write(usual.join("a"), "a").unwrap();
        system.private_folder(&private).unwrap();
        // It's never somebody else's.
        assert!(system.private_folder(&private).is_err());
        let alone = rights(&private);
        // Windows marks what comes from the folder above with an I.
        assert!(if cfg!(windows) { !alone.contains("(I)") } else { alone == "700" }, "{alone}");
        assert_ne!(alone, rights(&usual));

        fs::create_dir(private.join("folder")).unwrap();
        fs::write(private.join("folder/a"), "a").unwrap();
        if cfg!(windows) {
            assert_ne!(rights(&private.join("folder/a")), rights(&usual.join("a")));
        }
        fs::rename(private.join("folder"), &moved).unwrap();
        system.inherit_rights(&moved);
        // Who can do what is the same. Windows marks only some of it as coming from above.
        let same = |path: &std::path::Path| rights(path).replace("(I)", "");
        assert_eq!((same(&moved), same(&moved.join("a"))), (same(&usual), same(&usual.join("a"))));
        fs::remove_dir_all(here).unwrap();
    }
}

//! LATER: `bound-android` takes its place. Until then, this lets the screens be tried: keys are in a plain file, and
//! there's no TLS and no Bluetooth. Nobody gets this as an app.
use std::{
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

use bound_engine::platform::{Done, Kept, Keys, OwnersKeyState, Phone, Photos, Platform, Safe, Wording};
pub use bound_engine::*;

uniffi::setup_scaffolding!();

/// The phone's photo library, as `bound_engine::platform::Photos` explains it.
#[uniffi::export(with_foreign)]
pub trait PhotoLibrary: Send + Sync {
    /// Makes an empty entry, or nothing if the library never takes such a file.
    fn begin(&self, name: String, media_type: String) -> Option<String>;
    /// Copies a file there and shows it.
    fn finish(&self, place: String, file: String) -> bool;
    /// Whether everybody sees an entry, or nobody yet. Nothing if it isn't there.
    fn is_there(&self, place: String) -> Option<bool>;
    /// Deletes an entry that isn't finished.
    fn discard(&self, place: String);
}

/// The phone's screen lock.
#[uniffi::export(with_foreign)]
pub trait ScreenLock: Send + Sync {
    /// Whether there's one now.
    fn is_there(&self) -> bool;
}

/// Loses the owner's key the way Android does, but only until Bound starts again.
struct Loses {
    safe: Arc<dyn Safe>,
    lock: Arc<dyn ScreenLock>,
    is_lost: AtomicBool,
}

impl Safe for Loses {
    fn make_keys(&self, folder: &Path, name: &str) -> Done<Arc<dyn Keys>> {
        self.is_lost.store(false, Ordering::Relaxed);
        self.safe.make_keys(folder, name)
    }
    fn open_keys(&self, folder: &Path, name: &str) -> Done<Arc<dyn Keys>> {
        self.safe.open_keys(folder, name)
    }
    fn destroy_keys(&self, folder: &Path, name: &str) -> Done {
        self.safe.destroy_keys(folder, name)
    }
    fn seal(&self, name: &str, secret: &[u8]) -> Done<Vec<u8>> {
        self.safe.seal(name, secret)
    }
    fn open(&self, name: &str, sealed: &[u8]) -> Done<Vec<u8>> {
        self.safe.open(name, sealed)
    }
    fn owners_key(&self) -> OwnersKeyState {
        if !self.lock.is_there() {
            self.is_lost.store(true, Ordering::Relaxed);
            return OwnersKeyState::NoScreenLock;
        }
        if !self.is_lost.load(Ordering::Relaxed) {
            return OwnersKeyState::There;
        }
        OwnersKeyState::Lost { why: "Its screen lock was removed, and Android then deleted the key for that." }
    }
}

struct Asks(Arc<dyn PhotoLibrary>);

impl Photos for Asks {
    fn begin(&self, name: &str, media_type: &str) -> Done<Option<String>> {
        Ok(self.0.begin(name.into(), media_type.into()))
    }
    fn finish(&self, place: &str, file: &str) -> Done<bool> {
        Ok(self.0.finish(place.into(), file.into()))
    }
    fn state(&self, place: &str) -> Done<Kept> {
        Ok(match self.0.is_there(place.into()) {
            Some(true) => Kept::There,
            Some(false) => Kept::Unfinished,
            None => Kept::Gone,
        })
    }
    fn discard(&self, place: &str) -> Done {
        self.0.discard(place.into());
        Ok(())
    }
}

/// Keeps everything in `folder`, and saves files in `received`.
#[uniffi::export]
pub fn start(
    folder: String,
    received: String,
    screen: Arc<dyn Screen>,
    photos: Arc<dyn PhotoLibrary>,
    lock: Arc<dyn ScreenLock>,
    scans: bool,
    is_metered: bool,
) -> Result<Arc<Engine>, EngineError> {
    let others = bound_stand_ins::platform();
    let platform = Platform {
        wording: Wording {
            device: "phone",
            nothing_to_confirm_with: "no screen lock",
            how_to_confirm: "Set up a screen lock in Android's settings, then try again.",
        },
        phone: Some(Phone {
            scans,
            is_metered,
            cellular: Arc::new(Vec::new),
            photos: Arc::new(Asks(photos)),
        }),
        safe: Arc::new(Loses { safe: others.safe, lock, is_lost: AtomicBool::new(false) }),
        ..others
    };
    Engine::start(folder, received, screen, platform)
}

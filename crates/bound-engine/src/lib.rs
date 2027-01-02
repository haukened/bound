//! Everything of the apps for Windows and Android below their screens: it looks after the keys, finds the owner's
//! devices, adds them, and sends and saves files.
//!
//! A screen gets a [`Shown`] whenever something changed, and says what the owner wants with an [`Act`]. It needs
//! nothing else of Bound, and holds no rules. All of them are on one thread here.
//!
//! What only the system can do is behind the traits in [`platform`].
#[cfg(test)]
extern crate self as bound_engine;

mod adding;
mod bluetooth;
mod carrier;
mod cellular;
mod code;
mod conflict;
mod deletion;
mod failure;
mod files;
mod hellos;
mod idle;
mod log;
mod menu;
mod near;
mod net;
mod notices;
mod owner;
mod owners_key;
mod people;
mod photos;
pub mod platform;
mod push;
mod recover;
mod relay;
mod secrets;
mod settings;
mod shown;
#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests;
mod their_relays;
mod vault;
mod web;
mod work;

use std::{
    fmt,
    path::PathBuf,
    sync::{
        Arc, Mutex, PoisonError,
        mpsc::{self, SyncSender, channel},
    },
    time::Duration,
};

pub use code::*;
use net::{Event, on_a_thread};
use platform::Platform;
pub use shown::*;
use work::{Asked, Asks, Own, Work};

uniffi::setup_scaffolding!();

/// Hears that something changed. It's called on another thread than the screen's, and has to return at once.
#[uniffi::export(with_foreign)]
pub trait Screen: Send + Sync {
    /// Look at `Engine::shown` again.
    fn changed(&self);
    /// Have the system tell the owner this. It takes the place of any other about the same file.
    fn tell(&self, notice: Notice);
    /// Take back what the system told them about a file that they got.
    fn take_back(&self, file: Vec<u8>);
}

/// Bound on this device.
#[derive(uniffi::Object)]
pub struct Engine {
    shown: Arc<Mutex<Shown>>,
    events: SyncSender<Event<Own>>,
    asks: Asks,
    proof: String,
    /// Nothing comes here, but it breaks once everything has ended.
    end: Mutex<mpsc::Receiver<()>>,
}

/// How long the last words to other devices may take.
const LONGEST_GOODBYE: Duration = Duration::from_secs(5);

/// Why Bound can't start.
#[derive(Debug, uniffi::Error)]
pub enum EngineError {
    /// Its folder can't be used.
    CannotStart {
        /// What the system said.
        reason: String,
    },
}

impl fmt::Display for EngineError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Self::CannotStart { reason } = self;
        f.write_str(reason)
    }
}

impl std::error::Error for EngineError {}

/// Whether a device can have this name.
#[uniffi::export]
pub fn is_usable(name: String) -> bool {
    bound_ffi::is_usable_name(name)
}

/// Whether these can be the 24 recovery words, without asking anyone.
#[uniffi::export]
pub fn are_recovery_words(words: String) -> bool {
    bound_ffi::are_recovery_words(&words)
}

#[uniffi::export]
impl Engine {
    /// What to show now.
    pub fn shown(&self) -> Shown {
        self.shown.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }

    /// Whether this is from a notice that Bound showed since it started, so that the owner did choose what came with it.
    pub fn is_own(&self, proof: String) -> bool {
        proof == self.proof
    }

    /// Does what the owner wants. What comes of it is in `shown` a little later.
    pub fn act(&self, act: Act) {
        self.ask(Asked::Act(act));
    }

    /// Says goodbye to the other devices, and returns when that's done, or soon if it can't be.
    pub fn stop(&self) {
        self.ask(Asked::Stop);
        let _: Result<(), _> = self.end.lock().unwrap_or_else(PoisonError::into_inner).recv_timeout(LONGEST_GOODBYE);
    }
}

impl Engine {
    /// Keeps everything in `folder`, and saves files in `received` until the owner chooses another. Makes both once
    /// they're needed. `received` may be full of other files, and Bound touches none of them. The app for each system calls
    /// this with what it has.
    pub fn start(folder: String, received: String, screen: Arc<dyn Screen>, platform: Platform) -> Result<Arc<Self>, EngineError> {
        let shown = Arc::new(Mutex::new(Shown::default()));
        let mut work = Work::new(PathBuf::from(folder), PathBuf::from(received), shown.clone(), screen, platform)
            .map_err(|error| EngineError::CannotStart { reason: error.to_string() })?;
        let (events, asks, proof) = (work.net.events(), work.asks.clone(), work.notices.proof.clone());
        let (ending, end) = channel();
        let started = on_a_thread(move || {
            work.run();
            drop(work);
            drop(ending);
        });
        started.map_err(|error| EngineError::CannotStart { reason: error.to_string() })?;
        Ok(Arc::new(Self { shown, events, asks, proof, end: Mutex::new(end) }))
    }

    /// Never waits, as the window does meanwhile.
    fn ask(&self, asked: Asked) {
        self.asks.lock().unwrap_or_else(PoisonError::into_inner).push_back(asked);
        // If there's no room, what's there already has the other thread look.
        let _ = self.events.try_send(Event::Own(Own::Look));
    }
}

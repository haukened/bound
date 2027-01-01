//! Everything of the Windows app below its screens: it holds the keys, finds the owner's devices, adds them, and
//! sends and saves files.
//!
//! A screen gets a [`Shown`] whenever something changed, and says what the owner wants with an [`Act`]. It needs
//! nothing else of Bound, and holds no rules. All of them are on one thread here.
mod adding;
mod bluetooth;
mod carrier;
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
mod people;
#[cfg_attr(all(windows, not(test)), path = "radio_windows.rs")]
#[cfg_attr(any(not(windows), test), path = "radio_elsewhere.rs")]
mod radio;
mod recover;
mod relay;
mod secrets;
mod settings;
mod shown;
#[allow(missing_docs)]
mod system;
mod their_relays;
mod vault;
mod web;
mod work;

use std::{
    fmt,
    path::PathBuf,
    sync::{Arc, Mutex, PoisonError, mpsc::SyncSender},
    thread,
};

pub use code::*;
use net::Event;
pub use shown::*;
use work::{Own, Work};

uniffi::setup_scaffolding!();

/// Hears that something changed. It's called on another thread than the screen's, and has to return at once.
#[uniffi::export(with_foreign)]
pub trait Screen: Send + Sync {
    /// Look at `Engine::shown` again.
    fn changed(&self);
    /// Have Windows tell the owner this. It takes the place of any other about the same file.
    fn tell(&self, notice: Notice);
    /// Take back what Windows told them about a file that they got.
    fn take_back(&self, file: Vec<u8>);
}

/// Bound on this PC.
#[derive(uniffi::Object)]
pub struct Engine {
    shown: Arc<Mutex<Shown>>,
    events: SyncSender<Event<Own>>,
    thread: Mutex<Option<thread::JoinHandle<()>>>,
}

/// Why Bound can't start.
#[derive(Debug, uniffi::Error)]
pub enum EngineError {
    /// Its folder can't be used.
    CannotStart {
        /// What Windows said.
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
    /// Keeps everything in `folder`, and saves files in `received` until the owner chooses another. Makes both.
    #[uniffi::constructor]
    pub fn start(folder: String, received: String, screen: Arc<dyn Screen>) -> Result<Arc<Self>, EngineError> {
        let shown = Arc::new(Mutex::new(Shown::default()));
        let mut work = Work::new(PathBuf::from(folder), PathBuf::from(received), shown.clone(), screen)
            .map_err(|error| EngineError::CannotStart { reason: error.to_string() })?;
        let events = work.net.events();
        let thread = thread::spawn(move || work.run());
        Ok(Arc::new(Self { shown, events, thread: Mutex::new(Some(thread)) }))
    }

    /// What to show now.
    pub fn shown(&self) -> Shown {
        self.shown.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }

    /// Does what the owner wants. What comes of it is in `shown` a little later.
    pub fn act(&self, act: Act) {
        let _ = self.events.send(Event::Own(Own::Act(act)));
    }

    /// Says goodbye to the other devices, and returns when that's done.
    pub fn stop(&self) {
        let _ = self.events.send(Event::Own(Own::Stop));
        if let Some(thread) = self.thread.lock().unwrap_or_else(PoisonError::into_inner).take() {
            let _ = thread.join();
        }
    }
}

//! What a Windows app does below its screens: it holds the keys, finds the owner's devices on the network, adds
//! them with eight typed digits, and sends files both ways.
//!
//! A screen gets a [`Shown`] whenever something changed, and calls the methods of [`Engine`]. It needs nothing
//! else of Bound. All the work is on one thread here.
//!
//! This is for trying that out, not for use: it keeps some secrets in plain files.
mod device;
#[cfg_attr(windows, path = "keys_windows.rs")]
#[cfg_attr(not(windows), path = "keys_elsewhere.rs")]
mod keys;
mod net;
mod work;

use std::{
    path::PathBuf,
    sync::{Arc, Mutex, PoisonError, mpsc::SyncSender},
    thread,
};

use device::Device;
use net::{Event, Net};
use work::{Asked, Work};

uniffi::setup_scaffolding!();

/// Hears that something changed. It's called on another thread than the screen's, and has to return at once.
#[uniffi::export(with_foreign)]
pub trait Screen: Send + Sync {
    fn changed(&self);
}

/// Everything that a screen shows.
#[derive(Clone, Debug, Default, PartialEq, uniffi::Record)]
pub struct Shown {
    /// Whether this device belongs to an owner.
    pub is_set_up: bool,
    /// Where its keys are.
    pub key_place: String,
    pub devices: Vec<ShownDevice>,
    /// Newest first.
    pub files: Vec<ShownFile>,
    /// Only while a device is being added.
    pub adding: Option<Adding>,
    /// What went wrong last.
    pub problem: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct ShownDevice {
    pub id: Vec<u8>,
    pub name: String,
    pub is_this_device: bool,
    pub is_nearby: bool,
}

#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct ShownFile {
    pub id: Vec<u8>,
    pub name: String,
    pub is_sending: bool,
    pub device: String,
    pub size: u64,
    /// How much of it is there.
    pub done: u64,
    pub state: FileState,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum FileState {
    Waiting,
    Moving,
    Done,
    Failed,
}

/// How far adding a device is.
#[derive(Clone, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum Adding {
    /// The other device has to type these.
    Digits { code: String },
    /// The digits are typed here, and the other device isn't found yet.
    Looking,
    /// Is this the device? Call `answer`.
    Asking { name: String },
    /// The other device has to agree.
    WaitingFor { name: String },
}

/// Bound on this device.
#[derive(uniffi::Object)]
pub struct Engine {
    shown: Arc<Mutex<Shown>>,
    asked: SyncSender<Event<Asked>>,
    thread: Mutex<Option<thread::JoinHandle<()>>>,
}

#[derive(Debug, uniffi::Error)]
pub enum EngineError {
    CannotStart { reason: String },
}

impl std::fmt::Display for EngineError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let Self::CannotStart { reason } = self;
        f.write_str(reason)
    }
}

impl std::error::Error for EngineError {}

#[uniffi::export]
impl Engine {
    /// Keeps everything in this folder, and makes it.
    #[uniffi::constructor]
    pub fn start(folder: String, screen: Arc<dyn Screen>) -> Result<Arc<Self>, EngineError> {
        let cannot = |reason| EngineError::CannotStart { reason };
        let device = Device::open(&PathBuf::from(folder)).map_err(cannot)?;
        let net = Net::new().map_err(cannot)?;
        let (shown, asked) = (Arc::new(Mutex::new(Shown::default())), net.events());
        let mut work = Work::new(device, net, shown.clone(), screen).map_err(cannot)?;
        let thread = thread::spawn(move || work.run());
        Ok(Arc::new(Self { shown, asked, thread: Mutex::new(Some(thread)) }))
    }

    pub fn shown(&self) -> Shown {
        self.shown.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }

    /// Starts an identity with this device as its first.
    pub fn set_up(&self, name: String) {
        self.ask(Asked::SetUp(name));
    }

    /// Shows digits to type on the other device. A device that isn't set up needs a name, and joins the other
    /// one's owner.
    pub fn show_digits(&self, name: String) {
        self.ask(Asked::ShowDigits(name));
    }

    /// Adds the device that shows these digits, or joins it.
    pub fn type_digits(&self, digits: String, name: String) {
        self.ask(Asked::TypeDigits(digits, name));
    }

    /// Whether the device that was found is the right one.
    pub fn answer(&self, is_right: bool) {
        self.ask(Asked::Answer(is_right));
    }

    pub fn stop_adding(&self) {
        self.ask(Asked::StopAdding);
    }

    /// Encrypts a file for a device, and sends it once that's nearby.
    pub fn send(&self, device: Vec<u8>, path: String) {
        self.ask(Asked::Send(device, path));
    }

    /// Looks for the other devices at once, after the PC was asleep.
    pub fn wake(&self) {
        self.ask(Asked::Wake);
    }

    /// Says goodbye to the other devices, and returns when that's done.
    pub fn stop(&self) {
        self.ask(Asked::Stop);
        if let Some(thread) = self.thread.lock().unwrap_or_else(PoisonError::into_inner).take() {
            let _ = thread.join();
        }
    }
}

impl Engine {
    fn ask(&self, asked: Asked) {
        let _ = self.asked.send(Event::Asked(asked));
    }
}

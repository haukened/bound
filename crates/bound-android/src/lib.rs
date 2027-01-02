//! The engine for the Android app, with what only Android can do. What decides anything is in `bound-engine`.
mod keys;
mod photos;
mod radio;
mod system;
mod web;

use std::sync::{Arc, Mutex, PoisonError};

use bound_engine::platform::{Phone, Platform, Wording};
pub use bound_engine::*;

pub use crate::{
    keys::{Agreed, AndroidSafe, KeyPlace, Keystore, Made, OwnersFile, OwnersKey, OwnersLockState},
    photos::{NoPhotos, PhotoLibrary, PhotoState},
    radio::{Bluetooth, Connection, Heard, NoBluetooth, Search, Seen},
    web::{Answered, Asked, Header, NoAnswer, Request, Requests},
};

uniffi::setup_scaffolding!();

/// Which network interfaces are cellular. The app keeps it current, and the engine reads it whenever it needs to.
#[derive(Default, uniffi::Object)]
pub struct Cellular(Mutex<Vec<String>>);

#[uniffi::export]
impl Cellular {
    /// None yet.
    #[uniffi::constructor]
    pub fn new() -> Arc<Self> {
        Arc::default()
    }

    /// Sets all of them, as Android names them.
    pub fn set(&self, names: Vec<String>) {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = names;
    }
}

impl Cellular {
    /// On a network that only has IPv6, Android adds an interface for IPv4, and doesn't tell apps. Its name is "v4-" and
    /// that of the real one.
    fn names(&self) -> Vec<String> {
        let names = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        names.iter().flat_map(|name| [name.clone(), format!("v4-{name}")]).collect()
    }
}

/// What the engine needs from the app.
#[derive(uniffi::Record)]
pub struct FromApp {
    /// The keys.
    pub safe: Arc<AndroidSafe>,
    /// Requests to relays.
    pub requests: Arc<dyn Requests>,
    /// Photos and videos.
    pub photos: Arc<dyn PhotoLibrary>,
    /// Bluetooth.
    pub bluetooth: Arc<dyn Bluetooth>,
    /// Which networks are cellular.
    pub cellular: Arc<Cellular>,
    /// Whether the phone has a camera for codes.
    pub scans: bool,
    /// Whether the phone is on a metered network now. Later, `Act::Metered` says so.
    pub is_metered: bool,
}

/// Keeps everything in `folder`, which only Bound can read, and saves files in `received`.
#[uniffi::export]
pub fn start(folder: String, received: String, screen: Arc<dyn Screen>, app: FromApp) -> Result<Arc<Engine>, EngineError> {
    let FromApp { safe, requests, photos, bluetooth, cellular, scans, is_metered } = app;
    let platform = Platform {
        wording: Wording {
            device: "phone",
            nothing_to_confirm_with: "no screen lock",
            how_to_confirm: "Set up a screen lock in Android's settings, then try again.",
        },
        safe,
        system: Arc::new(system::AndroidSystem),
        carrier: Arc::new(move || Ok(Box::new(web::ByAndroid(requests.clone())))),
        radio: Arc::new(radio::ByApp(bluetooth)),
        phone: Some(Phone {
            scans,
            is_metered,
            cellular: Arc::new(move || cellular.names()),
            photos: Arc::new(photos::InLibrary(photos)),
        }),
    };
    Engine::start(folder, received, screen, platform)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cellular_interfaces_have_a_second_name() {
        let cellular = Cellular::new();
        assert!(cellular.names().is_empty());
        cellular.set(vec!["rmnet1".into()]);
        assert_eq!(cellular.names(), ["rmnet1", "v4-rmnet1"]);
    }
}

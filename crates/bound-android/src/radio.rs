//! Bluetooth, through the app. What's said over it is up to the engine.
use std::sync::Arc;

use bound_engine::platform::{Done, Failed, Failure, Found, Inbox, Line, Place, Radio, Watch};

/// Why Bluetooth can't be used. It's in the log, so it never says which device it was.
#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Error)]
pub enum NoBluetooth {
    /// This phone has none.
    Missing,
    /// It's off.
    Off,
    /// The owner hasn't allowed it.
    NotAllowed,
    /// The other device didn't answer in time.
    Slow,
    /// The other device isn't what it seemed.
    NoService,
    /// Android says no more than a number.
    Failed {
        /// The number.
        code: u32,
    },
}

impl std::fmt::Display for NoBluetooth {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{self:?}")
    }
}

impl std::error::Error for NoBluetooth {}

impl From<uniffi::UnexpectedUniFFICallbackError> for NoBluetooth {
    fn from(_: uniffi::UnexpectedUniFFICallbackError) -> Self {
        Self::Failed { code: 0 }
    }
}

impl From<NoBluetooth> for Failure {
    fn from(why: NoBluetooth) -> Self {
        let what = match why {
            NoBluetooth::Missing => "bluetooth missing",
            NoBluetooth::Off => "bluetooth off",
            NoBluetooth::NotAllowed => "bluetooth not allowed",
            NoBluetooth::Slow => "bluetooth slow",
            NoBluetooth::NoService => "bluetooth no service",
            NoBluetooth::Failed { code } => return Self::Other("bluetooth", Some(code)),
        };
        Self::Other(what, None)
    }
}

/// Bluetooth Low Energy. Each call can take long.
#[uniffi::export(with_foreign)]
pub trait Bluetooth: Send + Sync {
    /// Looks for devices until it's ended.
    fn look(&self, seen: Arc<Seen>) -> Result<Arc<dyn Search>, NoBluetooth>;
    /// Connects to a device that was seen, and listens to the stream of its service.
    fn connect(&self, address: u64, service: Vec<u8>, heard: Arc<Heard>) -> Result<Arc<dyn Connection>, NoBluetooth>;
}

/// Goes on until it's ended.
#[uniffi::export(with_foreign)]
pub trait Search: Send + Sync {
    /// Stops looking.
    fn end(&self);
}

/// A connection to one device.
#[uniffi::export(with_foreign)]
pub trait Connection: Send + Sync {
    /// How many bytes a value can have now.
    fn size(&self) -> u32;
    /// Returns once Android has room for the next value, or if it's to be answered, once the other device took it.
    /// `false` if the device is gone or refused.
    fn put(&self, value: Vec<u8>, is_answered: bool) -> bool;
    /// Hangs up.
    fn end(&self);
}

/// Takes what was seen.
#[derive(uniffi::Object)]
pub struct Seen {
    found: Found,
    failed: Failed,
}

#[uniffi::export]
impl Seen {
    /// A device at this address advertises these services. Each has 16 bytes.
    pub fn found(&self, address: u64, services: Vec<Vec<u8>>) {
        for service in services.into_iter().filter_map(|service| service.try_into().ok()) {
            (self.found)(Place { address, kind: 0 }, service);
        }
    }

    /// Android stopped looking.
    pub fn failed(&self, why: NoBluetooth) {
        (self.failed)(why.into());
    }
}

/// Takes what one device says.
#[derive(uniffi::Object)]
pub struct Heard(Arc<Inbox>);

#[uniffi::export]
impl Heard {
    /// It sent this value.
    pub fn arrived(&self, value: Vec<u8>) {
        self.0.arrived(&value);
    }

    /// It's gone.
    pub fn gone(&self) {
        self.0.end();
    }
}

/// Hands the engine's Bluetooth to the app.
pub struct ByApp(pub Arc<dyn Bluetooth>);

struct Searching(Arc<dyn Search>);

impl Watch for Searching {}

impl Drop for Searching {
    fn drop(&mut self) {
        self.0.end();
    }
}

struct Connected(Arc<dyn Connection>);

impl Drop for Connected {
    fn drop(&mut self) {
        self.0.end();
    }
}

impl Line for Connected {
    fn size(&self) -> usize {
        self.0.size() as usize
    }

    fn put(&self, value: &[u8], is_answered: bool) -> bool {
        self.0.put(value.into(), is_answered)
    }
}

impl Radio for ByApp {
    fn look(&self, found: Found, failed: Failed) -> Done<Box<dyn Watch>> {
        Ok(Box::new(Searching(self.0.look(Arc::new(Seen { found, failed }))?)))
    }

    fn connect(&self, place: &Place, service: [u8; 16], inbox: Arc<Inbox>) -> Done<Box<dyn Line>> {
        Ok(Box::new(Connected(self.0.connect(place.address, service.into(), Arc::new(Heard(inbox)))?)))
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use std::sync::Mutex;

    use super::*;

    #[derive(Default)]
    struct App {
        seen: Mutex<Option<Arc<Seen>>>,
        ended: Arc<Mutex<u32>>,
    }

    struct Ends(Arc<Mutex<u32>>);

    impl Search for Ends {
        fn end(&self) {
            *self.0.lock().unwrap() += 1;
        }
    }

    impl Bluetooth for App {
        fn look(&self, seen: Arc<Seen>) -> Result<Arc<dyn Search>, NoBluetooth> {
            *self.seen.lock().unwrap() = Some(seen);
            Ok(Arc::new(Ends(self.ended.clone())))
        }
        fn connect(&self, _: u64, _: Vec<u8>, _: Arc<Heard>) -> Result<Arc<dyn Connection>, NoBluetooth> {
            Err(NoBluetooth::Off)
        }
    }

    #[test]
    fn whoever_looks_hears_of_services_until_they_stop() {
        let (app, heard) = (Arc::new(App::default()), Arc::new(Mutex::new(vec![])));
        let (found, failed) = (heard.clone(), heard.clone());
        let looking = ByApp(app.clone()).look(
            Box::new(move |place, service| found.lock().unwrap().push(format!("{} {}", place.address, service[0]))),
            Box::new(move |why| failed.lock().unwrap().push(why.to_string())),
        );
        let seen = app.seen.lock().unwrap().take().unwrap();
        // One is no service at all.
        seen.found(7, vec![vec![1; 16], vec![2; 3], vec![3; 16]]);
        seen.failed(NoBluetooth::Failed { code: 6 });
        assert_eq!(*heard.lock().unwrap(), ["7 1", "7 3", "bluetooth 0x00000006"]);
        assert_eq!(*app.ended.lock().unwrap(), 0);
        drop(looking);
        assert_eq!(*app.ended.lock().unwrap(), 1);
    }
}

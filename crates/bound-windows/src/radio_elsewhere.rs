//! In place of Bluetooth, for trying out the rest: it joins devices in this process, and no others.
use std::{
    collections::BTreeMap,
    sync::{
        Arc, Mutex, MutexGuard, PoisonError, Weak,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    thread,
    time::Duration,
};

use crate::bluetooth::{Doors, Inbox, Line};

/// Those that are found now.
static AIR: Mutex<BTreeMap<u64, Showing>> = Mutex::new(BTreeMap::new());
static LAST: AtomicU64 = AtomicU64::new(0);
/// Whether there's no Bluetooth.
#[cfg(test)]
pub static IS_OFF: AtomicBool = AtomicBool::new(false);

struct Showing {
    service: [u8; 16],
    doors: Arc<Doors>,
    shown: Weak<Shown>,
}

pub struct Place {
    pub address: u64,
}

/// Looks until it's dropped.
pub struct Watch(Arc<AtomicBool>);

impl Drop for Watch {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

/// Is found until this and every line of it is dropped.
pub struct Shown(u64);

impl Drop for Shown {
    fn drop(&mut self) {
        air().remove(&self.0);
    }
}

fn air() -> MutexGuard<'static, BTreeMap<u64, Showing>> {
    AIR.lock().unwrap_or_else(PoisonError::into_inner)
}

fn check() -> Result<(), String> {
    #[cfg(test)]
    if IS_OFF.load(Ordering::Relaxed) {
        return Err("Bluetooth is off".into());
    }
    Ok(())
}

pub fn look(found: impl Fn(Place, [u8; 16]) + Send + Sync + 'static, _: impl Fn(String) + Send + Sync + 'static) -> Result<Watch, String> {
    check()?;
    let is_over = Arc::new(AtomicBool::new(false));
    let watch = Watch(is_over.clone());
    thread::spawn(move || {
        while !is_over.load(Ordering::Relaxed) {
            let all: Vec<_> = air().iter().map(|(address, showing)| (*address, showing.service)).collect();
            all.into_iter().for_each(|(address, service)| found(Place { address }, service));
            thread::sleep(Duration::from_millis(50));
        }
    });
    Ok(watch)
}

pub fn show(service: [u8; 16], doors: Arc<Doors>, _: impl Fn(String) + Send + Sync + 'static) -> Result<Arc<Shown>, String> {
    check()?;
    let address = LAST.fetch_add(1, Ordering::Relaxed) + 1;
    let shown = Arc::new(Shown(address));
    air().insert(address, Showing { service, doors, shown: Arc::downgrade(&shown) });
    Ok(shown)
}

pub fn connect(place: &Place, service: [u8; 16], inbox: Arc<Inbox>) -> Result<Box<dyn Line>, String> {
    let (doors, shown) = match air().get(&place.address) {
        Some(showing) if showing.service == service => (showing.doors.clone(), showing.shown.clone()),
        _ => return Err("not reached".into()),
    };
    let device = format!("device {}", LAST.fetch_add(1, Ordering::Relaxed));
    Ok(Box::new(ToServer { doors, shown, inbox, device }))
}

/// As long as most iPhones take.
const SIZE: usize = 182;

struct ToServer {
    doors: Arc<Doors>,
    shown: Weak<Shown>,
    inbox: Arc<Inbox>,
    device: String,
}

impl Drop for ToServer {
    fn drop(&mut self) {
        self.doors.keep(|device| device != self.device);
    }
}

impl Line for ToServer {
    fn size(&self) -> usize {
        SIZE
    }

    fn put(&self, value: &[u8], _: bool) -> bool {
        self.doors.wrote(&self.device, 0, value, || Some(Box::new(ToClient { _shown: self.shown.upgrade()?, inbox: self.inbox.clone() })))
    }
}

struct ToClient {
    _shown: Arc<Shown>,
    inbox: Arc<Inbox>,
}

impl Line for ToClient {
    fn size(&self) -> usize {
        SIZE
    }

    fn put(&self, value: &[u8], _: bool) -> bool {
        self.inbox.arrived(value);
        true
    }
}

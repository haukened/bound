//! In place of Bluetooth, for trying out the rest. Only tests have a device there that advertises.
use std::{
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::Duration,
};

use crate::{
    bluetooth::{Inbox, Line, Stream},
    failure::{Done, Failure},
};

/// Those that are found now.
static AIR: Mutex<Vec<Showing>> = Mutex::new(vec![]);
/// Whether there's no Bluetooth.
#[cfg(test)]
pub static IS_OFF: AtomicBool = AtomicBool::new(false);

struct Showing {
    service: [u8; 16],
    opened: Box<dyn Fn(Stream) + Send>,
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

fn air() -> MutexGuard<'static, Vec<Showing>> {
    AIR.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Has a device advertise this, in place of any before, and take every stream.
#[cfg_attr(not(test), expect(dead_code, reason = "Only for tests"))]
pub fn advertise(service: [u8; 16], opened: impl Fn(Stream) + Send + 'static) {
    *air() = vec![Showing { service, opened: Box::new(opened) }];
}

pub fn look(found: impl Fn(Place, [u8; 16]) + Send + Sync + 'static, _: impl Fn(Failure) + Send + Sync + 'static) -> Done<Watch> {
    #[cfg(test)]
    if IS_OFF.load(Ordering::Relaxed) {
        return Err(Failure::Other("bluetooth off", None));
    }
    let is_over = Arc::new(AtomicBool::new(false));
    let watch = Watch(is_over.clone());
    thread::spawn(move || {
        while !is_over.load(Ordering::Relaxed) {
            let all: Vec<_> = air().iter().map(|showing| showing.service).collect();
            (0..).zip(all).for_each(|(address, service)| found(Place { address }, service));
            thread::sleep(Duration::from_millis(50));
        }
    });
    Ok(watch)
}

pub fn connect(_: &Place, service: [u8; 16], inbox: Arc<Inbox>) -> Done<Box<dyn Line>> {
    let air = air();
    let showing = air.iter().find(|showing| showing.service == service).ok_or(Failure::Other("bluetooth not reached", None))?;
    let (there, stream) = Stream::answer(&inbox, Box::new(Wire(inbox.clone())));
    (showing.opened)(stream);
    Ok(Box::new(Wire(there)))
}

/// As long as most iPhones take.
const SIZE: usize = 182;

struct Wire(Arc<Inbox>);

impl Drop for Wire {
    fn drop(&mut self) {
        self.0.end();
    }
}

impl Line for Wire {
    fn size(&self) -> usize {
        SIZE
    }

    fn put(&self, value: &[u8], is_answered: bool) -> bool {
        // Only the beginning is, and this agrees to all.
        if !is_answered {
            self.0.arrived(value);
        }
        true
    }
}

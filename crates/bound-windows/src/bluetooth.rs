//! Adding a device or a person over Bluetooth, without the radio itself. "A stream in pieces" in
//! docs/protocol.md says how. `Pieces.swift` has the same rules.
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{
        Arc, Condvar, Mutex, MutexGuard, PoisonError,
        mpsc::{Receiver, SyncSender, sync_channel},
    },
    thread,
    time::Duration,
};

use crate::{
    adding::{Link, Visit},
    failure::Done,
    net::{Event, attached_networks},
    radio::{self, Place},
    shown::{AddingStep, Entry, Problem},
    work::{Own, Then, Work},
};

/// The longest value that Bluetooth allows. Most connections take less.
const LONGEST: usize = 512;
/// What comes before the bytes: the kind, the stream's number and the piece's.
const EXTRA: usize = 3;
const BEGIN: u8 = 0;
const BYTES: u8 = 1;
const END: u8 = 2;
const ROOM: u8 = 3;

/// The room for pieces at first. They're 4 KiB at most, which is what strangers get.
const FIRST_ROOM: u8 = 8;
/// The room once more than that has come, and the most that another device can give.
const MOST_ROOM: u8 = 32;
/// Whoever has no room for that long is gone.
const STALLED: Duration = Duration::from_secs(10);

/// Fewer than the core takes, so that strangers on Bluetooth leave room for the network.
const MOST: usize = 4;
/// The most devices to connect to. Anyone can advertise the same service.
const MOST_NEARBY: usize = 8;

/// The numbers count the pieces with bytes, and the end. After 255 comes 0.
#[derive(Debug, PartialEq, Eq)]
enum Piece<'a> {
    /// The connecting device's first. Whatever it said before is over.
    Begin,
    /// The next bytes.
    Bytes(u8, &'a [u8]),
    /// The sender says nothing more.
    End(u8),
    /// The sender has room for the pieces before this number.
    Room(u8),
}

/// The stream's number and the piece, or nothing if it's anything else.
fn read(value: &[u8]) -> Option<(u8, Piece<'_>)> {
    match value {
        _ if value.len() > LONGEST => None,
        [BEGIN, stream, 0] => Some((*stream, Piece::Begin)),
        [BYTES, stream, number, bytes @ ..] if !bytes.is_empty() => Some((*stream, Piece::Bytes(*number, bytes))),
        [END, stream, number] => Some((*stream, Piece::End(*number))),
        [ROOM, stream, number] => Some((*stream, Piece::Room(*number))),
        _ => None,
    }
}

impl Piece<'_> {
    fn value(&self, stream: u8) -> Vec<u8> {
        let (kind, number, bytes) = match *self {
            Self::Begin => (BEGIN, 0, &[][..]),
            Self::Bytes(number, bytes) => (BYTES, number, bytes),
            Self::End(number) => (END, number, &[][..]),
            Self::Room(number) => (ROOM, number, &[][..]),
        };
        [&[kind, stream, number], bytes].concat()
    }
}

/// How values get to one other device. Dropping it hangs up.
pub trait Line: Send + Sync {
    /// How long a value can be now.
    fn size(&self) -> usize;
    /// Returns once the system has room for the next value, or `false` if the device is gone. With `is_answered`,
    /// it returns once the other device has agreed, or `false` if it refused.
    fn put(&self, value: &[u8], is_answered: bool) -> bool;
}

/// What both directions of one stream know. A piece that's lost, repeated or out of order ends it, and the session
/// goes on over a new one.
pub struct Inbox {
    stream: u8,
    state: Mutex<State>,
    changed: Condvar,
}

struct State {
    /// Where the bytes go, until the stream is over.
    bytes: Option<SyncSender<Vec<u8>>>,
    /// The next piece's number, and the first that the other device has no room for.
    sent: u8,
    allowed: u8,
    /// The same for what comes.
    came: u8,
    given: u8,
    /// Whether the other device said that this is the end.
    was_told: bool,
}

impl Inbox {
    fn new(stream: u8) -> (Arc<Self>, Receiver<Vec<u8>>) {
        let (bytes, arriving) = sync_channel(MOST_ROOM.into());
        let state = State { bytes: Some(bytes), sent: 0, allowed: FIRST_ROOM, came: 0, given: FIRST_ROOM, was_told: false };
        (Arc::new(Self { stream, state: Mutex::new(state), changed: Condvar::new() }), arriving)
    }

    /// The device that this one connected to sent this.
    pub fn arrived(&self, value: &[u8]) {
        match read(value) {
            // The stream before may still have something to say.
            Some((stream, _)) if stream != self.stream => {}
            Some((_, piece)) => self.take(&piece),
            None => self.end(),
        }
    }

    /// Never waits, whatever a stranger sends.
    fn take(&self, piece: &Piece<'_>) {
        let mut state = self.lock();
        let goes_on = match *piece {
            Piece::Bytes(number, new) if number == state.came && number != state.given => {
                state.came = number.wrapping_add(1);
                state.bytes.as_ref().is_some_and(|bytes| bytes.try_send(new.to_vec()).is_ok())
            }
            // Always more than before.
            Piece::Room(number) if (state.allowed.wrapping_sub(state.sent) + 1..=MOST_ROOM).contains(&number.wrapping_sub(state.sent)) => {
                state.allowed = number;
                true
            }
            Piece::End(_) => {
                state.was_told = true;
                false
            }
            _ => false,
        };
        if !goes_on {
            state.bytes = None;
        }
        self.changed.notify_all();
    }

    /// Nothing more comes or goes.
    pub fn end(&self) {
        self.lock().bytes = None;
        self.changed.notify_all();
    }

    fn is_over(&self) -> bool {
        self.lock().bytes.is_none()
    }

    /// The next piece's number, once the other device has room for it.
    fn next(&self) -> Option<u8> {
        let waits = |state: &mut State| state.bytes.is_some() && state.sent == state.allowed;
        let (mut state, _) = self.changed.wait_timeout_while(self.lock(), STALLED, waits).unwrap_or_else(PoisonError::into_inner);
        if state.bytes.is_none() || state.sent == state.allowed {
            return None;
        }
        let number = state.sent;
        state.sent = number.wrapping_add(1);
        Some(number)
    }

    /// Whether to tell the other device that there's room up to this number, before it has to wait.
    fn gives(&self, number: u8, least: u8) -> bool {
        let mut state = self.lock();
        let gives = state.bytes.is_some() && number.wrapping_sub(state.given) >= least;
        if gives {
            state.given = number;
        }
        gives
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// An open stream to another device.
pub struct Stream {
    pub reader: Reader,
    pub writer: Writer,
}

pub struct Reader {
    arriving: Receiver<Vec<u8>>,
    inbox: Arc<Inbox>,
    line: Arc<dyn Line>,
    /// How many pieces were read, and how many bytes.
    taken: u8,
    count: usize,
}

pub struct Writer {
    line: Arc<dyn Line>,
    inbox: Arc<Inbox>,
    has_ended: bool,
    _room: Option<Room>,
}

impl Stream {
    fn new(line: Arc<dyn Line>, inbox: Arc<Inbox>, arriving: Receiver<Vec<u8>>, room: Option<Room>) -> Self {
        let reader = Reader { arriving, inbox: inbox.clone(), line: line.clone(), taken: 0, count: 0 };
        Self { reader, writer: Writer { line, inbox, has_ended: false, _room: room } }
    }

    /// Opens one to a device that shows a code. Takes a while.
    fn begin(stream: u8, connect: impl FnOnce(Arc<Inbox>) -> Result<Box<dyn Line>, String>) -> Result<Self, String> {
        let (inbox, arriving) = Inbox::new(stream);
        let line: Arc<dyn Line> = connect(inbox.clone())?.into();
        if !line.put(&Piece::Begin.value(stream), true) {
            return Err("the other device refused".into());
        }
        Ok(Self::new(line, inbox, arriving, None))
    }
}

impl Reader {
    /// Waits for the next bytes. Nothing if the stream is over. Whatever this returned before is taken by now.
    pub fn read(&mut self) -> Option<Vec<u8>> {
        let room = if self.count > 4096 { MOST_ROOM } else { FIRST_ROOM };
        let next = self.taken.wrapping_add(room);
        if self.inbox.gives(next, room / 4) && !self.line.put(&Piece::Room(next).value(self.inbox.stream), false) {
            // What came before that still counts.
            self.inbox.end();
        }
        let bytes = self.arriving.recv().ok()?;
        self.taken = self.taken.wrapping_add(1);
        self.count += bytes.len();
        Some(bytes)
    }
}

impl Writer {
    /// Returns once the system has all of it, or `false` if the stream is over.
    pub fn write(&mut self, mut bytes: &[u8]) -> bool {
        while !bytes.is_empty() {
            let size = self.line.size().min(LONGEST).saturating_sub(EXTRA);
            let Some((next, rest)) = bytes.split_at_checked(size.min(bytes.len())).filter(|(next, _)| !next.is_empty()) else { return false };
            let number = self.inbox.next();
            if !number.is_some_and(|number| self.line.put(&Piece::Bytes(number, next).value(self.inbox.stream), false)) {
                self.inbox.end();
                return false;
            }
            bytes = rest;
        }
        true
    }

    /// Ends the stream, and gives the last bytes time to leave.
    pub fn finish(mut self) {
        if !self.inbox.is_over() {
            self.say_end();
            thread::sleep(Duration::from_secs(1));
        }
    }

    fn say_end(&mut self) {
        let (number, was_told) = {
            let state = self.inbox.lock();
            (state.sent, state.was_told)
        };
        if !was_told && !std::mem::replace(&mut self.has_ended, true) {
            self.line.put(&Piece::End(number).value(self.inbox.stream), false);
        }
    }
}

impl Drop for Writer {
    fn drop(&mut self) {
        // If this doesn't get through, the other device notices that nothing comes, or that the radio is gone.
        self.say_end();
        self.inbox.end();
    }
}

/// Takes the streams that other devices open to this one, while it shows a code. Anyone nearby can write anything.
pub struct Doors {
    rooms: Mutex<Rooms>,
    opened: Box<dyn Fn(Stream) + Send + Sync>,
}

#[derive(Default)]
struct Rooms {
    /// The stream of each device, by what the system calls it.
    open: BTreeMap<String, Arc<Inbox>>,
    /// How many streams there are, with those that are over but still being closed.
    used: usize,
    are_closed: bool,
}

/// A place for one stream, until that's gone.
struct Room {
    doors: Arc<Doors>,
    device: String,
    inbox: Arc<Inbox>,
}

impl Drop for Room {
    fn drop(&mut self) {
        let mut rooms = self.doors.lock();
        rooms.used -= 1;
        if rooms.open.get(&self.device).is_some_and(|inbox| Arc::ptr_eq(inbox, &self.inbox)) {
            rooms.open.remove(&self.device);
        }
    }
}

impl Doors {
    fn new(opened: impl Fn(Stream) + Send + Sync + 'static) -> Arc<Self> {
        Arc::new(Self { rooms: Mutex::default(), opened: Box::new(opened) })
    }

    /// A device wrote this. Returns whether it may. `line` is the way back to it, if it listens.
    pub fn wrote(self: &Arc<Self>, device: &str, offset: u32, value: &[u8], line: impl FnOnce() -> Option<Box<dyn Line>>) -> bool {
        // Only long values come in parts, and Bound never sends one.
        let Some((stream, piece)) = read(value).filter(|_| offset == 0) else {
            self.left(device);
            return false;
        };
        if piece == Piece::Begin {
            self.left(device);
            return line().is_some_and(|line| self.open(device, stream, line));
        }
        // The stream before may still have something to say.
        let inbox = self.lock().open.get(device).filter(|inbox| inbox.stream == stream).cloned();
        if let Some(inbox) = inbox {
            inbox.take(&piece);
        }
        true
    }

    fn open(self: &Arc<Self>, device: &str, stream: u8, line: Box<dyn Line>) -> bool {
        let (inbox, arriving) = Inbox::new(stream);
        let room = {
            let mut rooms = self.lock();
            if rooms.are_closed || rooms.used >= MOST {
                return false;
            }
            rooms.used += 1;
            rooms.open.insert(device.into(), inbox.clone());
            Room { doors: self.clone(), device: device.into(), inbox: inbox.clone() }
        };
        (self.opened)(Stream::new(line.into(), inbox, arriving, Some(room)));
        true
    }

    /// This device is gone, or doesn't listen any more.
    fn left(&self, device: &str) {
        let inbox = self.lock().open.remove(device);
        if let Some(inbox) = inbox {
            inbox.end();
        }
    }

    /// Only these devices still listen.
    pub fn keep(&self, listens: impl Fn(&str) -> bool) {
        let gone: Vec<_> = self.lock().open.keys().filter(|device| !listens(device)).cloned().collect();
        gone.iter().for_each(|device| self.left(device));
    }

    fn lock(&self) -> MutexGuard<'_, Rooms> {
        self.rooms.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// What one attempt to add somebody does with Bluetooth. Dropping it stops that.
#[derive(Default)]
pub struct Bluetooth {
    using: Option<Using>,
    /// The UUIDs of services nearby, whatever they're for.
    pub services: BTreeSet<[u8; 16]>,
    /// Tells what was started last from what was before.
    turn: u32,
    /// The last stream's number.
    last: u8,
    /// What the log says already.
    noted: BTreeSet<String>,
}

enum Using {
    Looking(#[expect(dead_code, reason = "It looks until it's dropped")] radio::Watch),
    Showing(Arc<Doors>, #[expect(dead_code, reason = "It shows until it and all lines are dropped")] Arc<radio::Shown>),
}

impl Drop for Using {
    fn drop(&mut self) {
        // Streams that are open keep the service for their last bytes, but there are no new ones.
        if let Self::Showing(doors, _) = self {
            doors.lock().are_closed = true;
        }
    }
}

impl Work {
    /// Does over Bluetooth whatever this attempt needs now: look around, be found, or find the device that shows a
    /// code. Without Bluetooth, the network still does.
    pub fn use_bluetooth(&mut self) {
        let Some(visit) = &mut self.adding else { return };
        visit.bluetooth.using = None;
        visit.bluetooth.turn += 1;
        let now = (visit.attempt, visit.bluetooth.turn);
        let service = visit.pairing.as_ref().and_then(|pairing| <[u8; 16]>::try_from(pairing.bluetooth_service()).ok());
        let events = self.net.events();
        let tell = move |then: Then| drop(events.send(Event::Own(Own::Then(then))));
        let failed = {
            let tell = tell.clone();
            move |why| tell(Box::new(move |work| work.bluetooth_missing(now, why)))
        };
        let is_showing = visit.entry != Entry::Type;
        let start = move || match service {
            Some(service) if is_showing => {
                let doors = Doors::new(move |stream| {
                    tell(Box::new(move |work| {
                        if work.bluetooth_now(now).is_some() {
                            work.adding_opened(Link::Bluetooth(stream), None);
                        }
                        Ok(())
                    }));
                });
                radio::show(service, doors.clone(), failed).map(|shown| Using::Showing(doors, shown))
            }
            _ => {
                let seen = Mutex::new(BTreeSet::new());
                let found = move |place: Place, one: [u8; 16]| {
                    if service == Some(one) {
                        tell(Box::new(move |work| {
                            work.connect_over_bluetooth(now, place, one);
                            Ok(())
                        }));
                    } else if service.is_none() && seen.lock().unwrap_or_else(PoisonError::into_inner).insert(one) {
                        tell(Box::new(move |work| {
                            if let Some(visit) = work.bluetooth_now(now) {
                                visit.bluetooth.services.insert(one);
                            }
                            Ok(())
                        }));
                    }
                };
                radio::look(found, failed).map(Using::Looking)
            }
        };
        self.job(start, move |work, using| match using {
            Ok(using) => {
                if let Some(visit) = work.bluetooth_now(now) {
                    visit.bluetooth.using = Some(using);
                }
                Ok(())
            }
            Err(why) => work.bluetooth_missing(now, why),
        });
    }

    /// The visit, if this is still what it does.
    fn bluetooth_now(&mut self, (attempt, turn): (u32, u32)) -> Option<&mut Visit> {
        self.adding.as_mut().filter(|visit| visit.attempt == attempt && visit.bluetooth.turn == turn)
    }

    /// Bluetooth doesn't work, at least for now.
    fn bluetooth_missing(&mut self, now: (u32, u32), why: String) -> Done {
        let Some(visit) = self.bluetooth_now(now) else { return Ok(()) };
        visit.bluetooth.using = None;
        let is_waiting = matches!(visit.step, AddingStep::Preparing | AddingStep::Code { .. } | AddingStep::Digits { .. } | AddingStep::Connecting);
        self.note_bluetooth("Bluetooth isn't used", why);
        if is_waiting && attached_networks().is_empty() {
            self.end_adding(AddingStep::Ended {
                problem: Problem::with("Not added, Wi-Fi and Bluetooth off", "Turn one of them on, then try again."),
            });
            return Ok(());
        }
        // The owner may turn it on.
        self.after(Duration::from_secs(5), move |work| {
            if work.bluetooth_now(now).is_some() {
                work.use_bluetooth();
            }
            Ok(())
        });
        Ok(())
    }

    /// Says it once, as it's tried again and again.
    fn note_bluetooth(&mut self, what: &str, why: String) {
        if self.adding.as_mut().is_some_and(|visit| visit.bluetooth.noted.insert(why.clone())) {
            self.log.note(what, &why);
        }
    }

    /// A device that may have shown the typed digits is near. This comes again and again while it is.
    fn connect_over_bluetooth(&mut self, now: (u32, u32), place: Place, service: [u8; 16]) {
        let Some(visit) = self.bluetooth_now(now) else { return };
        let name = format!("bluetooth {:x}", place.address);
        if visit.trying.contains_key(&name) || visit.trying.keys().filter(|name| name.starts_with("bluetooth ")).count() >= MOST_NEARBY {
            return;
        }
        visit.trying.insert(name.clone(), visit.attempt);
        // Any but the last one, so that it says nothing.
        visit.bluetooth.last = visit.bluetooth.last.wrapping_add((getrandom::u32().unwrap_or_default() % 255) as u8 + 1);
        let number = visit.bluetooth.last;
        self.job(
            move || Stream::begin(number, |inbox| radio::connect(&place, service, inbox)),
            move |work, stream| {
                if work.bluetooth_now(now).is_none() {
                    return Ok(());
                }
                match stream {
                    Ok(stream) => work.adding_opened(Link::Bluetooth(stream), Some(name)),
                    Err(why) => {
                        work.note_bluetooth("Not connected over Bluetooth", why);
                        work.try_later(name, Duration::from_millis(500));
                    }
                }
                Ok(())
            },
        );
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing)]
mod tests;

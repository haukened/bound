//! Carries requests to a relay, and nothing the relay didn't ask to know.
//!
//! Each call takes its thread until the relay has answered. Another thread can end it with its [`Cancel`].
#[cfg_attr(windows, path = "web_windows.rs")]
#[cfg_attr(not(windows), path = "web_elsewhere.rs")]
mod carrier;
#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing)]
mod tests;

use std::{
    fs::File,
    io::{self, Read},
    net::IpAddr,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::Duration,
};

use bound_ffi::{RelayRequest, RelayUpload};
use carrier::{Carrier, Exchange};

/// Tests run relays on this computer, without a certificate. A release never does, and can't be told to.
const TESTS: bool = cfg!(any(debug_assertions, feature = "testing"));
/// More than any answer takes, apart from files.
const LARGEST_ANSWER: usize = 2 << 20;
/// How much of a file is in memory at a time.
const PIECE: usize = 64 << 10;

#[derive(Debug, PartialEq, Eq)]
pub struct Answer {
    pub status: u16,
    pub body: Vec<u8>,
}

#[derive(Debug)]
pub enum Failure {
    Cancelled,
    TooLarge,
    /// The relay sent another part of the file than it was asked for.
    WrongPart,
    /// There was no answer, or it broke off. Or the file to send can't be read.
    NoAnswer(io::Error),
}

impl From<io::Error> for Failure {
    fn from(error: io::Error) -> Self {
        Self::NoAnswer(error)
    }
}

/// Ends one request from another thread, at once. It stays cancelled.
#[derive(Clone, Default)]
pub struct Cancel(Arc<Mutex<Ending>>);

#[derive(Default)]
struct Ending {
    is_cancelled: bool,
    /// Wakes the thread that waits for the network.
    wake: Option<Box<dyn FnOnce() + Send>>,
}

impl Cancel {
    pub fn cancel(&self) {
        let mut ending = self.lock();
        ending.is_cancelled = true;
        let wake = ending.wake.take();
        drop(ending);
        if let Some(wake) = wake {
            wake();
        }
    }

    fn is_cancelled(&self) -> bool {
        self.lock().is_cancelled
    }

    fn wakes(&self, wake: Option<Box<dyn FnOnce() + Send>>) {
        self.lock().wake = wake;
    }

    fn lock(&self) -> MutexGuard<'_, Ending> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Where a request goes.
#[derive(Debug, PartialEq, Eq)]
struct Place {
    host: String,
    port: u16,
    path: String,
    /// Without TLS. Only in tests, and only to this computer.
    is_plain: bool,
}

impl Place {
    fn read(url: &str) -> Option<Self> {
        let (rest, is_plain) = match url.strip_prefix("https://") {
            Some(rest) => (rest, false),
            None if TESTS => (url.strip_prefix("http://")?, true),
            None => return None,
        };
        let (name, path) = rest.split_at(rest.find('/')?);
        let (host, port) = match name.rsplit_once(':') {
            Some((host, port)) if !port.ends_with(']') => (host, port.parse().ok()?),
            _ => (name, if is_plain { 80 } else { 443 }),
        };
        if is_plain && !host.parse::<IpAddr>().is_ok_and(|ip| ip.is_loopback()) {
            return None;
        }
        Some(Self { host: host.into(), port, path: path.into(), is_plain })
    }
}

/// What a request starts with.
struct Head<'a> {
    method: &'a str,
    place: Place,
    /// Each ends its line.
    headers: String,
    /// How long the body is.
    length: u64,
    /// How long nothing may move.
    patience: Duration,
}

/// Any number of threads can use it at the same time.
pub struct Web {
    carrier: Carrier,
    /// Where tests have the owner's relay, and another person's.
    test_relays: [Option<String>; 2],
}

impl Web {
    pub fn new() -> Result<Self, Failure> {
        let test_relay = |name| if TESTS { std::env::var(name).ok() } else { None };
        Ok(Self { carrier: Carrier::new()?, test_relays: [test_relay("BOUND_TEST_RELAY"), test_relay("BOUND_TEST_THEIR_RELAY")] })
    }

    pub fn send(&self, request: RelayRequest, cancel: &Cancel) -> Result<Answer, Failure> {
        let patience = Duration::from_secs(30 + u64::from(request.waits));
        self.send_within(patience, request, cancel)
    }

    fn send_within(&self, patience: Duration, request: RelayRequest, cancel: &Cancel) -> Result<Answer, Failure> {
        let mut head = self.head(&request.method, &request.url, (&request.header, &request.proof), patience)?;
        head.length = request.body.len() as u64;
        self.exchange(&head, request.body, cancel, |exchange| {
            let sent = exchange.send();
            let (status, length) = answer(exchange, sent)?;
            Ok(Answer { status, body: rest(exchange, length)? })
        })
    }

    /// Sends a part from its file. `progress` hears how much has gone.
    pub fn upload(&self, upload: &RelayUpload, cancel: &Cancel, mut progress: impl FnMut(u64)) -> Result<Answer, Failure> {
        // The time counts from the last byte that went. The relay then puts everything on its disk.
        let mut head = self.head("PUT", &upload.url, ("Bound-Part", &upload.proof), Duration::from_secs(60))?;
        let mut file = File::open(&upload.path)?;
        head.length = file.metadata()?.len();
        self.exchange(&head, vec![], cancel, |exchange| {
            let (mut sent, mut gone) = (exchange.send(), 0);
            while sent.is_ok() && gone < head.length {
                let mut piece = Vec::with_capacity(PIECE);
                file.by_ref().take((head.length - gone).min(PIECE as u64)).read_to_end(&mut piece)?;
                if piece.is_empty() {
                    return Err(io::Error::from(io::ErrorKind::UnexpectedEof).into());
                }
                let length = piece.len() as u64;
                sent = exchange.write(piece);
                if sent.is_ok() {
                    gone += length;
                    progress(gone);
                }
            }
            let (status, length) = answer(exchange, sent)?;
            Ok(Answer { status, body: rest(exchange, length)? })
        })
    }

    /// Gets a file from byte `from` on. `take` gets it in pieces, one after the other, and the relay waits
    /// meanwhile. The answer's body is empty, unless the relay refused.
    pub fn receive(&self, request: &RelayRequest, from: u64, cancel: &Cancel, mut take: impl FnMut(Vec<u8>)) -> Result<Answer, Failure> {
        let mut head = self.head(&request.method, &request.url, (&request.header, &request.proof), Duration::from_secs(60))?;
        if from > 0 {
            head.headers += &format!("Range: bytes={from}-\r\n");
        }
        self.exchange(&head, vec![], cancel, |exchange| {
            exchange.send()?;
            let (status, length) = exchange.answer()?;
            match status {
                200 if from == 0 => {}
                206 if from > 0 => {}
                200 | 206 => return Err(Failure::WrongPart),
                _ => return Ok(Answer { status, body: rest(exchange, length)? }),
            }
            pieces(exchange, length, |bytes| {
                // More may have been here already.
                if cancel.is_cancelled() {
                    return Err(Failure::Cancelled);
                }
                take(bytes);
                Ok(())
            })?;
            Ok(Answer { status, body: vec![] })
        })
    }

    fn head<'a>(&self, method: &'a str, url: &str, (name, proof): (&str, &str), patience: Duration) -> Result<Head<'a>, Failure> {
        let place = Place::read(&self.place_of(url)).ok_or(io::Error::from(io::ErrorKind::InvalidInput))?;
        // Compressed, byte numbers would mean something else.
        let headers = format!("Accept-Encoding: identity\r\n{name}: {proof}\r\n");
        Ok(Head { method, place, headers, length: 0, patience })
    }

    fn place_of(&self, url: &str) -> String {
        let [own, theirs] = &self.test_relays;
        let test = if url.starts_with("https://theirs.example/") { theirs } else { own };
        match (test, url.strip_prefix("https://").and_then(|rest| rest.find('/').map(|at| rest.split_at(at).1))) {
            (Some(test), Some(path)) => format!("{test}{path}"),
            _ => url.into(),
        }
    }

    /// Does one request, until it's over or cancelled.
    fn exchange<T>(&self, head: &Head, body: Vec<u8>, cancel: &Cancel, talk: impl FnOnce(&mut Exchange) -> Result<T, Failure>) -> Result<T, Failure> {
        let mut exchange = self.carrier.open(head, body)?;
        cancel.wakes(Some(exchange.wake()?));
        // It may have been cancelled before that.
        let result = if cancel.is_cancelled() { Err(Failure::Cancelled) } else { talk(&mut exchange) };
        cancel.wakes(None);
        if cancel.is_cancelled() { Err(Failure::Cancelled) } else { result }
    }
}

/// The status, and how much follows, if the relay says so. It can refuse a request before all of it was sent.
fn answer(exchange: &mut Exchange, sent: io::Result<()>) -> io::Result<(u16, Option<u64>)> {
    match sent {
        Err(error) if error.kind() != io::ErrorKind::TimedOut => exchange.answer().map_err(|_| error),
        sent => sent.and_then(|()| exchange.answer()),
    }
}

/// The rest of an answer, which can't be long.
fn rest(exchange: &mut Exchange, length: Option<u64>) -> Result<Vec<u8>, Failure> {
    if length.is_some_and(|length| length > LARGEST_ANSWER as u64) {
        return Err(Failure::TooLarge);
    }
    let mut body = vec![];
    pieces(exchange, length, |bytes| {
        body.extend(bytes);
        if body.len() > LARGEST_ANSWER { Err(Failure::TooLarge) } else { Ok(()) }
    })?;
    Ok(body)
}

fn pieces(exchange: &mut Exchange, length: Option<u64>, mut take: impl FnMut(Vec<u8>) -> Result<(), Failure>) -> Result<(), Failure> {
    let mut came = 0;
    loop {
        let bytes = exchange.read()?;
        if bytes.is_empty() {
            break;
        }
        came += bytes.len() as u64;
        take(bytes)?;
    }
    if length.is_some_and(|length| length != came) { Err(io::Error::from(io::ErrorKind::UnexpectedEof).into()) } else { Ok(()) }
}

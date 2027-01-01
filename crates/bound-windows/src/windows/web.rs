//! Requests by Windows itself, with its TLS, its certificates and its proxy settings.
//!
//! Windows does them in the background and calls [`told`]. The thread that asked waits for that, and is the only
//! one that uses or closes the handles. To cancel something only wakes that thread, as a handle that another one
//! had closed could by then be somebody else's.
#![allow(unsafe_code)]
use std::{
    cell::UnsafeCell,
    ffi::c_void,
    io,
    ptr::{null, null_mut},
    sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError},
    time::{Duration, Instant},
};

use windows_sys::{
    Win32::{Foundation::ERROR_IO_PENDING, Networking::WinHttp::*},
    core::BOOL,
};

use bound_engine::platform::{Carrier, Exchange, Head, PIECE, TESTS};

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

fn check(result: BOOL) -> io::Result<()> {
    if result == 0 { Err(io::Error::last_os_error()) } else { Ok(()) }
}

/// What [`told`] has to hear.
const EVENTS: u32 = WINHTTP_CALLBACK_STATUS_SENDREQUEST_COMPLETE
    | WINHTTP_CALLBACK_STATUS_WRITE_COMPLETE
    | WINHTTP_CALLBACK_STATUS_HEADERS_AVAILABLE
    | WINHTTP_CALLBACK_STATUS_READ_COMPLETE
    | WINHTTP_CALLBACK_STATUS_REQUEST_ERROR
    | WINHTTP_CALLBACK_STATUS_HANDLE_CLOSING;

struct Handle(*mut c_void);

// SAFETY: WinHTTP's handles can be used from any thread, also from several at a time.
unsafe impl Send for Handle {}
// SAFETY: as above.
unsafe impl Sync for Handle {}

impl Handle {
    fn new(handle: *mut c_void) -> io::Result<Self> {
        if handle.is_null() { Err(io::Error::last_os_error()) } else { Ok(Self(handle)) }
    }

    fn set(&self, option: u32, value: u32) -> io::Result<()> {
        // SAFETY: the handle is open, and the value is as long as it says. Windows copies it.
        check(unsafe { WinHttpSetOption(self.0, option, (&raw const value).cast(), 4) })
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: this is the only owner of an open handle.
        unsafe { WinHttpCloseHandle(self.0) };
    }
}

/// Keeps connections for the next request.
pub struct Session(Handle);

impl Session {
    pub fn new() -> io::Result<Self> {
        let name = wide("Bound");
        // SAFETY: the name ends with a zero and outlives the call.
        let session = unsafe { WinHttpOpen(name.as_ptr(), WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, null(), null(), WINHTTP_FLAG_ASYNC) };
        let session = Handle::new(session)?;
        session.set(WINHTTP_OPTION_SECURE_PROTOCOLS, WINHTTP_FLAG_SECURE_PROTOCOL_TLS1_2 | WINHTTP_FLAG_SECURE_PROTOCOL_TLS1_3)?;
        session.set(WINHTTP_OPTION_ENABLE_HTTP_PROTOCOL, WINHTTP_PROTOCOL_FLAG_HTTP2)?;
        // Doesn't wait long for an IPv6 address that leads nowhere.
        session.set(WINHTTP_OPTION_IPV6_FAST_FALLBACK, 1)?;
        Ok(Self(session))
    }

    fn begin(&self, head: &Head, body: Vec<u8>) -> io::Result<Request> {
        let Head { method, target, headers, length, patience } = head;
        let length = u32::try_from(*length).map_err(|_| io::ErrorKind::InvalidInput)?;
        let (host, method, path, headers) = (wide(&target.host), wide(method), wide(&target.path), wide(headers));
        // The path goes out as it was signed.
        let flags = WINHTTP_FLAG_ESCAPE_DISABLE | if TESTS && target.is_plain { 0 } else { WINHTTP_FLAG_SECURE };
        // SAFETY: the session is open, and the name ends with a zero and outlives the call.
        let connection = Handle::new(unsafe { WinHttpConnect(self.0.0, host.as_ptr(), target.port, 0) })?;
        // SAFETY: the connection is open, and the strings end with a zero and outlive the call.
        let request = unsafe { WinHttpOpenRequest(connection.0, method.as_ptr(), path.as_ptr(), null(), null(), null(), flags) };
        let request = Handle::new(request)?;
        // The proof is only for the relay the owner chose, and nobody gets to know the owner's Windows account.
        request.set(WINHTTP_OPTION_DISABLE_FEATURE, WINHTTP_DISABLE_REDIRECTS | WINHTTP_DISABLE_COOKIES | WINHTTP_DISABLE_AUTHENTICATION)?;
        // `Shared::wait` looks at the time. Windows would stop waiting before a relay that waits on purpose.
        request.set(WINHTTP_OPTION_RECEIVE_RESPONSE_TIMEOUT, u32::MAX)?;
        // SAFETY: the request is open, and the string ends with a zero and outlives the calls.
        unsafe {
            check(WinHttpSetTimeouts(request.0, 0, 0, 0, 0))?;
            check(WinHttpAddRequestHeaders(request.0, headers.as_ptr(), u32::MAX, WINHTTP_ADDREQ_FLAG_ADD))?;
        }

        let shared = Arc::new(Shared { told: Mutex::default(), changed: Condvar::new(), body, piece: UnsafeCell::default() });
        // SAFETY: `told` is there for as long as the program. Without a context it does nothing.
        let before = unsafe { WinHttpSetStatusCallback(request.0, Some(told), EVENTS, 0) };
        if before.is_some_and(|before| before as usize == usize::MAX) {
            return Err(io::Error::last_os_error());
        }
        let context = Arc::into_raw(shared.clone()) as usize;
        // SAFETY: the request is open, and the value is as long as it says. Windows copies it.
        let result =
            check(unsafe { WinHttpSetOption(request.0, WINHTTP_OPTION_CONTEXT_VALUE, (&raw const context).cast(), size_of::<usize>() as u32) });
        if let Err(error) = result {
            // SAFETY: Windows didn't take this share, so it's still here to give back.
            drop(unsafe { Arc::from_raw(context as *const Shared) });
            return Err(error);
        }
        Ok(Request { request, _connection: connection, shared, length, patience: *patience })
    }
}

impl Carrier for Session {
    fn open(&self, head: &Head, body: Vec<u8>) -> io::Result<Box<dyn Exchange>> {
        Ok(Box::new(self.begin(head, body)?))
    }
}

/// What a request and Windows both use. Windows has a share of its own until the handle is gone, so it never
/// writes to memory that's used for something else.
struct Shared {
    told: Mutex<Told>,
    changed: Condvar,
    /// Windows may send it again by itself, if a connection that it had kept is gone.
    body: Vec<u8>,
    /// What Windows reads or writes now. Nobody else may touch it while [`Told::is_busy`].
    piece: UnsafeCell<Vec<u8>>,
}

#[derive(Default)]
struct Told {
    is_cancelled: bool,
    /// Windows still has something to do.
    is_busy: bool,
    /// How that went, and how many bytes it was.
    result: Option<io::Result<u32>>,
}

// SAFETY: all but `piece` can be shared anyway. That's only used by the thread with the `Request`, and not while
// Windows is busy with it.
unsafe impl Send for Shared {}
// SAFETY: as above.
unsafe impl Sync for Shared {}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, Told> {
        self.told.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn finished(&self, result: io::Result<u32>) {
        let mut told = self.lock();
        (told.is_busy, told.result) = (false, Some(result));
        self.changed.notify_all();
    }

    fn cancel(&self) {
        self.lock().is_cancelled = true;
        self.changed.notify_all();
    }

    fn wait(&self, patience: Duration) -> io::Result<u32> {
        let begun = Instant::now();
        let mut told = self.lock();
        loop {
            if told.is_cancelled {
                return Err(io::ErrorKind::Interrupted.into());
            }
            if let Some(result) = told.result.take() {
                return result;
            }
            let left = patience.checked_sub(begun.elapsed()).ok_or(io::ErrorKind::TimedOut)?;
            told = self.changed.wait_timeout(told, left).unwrap_or_else(PoisonError::into_inner).0;
        }
    }
}

/// Windows calls this from its own threads, or from within the calls below.
unsafe extern "system" fn told(_: *mut c_void, context: usize, event: u32, about: *mut c_void, length: u32) {
    let shared = context as *const Shared;
    if shared.is_null() {
        return;
    }
    let result = match event {
        WINHTTP_CALLBACK_STATUS_HANDLE_CLOSING => {
            // SAFETY: this is the share that `begin` gave away, and the last that's heard of this request.
            drop(unsafe { Arc::from_raw(shared) });
            return;
        }
        WINHTTP_CALLBACK_STATUS_SENDREQUEST_COMPLETE | WINHTTP_CALLBACK_STATUS_HEADERS_AVAILABLE => Ok(0),
        WINHTTP_CALLBACK_STATUS_READ_COMPLETE => Ok(length),
        // SAFETY: with this event, it points to the number of bytes.
        WINHTTP_CALLBACK_STATUS_WRITE_COMPLETE => Ok(unsafe { *about.cast::<u32>() }),
        WINHTTP_CALLBACK_STATUS_REQUEST_ERROR => {
            // SAFETY: with this event, it points to what went wrong.
            let error = unsafe { (*about.cast::<WINHTTP_ASYNC_RESULT>()).dwError };
            Err(io::Error::from_raw_os_error(error as i32))
        }
        _ => return,
    };
    // SAFETY: Windows has a share until the handle is gone, which is told last.
    unsafe { &*shared }.finished(result);
}

struct Request {
    // The request has to go before its connection.
    request: Handle,
    _connection: Handle,
    shared: Arc<Shared>,
    /// Of the whole body.
    length: u32,
    patience: Duration,
}

impl Request {
    /// Has Windows do something with these bytes, and waits for it. Returns them, and how many bytes it was.
    fn ask(&mut self, piece: Vec<u8>, start: impl FnOnce(*mut c_void, *mut c_void, u32) -> io::Result<()>) -> io::Result<(Vec<u8>, u32)> {
        {
            let mut told = self.shared.lock();
            // After running out of time, Windows still has the last piece.
            if told.is_busy {
                return Err(io::ErrorKind::TimedOut.into());
            }
            (told.is_busy, told.result) = (true, None);
        }
        // SAFETY: Windows had finished, and hasn't been asked for anything new yet.
        let (bytes, length) = unsafe {
            let place = &mut *self.shared.piece.get();
            *place = piece;
            (place.as_mut_ptr(), place.len() as u32)
        };
        if let Err(error) = start(self.request.0, bytes.cast(), length) {
            self.shared.finished(Ok(0));
            return Err(error);
        }
        let count = self.shared.wait(self.patience)?;
        // SAFETY: Windows has finished with it.
        Ok((std::mem::take(unsafe { &mut *self.shared.piece.get() }), count))
    }

    /// Only short ones.
    fn header(&self, which: u32) -> Option<String> {
        let mut text = [0u16; 32];
        let mut bytes = size_of_val(&text) as u32;
        // SAFETY: the request is open, and the buffer is as long as it says.
        let found = unsafe { WinHttpQueryHeaders(self.request.0, which, null(), text.as_mut_ptr().cast(), &mut bytes, null_mut()) };
        if found == 0 { None } else { String::from_utf16(text.get(..bytes as usize / 2)?).ok() }
    }
}

impl Exchange for Request {
    fn wake(&self) -> io::Result<Box<dyn FnOnce() + Send>> {
        let shared = self.shared.clone();
        Ok(Box::new(move || shared.cancel()))
    }

    fn send(&mut self) -> io::Result<()> {
        let (shared, all) = (self.shared.clone(), self.length);
        let (body, length) = (shared.body.as_ptr(), shared.body.len() as u32);
        let context = Arc::as_ptr(&shared) as usize;
        // SAFETY: the request is open, and Windows has a share of what the body is in.
        self.ask(vec![], |request, _, _| check(unsafe { WinHttpSendRequest(request, null(), 0, body.cast(), length, all, context) }))?;
        Ok(())
    }

    fn write(&mut self, piece: Vec<u8>) -> io::Result<()> {
        // SAFETY: the request is open, and the bytes stay until Windows has finished.
        let (piece, count) = self.ask(piece, |request, bytes, length| check(unsafe { WinHttpWriteData(request, bytes, length, null_mut()) }))?;
        if count as usize == piece.len() { Ok(()) } else { Err(io::ErrorKind::WriteZero.into()) }
    }

    fn answer(&mut self) -> io::Result<(u16, Option<u64>)> {
        // SAFETY: the request is open.
        self.ask(vec![], |request, _, _| check(unsafe { WinHttpReceiveResponse(request, null_mut()) }))?;
        let status = self.header(WINHTTP_QUERY_STATUS_CODE).and_then(|status| status.parse().ok()).ok_or(io::ErrorKind::InvalidData)?;
        Ok((status, self.header(WINHTTP_QUERY_CONTENT_LENGTH).and_then(|length| length.parse().ok())))
    }

    fn read(&mut self) -> io::Result<Vec<u8>> {
        // This takes what's here. `WinHttpReadData` would wait until the piece is full.
        let (mut piece, count) = self.ask(vec![0; PIECE], |request, bytes, length| {
            // SAFETY: the request is open, and the bytes stay until Windows has finished.
            match unsafe { WinHttpReadDataEx(request, bytes, length, null_mut(), 0, 0, null()) } {
                // Unlike the other calls, this one says so if it goes on in the background.
                0 | ERROR_IO_PENDING => Ok(()),
                error => Err(io::Error::from_raw_os_error(error as i32)),
            }
        })?;
        piece.truncate(count as usize);
        Ok(piece)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use bound_engine::platform::Target;

    use super::*;

    /// Otherwise every request would leave something behind.
    #[test]
    fn windows_gives_back_its_share() {
        let target = Target::read("http://127.0.0.1:9/").unwrap();
        let head = Head { method: "GET", target, headers: "A: b\r\n".into(), length: 0, patience: Duration::from_millis(50) };
        for is_sent in [false, true] {
            let mut exchange = Session::new().unwrap().begin(&head, vec![]).unwrap();
            let share = Arc::downgrade(&exchange.shared);
            if is_sent {
                assert!(exchange.send().is_err());
            }
            drop(exchange);
            let end = Instant::now() + Duration::from_secs(20);
            while share.strong_count() > 0 {
                assert!(Instant::now() < end);
                std::thread::sleep(Duration::from_millis(5));
            }
        }
    }

    /// Run this by hand: it's the only one that needs the internet.
    #[test]
    #[ignore]
    fn real_certificates_and_http_2_work() {
        let session = Session::new().unwrap();
        let ask = |url: &str| {
            let target = Target::read(url).unwrap();
            let head = Head { method: "GET", target, headers: "Accept-Encoding: identity\r\n".into(), length: 0, patience: Duration::from_secs(20) };
            let mut exchange = session.begin(&head, vec![]).unwrap();
            exchange.send()?;
            let (status, length) = exchange.answer()?;
            let mut count = 0;
            loop {
                match exchange.read()?.len() as u64 {
                    0 => break,
                    more => count += more,
                }
            }
            let (mut protocol, mut size) = (0u32, 4);
            // SAFETY: the request is open, and the value is as long as it says.
            check(unsafe { WinHttpQueryOption(exchange.request.0, WINHTTP_OPTION_HTTP_PROTOCOL_USED, (&raw mut protocol).cast(), &mut size) })?;
            println!("{url}: {status}, {count} bytes of {length:?}, protocol {protocol}");
            Ok::<_, io::Error>((status, protocol))
        };
        assert_eq!(ask("https://github.com/robots.txt").unwrap(), (200, WINHTTP_PROTOCOL_FLAG_HTTP2));
        for bad in ["expired", "wrong.host", "self-signed", "untrusted-root", "tls-v1-1"] {
            let port = if bad.starts_with("tls") { ":1011" } else { "" };
            let answer = ask(&format!("https://{bad}.badssl.com{port}/"));
            println!("{bad}: {answer:?}");
            assert!(answer.is_err());
        }
    }
}

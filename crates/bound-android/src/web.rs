//! Requests by Android itself, with its TLS, its certificates and its proxy settings. The app makes them, through
//! [`Requests`] and [`Request`].
use std::{io, sync::Arc};

use bound_engine::platform::{Carrier, Exchange, Head, TESTS, Target};

/// What to ask for.
#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct Asked {
    /// Such as "GET".
    pub method: String,
    /// Where it goes. The path was signed, so it has to go out as it is.
    pub url: String,
    /// All that Bound says. Nothing may be added that says more about the phone.
    pub headers: Vec<Header>,
    /// How long the body is.
    pub length: u64,
    /// How many milliseconds each step may take.
    pub patience: u64,
}

/// One line of the head.
#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct Header {
    /// Before the colon.
    pub name: String,
    /// After it.
    pub value: String,
}

/// How an answer begins.
#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Record)]
pub struct Answered {
    /// Such as 200.
    pub status: u16,
    /// How long the body is, if that's known.
    pub length: Option<u64>,
}

/// Why there's no answer. It's in the log, so it names no relay.
#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Error)]
pub enum NoAnswer {
    /// Nothing moved for too long.
    TimedOut,
    /// There's no network, or nobody by that name.
    NotFound,
    /// Nobody took the connection.
    Refused,
    /// Android doesn't trust the other side.
    NotTrusted,
    /// The connection broke, or something else went wrong.
    Broken,
}

impl std::fmt::Display for NoAnswer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{self:?}")
    }
}

impl std::error::Error for NoAnswer {}

impl From<uniffi::UnexpectedUniFFICallbackError> for NoAnswer {
    fn from(_: uniffi::UnexpectedUniFFICallbackError) -> Self {
        Self::Broken
    }
}

impl From<NoAnswer> for io::Error {
    fn from(why: NoAnswer) -> Self {
        match why {
            NoAnswer::TimedOut => io::ErrorKind::TimedOut,
            NoAnswer::NotFound => io::ErrorKind::HostUnreachable,
            NoAnswer::Refused => io::ErrorKind::ConnectionRefused,
            NoAnswer::NotTrusted => io::ErrorKind::PermissionDenied,
            NoAnswer::Broken => io::ErrorKind::ConnectionAborted,
        }
        .into()
    }
}

/// Makes requests. It follows no redirects, and keeps no cookies, passwords or answers. Many threads use it at once.
#[uniffi::export(with_foreign)]
pub trait Requests: Send + Sync {
    /// Gets one ready, and connects to nobody yet.
    fn prepare(&self, asked: Asked) -> Result<Arc<dyn Request>, NoAnswer>;
}

/// One request. Only one thread uses it, apart from [`Request::end`]. Each call waits until it's done.
#[uniffi::export(with_foreign)]
pub trait Request: Send + Sync {
    /// Sends the head, and the body if all of it is here.
    fn send(&self, body: Vec<u8>) -> Result<(), NoAnswer>;
    /// Sends the next piece of a longer body.
    fn write(&self, piece: Vec<u8>) -> Result<(), NoAnswer>;
    /// Waits for the answer.
    fn answer(&self) -> Result<Answered, NoAnswer>;
    /// Returns some of its body, or nothing once that's over.
    fn read(&self) -> Result<Vec<u8>, NoAnswer>;
    /// Ends it, whatever it waits for. This comes from any thread, more than once, and always in the end.
    fn end(&self);
}

/// Hands the engine's requests to the app.
pub struct ByAndroid(pub Arc<dyn Requests>);

impl Carrier for ByAndroid {
    fn open(&self, head: &Head, body: Vec<u8>) -> io::Result<Box<dyn Exchange>> {
        let Target { host, port, path, is_plain } = &head.target;
        if *is_plain && !TESTS {
            return Err(io::ErrorKind::Unsupported.into());
        }
        let headers = head.headers.lines().filter_map(|line| line.split_once(':'));
        let asked = Asked {
            method: head.method.into(),
            url: format!("{}://{host}:{port}{path}", if *is_plain { "http" } else { "https" }),
            headers: headers.map(|(name, value)| Header { name: name.into(), value: value.trim().into() }).collect(),
            length: head.length,
            patience: head.patience.as_millis() as u64,
        };
        Ok(Box::new(Asking { request: self.0.prepare(asked)?, body }))
    }
}

struct Asking {
    request: Arc<dyn Request>,
    body: Vec<u8>,
}

impl Drop for Asking {
    fn drop(&mut self) {
        self.request.end();
    }
}

impl Exchange for Asking {
    fn wake(&self) -> io::Result<Box<dyn FnOnce() + Send>> {
        let request = self.request.clone();
        Ok(Box::new(move || request.end()))
    }

    fn send(&mut self) -> io::Result<()> {
        Ok(self.request.send(std::mem::take(&mut self.body))?)
    }

    fn write(&mut self, piece: Vec<u8>) -> io::Result<()> {
        Ok(self.request.write(piece)?)
    }

    fn answer(&mut self) -> io::Result<(u16, Option<u64>)> {
        let Answered { status, length } = self.request.answer()?;
        Ok((status, length))
    }

    fn read(&mut self) -> io::Result<Vec<u8>> {
        Ok(self.request.read()?)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use std::{sync::Mutex, time::Duration};

    use super::*;

    /// Writes down what it was asked, and echoes the body.
    #[derive(Default)]
    struct Echo {
        asked: Mutex<Vec<Asked>>,
        said: Mutex<Vec<u8>>,
        ended: Mutex<u32>,
    }

    struct Shared(Arc<Echo>);

    impl Requests for Shared {
        fn prepare(&self, asked: Asked) -> Result<Arc<dyn Request>, NoAnswer> {
            self.0.asked.lock().unwrap().push(asked);
            Ok(self.0.clone())
        }
    }

    impl Request for Echo {
        fn send(&self, body: Vec<u8>) -> Result<(), NoAnswer> {
            self.write(body)
        }
        fn write(&self, piece: Vec<u8>) -> Result<(), NoAnswer> {
            self.said.lock().unwrap().extend(piece);
            Ok(())
        }
        fn answer(&self) -> Result<Answered, NoAnswer> {
            if *self.ended.lock().unwrap() > 0 { Err(NoAnswer::Broken) } else { Ok(Answered { status: 201, length: None }) }
        }
        fn read(&self) -> Result<Vec<u8>, NoAnswer> {
            Ok(std::mem::take(&mut *self.said.lock().unwrap()))
        }
        fn end(&self) {
            *self.ended.lock().unwrap() += 1;
        }
    }

    fn head(url: &str) -> Head<'static> {
        let target = Target::read(url).unwrap();
        Head { method: "PUT", target, headers: "Bound-Part: a:b\r\nRange: bytes=3-\r\n".into(), length: 5, patience: Duration::from_secs(60) }
    }

    #[test]
    fn a_request_goes_out_as_the_engine_has_it() {
        let echo = Arc::new(Echo::default());
        let mut exchange = ByAndroid(Arc::new(Shared(echo.clone()))).open(&head("https://[::1]:8443/v2/a%2Fb?c=d"), b"he".to_vec()).unwrap();
        exchange.send().unwrap();
        exchange.write(b"llo".to_vec()).unwrap();
        assert_eq!(exchange.answer().unwrap(), (201, None));
        assert_eq!((exchange.read().unwrap(), exchange.read().unwrap()), (b"hello".to_vec(), vec![]));
        drop(exchange);
        assert_eq!(*echo.ended.lock().unwrap(), 1);
        let header = |name: &str, value: &str| Header { name: name.into(), value: value.into() };
        let asked = Asked {
            method: "PUT".into(),
            url: "https://[::1]:8443/v2/a%2Fb?c=d".into(),
            headers: vec![header("Bound-Part", "a:b"), header("Range", "bytes=3-")],
            length: 5,
            patience: 60_000,
        };
        assert_eq!(*echo.asked.lock().unwrap(), [asked]);
    }

    #[test]
    fn another_thread_can_end_it() {
        let echo = Arc::new(Echo::default());
        let mut exchange = ByAndroid(Arc::new(Shared(echo))).open(&head("https://relay.example/"), vec![]).unwrap();
        let wake = exchange.wake().unwrap();
        std::thread::spawn(wake).join().unwrap();
        assert_eq!(exchange.answer().unwrap_err().kind(), io::ErrorKind::ConnectionAborted);
    }
}

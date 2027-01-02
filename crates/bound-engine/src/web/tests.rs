//! Against a small server that misbehaves as it's told, and against a real relay.
pub(crate) mod relay;

use std::{
    io::Write,
    net::{TcpListener, TcpStream},
    path::PathBuf,
    sync::{
        atomic::{AtomicUsize, Ordering::SeqCst},
        mpsc::{Receiver, channel},
    },
    thread::{self, sleep},
    time::Instant,
};

use super::*;

const MIB: usize = 1 << 20;

/// What a request began with. The rest of it is still to be read.
struct Asked {
    head: String,
    stream: TcpStream,
    /// Of the body, along with the head.
    early: Vec<u8>,
}
impl Asked {
    fn read(mut stream: TcpStream) -> Option<Self> {
        let mut head = vec![];
        loop {
            if let Some(end) = head.windows(4).position(|end| end == b"\r\n\r\n") {
                let early = head.split_off(end + 4);
                return Some(Self { head: String::from_utf8(head).unwrap(), stream, early });
            }
            let mut some = [0; 1000];
            let count = stream.read(&mut some).ok().filter(|count| *count > 0)?;
            head.extend(&some[..count]);
        }
    }
    fn header(&self, name: &str) -> Option<&str> {
        self.head.lines().filter_map(|line| line.split_once(": ")).find(|(one, _)| one.eq_ignore_ascii_case(name)).map(|(_, value)| value)
    }
    fn body(&mut self) -> Vec<u8> {
        let length = self.header("content-length").unwrap().parse().unwrap();
        let mut body = std::mem::take(&mut self.early);
        let (some, mut rest) = (body.len(), vec![0; length]);
        self.stream.read_exact(&mut rest[some..]).unwrap();
        body.resize(length, 0);
        body[some..].copy_from_slice(&rest[some..]);
        body
    }
    /// A client that doesn't want all of it is fine.
    fn answer(&mut self, start: &str, body: &[u8]) {
        let _ = self.stream.write_all(format!("HTTP/1.1 {start}\r\nConnection: close\r\n\r\n").as_bytes());
        let _ = self.stream.write_all(body);
    }
}

/// A relay that does this with every request.
fn relay(answer: impl Fn(Asked) + Send + Sync + 'static) -> Web {
    let (listener, answer) = (TcpListener::bind("127.0.0.1:0").unwrap(), Arc::new(answer));
    let address = format!("http://{}", listener.local_addr().unwrap());
    thread::spawn(move || {
        for stream in listener.incoming() {
            let answer = answer.clone();
            thread::spawn(move || Asked::read(stream.unwrap()).map(|asked| answer(asked)));
        }
    });
    at(&address)
}

fn new() -> Web {
    Web::new((crate::tests::platform().carrier)().unwrap())
}

fn at(address: &str) -> Web {
    Web { test_relays: [Some(address.into()), None], ..new() }
}

fn request(method: &str, body: &[u8]) -> RelayRequest {
    let (url, proof, header) = ("https://relay.example/v2/inbox?wait=1".into(), "pr-_oof".into(), "Bound-Request".into());
    RelayRequest { number: 1, method: method.into(), url, proof, body: body.into(), waits: 0, header }
}

/// Bytes that are nowhere the same.
fn bytes(count: usize) -> Vec<u8> {
    (0..count).map(|n| (n * 31 + n / 251) as u8).collect()
}

struct Part(RelayUpload, PathBuf);
impl Part {
    fn new(test: &str, content: &[u8]) -> Self {
        let path = std::env::temp_dir().join(format!("bound-web-{test}-{}", std::process::id()));
        std::fs::write(&path, content).unwrap();
        let (url, proof) = ("https://relay.example/v2/transfers/1/parts/0".into(), "proof".into());
        Self(RelayUpload { number: 1, part: 0, bytes: content.len() as u64, url, proof, path: path.to_str().unwrap().into() }, path)
    }
}
impl Drop for Part {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.1);
    }
}

/// Cancels this a moment after the other side says so. Returns when that was, if it did.
fn cancel_soon(cancel: &Cancel, when: Receiver<()>) -> thread::JoinHandle<Option<Instant>> {
    let cancel = cancel.clone();
    thread::spawn(move || {
        let told = when.recv_timeout(Duration::from_secs(10));
        sleep(Duration::from_millis(100));
        let now = Instant::now();
        cancel.cancel();
        told.is_ok().then_some(now)
    })
}

fn is_cancelled<T>(result: &Result<T, Failure>, when: thread::JoinHandle<Option<Instant>>) -> bool {
    when.join().unwrap().is_some_and(|when| when.elapsed() < Duration::from_secs(1)) && matches!(result, Err(Failure::Cancelled))
}

#[test]
fn a_request_says_only_what_it_has_to() {
    let (heard, asked) = channel();
    let web = relay(move |mut asked| {
        let body = if asked.head.starts_with("GET") { vec![] } else { asked.body() };
        heard.send((asked.head.clone(), body)).unwrap();
        asked.answer("200 OK\r\nSet-Cookie: a=b", b"yes");
    });
    for (method, body) in [("GET", vec![]), ("POST", vec![]), ("PUT", bytes(300_000))] {
        let answer = web.send(request(method, &body), &Cancel::default()).unwrap();
        assert_eq!(answer, Answer { status: 200, body: b"yes".into() });
        let (head, arrived) = asked.recv().unwrap();
        assert!(arrived == body);
        let mut lines = head.trim_end().lines();
        assert!(lines.next().unwrap().starts_with(&format!("{method} /v2/inbox?wait=1 HTTP/1.")));
        let mut headers: Vec<_> = lines.map(|line| line.split_once(": ").unwrap()).map(|(name, value)| (name.to_lowercase(), value)).collect();
        headers.sort();
        headers.retain(|(name, _)| !["host", "connection"].contains(&name.as_str()));
        let length = body.len().to_string();
        let mut expected = vec![("accept-encoding", "identity"), ("bound-request", "pr-_oof"), ("content-length", &length), ("user-agent", "Bound")];
        if method == "GET" {
            expected.remove(2);
        }
        assert_eq!(headers.iter().map(|(name, value)| (name.as_str(), *value)).collect::<Vec<_>>(), expected);
    }
}

#[test]
fn redirects_are_not_followed() {
    let count = Arc::new(AtomicUsize::new(0));
    let counted = count.clone();
    let web = relay(move |mut asked| {
        counted.fetch_add(1, SeqCst);
        asked.answer("302 Found\r\nLocation: /elsewhere\r\nContent-Length: 4", b"away");
    });
    let away = Answer { status: 302, body: b"away".into() };
    assert_eq!(web.send(request("GET", b""), &Cancel::default()).unwrap(), away);
    assert_eq!(web.receive(&request("GET", b""), 0, &Cancel::default(), |_| panic!()).unwrap(), away);
    assert_eq!(count.load(SeqCst), 2);
}

#[test]
fn nobody_gets_to_sign_in() {
    let count = Arc::new(AtomicUsize::new(0));
    let counted = count.clone();
    let web = relay(move |mut asked| {
        counted.fetch_add(1, SeqCst);
        asked.answer("401 Unauthorized\r\nWWW-Authenticate: NTLM\r\nWWW-Authenticate: Negotiate\r\nContent-Length: 2", b"no");
    });
    assert_eq!(web.send(request("GET", b""), &Cancel::default()).unwrap(), Answer { status: 401, body: b"no".into() });
    assert_eq!(count.load(SeqCst), 1);
}

#[test]
fn answers_cant_be_too_long() {
    for says_so in [true, false] {
        for (length, is_fine) in [(2 * MIB, true), (2 * MIB + 1, false), (50 * MIB, false)] {
            let length_line = if says_so { format!("\r\nContent-Length: {length}") } else { String::new() };
            let web = relay(move |mut asked| {
                asked.answer(&format!("{} OK{length_line}", if asked.header("range").is_some() { 404 } else { 200 }), &vec![1; length]);
            });
            let answers = [web.send(request("GET", b""), &Cancel::default()), web.receive(&request("GET", b""), 1, &Cancel::default(), |_| panic!())];
            for answer in answers {
                match answer {
                    Ok(answer) => assert!(is_fine && answer.body.len() == length),
                    Err(Failure::TooLarge) => assert!(!is_fine),
                    Err(other) => panic!("{other:?}"),
                }
            }
        }
    }
}

#[test]
fn only_the_part_that_was_asked_for_is_taken() {
    let web = relay(|mut asked| {
        // It says in its proof what it wants to be told.
        let status = asked.header("bound-request").unwrap().to_owned();
        asked.answer(&format!("{status} Some"), asked.header("range").unwrap_or("all").to_owned().as_bytes());
    });
    let ask = |status: u16, from| {
        let (mut taken, proof) = (vec![], status.to_string());
        let answer = web.receive(&RelayRequest { proof, ..request("GET", b"") }, from, &Cancel::default(), |some| taken.extend(some));
        (answer, String::from_utf8(taken).unwrap())
    };
    assert!(matches!(ask(200, 0), (Ok(Answer { status: 200, body }), taken) if body.is_empty() && taken == "all"));
    assert!(matches!(ask(206, 5_000_000_000), (Ok(Answer { status: 206, body }), taken) if body.is_empty() && taken == "bytes=5000000000-"));
    for (status, from) in [(200, 5), (206, 0)] {
        assert!(matches!(ask(status, from), (Err(Failure::WrongPart), taken) if taken.is_empty()));
    }
    assert!(matches!(ask(404, 5), (Ok(Answer { status: 404, body }), taken) if body == b"bytes=5-" && taken.is_empty()));
}

#[test]
fn a_relay_has_only_so_much_time() {
    // Something has to move, but all of it may take longer.
    let web = relay(|mut asked| {
        asked.answer("200 OK\r\nContent-Length: 6", b"");
        let is_whole = asked.head.starts_with("GET");
        for _ in 0..if is_whole { 6 } else { 3 } {
            sleep(Duration::from_millis(300));
            asked.stream.write_all(b"a").unwrap();
        }
        if !is_whole {
            sleep(Duration::from_secs(5));
        }
    });
    let ask = |method| web.send_within(Duration::from_millis(1000), request(method, b""), &Cancel::default());
    assert_eq!(ask("GET").unwrap().body, b"aaaaaa");
    let begun = Instant::now();
    assert!(matches!(ask("DELETE"), Err(Failure::NoAnswer(error)) if error.kind() == io::ErrorKind::TimedOut));
    assert!(begun.elapsed() > Duration::from_millis(1500) && begun.elapsed() < Duration::from_secs(4));

    let silent = relay(|asked| {
        sleep(Duration::from_secs(5));
        drop(asked);
    });
    let begun = Instant::now();
    let answer = silent.send_within(Duration::from_millis(300), request("GET", b""), &Cancel::default());
    assert!(matches!(answer, Err(Failure::NoAnswer(error)) if error.kind() == io::ErrorKind::TimedOut));
    assert!(begun.elapsed() < Duration::from_secs(2));
}

#[test]
fn whatever_goes_on_can_be_cancelled() {
    // Before it starts.
    let (heard, asked) = channel();
    let cancel = Cancel::default();
    cancel.cancel();
    let web = relay(move |_| heard.send(()).unwrap());
    assert!(matches!(web.send(request("GET", b""), &cancel), Err(Failure::Cancelled)));
    assert!(asked.recv_timeout(Duration::from_millis(200)).is_err());

    // While the relay waits on purpose.
    let (heard, asked) = channel();
    let (closed, over) = channel();
    let web = relay(move |mut asked| {
        heard.send(()).unwrap();
        // The relay hears of it too.
        let _ = asked.stream.read(&mut [0]);
        closed.send(()).unwrap();
    });
    let cancel = Cancel::default();
    let when = cancel_soon(&cancel, asked);
    assert!(is_cancelled(&web.send(RelayRequest { waits: 60, ..request("GET", b"") }, &cancel), when));
    over.recv_timeout(Duration::from_secs(5)).unwrap();

    // While a file arrives, and then nothing more.
    let (heard, asked) = channel();
    let web = relay(move |mut asked| {
        asked.answer("200 OK\r\nContent-Length: 100", b"some");
        let _ = asked.stream.read(&mut [0]);
    });
    let cancel = Cancel::default();
    let when = cancel_soon(&cancel, asked);
    assert!(is_cancelled(&web.receive(&request("GET", b""), 0, &cancel, |_| heard.send(()).unwrap()), when));

    // While a file goes, and the relay takes no more of it.
    let (heard, asked) = channel();
    let (end, until) = channel::<()>();
    let until = Mutex::new(until);
    let web = relay(move |asked| {
        heard.send(()).unwrap();
        let _ = until.lock().unwrap().recv();
        drop(asked);
    });
    let part = Part::new("cancel", &vec![1; 64 * MIB]);
    let cancel = Cancel::default();
    let when = cancel_soon(&cancel, asked);
    let mut gone = 0;
    assert!(is_cancelled(&web.upload(&part.0, &cancel, |bytes| gone = bytes), when));
    assert!(gone < 64 * MIB as u64);
    drop(end);

    // Nothing more is taken, though more is here already.
    let web = relay(|mut asked| asked.answer("200 OK", &[1; 4 * MIB]));
    let (cancel, mut taken) = (Cancel::default(), 0);
    let result = web.receive(&request("GET", b""), 0, &cancel, |_| {
        taken += 1;
        cancel.cancel();
    });
    assert!(matches!(result, Err(Failure::Cancelled)) && taken == 1);
}

#[test]
fn cancelling_one_leaves_the_others_alone() {
    let web = relay(|mut asked| {
        let proof = asked.header("bound-request").unwrap().to_owned();
        sleep(Duration::from_millis(proof.len() as u64 % 3));
        asked.answer("200 OK", proof.repeat(20_000).as_bytes());
    });
    thread::scope(|scope| {
        for thread in 0..16 {
            let web = &web;
            scope.spawn(move || {
                for n in 0..40 {
                    let proof = format!("{}{n}", "x".repeat(thread));
                    let cancel = Cancel::default();
                    let other = cancel.clone();
                    let canceller = (n % 2 == 1).then(|| {
                        thread::spawn(move || {
                            sleep(Duration::from_micros((thread * 400 + n * 50) as u64));
                            other.cancel();
                        })
                    });
                    match web.send(RelayRequest { proof: proof.clone(), ..request("GET", b"") }, &cancel) {
                        Ok(answer) => assert!(answer.body == proof.repeat(20_000).as_bytes()),
                        Err(Failure::Cancelled) => assert!(canceller.is_some()),
                        Err(other) => panic!("{other:?}"),
                    }
                    if let Some(one) = canceller {
                        one.join().unwrap();
                    }
                }
            });
        }
    });
}

#[test]
fn a_part_goes_as_it_is() {
    let (heard, asked) = channel();
    let web = relay(move |mut asked| {
        let body = asked.body();
        heard.send((asked.head.clone(), body)).unwrap();
        asked.answer("202 Accepted", b"");
    });
    for length in [0, 1, PIECE, 5 * MIB + 3] {
        let content = bytes(length);
        let part = Part::new("upload", &content);
        let mut progress = vec![];
        let answer = web.upload(&part.0, &Cancel::default(), |gone| progress.push(gone)).unwrap();
        assert_eq!(answer, Answer { status: 202, body: vec![] });
        let (head, body) = asked.recv().unwrap();
        assert!(head.starts_with("PUT /v2/transfers/1/parts/0 ") && head.contains("Bound-Part: proof\r\n"));
        assert!(body == content);
        assert!(progress.is_sorted_by(|one, next| one < next));
        assert_eq!((progress.len(), progress.last().copied().unwrap_or(0)), (length.div_ceil(PIECE), length as u64));
    }
    let mut gone = Part::new("gone", b"").0.clone();
    gone.path += "-never";
    assert!(matches!(web.upload(&gone, &Cancel::default(), |_| {}), Err(Failure::NoAnswer(error)) if error.kind() == io::ErrorKind::NotFound));
}

#[test]
fn a_part_can_be_refused() {
    // As the relay does: it answers at once, and reads the rest all the same.
    let web = relay(|mut asked| {
        let length: u64 = asked.header("content-length").unwrap().parse().unwrap();
        asked.answer("507 Full\r\nContent-Length: 4", b"full");
        let _ = asked.stream.take(length - asked.early.len() as u64).read_to_end(&mut vec![]);
    });
    let part = Part::new("refused", &vec![1; 64 * MIB]);
    assert_eq!(web.upload(&part.0, &Cancel::default(), |_| {}).unwrap(), Answer { status: 507, body: b"full".into() });

    // Otherwise the answer may not get here, but nothing waits for it.
    let web = relay(|mut asked| asked.answer("507 Full", b"full"));
    let begun = Instant::now();
    let _ = web.upload(&part.0, &Cancel::default(), |_| {});
    assert!(begun.elapsed() < Duration::from_secs(10));
}

#[test]
fn a_file_arrives_as_fast_as_its_taken() {
    let sent = Arc::new(AtomicUsize::new(0));
    let (counted, content) = (sent.clone(), Arc::new(bytes(96 * MIB)));
    let all = content.clone();
    let web = relay(move |mut asked| {
        asked.answer(&format!("200 OK\r\nContent-Length: {}", all.len()), b"");
        for some in all.chunks(100_000) {
            asked.stream.write_all(some).unwrap();
            counted.fetch_add(some.len(), SeqCst);
        }
    });
    let (mut arrived, mut largest) = (Vec::with_capacity(content.len()), 0);
    let answer = web.receive(&request("GET", b""), 0, &Cancel::default(), |some| {
        if arrived.is_empty() {
            sleep(Duration::from_secs(1));
            let ahead = sent.load(SeqCst);
            println!("The relay got {ahead} bytes ahead.");
            assert!(ahead < 32 * MIB);
        }
        largest = largest.max(some.len());
        arrived.extend(some);
    });
    assert_eq!(answer.unwrap(), Answer { status: 200, body: vec![] });
    assert!(arrived == *content && largest <= PIECE);
}

#[test]
fn what_is_here_doesnt_wait_for_more() {
    let (taken, go_on) = channel::<()>();
    let go_on = Mutex::new(go_on);
    let web = relay(move |mut asked| {
        asked.answer("200 OK\r\nContent-Length: 30", b"");
        for _ in 0..3 {
            asked.stream.write_all(&[1; 10]).unwrap();
            go_on.lock().unwrap().recv_timeout(Duration::from_secs(5)).unwrap();
        }
    });
    let mut arrived = 0;
    let answer = web.receive(&request("GET", b""), 0, &Cancel::default(), |some| {
        arrived += some.len();
        taken.send(()).unwrap();
    });
    assert!(answer.is_ok() && arrived == 30);
}

#[test]
fn half_an_answer_is_none() {
    let web = relay(|mut asked| asked.answer("200 OK\r\nContent-Length: 100", b"half"));
    assert!(matches!(web.send(request("GET", b""), &Cancel::default()), Err(Failure::NoAnswer(_))));
    assert!(matches!(web.receive(&request("GET", b""), 0, &Cancel::default(), |_| {}), Err(Failure::NoAnswer(_))));
    let web = relay(drop);
    assert!(matches!(web.send(request("GET", b""), &Cancel::default()), Err(Failure::NoAnswer(_))));
}

#[test]
fn nothing_goes_elsewhere_without_tls() {
    let read = |url| Target::read(url).map(|place| (place.host, place.port, place.path, place.is_plain));
    assert_eq!(read("https://relay.example/v2/a?b=c"), Some(("relay.example".into(), 443, "/v2/a?b=c".into(), false)));
    assert_eq!(read("https://relay.example:8443/"), Some(("relay.example".into(), 8443, "/".into(), false)));
    assert_eq!(read("https://[2001:db8::1]/"), Some(("[2001:db8::1]".into(), 443, "/".into(), false)));
    assert_eq!(read("http://127.0.0.1:80/"), TESTS.then(|| ("127.0.0.1".into(), 80, "/".into(), true)));
    for bad in ["http://relay.example/", "http://192.0.2.1/", "ftp://127.0.0.1/", "https://relay.example", "https://relay.example:x/", ""] {
        assert_eq!(read(bad), None, "{bad}");
    }
    let web = Web { test_relays: [Some("http://192.0.2.1".into()), Some("http://127.0.0.1:1".into())], ..new() };
    assert!(
        matches!(web.send(request("GET", b""), &Cancel::default()), Err(Failure::NoAnswer(error)) if error.kind() == io::ErrorKind::InvalidInput)
    );
    assert_eq!(web.place_of("https://theirs.example/v2/a"), "http://127.0.0.1:1/v2/a");
}

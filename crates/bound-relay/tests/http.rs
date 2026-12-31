//! Devices that talk to a real relay: over HTTP, with its records and parts on disk.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

// The signing helpers are the same as for the relay's rules.
#[path = "http/any_device.rs"]
mod any_device;
#[cfg(debug_assertions)]
#[path = "http/apple.rs"]
mod apple;
#[path = "http/bodies.rs"]
mod bodies;
#[allow(dead_code, clippy::duplicate_mod)]
#[path = "../../bound-relay-core/tests/common/mod.rs"]
mod common;
#[path = "http/deletion.rs"]
mod deletion;
#[path = "http/people.rs"]
mod people;
#[cfg(debug_assertions)]
#[path = "http/push.rs"]
mod push;

use std::{
    net::SocketAddr,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};

use bound_domain::*;
use bound_relay::{
    care,
    config::Config,
    hex,
    http::{App, internal, now, public},
    parts::DiskParts,
    store::SqliteStore,
};
use bound_wire::*;
use common::{ADDRESS, Upload, enroll, long_proof, sign_with, two_devices};
use sha2::{Digest, Sha256};
use tokio::{
    io::{AsyncReadExt as _, AsyncWriteExt as _},
    net::{TcpListener, TcpStream},
};

struct Folder(PathBuf);
impl Folder {
    fn new(name: &str) -> Self {
        let path = std::env::temp_dir().join(format!("bound-relay-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }
    fn files(&self) -> usize {
        let folders = std::fs::read_dir(self.0.join("transfers")).unwrap();
        folders.map(|folder| std::fs::read_dir(folder.unwrap().path()).unwrap().count()).sum()
    }
    /// What a stopped upload leaves is deleted a moment after its answer.
    async fn soon_has(&self, files: usize) {
        for _ in 0..100 {
            if self.files() == files {
                return;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert_eq!(self.files(), files);
    }
}
impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

struct Server {
    app: Arc<App>,
    outside: SocketAddr,
    inside: SocketAddr,
}

struct Reply {
    status: u16,
    head: String,
    body: Vec<u8>,
}
impl Reply {
    fn text(&self) -> &str {
        std::str::from_utf8(&self.body).unwrap()
    }
    #[track_caller]
    fn is(self, status: u16, body: &str) {
        assert_eq!((self.status, self.text()), (status, body));
    }
}

async fn ask(to: SocketAddr, method: &str, path: &str, headers: &[(&str, String)], body: &[u8]) -> Reply {
    let mut stream = TcpStream::connect(to).await.unwrap();
    let mut head = format!("{method} {path} HTTP/1.1\r\nHost: relay\r\nConnection: close\r\nContent-Length: {}\r\n", body.len());
    headers.iter().for_each(|(name, value)| head += &format!("{name}: {value}\r\n"));
    // The relay may answer before it has everything. If the rest came after it closed, the answer would be
    // lost, so a short body goes along with the head.
    let (first, rest) = body.split_at(body.len().min(16 * 1024));
    stream.write_all(&[format!("{head}\r\n").as_bytes(), first].concat()).await.unwrap();
    let _ = stream.write_all(rest).await;
    let mut reply = Vec::new();
    stream.read_to_end(&mut reply).await.unwrap();
    let end = reply.windows(4).position(|bytes| bytes == b"\r\n\r\n").unwrap();
    let head = String::from_utf8(reply[..end].into()).unwrap().to_lowercase();
    Reply { status: head[9..12].parse().unwrap(), head, body: reply[end + 4..].into() }
}

fn nonce() -> [u8; 16] {
    let mut nonce = [0; 16];
    getrandom::fill(&mut nonce).unwrap();
    nonce
}

async fn start(folder: &Path) -> Server {
    start_with(folder, |_| None).await
}

async fn start_with(folder: &Path, more: impl Fn(&str) -> Option<String>) -> Server {
    let settings = |name: &str| match name {
        _ if more(name).is_some() => more(name),
        "BOUND_PUBLIC_URL" => Some(ADDRESS.into()),
        "BOUND_TRUSTED_PROXIES" => Some("192.0.2.1".into()),
        "BOUND_MIN_FREE_DISK" => Some("1MB".into()),
        "BOUND_LOG_LEVEL" => Some("warn".into()),
        _ => None,
    };
    let config = Config::load(settings).unwrap();
    let store = SqliteStore::open(&folder.join("relay.sqlite")).unwrap();
    let app = App::new(config, store, DiskParts::open(&folder.join("transfers")).unwrap()).unwrap();
    let [outside, inside] = [TcpListener::bind("127.0.0.1:0").await.unwrap(), TcpListener::bind("127.0.0.1:0").await.unwrap()];
    let server = Server { app: app.clone(), outside: outside.local_addr().unwrap(), inside: inside.local_addr().unwrap() };
    let service = public(app.clone()).into_make_service_with_connect_info::<SocketAddr>();
    tokio::spawn(axum::serve(outside, service).into_future());
    tokio::spawn(axum::serve(inside, internal(app)).into_future());
    server
}

impl Server {
    async fn signed(&self, log: &IdentityLog, by: u8, method: &str, path: &str, body: &[u8]) -> Reply {
        self.signed_with(log, by, method, path, body, vec![]).await
    }

    async fn signed_with(&self, log: &IdentityLog, by: u8, method: &str, path: &str, body: &[u8], mut more: Vec<(&str, String)>) -> Reply {
        more.push(("Bound-Request", write_header(&long_proof(log.id(), by, now(), nonce(), (method, path, body)))));
        ask(self.outside, method, path, &more, body).await
    }

    async fn register(&self, log: &IdentityLog, code: [u8; 16]) -> Reply {
        let body = encode_registration(&code, &encode_log(log.entries()));
        self.signed(log, 1, "POST", "/v1/identities", &body).await
    }

    async fn put(&self, file: &File, number: u64, body: &[u8]) -> Reply {
        let part = file.part(number);
        let header = write_header(&encode_upload_part(&part, &sign_with(3, &part_to_sign(&part))));
        let path = format!("{}/parts/{number}", file.path());
        ask(self.outside, "PUT", &path, &[("Bound-Part", header)], body).await
    }

    /// Asks for a part with a header that was signed ahead.
    async fn fetch(&self, log: &IdentityLog, by: u8, file: &File, part: u64) -> Reply {
        let fetch = Fetch { identity: log.id(), device: common::id(by), transfer: file.upload.id(), part, until: now() + 3600 };
        let header = write_header(&encode_fetch(&fetch, &sign_with(3 * by, &fetch_to_sign(ADDRESS, &fetch))));
        ask(self.outside, "GET", &format!("{}/parts/{part}", file.path()), &[("Bound-Fetch", header)], b"").await
    }

    async fn inbox(&self, log: &IdentityLog, by: u8, after: u64, wait: u64) -> Inbox {
        let reply = self.signed(log, by, "GET", &format!("/v1/inbox?after={after}&wait={wait}"), b"").await;
        assert_eq!(reply.status, 200);
        decode_inbox(&reply.body).unwrap()
    }

    async fn status(&self, log: &IdentityLog, file: &File) -> RelayStatus {
        let reply = self.signed(log, 1, "GET", &format!("{}/status", file.path()), b"").await;
        decode_relay_status(&reply.body).unwrap()
    }
}

/// A relay that knows an identity with devices 1 and 2.
async fn with_identity(folder: &Path) -> (Server, IdentityLog) {
    let (server, log) = (start(folder).await, two_devices());
    invite(folder, [1; 16]);
    assert_eq!(server.register(&log, [1; 16]).await.status, 201);
    (server, log)
}

/// What `bound-relay invite` does while the relay runs.
fn invite(folder: &Path, code: [u8; 16]) {
    use bound_relay_core::RelayStore as _;
    let mut store = SqliteStore::open(&folder.join("relay.sqlite")).unwrap();
    store.add_invite(bound_relay_core::hash_invite(&code), now() + 60).unwrap();
}

/// A transfer with contents, from device 1 to device 2.
struct File {
    upload: Upload,
    bytes: Vec<u8>,
}
impl File {
    fn new(log: &IdentityLog, n: u8, length: usize) -> Self {
        let bytes: Vec<u8> = (0..length).map(|i| (i % 251) as u8).collect();
        let mut preamble = Upload::new(log, n, length as u64).preamble;
        preamble.expires_at = now() + 3600;
        Self { upload: Upload::with(preamble, 2), bytes }
    }
    fn path(&self) -> String {
        format!("/v1/transfers/{}", hex(&self.upload.id().0))
    }
    fn body(&self, number: u64) -> &[u8] {
        match number {
            0 => &self.upload.offer,
            n => self.bytes.chunks(PART_BYTES.get() as usize).nth(n as usize - 1).unwrap(),
        }
    }
    fn part(&self, number: u64) -> UploadPart {
        let body = self.body(number);
        UploadPart { preamble: self.upload.preamble.clone(), number, bytes: body.len() as u64, hash: Sha256::digest(body).into() }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_file_waits_for_a_sleeping_device() {
    let folder = Folder::new("waits");
    let (server, log) = with_identity(&folder.0).await;
    let file = File::new(&log, 7, 100_000);
    let path = file.path();
    assert_eq!(server.put(&file, 1, file.body(1)).await.status, 202);
    assert_eq!(server.put(&file, 1, file.body(1)).await.status, 200, "here already");
    assert_eq!(server.status(&log, &file).await, RelayStatus::Uploading(vec![0]));

    // Device 2 is waiting when the last part arrives.
    let started = Instant::now();
    let (inbox, last) = tokio::join!(server.inbox(&log, 2, 0, 30), async {
        tokio::time::sleep(Duration::from_millis(300)).await;
        server.put(&file, 0, file.body(0)).await
    });
    assert_eq!((last.status, inbox.waiting.as_slice()), (201, [file.upload.id()].as_slice()));
    assert!((300..10_000).contains(&started.elapsed().as_millis()), "woken, not timed out");

    // The relay restarts, and still has it.
    server.app.stop();
    drop(server);
    let server = start(&folder.0).await;
    assert_eq!(server.status(&log, &file).await, RelayStatus::Stored);
    assert_eq!(server.signed(&log, 2, "GET", &format!("{path}/offer"), b"").await.body, file.upload.offer);
    server.signed(&log, 2, "GET", &format!("{path}/payload"), b"").await.is(409, "conflict");
    let claim = server.signed(&log, 2, "POST", &format!("{path}/claim"), b"").await;
    assert!((590..=600).contains(&claim.text().parse::<u64>().unwrap()));
    assert_eq!(server.signed(&log, 2, "GET", &format!("{path}/payload"), b"").await.body, file.bytes);

    let receipt = file.upload.receipt(Outcome::Delivered, 2);
    for _ in 0..2 {
        assert_eq!(server.signed(&log, 2, "POST", &format!("{path}/receipt"), &receipt).await.status, 204);
    }
    assert_eq!(server.status(&log, &file).await, RelayStatus::Answered(receipt));
    server.signed(&log, 2, "GET", &format!("{path}/payload"), b"").await.is(410, "gone");
    assert_eq!(folder.files(), 0);
    let metrics = ask(server.inside, "GET", "/metrics", &[], b"").await;
    assert!(metrics.text().contains("bound_transfers_finished_total{result=\"delivered\"} 1\n"), "{}", metrics.text());
    assert!(metrics.text().contains("bound_state{state=\"ready\"} 1\n"));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_download_goes_on_from_any_byte() {
    let folder = Folder::new("ranges");
    let (server, log) = with_identity(&folder.0).await;
    let part = PART_BYTES.get() as usize;
    let file = File::new(&log, 8, part + 1000);
    for number in 0..=2 {
        assert!(server.put(&file, number, file.body(number)).await.status < 300);
    }
    server.signed(&log, 2, "POST", &format!("{}/claim", file.path()), b"").await;
    let size = file.bytes.len();
    for from in [0, part - 10, part, size - 1] {
        let range = vec![("Range", format!("bytes={from}-"))];
        let reply = server.signed_with(&log, 2, "GET", &format!("{}/payload", file.path()), b"", range).await;
        assert_eq!(reply.status, 206);
        assert!(reply.head.contains(&format!("content-range: bytes {from}-{}/{size}", size - 1)), "{}", reply.head);
        assert!(reply.body == file.bytes[from..], "from {from}");
    }
    for (range, status) in [(format!("bytes={size}-"), 416), ("bytes=0-5".into(), 400), ("bytes=-5".into(), 400)] {
        let reply = server.signed_with(&log, 2, "GET", &format!("{}/payload", file.path()), b"", vec![("Range", range)]).await;
        assert_eq!(reply.status, status);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn parts_download_without_the_app() {
    let folder = Folder::new("fetch");
    let (server, log) = with_identity(&folder.0).await;
    let file = File::new(&log, 8, PART_BYTES.get() as usize + 1000);
    for number in 0..=2 {
        assert!(server.put(&file, number, file.body(number)).await.status < 300);
    }
    server.fetch(&log, 2, &file, 1).await.is(409, "conflict");
    let claim = format!("{}/claim", file.path());
    server.signed(&log, 2, "POST", &format!("{claim}?for=ever"), b"").await.is(400, "malformed");
    let lasts: u64 = server.signed(&log, 2, "POST", &format!("{claim}?for=background"), b"").await.text().parse().unwrap();
    assert!((4190..=4200).contains(&lasts), "an hour until it expires, and ten minutes: {lasts}");
    for number in [2, 1, 1] {
        let reply = server.fetch(&log, 2, &file, number).await;
        assert_eq!(reply.status, 200);
        assert!(reply.head.contains(&format!("content-length: {}", file.body(number).len())), "{}", reply.head);
        assert!(reply.body == file.body(number));
    }
    let path = format!("{}/parts/1", file.path());
    ask(server.outside, "GET", &path, &[], b"").await.is(401, "unauthorized");
    server.signed(&log, 2, "GET", &path, b"").await.is(401, "unauthorized");
    server.fetch(&log, 1, &file, 1).await.is(404, "not_found");
    server.fetch(&log, 5, &file, 1).await.is(401, "unauthorized");
    server.fetch(&log, 2, &file, 3).await.is(404, "not_found");

    let entries = common::entries(&common::revoke(&log, 2, Some(1)), 2);
    ask(server.outside, "POST", &format!("/v1/identities/{}/log", hex(&log.id().0)), &[], &entries).await;
    server.fetch(&log, 2, &file, 1).await.is(401, "removed");
}

#[tokio::test(flavor = "multi_thread")]
async fn damaged_parts_leave_nothing_behind() {
    let folder = Folder::new("damaged");
    let (server, log) = with_identity(&folder.0).await;
    let file = File::new(&log, 9, 50_000);
    let mut other = file.bytes.clone();
    other[40_000] ^= 1;
    server.put(&file, 1, &other).await.is(400, "malformed");
    server.put(&file, 1, &other[..49_999]).await.is(400, "malformed");
    server.put(&file, 0, &file.bytes[..file.upload.offer.len()]).await.is(400, "malformed");
    assert_eq!(folder.files(), 0);
    // A connection that breaks off.
    let part = file.part(1);
    let header = write_header(&encode_upload_part(&part, &sign_with(3, &part_to_sign(&part))));
    let head = format!("PUT {}/parts/1 HTTP/1.1\r\nHost: relay\r\nContent-Length: 50000\r\nBound-Part: {header}\r\n\r\n", file.path());
    let mut stream = TcpStream::connect(server.outside).await.unwrap();
    stream.write_all(head.as_bytes()).await.unwrap();
    stream.write_all(&file.bytes[..20_000]).await.unwrap();
    folder.soon_has(1).await;
    drop(stream);
    folder.soon_has(0).await;
    assert_eq!(server.put(&file, 1, file.body(1)).await.status, 202);
    // The sender changes their mind.
    assert_eq!(server.signed(&log, 1, "DELETE", &file.path(), b"").await.status, 204);
    assert_eq!((folder.files(), server.status(&log, &file).await), (0, RelayStatus::Cancelled));
    server.put(&file, 1, file.body(1)).await.is(410, "gone");
}

#[tokio::test(flavor = "multi_thread")]
async fn only_invited_people_get_in() {
    let folder = Folder::new("invited");
    let (server, log) = with_identity(&folder.0).await;
    assert_eq!(server.register(&log, [1; 16]).await.status, 201, "the first answer may be lost");
    let stranger = common::started(4);
    let body = encode_registration(&[1; 16], &encode_log(stranger.entries()));
    server.signed(&stranger, 4, "POST", "/v1/identities", &body).await.is(403, "bad_invite");
    let path = format!("/v1/identities/{}/log", hex(&log.id().0));
    let read = server.signed(&log, 2, "GET", &format!("{path}?from=1"), b"").await;
    assert_eq!((read.status, read.body.is_empty()), (200, false));
    server.signed(&log, 5, "GET", &path, b"").await.is(401, "unauthorized");
    ask(server.outside, "GET", &path, &[], b"").await.is(401, "unauthorized");

    // The same request twice, and one for another path.
    let sign = |path: &str| write_header(&long_proof(log.id(), 2, now(), nonce(), ("GET", path, b"")));
    let header = [("Bound-Request", sign("/v1/inbox"))];
    assert_eq!(ask(server.outside, "GET", "/v1/inbox", &header, b"").await.status, 200);
    ask(server.outside, "GET", "/v1/inbox", &header, b"").await.is(401, "replayed");
    ask(server.outside, "GET", "/v1/inbox?wait=5", &[("Bound-Request", sign("/v1/inbox"))], b"").await.is(401, "unauthorized");

    // A new device can use the relay as soon as the log says so, and the others hear about it.
    let longer = enroll(&log, 3, Policy::UNRESTRICTED);
    let (inbox, added) = tokio::join!(server.inbox(&log, 2, 0, 30), async {
        tokio::time::sleep(Duration::from_millis(200)).await;
        ask(server.outside, "POST", &path, &[], &common::entries(&longer, log.entries().len())).await
    });
    assert_eq!((added.status, inbox.log.sequence), (204, longer.entries().len() as u64 - 1));
    assert_eq!(server.signed(&log, 3, "GET", "/v1/inbox", b"").await.status, 200);
    ask(server.outside, "GET", &format!("/v1/recovery/{}", hex(&[9; 32])), &[], b"").await.is(401, "unauthorized");
    let proof = [(
        "Bound-Request",
        write_header(&encode_recovery(
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs(),
            &common::sign_with(9, b""),
        )),
    )];
    ask(server.outside, "GET", &format!("/v1/recovery/{}", hex(&[9; 32])), &proof, b"").await.is(404, "not_found");
}

#[tokio::test(flavor = "multi_thread")]
async fn addresses_that_keep_failing_have_to_wait() {
    let folder = Folder::new("gate");
    let (server, log) = with_identity(&folder.0).await;
    for _ in 0..20 {
        assert_eq!(server.signed(&log, 5, "GET", "/v1/inbox", b"").await.status, 401);
    }
    server.signed(&log, 5, "GET", "/v1/inbox", b"").await.is(429, "too_many");
    ask(server.outside, "GET", "/healthz", &[], b"").await.is(200, "ok");
    let metrics = ask(server.inside, "GET", "/metrics", &[], b"").await;
    assert!(metrics.text().contains("bound_security_events_total{event=\"auth_failed\"} 20\n"));
}

#[tokio::test(flavor = "multi_thread")]
async fn status_is_only_inside_and_stopping_lets_go() {
    let folder = Folder::new("status");
    let (server, log) = with_identity(&folder.0).await;
    for path in ["/metrics", "/readyz", "/livez"] {
        assert_eq!(ask(server.outside, "GET", path, &[], b"").await.status, 404);
        assert_eq!(ask(server.inside, "GET", path, &[], b"").await.status, 200);
    }
    let checks = ask(server.inside, "GET", "/readyz?verbose", &[], b"").await;
    assert_eq!(checks.text().matches("[+]").count(), 5, "{}", checks.text());
    let started = Instant::now();
    tokio::join!(server.inbox(&log, 2, 0, 30), async {
        tokio::time::sleep(Duration::from_millis(200)).await;
        server.app.stop();
    });
    assert!(started.elapsed() < Duration::from_secs(10));
    server.signed(&log, 2, "GET", "/v1/inbox", b"").await.is(503, "stopping");
    ask(server.inside, "GET", "/readyz", &[], b"").await.is(503, "draining: shutting down\n");
}

/// Sends the start of a request, and leaves the rest of its body to come.
async fn begin(to: SocketAddr, method: &str, path: &str, header: (&str, &str), length: usize, body: &[u8]) -> TcpStream {
    let mut stream = TcpStream::connect(to).await.unwrap();
    let head = format!("{method} {path} HTTP/1.1\r\nHost: relay\r\nContent-Length: {length}\r\n{}: {}\r\n\r\n", header.0, header.1);
    stream.write_all(head.as_bytes()).await.unwrap();
    stream.write_all(body).await.unwrap();
    stream
}

#[tokio::test(flavor = "multi_thread")]
async fn slow_senders_cant_keep_the_relay_busy() {
    let folder = Folder::new("slow");
    let (server, log) = with_identity(&folder.0).await;
    let revoked = common::revoke(&log, 2, Some(1));
    let path = format!("/v1/identities/{}/log", hex(&log.id().0));
    assert_eq!(ask(server.outside, "POST", &path, &[], &common::entries(&revoked, 2)).await.status, 204);

    let file = File::new(&log, 7, 50_000);
    let mut theirs = file.part(1);
    theirs.preamble.sender = common::id(2).into();
    let removed = write_header(&encode_upload_part(&theirs, &sign_with(6, &part_to_sign(&theirs))));
    let mut open = Vec::new();
    for _ in 0..40 {
        open.push(begin(server.outside, "POST", &format!("{}/receipt", file.path()), ("Bound-Request", "AA"), 100, b"x").await);
        open.push(begin(server.outside, "PUT", &format!("{}/parts/1", file.path()), ("Bound-Part", &removed), 50_000, b"x").await);
    }
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(server.signed(&log, 1, "GET", "/v1/inbox", b"").await.status, 200);
    assert_eq!(server.put(&file, 1, file.body(1)).await.status, 202);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_newer_try_replaces_an_older_one() {
    let folder = Folder::new("again");
    let (server, log) = with_identity(&folder.0).await;
    let file = File::new(&log, 7, 50_000);
    let part = file.part(1);
    let header = write_header(&encode_upload_part(&part, &sign_with(3, &part_to_sign(&part))));
    let path = format!("{}/parts/1", file.path());
    // The phone changed networks, and the relay doesn't know yet that this one is dead.
    let _dead = begin(server.outside, "PUT", &path, ("Bound-Part", &header), 50_000, &file.bytes[..20_000]).await;
    folder.soon_has(1).await;
    assert_eq!(server.put(&file, 1, file.body(1)).await.status, 202);
    folder.soon_has(1).await;

    // Many at once end with one good copy.
    let first = file.part(0);
    let header = write_header(&encode_upload_part(&first, &sign_with(3, &part_to_sign(&first))));
    let path = format!("{}/parts/0", file.path());
    let headers = [("Bound-Part", header)];
    let all = futures_util::future::join_all((0..8).map(|_| ask(server.outside, "PUT", &path, &headers, file.body(0)))).await;
    assert!(all.iter().all(|reply| matches!(reply.status, 200 | 201 | 400)) && all.iter().any(|reply| reply.status < 300));
    assert_eq!(server.status(&log, &file).await, RelayStatus::Stored);
    folder.soon_has(2).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn anyone_may_ask_only_so_often() {
    let folder = Folder::new("open");
    let (server, log) = with_identity(&folder.0).await;
    let path = format!("/v1/identities/{}/log", hex(&log.id().0));
    let body = common::entries(&log, 0);
    let mut accepted = 0;
    for _ in 0..70 {
        accepted += u32::from(ask(server.outside, "POST", &path, &[("Bound-Request", "x".into())], &body).await.status == 204);
    }
    assert_eq!(accepted, 60, "a header that isn't a signature changes nothing");
    assert_eq!(server.signed(&log, 1, "GET", "/v1/inbox", b"").await.status, 200);
}

#[tokio::test(flavor = "multi_thread")]
async fn records_without_files_dont_count() {
    let folder = Folder::new("lost");
    let (server, log) = with_identity(&folder.0).await;
    let file = File::new(&log, 7, 1000);
    for number in 0..=1 {
        assert!(server.put(&file, number, file.body(number)).await.status < 300);
    }
    server.app.stop();
    drop(server);
    std::fs::remove_dir_all(folder.0.join("transfers")).unwrap();
    let server = start(&folder.0).await;
    server.signed(&log, 1, "GET", &format!("{}/status", file.path()), b"").await.is(404, "not_found");
    assert_eq!(server.put(&file, 1, file.body(1)).await.status, 202, "it can be sent again");
}

/// Every file in a data folder.
fn names(folder: &Path) -> Vec<String> {
    let mut names: Vec<_> = std::fs::read_dir(folder).unwrap().map(|file| file.unwrap().file_name().into_string().unwrap()).collect();
    names.sort();
    names
}

#[tokio::test(flavor = "multi_thread")]
async fn a_backup_works_at_another_place() {
    let (folder, elsewhere) = (Folder::new("backup"), Folder::new("restored"));
    assert!(care::back_up(&folder.0, &mut vec![]).is_err(), "nothing there");
    let (server, log) = with_identity(&folder.0).await;
    let file = File::new(&log, 7, 1000);
    for number in [0, 1] {
        server.put(&file, number, file.body(number)).await;
    }
    invite(&folder.0, [2; 16]);
    let before = names(&folder.0);
    let mut backup = Vec::new();
    care::back_up(&folder.0, &mut backup).unwrap();
    assert_eq!(names(&folder.0), before, "nothing left behind");
    assert_eq!(server.status(&log, &file).await, RelayStatus::Stored, "it goes on");

    for bad in [&b"hello"[..], &backup[..backup.len() / 2], &[]] {
        assert!(care::restore(&elsewhere.0, &mut &*bad).is_err());
        assert_eq!(names(&elsewhere.0), [""; 0]);
    }
    assert_eq!(care::restore(&elsewhere.0, &mut &backup[..]), Ok(1));
    assert_eq!(names(&elsewhere.0), ["relay.sqlite"]);
    assert!(care::restore(&elsewhere.0, &mut &backup[..]).unwrap_err().contains("already"));

    // Its devices need no setup. The file isn't there, and the sender learns that.
    let server = start(&elsewhere.0).await;
    assert_eq!(server.inbox(&log, 2, 0, 0).await.waiting, []);
    assert_eq!(server.signed(&log, 1, "GET", &format!("{}/status", file.path()), b"").await.status, 404);
    // An invite from before can't be used again.
    let other = common::started(9);
    assert_eq!(server.signed(&other, 9, "POST", "/v1/identities", &encode_registration(&[2; 16], &encode_log(other.entries()))).await.status, 403);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_database_of_the_first_version_keeps_everything() {
    let folder = Folder::new("upgrade");
    let (server, log) = with_identity(&folder.0).await;
    let file = File::new(&log, 7, 1000);
    for number in [0, 1] {
        server.put(&file, number, file.body(number)).await;
    }
    server.app.stop();
    // What later versions added. A test in `store.rs` watches that the first stays as it was.
    let path = folder.0.join("relay.sqlite");
    let records = rusqlite::Connection::open(&path).unwrap();
    let undo = "DROP INDEX answered_for_any; ALTER TABLE transfer DROP COLUMN any_to; DROP INDEX answered_from_person; ALTER TABLE transfer DROP COLUMN person_to; DROP TABLE note; DROP TABLE drop_box; DROP TABLE people;
        DROP TABLE push; DROP TABLE push_token; PRAGMA user_version = 1;";
    records.execute_batch(undo).unwrap();
    let rows = |records: &rusqlite::Connection| {
        let count = |table: &str| records.query_row(&format!("SELECT count(*) FROM {table}"), [], |row| row.get::<_, u32>(0)).unwrap();
        ["identity", "transfer", "part", "prekeys", "invite"].map(count)
    };
    let before = rows(&records);
    assert_eq!(before[..3], [1, 1, 2]);
    let mut backup = Vec::new();
    records.execute("VACUUM INTO ?1", [folder.0.join("old").to_str().unwrap()]).unwrap();
    std::io::Read::read_to_end(&mut std::fs::File::open(folder.0.join("old")).unwrap(), &mut backup).unwrap();

    let server = start(&folder.0).await;
    assert_eq!(rows(&records), before);
    assert_eq!(server.inbox(&log, 2, 0, 0).await.waiting, [file.upload.id()]);
    assert_eq!(server.signed(&log, 2, "GET", &format!("{}/offer", file.path()), b"").await.body, file.upload.offer);
    let copy = rusqlite::Connection::open(folder.0.join("before-upgrade.sqlite")).unwrap();
    assert_eq!((rows(&copy), copy.pragma_query_value(None, "user_version", |row| row.get(0)).unwrap()), (before, 1));

    // So does a backup from then.
    let other = Folder::new("upgrade-backup");
    assert_eq!(care::restore(&other.0, &mut backup.as_slice()), Ok(1));
}

/// The records of a relay of v0.2, with everything as it was except for the dates, and the files that they are about.
fn records_of_v02(folder: &Path, log: &IdentityLog) -> (rusqlite::Connection, [File; 4]) {
    let records = rusqlite::Connection::open(folder.join("relay.sqlite")).unwrap();
    records.execute_batch(include_str!("v0.2.sql")).unwrap();
    // Made once, because the dates are also in the preamble, and so in part 0.
    let files = [7, 8, 9, 10].map(|n| File::new(log, n, 1000));
    for file in &files {
        let id = file.upload.id().0;
        let preamble = encode_preamble(&file.upload.preamble);
        let end = file.upload.preamble.expires_at as i64;
        records.execute("UPDATE transfer SET preamble = ?2, their_expiry = ?3, expires_at = ?3 WHERE id = ?1", (id, preamble, end)).unwrap();
        records.execute("UPDATE part SET hash = ?2 WHERE transfer = ?1 AND number = 0", (id, file.part(0).hash)).unwrap();
    }
    records.execute("UPDATE transfer SET ended_at = ?1 WHERE ended_at IS NOT NULL", [now() as i64]).unwrap();
    (records, files)
}

#[tokio::test(flavor = "multi_thread")]
async fn a_database_of_v02_keeps_everything() {
    let (folder, log) = (Folder::new("upgrade-v02"), two_devices());
    let (records, [stored, unfinished, cancelled, answered]) = records_of_v02(&folder.0, &log);
    let rows = |records: &rusqlite::Connection| {
        let tables = ["identity", "transfer", "part", "prekeys", "invite", "push_token", "push"];
        tables.map(|table| records.query_row(&format!("SELECT count(*) FROM {table}"), [], |row| row.get::<_, u32>(0)).unwrap())
    };
    let before = rows(&records);
    assert_eq!(before, [1, 4, 6, 0, 0, 1, 0]);
    // The parts on disk are the ones that v0.2 wrote.
    for (file, number) in [(&stored, 0), (&stored, 1), (&unfinished, 1)] {
        let place = folder.0.join("transfers").join(hex(&file.upload.id().0));
        std::fs::create_dir_all(&place).unwrap();
        std::fs::write(place.join(format!("{number}-{}", hex(&file.part(number).hash))), file.body(number)).unwrap();
    }

    let server = start(&folder.0).await;
    assert_eq!(rows(&records), before);
    let copy = rusqlite::Connection::open(folder.0.join("before-upgrade.sqlite")).unwrap();
    assert_eq!((rows(&copy), copy.pragma_query_value(None, "user_version", |row| row.get(0)).unwrap()), (before, 2));

    // A v0.2 app goes on as if nothing had happened.
    let reply = server.signed(&log, 2, "GET", "/v1/inbox?after=0&wait=0", b"").await;
    let inbox = decode_inbox(&reply.body).unwrap();
    assert_eq!((inbox.waiting.as_slice(), &reply.body), ([stored.upload.id()].as_slice(), &encode_inbox(&inbox)));
    assert_eq!(server.status(&log, &unfinished).await, RelayStatus::Uploading(vec![0]));
    assert_eq!(server.status(&log, &cancelled).await, RelayStatus::Cancelled);
    assert!(matches!(server.status(&log, &answered).await, RelayStatus::Answered(_)));
    server.put(&unfinished, 0, unfinished.body(0)).await.is(201, "");
    for file in [&stored, &unfinished] {
        assert_eq!(server.signed(&log, 2, "GET", &format!("{}/offer", file.path()), b"").await.body, file.upload.offer);
        assert_eq!(server.signed(&log, 2, "POST", &format!("{}/claim", file.path()), b"").await.status, 200);
        assert_eq!(server.signed(&log, 2, "GET", &format!("{}/payload", file.path()), b"").await.body, file.bytes);
        let receipt = file.upload.receipt(Outcome::Delivered, 2);
        server.signed(&log, 2, "POST", &format!("{}/receipt", file.path()), &receipt).await.is(204, "");
    }
    // And its owner can now have people.
    server.signed(&log, 1, "PUT", &format!("/v1/drops/{}", hex(&common::drop_id(100).0)), &encode_new_drop(&common::public(100))).await.is(204, "");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_removed_identity_is_gone_at_once() {
    let folder = Folder::new("removed");
    let (server, log) = with_identity(&folder.0).await;
    let file = File::new(&log, 7, 1000);
    for number in [0, 1] {
        server.put(&file, number, file.body(number)).await;
    }
    std::fs::write(folder.0.join("before-upgrade.sqlite"), b"old").unwrap();
    let all = care::list(&folder.0).unwrap();
    assert_eq!((all.len(), all[0].id, all[0].devices), (1, log.id(), 2));
    assert_eq!(all[0].bytes, 1000 + file.body(0).len() as u64);

    let id = hex(&log.id().0);
    assert!(care::remove(&folder.0, &id[..7]).is_err(), "too short");
    assert!(care::remove(&folder.0, "0123456789").is_err());
    assert_eq!(server.inbox(&log, 2, 0, 0).await.waiting.len(), 1);
    assert_eq!(care::remove(&folder.0, &id[..8].to_uppercase()), Ok(log.id()));
    // The relay still runs, and doesn't rely on what it remembers.
    assert_eq!(server.signed(&log, 2, "GET", "/v1/inbox?after=0&wait=0", b"").await.status, 401);
    assert_eq!((folder.files(), care::list(&folder.0).unwrap().len()), (0, 0));
    assert!(!folder.0.join("before-upgrade.sqlite").exists());
    let records = std::fs::read(folder.0.join("relay.sqlite")).unwrap();
    assert!(!records.windows(32).any(|bytes| bytes == log.id().0));

    // A new invite lets it in again.
    invite(&folder.0, [3; 16]);
    assert_eq!(server.register(&log, [3; 16]).await.status, 201);
}

//! Devices that talk to a real relay: over HTTP, with its records and parts on disk.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

// The signing helpers are the same as for the relay's rules.
#[allow(dead_code, clippy::duplicate_mod)]
#[path = "../../bound-relay-core/tests/common/mod.rs"]
mod common;

use std::{
    net::SocketAddr,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicU8, Ordering::Relaxed},
    },
    time::{Duration, Instant},
};

use bound_domain::*;
use bound_relay::{
    config::Config,
    hex,
    http::{App, internal, now, public},
    parts::DiskParts,
    store::SqliteStore,
};
use bound_wire::*;
use common::{ADDRESS, Upload, enroll, proof, sign_with, two_devices};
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
    stream.write_all(format!("{head}\r\n").as_bytes()).await.unwrap();
    // The relay may answer before it has everything.
    let _ = stream.write_all(body).await;
    let mut reply = Vec::new();
    stream.read_to_end(&mut reply).await.unwrap();
    let end = reply.windows(4).position(|bytes| bytes == b"\r\n\r\n").unwrap();
    let head = String::from_utf8(reply[..end].into()).unwrap().to_lowercase();
    Reply { status: head[9..12].parse().unwrap(), head, body: reply[end + 4..].into() }
}

fn nonce() -> u8 {
    static NEXT: AtomicU8 = AtomicU8::new(1);
    NEXT.fetch_add(1, Relaxed)
}

async fn start(folder: &Path) -> Server {
    let settings = |name: &str| match name {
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
        more.push(("Bound-Request", write_header(&proof(log.id(), by, now(), nonce(), (method, path, body)))));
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
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(folder.files(), 1, "being written");
    drop(stream);
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(folder.files(), 0);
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
    let sign = |path: &str| write_header(&proof(log.id(), 2, now(), nonce(), ("GET", path, b"")));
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
    ask(server.outside, "GET", &format!("/v1/recovery/{}", hex(&[9; 32])), &[], b"").await.is(404, "not_found");
}

#[tokio::test(flavor = "multi_thread")]
async fn addresses_that_keep_failing_have_to_wait() {
    let folder = Folder::new("gate");
    let (server, log) = with_identity(&folder.0).await;
    for _ in 0..20 {
        assert_eq!(server.signed(&log, 5, "GET", "/v1/inbox", b"").await.status, 401);
    }
    server.signed(&log, 2, "GET", "/v1/inbox", b"").await.is(429, "too_many");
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

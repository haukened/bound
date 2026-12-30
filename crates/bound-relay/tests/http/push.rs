//! A relay that tells phones about files, and a server that plays Apple's.
use std::{
    collections::VecDeque,
    process::Command,
    sync::{
        Mutex,
        atomic::{AtomicU8, Ordering::Relaxed},
    },
};

use axum::body::Bytes;
use bound_relay::{apns::Apple, config::PushConfig};
use ring::{
    rand::SystemRandom,
    signature::{ECDSA_P256_SHA256_ASN1_SIGNING, ECDSA_P256_SHA256_FIXED, EcdsaKeyPair, KeyPair as _, UnparsedPublicKey},
};
use rustls::{
    RootCertStore, ServerConfig,
    pki_types::{CertificateDer, PrivatePkcs8KeyDer},
};
use serde_json::{Value, json};
use tokio_rustls::TlsAcceptor;

use super::*;

const NAME: &str = "apple.test";
const TOKEN: [u8; 32] = [0xab; 32];

fn der(tag: u8, parts: &[&[u8]]) -> Vec<u8> {
    let inner = parts.concat();
    let length = match inner.len() {
        short @ 0..128 => vec![short as u8],
        medium @ 128..256 => vec![0x81, medium as u8],
        long => vec![0x82, (long >> 8) as u8, long as u8],
    };
    [&[tag][..], &length, &inner].concat()
}

/// A certificate for `NAME`, signed by itself.
fn certificate(key: &EcdsaKeyPair) -> CertificateDer<'static> {
    let ecdsa = der(0x30, &[&[6, 8, 0x2a, 0x86, 0x48, 0xce, 0x3d, 4, 3, 2]]);
    let name = der(0x30, &[&der(0x31, &[&der(0x30, &[&[6, 3, 0x55, 4, 3], &der(0x0c, &[NAME.as_bytes()])])])]);
    let valid = der(0x30, &[&der(0x17, &[b"200101000000Z"]), &der(0x17, &[b"491231235959Z"])]);
    let public = der(0x30, &[&P256, &der(3, &[&[0], key.public_key().as_ref()])]);
    let names = der(0x30, &[&[6, 3, 0x55, 0x1d, 0x11], &der(4, &[&der(0x30, &[&der(0x82, &[NAME.as_bytes()])])])]);
    let content = der(0x30, &[&[0xa0, 3, 2, 1, 2, 2, 1, 1], &ecdsa, &name, &valid, &name, &public, &der(0xa3, &[&der(0x30, &[&names])])]);
    let signature = key.sign(&SystemRandom::new(), &content).unwrap();
    der(0x30, &[&content, &ecdsa, &der(3, &[&[0], signature.as_ref()])]).into()
}

/// The kind of key: an elliptic curve, P-256.
const P256: [u8; 21] = [0x30, 19, 6, 7, 0x2a, 0x86, 0x48, 0xce, 0x3d, 2, 1, 6, 8, 0x2a, 0x86, 0x48, 0xce, 0x3d, 3, 1, 7];

/// The operator's key, in a file like those from Apple.
fn key_file(folder: &Folder) -> PathBuf {
    let point = common::key(77).verifying_key().to_sec1_point(false);
    let inner = der(0x30, &[&[2, 1, 1], &der(4, &[&[77; 32]]), &der(0xa0, &[&P256[11..]]), &der(0xa1, &[&der(3, &[&[0], point.as_bytes()])])]);
    let whole = der(0x30, &[&[2, 1, 0], &P256, &der(4, &[&inner])]);
    let mut text = write_header(&whole).replace('-', "+").replace('_', "/");
    text += &"=".repeat(text.len().next_multiple_of(4) - text.len());
    let path = folder.0.join("key.p8");
    std::fs::write(&path, format!("-----BEGIN PRIVATE KEY-----\n{text}\n-----END PRIVATE KEY-----")).unwrap();
    path
}

struct Got {
    path: String,
    headers: axum::http::HeaderMap,
    body: Value,
}

/// Plays Apple. It answers as it's told, and 200 after that.
struct FakeApple {
    port: u16,
    roots: RootCertStore,
    got: Arc<Mutex<Vec<Got>>>,
    connections: Arc<AtomicU8>,
}
impl FakeApple {
    async fn new(answers: &[(u16, Value)]) -> Self {
        let pkcs8 = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, &SystemRandom::new()).unwrap();
        let key = EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, pkcs8.as_ref(), &SystemRandom::new()).unwrap();
        let certificate = certificate(&key);
        let mut roots = RootCertStore::empty();
        roots.add(certificate.clone()).unwrap();
        #[allow(deprecated)]
        let tls = ServerConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()));
        let tls = tls.with_safe_default_protocol_versions().unwrap().with_no_client_auth();
        let mut tls = tls.with_single_cert(vec![certificate], PrivatePkcs8KeyDer::from(pkcs8.as_ref().to_vec()).into()).unwrap();
        tls.alpn_protocols = vec![b"h2".to_vec()];

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let (got, connections) = (Arc::new(Mutex::new(vec![])), Arc::new(AtomicU8::new(0)));
        let answers = Arc::new(Mutex::new(answers.iter().cloned().collect::<VecDeque<_>>()));
        let (all, count, acceptor) = (got.clone(), connections.clone(), TlsAcceptor::from(Arc::new(tls)));
        tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                count.fetch_add(1, Relaxed);
                let (all, answers, acceptor) = (all.clone(), answers.clone(), acceptor.clone());
                tokio::spawn(async move {
                    let mut connection = h2::server::handshake(acceptor.accept(stream).await.ok()?).await.ok()?;
                    while let Some(Ok((request, mut respond))) = connection.accept().await {
                        let (all, answers) = (all.clone(), answers.clone());
                        // The connection only goes on while it's asked for more.
                        tokio::spawn(async move {
                            let (head, mut body) = request.into_parts();
                            let mut bytes = vec![];
                            while let Some(some) = body.data().await {
                                bytes.extend_from_slice(&some.unwrap());
                            }
                            assert_eq!(head.method, "POST");
                            let body = serde_json::from_slice(&bytes).unwrap();
                            all.lock().unwrap().push(Got { path: head.uri.path().into(), headers: head.headers, body });
                            let (status, body) = answers.lock().unwrap().pop_front().unwrap_or((200, Value::Null));
                            let answer = axum::http::Response::builder().status(status).body(()).unwrap();
                            let mut stream = respond.send_response(answer, status == 200).unwrap();
                            if status != 200 {
                                stream.send_data(Bytes::from(body.to_string()), true).unwrap();
                            }
                        });
                    }
                    Some(())
                });
            }
        });
        Self { port, roots, got, connections }
    }
    async fn soon_has(&self, count: usize) {
        for _ in 0..250 {
            if self.count() >= count {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert_eq!(self.count(), count);
    }
    fn count(&self) -> usize {
        self.got.lock().unwrap().len()
    }
}

fn config(key_file: PathBuf) -> PushConfig {
    PushConfig { key_file, key_id: "ABC123DEFG".into(), team_id: "DEF123GHIJ".into(), topic: "com.example.app".into() }
}

/// A relay with a key, which takes this for Apple.
async fn start_push(folder: &Folder, port: u16, roots: &RootCertStore) -> Server {
    let PushConfig { key_file, key_id, team_id, topic } = config(key_file(folder));
    let server = start_with(&folder.0, |name| match name {
        "BOUND_APNS_KEY_FILE" => Some(key_file.to_str().unwrap().into()),
        "BOUND_APNS_KEY_ID" => Some(key_id.clone()),
        "BOUND_APNS_TEAM_ID" => Some(team_id.clone()),
        "BOUND_APNS_TOPIC" => Some(topic.clone()),
        "BOUND_LOG_LEVEL" => Some("info".into()),
        _ => None,
    })
    .await;
    let apple = Apple::elsewhere(&config(key_file.clone()), NAME, ("127.0.0.1", port), roots.clone());
    tokio::spawn(server.app.clone().send_pushes(apple.unwrap()));
    server
}

fn push_path(n: u8) -> String {
    format!("/v1/devices/{}/push", hex(&common::id(n).0))
}

impl Server {
    /// The same as [`with_identity`], and device 2 wants pushes.
    async fn and_token(self, folder: &Folder) -> (Self, IdentityLog) {
        let log = two_devices();
        invite(&folder.0, [1; 16]);
        assert_eq!(self.register(&log, [1; 16]).await.status, 201);
        self.save_token(&log).await;
        (self, log)
    }
    async fn save_token(&self, log: &IdentityLog) {
        self.signed(log, 2, "PUT", &push_path(2), &encode_push_token(&TOKEN)).await.is(204, "");
    }
    async fn send(&self, log: &IdentityLog, n: u8) -> File {
        let file = File::new(log, n, 1000);
        self.put(&file, 0, file.body(0)).await.is(202, "");
        self.put(&file, 1, file.body(1)).await.is(201, "");
        file
    }
    async fn inside(&self, path: &str) -> String {
        ask(self.inside, "GET", path, &[], b"").await.text().into()
    }
    async fn soon_counts(&self, line: &str) {
        for _ in 0..250 {
            if self.inside("/metrics").await.contains(&format!("bound_pushes_total{{result={line}\n")) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("{}", self.inside("/metrics").await);
    }
}

fn count(folder: &Folder, what: &str) -> u32 {
    let records = rusqlite::Connection::open(folder.0.join("relay.sqlite")).unwrap();
    records.query_row(&format!("SELECT count(*) FROM {what}"), [], |row| row.get(0)).unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn apple_hears_about_a_complete_file() {
    let folder = Folder::new("push");
    let apple = FakeApple::new(&[]).await;
    let (server, log) = start_push(&folder, apple.port, &apple.roots).await.and_token(&folder).await;
    let file = File::new(&log, 7, 1000);
    server.put(&file, 0, file.body(0)).await.is(202, "");
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!((apple.count(), apple.connections.load(Relaxed)), (0, 0), "it isn't complete");
    server.put(&file, 1, file.body(1)).await.is(201, "");
    apple.soon_has(1).await;
    let other = server.send(&log, 8).await;
    apple.soon_has(2).await;
    server.soon_counts("\"sent\"} 2").await;
    server.put(&other, 1, other.body(1)).await.is(200, "");

    let got = std::mem::take(&mut *apple.got.lock().unwrap());
    let [first, second] = got.as_slice() else { panic!() };
    let header = |got: &Got, name: &str| got.headers.get(name).unwrap().to_str().unwrap().to_owned();
    let id = write_header(&file.upload.id().0);
    assert_eq!(first.path, format!("/3/device/{}", hex(&TOKEN)));
    // Nothing about the file or the owner.
    assert_eq!(first.body, json!({"aps": {"alert": "A file is waiting", "mutable-content": 1}, "t": id}));
    for (name, value) in [
        ("apns-topic", "com.example.app"),
        ("apns-push-type", "alert"),
        ("apns-priority", "10"),
        ("apns-collapse-id", &id),
        ("apns-expiration", &file.upload.preamble.expires_at.to_string()),
    ] {
        assert_eq!(header(first, name), value);
    }
    assert_eq!(first.headers.len(), 6);

    // One token and one connection for both.
    assert_eq!((header(first, "authorization"), apple.connections.load(Relaxed)), (header(second, "authorization"), 1));
    let token = header(first, "authorization");
    let (signed, signature) = token.strip_prefix("bearer ").unwrap().rsplit_once('.').unwrap();
    let key = common::key(77).verifying_key().to_sec1_point(false);
    UnparsedPublicKey::new(&ECDSA_P256_SHA256_FIXED, key.as_bytes()).verify(signed.as_bytes(), &read_header(signature).unwrap()).unwrap();
    let [head, claims] = [0, 1].map(|n| serde_json::from_slice::<Value>(&read_header(signed.split('.').nth(n).unwrap()).unwrap()).unwrap());
    assert_eq!(head, json!({"alg": "ES256", "kid": "ABC123DEFG"}));
    assert_eq!(claims["iss"], "DEF123GHIJ");
    assert!(claims["iat"].as_u64().unwrap().abs_diff(now()) < 60);

    let metrics = server.inside("/metrics").await;
    assert!(![hex(&TOKEN), hex(&file.upload.id().0), id].iter().any(|secret| metrics.contains(secret)));
    assert!(server.inside("/readyz?verbose").await.contains("[+] push key\n"));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_push_for_a_file_from_a_person_says_nothing_about_them() {
    let folder = Folder::new("push-person");
    let apple = FakeApple::new(&[]).await;
    let (server, log) = start_push(&folder, apple.port, &apple.roots).await.and_token(&folder).await;
    let (id, name) = (common::drop_id(100), format!("/v1/drops/{}", hex(&common::drop_id(100).0)));
    server.signed(&log, 1, "PUT", &name, &encode_new_drop(&common::public(100))).await.is(204, "");
    let mut file = File::new(&log, 7, 1000);
    file.upload = Upload::with(Preamble { sender: Sender::Drop(id), ..file.upload.preamble }, 2);
    for (number, status) in [(0, 202), (1, 201)] {
        let header = write_header(&Upload::person_header(&file.part(number), 100));
        let path = format!("{}/parts/{number}", file.path());
        ask(server.outside, "PUT", &path, &[("Bound-Part", header)], file.body(number)).await.is(status, "");
    }
    apple.soon_has(1).await;
    let got = apple.got.lock().unwrap();
    // The same as for a file from an own device, so there's no place for more.
    let transfer = write_header(&file.upload.id().0);
    assert_eq!(got[0].body, json!({"aps": {"alert": "A file is waiting", "mutable-content": 1}, "t": transfer}));
    assert_eq!(got[0].headers.len(), 6);
    let all = format!("{} {:?}", got[0].path, got[0].headers);
    assert!(!all.contains(&hex(&id.0)) && !all.contains(&write_header(&id.0)));
}

#[tokio::test(flavor = "multi_thread")]
async fn uploads_go_on_without_apple_and_a_restart_loses_nothing() {
    let folder = Folder::new("push-down");
    let port = TcpListener::bind("127.0.0.1:0").await.unwrap().local_addr().unwrap().port();
    let (server, log) = start_push(&folder, port, &RootCertStore::empty()).await.and_token(&folder).await;
    let file = server.send(&log, 7).await;
    server.soon_counts("\"failed\"} 1").await;
    server.send(&log, 8).await;
    assert_eq!(server.inbox(&log, 2, 0, 0).await.waiting.len(), 2);
    assert_eq!(count(&folder, "push WHERE sent_at IS NULL"), 2);
    assert!(server.inside("/readyz?verbose").await.contains("[+] push key\n"), "nobody knows");
    server.app.stop();
    tokio::time::sleep(Duration::from_millis(200)).await;

    // The pause is over.
    let records = rusqlite::Connection::open(folder.0.join("relay.sqlite")).unwrap();
    records.execute("UPDATE push SET due = due - 60", []).unwrap();
    let apple = FakeApple::new(&[]).await;
    let _server = start_push(&folder, apple.port, &apple.roots).await;
    apple.soon_has(2).await;
    assert!(apple.got.lock().unwrap().iter().any(|got| got.body["t"] == write_header(&file.upload.id().0)));
}

#[tokio::test(flavor = "multi_thread")]
async fn only_apples_certificate_will_do() {
    let folder = Folder::new("push-certificate");
    let (apple, other) = (FakeApple::new(&[]).await, FakeApple::new(&[]).await);
    let (server, log) = start_push(&folder, apple.port, &other.roots).await.and_token(&folder).await;
    server.send(&log, 7).await;
    server.soon_counts("\"failed\"} 1").await;
    assert_eq!((apple.count(), apple.connections.load(Relaxed)), (0, 1));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_refused_key_stops_only_pushes() {
    let folder = Folder::new("push-key");
    let apple = FakeApple::new(&[(403, json!({"reason": "InvalidProviderToken"}))]).await;
    let (server, log) = start_push(&folder, apple.port, &apple.roots).await.and_token(&folder).await;
    server.send(&log, 7).await;
    server.soon_counts("\"refused\"} 1").await;
    let state = server.inside("/readyz?verbose").await;
    assert!(state.starts_with("ready: ") && state.contains("[-] push key\n"), "{state}");
    server.send(&log, 8).await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!((apple.count(), count(&folder, "push")), (1, 2), "it leaves Apple alone, and keeps them");
    assert_eq!(count(&folder, "push_token"), 1);
}

/// `the_log_has_no_secrets` reads what this writes.
#[tokio::test(flavor = "multi_thread")]
async fn a_dead_token_is_deleted() {
    let folder = Folder::new("push-token");
    let gone = json!({"reason": "Unregistered", "timestamp": (now() + 60) * 1000});
    let apple = FakeApple::new(&[(410, gone), (400, json!({"reason": "BadDeviceToken"}))]).await;
    let (server, log) = start_push(&folder, apple.port, &apple.roots).await.and_token(&folder).await;
    for n in 1..=2 {
        server.send(&log, 6 + n).await;
        server.soon_counts(&format!("\"refused\"}} {n}")).await;
        for _ in 0..100 {
            if count(&folder, "push_token") == 0 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert_eq!((count(&folder, "push_token"), count(&folder, "push")), (0, 0));
        server.save_token(&log).await;
    }
    server.send(&log, 9).await;
    server.soon_counts("\"sent\"} 1").await;
}

#[test]
fn the_log_has_no_secrets() {
    let mut relay = Command::new(std::env::current_exe().unwrap());
    let output = relay.args(["--exact", "push::a_dead_token_is_deleted", "--nocapture"]).output().unwrap();
    let log = String::from_utf8([output.stdout, output.stderr].concat()).unwrap();
    assert!(output.status.success(), "{log}");
    for expected in ["\"event\":\"push_failed\"", "Unregistered", "BadDeviceToken", "/v1/devices/{id}/push"] {
        assert!(log.contains(expected), "the relay didn't log {expected}");
    }
    let secrets = [&TOKEN[..], &[7; 16], &[8; 16], &[9; 16], &[77; 32], &common::id(2).0];
    for secret in secrets {
        // Base64 without the end, which depends on what follows.
        let base64 = write_header(&secret[..secret.len() / 3 * 3]);
        assert!(!log.contains(&hex(secret)) && !log.contains(&base64), "{}", hex(secret));
    }
    assert!(!log.contains("bearer") && !log.contains("PRIVATE KEY") && !log.contains("eyJ"));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_device_that_listens_gets_a_head_start() {
    let folder = Folder::new("push-listening");
    let apple = FakeApple::new(&[]).await;
    let (server, log) = start_push(&folder, apple.port, &apple.roots).await.and_token(&folder).await;
    let (_, file) = tokio::join!(server.inbox(&log, 2, 0, 30), async {
        tokio::time::sleep(Duration::from_millis(300)).await;
        server.send(&log, 7).await
    });
    assert_eq!(count(&folder, &format!("push WHERE due > {}", now() + 5)), 1);
    assert_eq!(server.signed(&log, 2, "GET", &format!("{}/offer", file.path()), b"").await.status, 200);
    assert_eq!((count(&folder, "push"), apple.count()), (0, 0));
    // It's no longer listening.
    server.send(&log, 8).await;
    apple.soon_has(1).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn only_a_device_itself_says_where_it_gets_pushes() {
    let folder = Folder::new("push-whose");
    let apple = FakeApple::new(&[]).await;
    let (server, log) = start_push(&folder, apple.port, &apple.roots).await.and_token(&folder).await;
    let (path, body) = (push_path(2), encode_push_token(&[1; 32]));
    let refused = async |log: &IdentityLog, by: u8, status: u16, word: &str| {
        server.signed(log, by, "PUT", &path, &body).await.is(status, word);
        server.signed(log, by, "DELETE", &path, b"").await.is(status, word);
    };
    for method in ["PUT", "DELETE"] {
        ask(server.outside, method, &path, &[], b"").await.is(401, "unauthorized");
    }
    refused(&log, 1, 403, "forbidden").await;
    refused(&log, 5, 401, "unauthorized").await;
    refused(&common::started(3), 3, 401, "unauthorized").await;
    // Another owner who may use the relay, and says that they have this device too.
    let other = common::and(&common::started(3), Change::Enroll { device: common::device(2), policy: Policy::UNRESTRICTED }, &[Some(3), Some(2)]);
    invite(&folder.0, [2; 16]);
    let registration = encode_registration(&[2; 16], &encode_log(other.entries()));
    assert_eq!(server.signed(&other, 3, "POST", "/v1/identities", &registration).await.status, 201);
    refused(&other, 3, 403, "forbidden").await;
    // A signature for another token.
    let header = write_header(&long_proof(log.id(), 2, now(), nonce(), ("PUT", &path, &encode_push_token(&TOKEN))));
    ask(server.outside, "PUT", &path, &[("Bound-Request", header)], &body).await.is(401, "unauthorized");
    server.signed(&log, 2, "PUT", &path, b"\x82\x01\x40").await.is(400, "malformed");

    server.send(&log, 7).await;
    apple.soon_has(1).await;
    assert_eq!(apple.got.lock().unwrap()[0].path, format!("/3/device/{}", hex(&TOKEN)), "it's still the first one");

    let removed = common::revoke(&log, 2, Some(1));
    let entries = common::entries(&removed, 2);
    ask(server.outside, "POST", &format!("/v1/identities/{}/log", hex(&log.id().0)), &[], &entries).await.is(204, "");
    refused(&log, 2, 401, "removed").await;
    assert_eq!(count(&folder, "push_token"), 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_relay_without_a_key_has_no_push() {
    let folder = Folder::new("push-none");
    let (server, log) = with_identity(&folder.0).await;
    server.signed(&log, 2, "PUT", &push_path(2), &encode_push_token(&TOKEN)).await.is(404, "not_found");
    server.signed(&log, 2, "DELETE", &push_path(2), b"").await.is(404, "not_found");
    server.send(&log, 7).await;
    assert_eq!((count(&folder, "push"), count(&folder, "push_token")), (0, 0));
    assert_eq!(server.inbox(&log, 2, 0, 0).await.waiting.len(), 1);
    assert!(!server.inside("/readyz?verbose").await.contains("push"));

    let problem = |path: &Path| Apple::new(&config(path.into())).err().unwrap();
    assert_eq!(problem(&folder.0.join("missing")), "BOUND_APNS_KEY_FILE can't be read: entity not found");
    std::fs::write(folder.0.join("other"), "-----BEGIN PRIVATE KEY-----\nAAAA\n-----END PRIVATE KEY-----").unwrap();
    assert!(problem(&folder.0.join("other")).contains("isn't a key from Apple"));
    assert!(Apple::new(&config(key_file(&folder))).is_ok());
}

#[tokio::test(flavor = "multi_thread")]
async fn backups_and_removed_identities_have_no_tokens() {
    let folder = Folder::new("push-backup");
    let port = TcpListener::bind("127.0.0.1:0").await.unwrap().local_addr().unwrap().port();
    let (server, log) = start_push(&folder, port, &RootCertStore::empty()).await.and_token(&folder).await;
    server.send(&log, 7).await;
    let has_token = |bytes: &[u8]| bytes.windows(TOKEN.len()).any(|some| some == TOKEN);
    let mut backup = Vec::new();
    care::back_up(&folder.0, &mut backup).unwrap();
    assert!(!has_token(&backup));
    care::remove(&folder.0, &hex(&log.id().0)).unwrap();
    assert_eq!((count(&folder, "push"), count(&folder, "push_token")), (0, 0));
    assert!(!has_token(&std::fs::read(folder.0.join("relay.sqlite")).unwrap()));
}

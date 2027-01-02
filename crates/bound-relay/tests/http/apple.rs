//! A server that plays Apple's, for pushes, or Google's. Tests of bound-ffi use it too.
use std::{
    collections::VecDeque,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicU8, Ordering::Relaxed},
    },
    time::Duration,
};

use axum::{
    body::Bytes,
    http::{HeaderMap, Response},
};
use bound_relay::config::AppleConfig;
use bound_wire::write_header;
use p256::ecdsa::SigningKey;
use ring::{
    rand::SystemRandom,
    signature::{ECDSA_P256_SHA256_ASN1_SIGNING, EcdsaKeyPair, KeyPair as _},
};
use rustls::{
    RootCertStore, ServerConfig,
    pki_types::{CertificateDer, PrivatePkcs8KeyDer},
};
use serde_json::{Value, json};
use tokio::net::TcpListener;
use tokio_rustls::TlsAcceptor;

pub const NAME: &str = "apple.test";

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
pub fn key_file(folder: &Path) -> PathBuf {
    let point = SigningKey::from_slice(&[77; 32]).unwrap().verifying_key().to_sec1_point(false);
    let inner = der(0x30, &[&[2, 1, 1], &der(4, &[&[77; 32]]), &der(0xa0, &[&P256[11..]]), &der(0xa1, &[&der(3, &[&[0], point.as_bytes()])])]);
    let whole = der(0x30, &[&[2, 1, 0], &P256, &der(4, &[&inner])]);
    let path = folder.join("key.p8");
    std::fs::write(&path, pem(&whole)).unwrap();
    path
}

fn pem(key: &[u8]) -> String {
    let mut text = write_header(key).replace('-', "+").replace('_', "/");
    text += &"=".repeat(text.len().next_multiple_of(4) - text.len());
    format!("-----BEGIN PRIVATE KEY-----\n{text}\n-----END PRIVATE KEY-----\n")
}

/// Made for these tests, and used nowhere else.
pub const GOOGLE_KEY: &[u8] = include_bytes!("google-key.der");

/// The key of a service account, in a file like those from Google.
pub fn google_key_file(folder: &Path) -> PathBuf {
    let path = folder.join("google.json");
    let file = json!({
        "type": "service_account",
        "project_id": "test-project",
        "private_key_id": "0123abcd",
        "private_key": pem(GOOGLE_KEY),
        "client_email": "push@test-project.iam.gserviceaccount.com",
        "client_id": "1",
        "token_uri": "https://elsewhere.example/token",
    });
    std::fs::write(&path, file.to_string()).unwrap();
    path
}

pub struct Got {
    pub path: String,
    pub headers: HeaderMap,
    /// A text if it isn't JSON.
    pub body: Value,
}

/// Plays Apple. It answers as it's told, and 200 after that.
pub struct FakeApple {
    pub port: u16,
    pub roots: RootCertStore,
    pub got: Arc<Mutex<Vec<Got>>>,
    pub connections: Arc<AtomicU8>,
}
impl FakeApple {
    pub async fn new(answers: &[(u16, Value)]) -> Self {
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
                            let body = serde_json::from_slice(&bytes).unwrap_or_else(|_| String::from_utf8(bytes).unwrap().into());
                            all.lock().unwrap().push(Got { path: head.uri.path().into(), headers: head.headers, body });
                            let (status, body) = answers.lock().unwrap().pop_front().unwrap_or((200, Value::Null));
                            let answer = Response::builder().status(status).body(()).unwrap();
                            let mut stream = respond.send_response(answer, body.is_null()).unwrap();
                            if !body.is_null() {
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
    pub async fn soon_has(&self, count: usize) {
        for _ in 0..250 {
            if self.count() >= count {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert_eq!(self.count(), count);
    }
    pub fn count(&self) -> usize {
        self.got.lock().unwrap().len()
    }
}

pub fn config(key_file: PathBuf) -> AppleConfig {
    AppleConfig { key_file, key_id: "ABC123DEFG".into(), team_id: "DEF123GHIJ".into(), topic: "com.example.app".into() }
}

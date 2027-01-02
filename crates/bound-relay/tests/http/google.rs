//! A relay that tells phones with Android about files, and a server that plays Google's.
use std::{process::Command, sync::atomic::Ordering::Relaxed};

use bound_relay::{apns::Apple, fcm::Google};
use ring::signature::{KeyPair as _, RSA_PKCS1_2048_8192_SHA256, RsaKeyPair, UnparsedPublicKey};
use rustls::RootCertStore;
use serde_json::{Value, json};

use super::{
    apple::{FakeApple, GOOGLE_KEY, NAME, config, google_key_file, key_file},
    push::{count, push_path},
    *,
};

/// As Firebase names an app on a phone.
const PHONE: &[u8] = b"cIldren_Of-the0123456w";

/// A relay with Google's key, and maybe Apple's, which takes these servers for theirs.
async fn start_google(folder: &Folder, port: u16, roots: &RootCertStore, apple: Option<&FakeApple>) -> Server {
    let (key, apples) = (google_key_file(&folder.0), config(key_file(&folder.0)));
    let server = start_with(&folder.0, |name| match name {
        "BOUND_FCM_KEY_FILE" => Some(key.to_str().unwrap().into()),
        "BOUND_APNS_KEY_FILE" if apple.is_some() => Some(apples.key_file.to_str().unwrap().into()),
        "BOUND_APNS_KEY_ID" if apple.is_some() => Some(apples.key_id.clone()),
        "BOUND_APNS_TEAM_ID" if apple.is_some() => Some(apples.team_id.clone()),
        "BOUND_APNS_TOPIC" if apple.is_some() => Some(apples.topic.clone()),
        "BOUND_LOG_LEVEL" => Some("info".into()),
        _ => None,
    })
    .await;
    if let Some(fake) = apple {
        tokio::spawn(server.app.clone().send_pushes(Apple::elsewhere(&apples, NAME, fake.port, fake.roots.clone()).unwrap()));
    }
    tokio::spawn(server.app.clone().send_pushes(Google::elsewhere(&key, NAME, port, roots.clone()).unwrap()));
    server
}

fn path(n: u8) -> String {
    push_path(n) + "/google"
}

impl Server {
    /// The same as [`with_identity`], and device 2 wants pushes through Google.
    async fn and_android(self, folder: &Folder) -> (Self, IdentityLog) {
        let log = two_devices();
        invite(&folder.0, [1; 16]);
        assert_eq!(self.register(&log, [1; 16]).await.status, 201);
        self.save_phone(&log).await;
        (self, log)
    }
    async fn save_phone(&self, log: &IdentityLog) {
        self.signed(log, 2, "PUT", &path(2), &encode_push_token(PHONE)).await.is(204, "");
    }
}

/// What Google gives for the signed request.
fn token() -> (u16, Value) {
    (200, json!({"access_token": "ya29.secret-of-google", "expires_in": 3599, "token_type": "Bearer"}))
}
fn refusal(code: u16, status: &str, word: Option<&str>) -> (u16, Value) {
    let details: Vec<_> =
        word.map(|word| json!({"@type": "type.googleapis.com/google.firebase.fcm.v1.FcmError", "errorCode": word})).into_iter().collect();
    (code, json!({"error": {"code": code, "message": "Words.", "status": status, "details": details}}))
}

#[tokio::test(flavor = "multi_thread")]
async fn google_hears_about_a_complete_file() {
    let folder = Folder::new("google");
    let google = FakeApple::new(&[token()]).await;
    let (server, log) = start_google(&folder, google.port, &google.roots, None).await.and_android(&folder).await;
    let file = File::new(&log, 7, 1000);
    server.put(&file, 0, file.body(0)).await.is(202, "");
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!((google.count(), google.connections.load(Relaxed)), (0, 0), "it isn't complete");
    server.put(&file, 1, file.body(1)).await.is(201, "");
    google.soon_has(2).await;
    server.send(&log, 8).await;
    google.soon_has(3).await;
    server.soon_counts_for("google", "\"sent\"} 2").await;
    // One for the token and one for messages.
    assert_eq!(google.connections.load(Relaxed), 2);

    let got = std::mem::take(&mut *google.got.lock().unwrap());
    let [asked, first, second] = got.as_slice() else { panic!() };
    // The request for a token, signed with the key. The address in the key file doesn't count.
    assert_eq!((asked.path.as_str(), asked.headers.len()), ("/token", 1));
    assert_eq!(asked.headers["content-type"], "application/x-www-form-urlencoded");
    let form = asked.body.as_str().unwrap();
    let assertion = form.strip_prefix("grant_type=urn%3Aietf%3Aparams%3Aoauth%3Agrant-type%3Ajwt-bearer&assertion=").unwrap();
    let (signed, signature) = assertion.rsplit_once('.').unwrap();
    let key = RsaKeyPair::from_pkcs8(GOOGLE_KEY).unwrap();
    let key = UnparsedPublicKey::new(&RSA_PKCS1_2048_8192_SHA256, key.public_key().as_ref().to_vec());
    key.verify(signed.as_bytes(), &read_header(signature).unwrap()).unwrap();
    let [head, claims] = [0, 1].map(|n| serde_json::from_slice::<Value>(&read_header(signed.split('.').nth(n).unwrap()).unwrap()).unwrap());
    assert_eq!(head, json!({"alg": "RS256", "typ": "JWT", "kid": "0123abcd"}));
    let time = claims["iat"].as_u64().unwrap();
    assert!(time.abs_diff(now()) < 60);
    let expected = json!({"iss": "push@test-project.iam.gserviceaccount.com", "scope": "https://www.googleapis.com/auth/firebase.messaging",
        "aud": "https://oauth2.googleapis.com/token", "iat": time, "exp": time + 3600});
    assert_eq!(claims, expected);

    // The messages. Nothing about the file or the owner, not even its random ID.
    for sent in [first, second] {
        assert_eq!((sent.path.as_str(), sent.headers.len()), ("/v1/projects/test-project/messages:send", 2));
        assert_eq!(sent.headers["authorization"], "Bearer ya29.secret-of-google");
        assert_eq!(sent.headers["content-type"], "application/json");
        let ttl = sent.body["message"]["android"]["ttl"].as_str().unwrap();
        let left = file.upload.preamble.expires_at - now();
        assert!(ttl.strip_suffix('s').unwrap().parse::<u64>().unwrap().abs_diff(left) < 60);
        let message = json!({"fid": "cIldren_Of-the0123456w", "data": {"about": "files"}, "android": {"priority": "high", "ttl": ttl}});
        assert_eq!(sent.body, json!({ "message": message }));
    }
    let metrics = server.inside("/metrics").await;
    assert!(!metrics.contains("cIldren"));
    let state = server.inside("/readyz?verbose").await;
    assert!(state.contains("[+] Google push key\n") && !state.contains("Apple"), "{state}");
}

#[tokio::test(flavor = "multi_thread")]
async fn each_service_has_its_own_phones_and_troubles() {
    let folder = Folder::new("google-both");
    let (apple, google) = (FakeApple::new(&[]).await, FakeApple::new(&[(400, json!({"error": "invalid_grant"}))]).await);
    let (server, log) = start_google(&folder, google.port, &google.roots, Some(&apple)).await.and_android(&folder).await;
    server.send(&log, 7).await;
    server.soon_counts_for("google", "\"refused\"} 1").await;
    let state = server.inside("/readyz?verbose").await;
    assert!(state.starts_with("ready: ") && state.contains("[-] Google push key\n") && state.contains("[+] Apple push key\n"), "{state}");

    // The same device with the other service, which goes on. Its old push is of no use there.
    server.save_token(&log).await;
    server.send(&log, 8).await;
    apple.soon_has(1).await;
    server.soon_counts_for("apple", "\"sent\"} 1").await;
    assert_eq!((google.count(), count(&folder, "push_token")), (1, 1), "it leaves Google alone");
    assert_eq!(count(&folder, "push WHERE service = 1 AND sent_at IS NULL"), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_relay_takes_only_tokens_that_it_can_use() {
    let body = encode_push_token(PHONE);
    let folder = Folder::new("google-only");
    let google = FakeApple::new(&[]).await;
    let (server, log) = start_google(&folder, google.port, &google.roots, None).await.and_android(&folder).await;
    for (method, body) in [("PUT", &body[..]), ("DELETE", b"")] {
        server.signed(&log, 1, method, &path(2), body).await.is(403, "forbidden");
        server.signed(&log, 5, method, &path(2), body).await.is(401, "unauthorized");
        if method == "PUT" {
            server.signed(&log, 2, method, &push_path(2), body).await.is(404, "not_found");
        }
    }
    for bad in [&b"with space"[..], b"line\n", &[0xff; 22], &[b'a'; 201], b""] {
        server.signed(&log, 2, "PUT", &path(2), &encode_push_token(bad)).await.is(400, "malformed");
    }
    assert_eq!(count(&folder, "push_token WHERE service = 1"), 1);
    server.signed(&log, 2, "DELETE", &path(2), b"").await.is(204, "");
    assert_eq!(count(&folder, "push_token"), 0);

    // Without a key there's no such thing, and without one for Google neither.
    let other = Folder::new("google-none");
    let (server, log) = with_identity(&other.0).await;
    server.signed(&log, 2, "PUT", &path(2), &body).await.is(404, "not_found");
    server.signed(&log, 2, "DELETE", &path(2), b"").await.is(404, "not_found");
    assert_eq!(count(&other, "push_token"), 0);

    let problem = |path: &Path| Google::new(path).err().unwrap();
    assert_eq!(problem(&folder.0.join("missing")), "BOUND_FCM_KEY_FILE can't be read: entity not found");
    let good = google_key_file(&folder.0);
    assert!(Google::new(&good).is_ok());
    let good: Value = serde_json::from_slice(&std::fs::read(good).unwrap()).unwrap();
    for (name, value) in [("project_id", "a/b"), ("project_id", ""), ("private_key", "x"), ("client_email", "")] {
        let mut bad = good.clone();
        if name == "client_email" {
            bad.as_object_mut().unwrap().remove(name)
        } else {
            bad.as_object_mut().unwrap().insert(name.into(), value.into())
        };
        std::fs::write(folder.0.join("other"), bad.to_string()).unwrap();
        assert!(problem(&folder.0.join("other")).contains("isn't a service account's key"), "{name}");
    }
}

/// `googles_log_has_no_secrets` reads what this writes.
#[tokio::test(flavor = "multi_thread")]
async fn a_phone_that_google_no_longer_knows_is_forgotten() {
    let folder = Folder::new("google-gone");
    let gone = || refusal(404, "NOT_FOUND", Some("UNREGISTERED"));
    let google = FakeApple::new(&[token(), gone(), gone(), refusal(400, "INVALID_ARGUMENT", Some("INVALID_ARGUMENT"))]).await;
    let (server, log) = start_google(&folder, google.port, &google.roots, None).await.and_android(&folder).await;
    server.send(&log, 7).await;
    server.soon_counts_for("google", "\"refused\"} 1").await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!((count(&folder, "push"), count(&folder, "push_token")), (0, 1), "it may be too new for Google");

    let records = rusqlite::Connection::open(folder.0.join("relay.sqlite")).unwrap();
    records.execute("UPDATE push_token SET saved_at = saved_at - 120", []).unwrap();
    server.send(&log, 8).await;
    server.soon_counts_for("google", "\"refused\"} 2").await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!((count(&folder, "push"), count(&folder, "push_token")), (0, 0));

    server.save_phone(&log).await;
    server.send(&log, 9).await;
    server.soon_counts_for("google", "\"refused\"} 3").await;
    server.send(&log, 10).await;
    server.soon_counts_for("google", "\"sent\"} 1").await;
    assert_eq!(count(&folder, "push_token"), 1);
}

#[test]
fn googles_log_has_no_secrets() {
    let mut relay = Command::new(std::env::current_exe().unwrap());
    let output = relay.args(["--exact", "google::a_phone_that_google_no_longer_knows_is_forgotten", "--nocapture"]).output().unwrap();
    let log = String::from_utf8([output.stdout, output.stderr].concat()).unwrap();
    assert!(output.status.success(), "{log}");
    for expected in ["\"event\":\"push_failed\"", "\"service\":\"google\"", "UNREGISTERED", "INVALID_ARGUMENT", "/v2/devices/{id}/push/google"] {
        assert!(log.contains(expected), "the relay didn't log {expected}");
    }
    for secret in ["cIldren", "ya29", "Bearer", "PRIVATE KEY", "eyJ", "gserviceaccount", "test-project", &hex(PHONE), &write_header(&PHONE[..21])] {
        assert!(!log.contains(secret), "{secret}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn uploads_go_on_without_google() {
    let folder = Folder::new("google-down");
    let google = FakeApple::new(&[(503, json!({}))]).await;
    let (server, log) = start_google(&folder, google.port, &google.roots, None).await.and_android(&folder).await;
    server.send(&log, 7).await;
    server.soon_counts_for("google", "\"failed\"} 1").await;
    server.send(&log, 8).await;
    assert_eq!(server.inbox(&log, 2, 0, 0).await.waiting.len(), 2);
    assert_eq!((count(&folder, "push WHERE sent_at IS NULL"), google.count()), (2, 1));
    assert!(server.inside("/readyz?verbose").await.contains("[+] Google push key\n"), "nobody knows");
    server.app.stop();
    tokio::time::sleep(Duration::from_millis(200)).await;

    // The pause is over, but somebody else answers.
    let records = rusqlite::Connection::open(folder.0.join("relay.sqlite")).unwrap();
    records.execute("UPDATE push SET due = due - 60", []).unwrap();
    let server = start_google(&folder, google.port, &FakeApple::new(&[]).await.roots, None).await;
    server.soon_counts_for("google", "\"failed\"} 1").await;
    assert_eq!(google.count(), 1, "it hears nothing without the right certificate");
}

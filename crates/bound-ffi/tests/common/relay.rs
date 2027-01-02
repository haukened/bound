//! A real relay, without a network.
use std::{
    cell::RefCell,
    collections::BTreeSet,
    net::SocketAddr,
    path::{Path, PathBuf},
    sync::Arc,
};

use axum::{
    Router,
    body::{Body, to_bytes},
    http::Request,
};
use bound_ffi::*;
use bound_relay::{apns::Apple, config::Config, http, parts::DiskParts, store::SqliteStore};
use bound_relay_core::{RelayStore as _, hash_invite};
use bound_wire::{Invite, write_relay_code};
use tokio::{net::TcpListener, runtime::Runtime};
use tower::ServiceExt as _;

use super::{
    TestSigner,
    apple::{self, FakeApple},
    privacy::{PUSHES, copy},
};

pub struct TestRelay {
    pub address: String,
    /// It's from before v0.5.
    pub is_old: bool,
    pub folder: PathBuf,
    /// It gets each request twice, the first time that it's made, and the app hears only the second answer.
    /// Android does so when a connection breaks.
    pub repeats: RefCell<Option<BTreeSet<String>>>,
    /// Whom it was asked by, for what, and the status, in that order.
    pub asked: RefCell<Vec<(String, u16)>>,
    router: Router,
    /// What only its operator reaches.
    inside: Router,
    runtime: Runtime,
    /// Whom it tells about files, if it does.
    apple: Option<FakeApple>,
}
impl TestRelay {
    pub fn new(test: &str) -> Self {
        Self::named(test, "relay")
    }
    /// A relay at `https://<name>.example`.
    pub fn named(test: &str, name: &str) -> Self {
        let folder = std::env::temp_dir().join(format!("bound-ffi-relay-{test}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).unwrap();
        Self::at(folder, format!("https://{name}.example"))
    }
    fn at(folder: PathBuf, address: String) -> Self {
        let is_small = folder.to_str().unwrap().contains("small");
        let sends_pushes = folder.to_str().unwrap().contains("privacy");
        let has_push = sends_pushes || folder.to_str().unwrap().contains("push");
        let push = apple::config(if sends_pushes { apple::key_file(&folder) } else { "key.p8".into() });
        let config = Config::load(|name| match name {
            "BOUND_PUBLIC_URL" => Some(address.clone()),
            "BOUND_TRUSTED_PROXIES" => Some("192.0.2.1".into()),
            // The tests look for traces in everything that a relay can log.
            "BOUND_LOG_LEVEL" => Some("info".into()),
            // However full this disk is.
            "BOUND_MIN_FREE_DISK" => Some("1MB".into()),
            "BOUND_MAX_FILE_SIZE" if is_small => Some("4MB".into()),
            "BOUND_IDENTITY_QUOTA" if is_small => Some("7MB".into()),
            "BOUND_PEOPLE" if folder.to_str().unwrap().contains("nobody") => Some("off".into()),
            // It's only read to send pushes.
            "BOUND_APNS_KEY_FILE" if has_push => Some(push.key_file.to_str().unwrap().into()),
            "BOUND_APNS_KEY_ID" if has_push => Some(push.key_id.clone()),
            "BOUND_APNS_TEAM_ID" if has_push => Some(push.team_id.clone()),
            "BOUND_FCM_KEY_FILE" if has_push => Some("key.json".into()),
            "BOUND_APNS_TOPIC" if has_push => Some(push.topic.clone()),
            _ => None,
        });
        let store = SqliteStore::open(&folder.join("relay.sqlite")).unwrap();
        let app = http::App::new(config.unwrap(), store, DiskParts::open(&folder.join("transfers")).unwrap()).unwrap();
        let runtime = Runtime::new().unwrap();
        let apple = sends_pushes.then(|| runtime.block_on(FakeApple::new(&[])));
        if let Some(fake) = &apple {
            let apple = Apple::elsewhere(&push, apple::NAME, fake.port, fake.roots.clone());
            runtime.spawn(app.clone().send_pushes(apple.unwrap()));
        }
        let (inside, router) = (http::internal(app.clone()), http::public(app));
        Self { router, inside, runtime, folder, address, is_old: false, repeats: RefCell::default(), asked: RefCell::default(), apple }
    }
    /// Has it answer on a real connection too, without TLS. Returns where.
    #[allow(dead_code)]
    pub fn serve(&self) -> String {
        let listener = self.runtime.block_on(TcpListener::bind("127.0.0.1:0")).unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        let service = self.router.clone().into_make_service_with_connect_info::<SocketAddr>();
        self.runtime.spawn(async move { axum::serve(listener, service).await });
        address
    }
    /// What the relay answers.
    fn send(&self, (method, path): (&str, &str), headers: &[(&str, &str)], body: Vec<u8>) -> (u16, Vec<u8>) {
        let mut sent = Request::builder().method(method).uri(path);
        for (name, value) in headers {
            sent = sent.header(*name, *value);
        }
        self.answer(&self.router, sent.body(Body::from(body)).unwrap())
    }
    fn answer(&self, router: &Router, sent: Request<Body>) -> (u16, Vec<u8>) {
        self.runtime.block_on(async {
            let answer = router.clone().oneshot(sent).await.unwrap();
            (answer.status().as_u16(), to_bytes(answer.into_body(), usize::MAX).await.unwrap().to_vec())
        })
    }
    pub fn restarted(mut self) -> Self {
        let folder = std::mem::take(&mut self.folder);
        self.runtime = Runtime::new().unwrap();
        Self::at(folder, self.address.clone())
    }
    pub fn invite(&self, code: u8) -> Arc<RelayCode> {
        let mut store = SqliteStore::open(&self.folder.join("relay.sqlite")).unwrap();
        store.add_invite(hash_invite(&[code; 16]), http::now() + 60).unwrap();
        RelayCode::read(&write_relay_code(&Invite { relay: self.address.clone(), code: [code; 16] })).unwrap()
    }
    /// Has the relay delete the owner's identity, until it's gone or can't be. Device `n` signs with `key`.
    pub fn delete(&self, deletion: &RelayDeletion, key: u8) -> DeletionStep {
        let mut step = deletion.start();
        loop {
            step = match step {
                DeletionStep::Ask { request } => {
                    let (status, body) = self.ask(&request);
                    deletion.answered(Some(status), &body)
                }
                DeletionStep::Confirm { to_sign } => deletion.confirmed(TestSigner(key).sign(to_sign).unwrap()).unwrap(),
                over => return over,
            };
        }
    }
    pub fn ask(&self, request: &RelayRequest) -> (u16, Vec<u8>) {
        let path = request.url.strip_prefix(self.address.as_str()).unwrap();
        let headers = [(request.header.as_str(), request.proof.as_str())];
        let route = format!("{} {} {path}", request.header, request.method);
        if self.repeats.borrow_mut().as_mut().is_some_and(|known| known.insert(route.clone())) {
            self.send((&request.method, path), &headers, request.body.clone());
        }
        // It knows none of these addresses.
        let (status, body) = if self.is_old { (404, vec![]) } else { self.send((&request.method, path), &headers, request.body.clone()) };
        self.asked.borrow_mut().push((route, status));
        (status, body)
    }
    /// What the relay sends of a file, from this byte on.
    pub fn download(&self, request: &RelayRequest, from: u64) -> (u16, Vec<u8>) {
        let path = request.url.strip_prefix(self.address.as_str()).unwrap();
        let range = format!("bytes={from}-");
        let headers = [(request.header.as_str(), request.proof.as_str()), ("range", range.as_str())];
        self.send(("GET", path), if from > 0 { &headers } else { &headers[..1] }, vec![])
    }
    /// What the relay answers to the system, which sends only what it was given.
    pub fn fetch(&self, download: &RelayDownload) -> (u16, Vec<u8>) {
        let path = download.url.strip_prefix(self.address.as_str()).unwrap();
        self.send(("GET", path), &[("bound-fetch", &download.proof)], vec![])
    }
    /// What it was asked for since this was called last, such as `Bound-Drop PUT /v2/drops`.
    pub fn take_asked(&self) -> Vec<(String, u16)> {
        std::mem::take(&mut self.asked.borrow_mut())
    }
    /// Leaves a copy of its data in this folder, and its metrics beside that.
    pub fn copy_to(&self, folder: &Path) {
        copy(&self.folder, folder);
        let (status, metrics) = self.answer(&self.inside, Request::get("/metrics").body(Body::empty()).unwrap());
        assert_eq!(status, 200);
        std::fs::write(folder.with_extension("metrics"), metrics).unwrap();
    }
    /// Waits until Apple has this many pushes, and leaves all that it got in this folder.
    pub fn copy_pushes(&self, count: usize, folder: &Path) {
        let apple = self.apple.as_ref().unwrap();
        self.runtime.block_on(apple.soon_has(count));
        let mut all = vec![];
        for got in apple.got.lock().unwrap().iter() {
            let headers = got.headers.iter().flat_map(|(name, value)| [name.as_str().as_bytes(), b": ", value.as_bytes(), b"\n"].concat());
            all.extend([got.path.as_bytes(), b"\n"].concat().into_iter().chain(headers).chain(format!("{}\n", got.body).into_bytes()));
        }
        std::fs::write(folder.join(PUSHES), all).unwrap();
    }
    /// Its records, past all the rules.
    pub fn records(&self) -> rusqlite::Connection {
        rusqlite::Connection::open(self.folder.join("relay.sqlite")).unwrap()
    }
    /// How many parts of files it has.
    pub fn parts(&self) -> usize {
        let folders = std::fs::read_dir(self.folder.join("transfers")).unwrap();
        folders.map(|folder| std::fs::read_dir(folder.unwrap().path()).unwrap().count()).sum()
    }
    pub fn count(&self, what: &str) -> u32 {
        self.records().query_row(&format!("SELECT count(*) FROM {what}"), [], |row| row.get(0)).unwrap()
    }
    pub fn upload(&self, upload: &RelayUpload) -> (u16, Vec<u8>) {
        let path = upload.url.strip_prefix(self.address.as_str()).unwrap();
        let part = std::fs::read(&upload.path).unwrap();
        let length = part.len().to_string();
        let send = || self.send(("PUT", path), &[("bound-part", &upload.proof), ("content-length", &length)], part.clone());
        if self.repeats.borrow().is_some() {
            send();
        }
        send()
    }
}
impl Drop for TestRelay {
    fn drop(&mut self) {
        // It has none once another took its place.
        if !self.folder.as_os_str().is_empty() {
            let _ = std::fs::remove_dir_all(&self.folder);
        }
    }
}

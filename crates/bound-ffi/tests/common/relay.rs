//! A real relay, without a network.
use std::{
    cell::RefCell,
    path::{Path, PathBuf},
    sync::Arc,
};

use axum::{
    Router,
    body::{Body, to_bytes},
    http::Request,
};
use bound_ffi::*;
use bound_relay::{config::Config, http, parts::DiskParts, store::SqliteStore};
use bound_relay_core::{RelayStore as _, hash_invite};
use bound_wire::{Invite, decode_people_inbox, encode_inbox, write_relay_code};
use tokio::runtime::Runtime;
use tower::ServiceExt as _;

use super::privacy::{copy, hex, unhex};

/// Answers the lines that `v0.2/peer.rs` knows.
pub type Other = Box<dyn Fn(&str) -> Vec<String>>;

pub struct TestRelay {
    pub address: String,
    /// It's from before there were people.
    pub is_old: bool,
    pub folder: PathBuf,
    /// Whom it was asked by, for what, and the status, in that order.
    pub asked: RefCell<Vec<(String, u16)>>,
    router: Router,
    /// What only its operator reaches.
    inside: Router,
    runtime: Runtime,
    /// Another version of the relay.
    other: Option<Other>,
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
        let has_push = folder.to_str().unwrap().contains("push") || folder.to_str().unwrap().contains("privacy");
        let config = Config::load(|name| match name {
            "BOUND_PUBLIC_URL" => Some(address.clone()),
            "BOUND_TRUSTED_PROXIES" => Some("192.0.2.1".into()),
            // However full this disk is.
            "BOUND_MIN_FREE_DISK" => Some("1MB".into()),
            "BOUND_MAX_FILE_SIZE" if is_small => Some("4MB".into()),
            "BOUND_IDENTITY_QUOTA" if is_small => Some("7MB".into()),
            "BOUND_PEOPLE" if folder.to_str().unwrap().contains("nobody") => Some("off".into()),
            // Nothing here sends pushes, so the key isn't read.
            "BOUND_APNS_KEY_FILE" if has_push => Some("key.p8".into()),
            "BOUND_APNS_KEY_ID" | "BOUND_APNS_TEAM_ID" if has_push => Some("ABC123DEFG".into()),
            "BOUND_APNS_TOPIC" if has_push => Some("com.example.app".into()),
            _ => None,
        });
        let store = SqliteStore::open(&folder.join("relay.sqlite")).unwrap();
        let app = http::App::new(config.unwrap(), store, DiskParts::open(&folder.join("transfers")).unwrap()).unwrap();
        let (inside, router) = (http::internal(app.clone()), http::public(app));
        Self { router, inside, runtime: Runtime::new().unwrap(), folder, address, is_old: false, asked: RefCell::default(), other: None }
    }
    /// The relay of another version, with its data in this folder.
    pub fn of_another_version(folder: PathBuf, address: &str, other: Other) -> Self {
        let runtime = Runtime::new().unwrap();
        Self {
            router: Router::new(),
            inside: Router::new(),
            runtime,
            folder,
            address: address.into(),
            is_old: false,
            asked: RefCell::default(),
            other: Some(other),
        }
    }
    /// What the relay answers.
    fn send(&self, (method, path): (&str, &str), headers: &[(&str, &str)], body: Vec<u8>) -> (u16, Vec<u8>) {
        if let Some(other) = &self.other {
            let headers: String = headers.iter().map(|(name, value)| format!(" {name} {value}")).collect();
            let [answer] = other(&format!("http {method} {path} x{}{headers}", hex(&body))).try_into().unwrap();
            let (status, body) = answer.split_once(" x").unwrap();
            return (status.parse().unwrap(), unhex(body));
        }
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
        if let Some(other) = &self.other {
            let answer = other(&format!("invite {code} {}", self.address));
            return RelayCode::read(&String::from_utf8(unhex(&answer[0][1..])).unwrap()).unwrap();
        }
        let mut store = SqliteStore::open(&self.folder.join("relay.sqlite")).unwrap();
        store.add_invite(hash_invite(&[code; 16]), http::now() + 60).unwrap();
        RelayCode::read(&write_relay_code(&Invite { relay: self.address.clone(), code: [code; 16] })).unwrap()
    }
    pub fn ask(&self, request: &RelayRequest) -> (u16, Vec<u8>) {
        let path = request.url.strip_prefix(self.address.as_str()).unwrap();
        let headers = [(request.header.as_str(), request.proof.as_str())];
        let (mut status, mut body) = self.send((&request.method, path), &headers, request.body.clone());
        if self.is_old {
            if path.starts_with("/v1/people") || path.starts_with("/v1/drops") {
                (status, body) = (404, vec![]);
            } else if let Ok((inbox, _)) = decode_people_inbox(&body) {
                body = encode_inbox(&inbox);
            }
        }
        self.asked.borrow_mut().push((format!("{} {} {path}", request.header, request.method), status));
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
    /// What it was asked for since this was called last, such as `Bound-Drop PUT /v1/drops`.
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
        self.send(("PUT", path), &[("bound-part", &upload.proof), ("content-length", &length)], part)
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

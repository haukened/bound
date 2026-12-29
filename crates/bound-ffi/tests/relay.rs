//! Apps and a real relay, without a network between them.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

#[allow(dead_code)]
mod common;

use std::{path::PathBuf, sync::Arc};

use axum::{
    Router,
    body::{Body, to_bytes},
    http::Request,
};
use bound_ffi::*;
use bound_relay::{config::Config, http, parts::DiskParts, store::SqliteStore};
use bound_relay_core::{RelayStore as _, hash_invite};
use bound_wire::{Invite, write_relay_code};
use common::*;
use tokio::runtime::Runtime;
use tower::ServiceExt as _;

struct TestRelay {
    folder: PathBuf,
    router: Router,
    runtime: Runtime,
}
impl TestRelay {
    fn new(test: &str) -> Self {
        let folder = std::env::temp_dir().join(format!("bound-ffi-relay-{test}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).unwrap();
        let config = Config::load(|name| match name {
            "BOUND_PUBLIC_URL" => Some("https://relay.example".into()),
            "BOUND_TRUSTED_PROXIES" => Some("192.0.2.1".into()),
            _ => None,
        });
        let store = SqliteStore::open(&folder.join("relay.sqlite")).unwrap();
        let app = http::App::new(config.unwrap(), store, DiskParts::open(&folder.join("transfers")).unwrap()).unwrap();
        Self { router: http::public(app), runtime: Runtime::new().unwrap(), folder }
    }
    fn invite(&self, code: u8) -> Arc<RelayCode> {
        let mut store = SqliteStore::open(&self.folder.join("relay.sqlite")).unwrap();
        store.add_invite(hash_invite(&[code; 16]), http::now() + 60).unwrap();
        RelayCode::read(&write_relay_code(&Invite { relay: "https://relay.example".into(), code: [code; 16] })).unwrap()
    }
    fn ask(&self, request: &RelayRequest) -> (u16, Vec<u8>) {
        let path = request.url.strip_prefix("https://relay.example").unwrap();
        let sent = Request::builder().method(request.method.as_str()).uri(path).header("bound-request", &request.proof);
        let sent = sent.body(Body::from(request.body.clone())).unwrap();
        self.runtime.block_on(async {
            let answer = self.router.clone().oneshot(sent).await.unwrap();
            (answer.status().as_u16(), to_bytes(answer.into_body(), 1 << 20).await.unwrap().to_vec())
        })
    }
    /// Lets the relay answer until it would wait. Returns what else the app was told.
    fn visit(&self, app: &App) -> Vec<RelayStep> {
        let connection = RelayConnection::open(&app.identity(), Arc::new(TestSigner(app.first_key))).unwrap();
        let (mut steps, mut told) = (connection.start(), vec![]);
        while !steps.is_empty() {
            match steps.remove(0) {
                RelayStep::Ask { request } if request.waits > 0 => {}
                RelayStep::Ask { request } => {
                    let (status, body) = self.ask(&request);
                    steps.extend(connection.answered(request.number, status, &body));
                    assert!(connection.answered(request.number, status, &body).is_empty(), "only once");
                }
                RelayStep::Save { secrets } => {
                    assert_eq!(secrets, []);
                    connection.save(&app.store).unwrap();
                    told.push(RelayStep::Save { secrets });
                }
                RelayStep::Conflict => {
                    connection.note_conflict(&app.store).unwrap();
                    told.push(RelayStep::Conflict);
                }
                RelayStep::Connected => {
                    told.push(RelayStep::Connected);
                    steps.extend(connection.ask_usage());
                }
                other => told.push(other),
            }
        }
        told
    }
}
impl Drop for TestRelay {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.folder);
    }
}

fn change(app: &App, change: Arc<PendingChange>) {
    change.finish(&app.store, sign(app.first_key, &change)).unwrap();
}

/// A phone and a Mac that use this relay, and the recovery words.
fn using(relay: &TestRelay, test: &str) -> (App, App, String) {
    let new = new_identity(keys(1), "My iPhone".into(), 100).unwrap();
    let store = |name: &str| store(&format!("{test}-{name}")).0;
    let mut phone = App::new(1, store("phone"), vec![new.change.new_secret().unwrap().bytes]);
    change(&phone, new.change.clone());
    let mut mac = App::new(4, store("mac"), vec![]);
    pair(&mut phone, &mut mac, "My Mac");

    let code = relay.invite(1);
    assert_eq!((code.name().as_str(), phone.identity().relay()), ("relay.example", None));
    for _ in 0..2 {
        let (status, body) = relay.ask(&code.registration(&phone.identity(), Arc::new(TestSigner(1))).unwrap());
        assert_eq!(registration_problem(status, &body), None, "again is fine");
    }
    change(&phone, code.use_relay(&phone.identity(), 200).unwrap());
    meet((&phone.identity(), 1, &phone.store), (&mac.identity(), 4, &mac.store));
    for app in [&phone, &mac] {
        assert_eq!(app.identity().relay().as_deref(), Some("relay.example"));
    }
    (phone, mac, new.words.join(" "))
}

const UNUSED: RelayStep = RelayStep::Usage { used: 0, allowed: 20_000_000_000, largest_file: 5_000_000_000 };
const REFUSED: RelayStep = RelayStep::Ended { problem: RelayProblem::Refused };

#[test]
fn devices_learn_of_changes_through_the_relay() {
    let relay = TestRelay::new("changes");
    let (phone, mac, words) = using(&relay, "relay-changes");
    assert!(relay.visit(&phone) == [RelayStep::Connected, UNUSED]);
    assert!(relay.visit(&mac) == [RelayStep::Connected, UNUSED]);

    let new = phone.identity().replace_recovery_key(&words, 300).unwrap();
    change(&phone, new.change);
    // The Mac asks before the phone has told the relay, then after it.
    assert!(relay.visit(&mac) == [RelayStep::Connected, UNUSED]);
    assert!(relay.visit(&phone) == [RelayStep::Connected, UNUSED]);
    assert!(relay.visit(&mac) == [RelayStep::Save { secrets: vec![] }]);
    assert_eq!(mac.identity().recovery_key_id(), new.key_id);
    assert!(relay.visit(&mac) == [RelayStep::Connected, UNUSED]);

    // A removed device gets nothing more.
    let change_ = phone.identity().remove_device(mac.identity().devices()[0].id.clone(), 400).unwrap();
    let secrets = [phone.secrets.clone(), vec![change_.new_secret().unwrap().bytes]].concat();
    change(&phone, change_);
    let phone = App { secrets, ..phone };
    assert_eq!(phone.identity().relay().as_deref(), Some("relay.example"), "sealed with the secret before");
    assert!(relay.visit(&phone) == [RelayStep::Connected, UNUSED]);
    assert!(relay.visit(&mac) == [REFUSED]);

    change(&phone, phone.identity().stop_using_relay(500).unwrap());
    assert_eq!(phone.identity().relay(), None);
    assert_eq!(RelayConnection::open(&phone.identity(), Arc::new(TestSigner(1))).err(), Some(BoundError::NotAllowed));
}

#[test]
fn changes_made_apart_meet_at_the_relay() {
    let relay = TestRelay::new("apart");
    let (phone, mac, words) = using(&relay, "relay-apart");
    relay.visit(&phone);
    let code = relay.invite(2);
    change(&phone, code.use_relay(&phone.identity(), 300).unwrap());
    change(&mac, code.use_relay(&mac.identity(), 301).unwrap());
    assert!(relay.visit(&phone) == [RelayStep::Connected, UNUSED]);
    assert!(relay.visit(&mac) == [RelayStep::Conflict]);
    assert_eq!(mac.identity().conflict().unwrap().other.changes.len(), 1);

    // The Mac's version wins, which the phone hears from the relay.
    mac.identity().settle(true, &words).unwrap().finish(&mac.store).unwrap();
    assert!(relay.visit(&mac) == [RelayStep::Connected, UNUSED]);
    assert!(relay.visit(&phone) == [RelayStep::Save { secrets: vec![] }]);
    assert_eq!(phone.identity().version(), mac.identity().version());
}

#[test]
fn problems_are_told_apart() {
    let relay = TestRelay::new("problems");
    let (phone, ..) = using(&relay, "relay-problems");
    let (other_store, _) = store("relay-stranger");
    let new = new_identity(keys(7), "Stranger".into(), 100).unwrap();
    let stranger = App::new(7, other_store, vec![new.change.new_secret().unwrap().bytes]);
    change(&stranger, new.change);
    let used = RelayCode::read(&write_relay_code(&Invite { relay: "https://relay.example".into(), code: [1; 16] })).unwrap();
    let (status, body) = relay.ask(&used.registration(&stranger.identity(), Arc::new(TestSigner(7))).unwrap());
    assert_eq!(registration_problem(status, &body), Some(RelayProblem::CodeUsed));
    // It uses the relay without having been let in.
    change(&stranger, used.use_relay(&stranger.identity(), 200).unwrap());
    assert!(relay.visit(&stranger) == [REFUSED]);

    let open = || {
        let connection = RelayConnection::open(&phone.identity(), Arc::new(TestSigner(1))).unwrap();
        assert!(matches!(connection.start().as_slice(), [RelayStep::Ask { .. }]));
        connection
    };
    let ended = |steps: Vec<RelayStep>| match steps.as_slice() {
        [RelayStep::Ended { problem }] => *problem,
        _ => panic!(),
    };
    assert_eq!(ended(open().failed(1)), RelayProblem::Offline);
    assert_eq!(ended(open().answered(1, 503, b"stopping")), RelayProblem::Offline);
    assert_eq!(ended(open().answered(1, 401, b"wrong_time")), RelayProblem::WrongTime);
    assert_eq!(ended(open().answered(1, 200, b"<html>")), RelayProblem::Damaged);
    assert_eq!(ended(open().answered(1, 302, b"")), RelayProblem::Damaged);

    assert_eq!(RelayCode::read("https://relay.example").err(), Some(RelayCodeError::NotBound));
    let pairing = Pairing::show_code(&PairingParty::new_device(keys(4), "Mac".into()).unwrap()).unwrap();
    assert_eq!(RelayCode::read(&pairing.code_text(vec![]).unwrap()).err(), Some(RelayCodeError::ForPairing));
}

//! A file goes from one device to another, through a real relay and a real connection to it.
#[allow(dead_code, missing_docs)]
#[path = "../../../../bound-ffi/tests/common/mod.rs"]
mod common;

use bound_ffi::*;
use bound_relay::http::now;
use common::{relay::TestRelay, *};

use super::*;

struct Quiet;
impl SealingProgress for Quiet {
    fn sealed(&self, _: u64) -> bool {
        true
    }
}

struct Files {
    folder: PathBuf,
    transfers: Arc<Transfers>,
}
impl Files {
    fn new(app: &App) -> Self {
        let folder = std::env::temp_dir().join(format!("bound-web-files-{}-{}", app.first_key, std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).unwrap();
        Self { transfers: Transfers::new(app.store.clone(), folder.to_str().unwrap()).unwrap(), folder }
    }
}
impl Drop for Files {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.folder);
    }
}

/// Does what the relay's connection asks for, until it would wait. Returns the files that arrived.
fn visit(web: &Web, app: &App, files: &Files, prekeys: &mut Vec<NewPrekeySecrets>) -> Vec<Vec<u8>> {
    let connection = RelayConnection::open(&app.identity(), signs(app.first_key), files.transfers.clone()).unwrap();
    let (mut steps, mut placed, mut upload_statuses, cancel) = (connection.start(), vec![], vec![], Cancel::default());
    while !steps.is_empty() {
        match steps.remove(0) {
            RelayStep::Ask { request } if request.waits > 0 => {
                let cancel = Cancel::default();
                let (go, when) = channel();
                let when = cancel_soon(&cancel, when);
                go.send(()).unwrap();
                assert!(is_cancelled(&web.send(request, &cancel), when));
            }
            RelayStep::Ask { request } => {
                let number = request.number;
                let answer = web.send(request, &cancel).unwrap();
                steps.extend(connection.answered(number, answer.status, &answer.body));
            }
            RelayStep::Connected => steps.extend(connection.update_transfers(vec![])),
            RelayStep::SavePrekeys { secrets } => {
                prekeys.extend(secrets);
                steps.extend(connection.publish_prekeys());
            }
            RelayStep::Upload { upload } => {
                let answer = web.upload(&upload, &cancel, |gone| drop(connection.uploaded(upload.number, gone))).unwrap();
                // The last part completes the file.
                let is_complete = upload_statuses.contains(&202) && answer.status == 201;
                assert!(answer.status == 202 || is_complete, "{}", answer.status);
                upload_statuses.push(answer.status);
                steps.extend(connection.answered(upload.number, answer.status, &answer.body));
            }
            RelayStep::OpenFileKey { key } => {
                let opened = open_file_key(app.first_key, prekeys, &key);
                steps.extend(connection.file_key_opened(key.transfer, opened, true).unwrap());
            }
            RelayStep::Download { request, from } => {
                let mut more = vec![];
                let answer = web.receive(&request, from, &cancel, |some| more.extend(connection.arrived(request.number, &some))).unwrap();
                steps.extend(more);
                steps.extend(connection.answered(request.number, answer.status, &answer.body));
            }
            RelayStep::PlaceFile { path, .. } => {
                placed.push(std::fs::read(path).unwrap());
                steps.extend(connection.placed(PlaceResult::Done));
            }
            RelayStep::Ended { problem } => panic!("{problem:?}"),
            _ => {}
        }
    }
    connection.close();
    placed
}

#[test]
fn a_file_goes_through_a_real_relay() {
    let relay = TestRelay::new("web");
    let web = at(&relay.serve());
    let new = new_identity(keys(1), "My PC".into(), 100, signs(1)).unwrap();
    let (phones, path) = store("web-pc");
    let mut pc = App::new(1, phones, vec![new.change.new_secret().unwrap().bytes]);
    new.change.finish(&pc.store, sign(1, &new.change)).unwrap();
    let mut mac = App::new(4, store("web-mac").0, vec![]);
    pair(&mut pc, &mut mac, "My Mac");

    let code = relay.invite(1);
    let registration = code.registration(&pc.identity(), signs(1)).unwrap();
    let answer = web.send(registration, &Cancel::default()).unwrap();
    assert_eq!(registration_problem(answer.status, &answer.body), None);
    let change = code.use_relay(&pc.identity(), 200).unwrap();
    change.finish(&pc.store, sign(1, &change)).unwrap();
    meet((&pc.identity(), 1, &pc.store), (&mac.identity(), 4, &mac.store));
    // It gets the other's from the relay.
    rusqlite::Connection::open(path).unwrap().execute("DELETE FROM prekey", []).unwrap();

    let (from, to, mut prekeys) = (Files::new(&pc), Files::new(&mac), vec![]);
    visit(&web, &mac, &to, &mut prekeys);
    visit(&web, &pc, &from, &mut vec![]);
    let content = bytes(65 * MIB + 3);
    let path = from.folder.join("Holiday.mov");
    std::fs::write(&path, &content).unwrap();
    let file = FileToSend {
        path: path.to_str().unwrap().into(),
        name: "Holiday.mov".into(),
        media_type: "video/quicktime".into(),
        thumbnail: None,
        expires_at: now() + 3600,
    };
    let device = mac.identity().devices().remove(0).id;
    from.transfers.send(&pc.identity(), device, file, now(), signs(1), Arc::new(Quiet)).unwrap();

    visit(&web, &pc, &from, &mut vec![]);
    assert!(visit(&web, &mac, &to, &mut prekeys) == [content]);
    visit(&web, &pc, &from, &mut vec![]);
    let sent = from.transfers.list(&pc.identity(), now()).unwrap().remove(0);
    assert_eq!(sent.status, TransferStatus::Delivered);
}

/// Windows doesn't know who signed this certificate.
#[cfg(windows)]
#[test]
fn a_relay_has_to_prove_who_it_is() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let other = runtime.block_on(apple::FakeApple::new(&[]));
    let answer = at(&format!("https://127.0.0.1:{}", other.port)).send(request("POST", b"{}"), &Cancel::default());
    // ERROR_WINHTTP_SECURE_FAILURE
    assert!(matches!(&answer, Err(Failure::NoAnswer(error)) if error.raw_os_error() == Some(12175)), "{answer:?}");
    assert_eq!((other.connections.load(SeqCst), other.count()), (1, 0));
}

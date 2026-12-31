//! A device and a relay that do what they're told, one line at a time. It's built with older versions and
//! with this one, so that each can talk to the other. What differs is in `version`, next to it.
use std::{collections::VecDeque, path::PathBuf, sync::Arc};

use axum::{
    Router,
    body::{Body, to_bytes},
    http::Request,
};
use bound_ffi::*;
use bound_relay::{config::Config, http, parts::DiskParts, store::SqliteStore};
use bound_relay_core::{RelayStore as _, hash_invite};
use bound_wire::{Invite, write_relay_code};
use tokio::runtime::Runtime;
use tower::ServiceExt as _;

use super::{common::*, version};

pub fn hex(bytes: &[u8]) -> String {
    // Something has to be there.
    format!("x{}", bytes.iter().map(|byte| format!("{byte:02x}")).collect::<String>())
}
pub fn unhex(text: &str) -> Vec<u8> {
    (1..text.len()).step_by(2).map(|at| u8::from_str_radix(&text[at..at + 2], 16).unwrap()).collect()
}

/// Codes have spaces.
fn unhexed(text: &str) -> String {
    String::from_utf8(unhex(text)).unwrap()
}

struct Patient;
impl SealingProgress for Patient {
    fn sealed(&self, _: u64) -> bool {
        true
    }
}

pub struct Owned {
    pub app: App,
    pub transfers: Arc<Transfers>,
    folder: PathBuf,
    prekeys: Vec<NewPrekeySecrets>,
    saves_automatically: bool,
}
#[derive(Default)]
pub struct Peer {
    pub owned: Option<Owned>,
    words: String,
    pub near: Option<Arc<NearbyConnection>>,
    visiting: Option<Arc<RelayConnection>>,
    relay: Option<(Router, Runtime, PathBuf)>,
}

impl Peer {
    fn owned(&mut self) -> &mut Owned {
        self.owned.as_mut().unwrap()
    }
    /// Does what the line says, and returns the lines to say.
    pub fn act(&mut self, line: &str) -> Vec<String> {
        let words: Vec<_> = line.split(' ').collect();
        match words.as_slice() {
            // Its data, a folder for files, the first of its keys, and its secrets.
            ["device", data, folder, first_key, secrets @ ..] => {
                let store = match BoundStore::open((*data).into()) {
                    Ok(store) => store,
                    Err(error) => return vec![format!("{error:?}")],
                };
                let _ = std::fs::create_dir_all(PathBuf::from(folder).join("Inbox"));
                let transfers = Transfers::new(store.clone(), folder).unwrap();
                let app = App::new(first_key.parse().unwrap(), store, secrets.iter().map(|secret| unhex(secret)).collect());
                self.owned = Some(Owned { app, transfers, folder: folder.into(), prekeys: vec![], saves_automatically: false });
            }
            ["start"] => {
                let app = &mut self.owned().app;
                let new = new_identity(keys(app.first_key), "First".into(), http::now()).unwrap();
                app.secrets.push(new.change.new_secret().unwrap().bytes);
                new.change.finish(&app.store, sign(app.first_key, &new.change)).unwrap();
                self.words = new.words.join(" ");
            }
            // What the keychain has.
            ["secrets"] => return self.owned().app.secrets.iter().map(|secret| hex(secret)).collect(),
            ["prekeys"] => {
                let line = |new: &NewPrekeySecrets| format!("{} {} {} {}", hex(&new.sender), new.time, new.is_fallback, hex(&new.keys));
                return self.owned().prekeys.iter().map(line).collect();
            }
            ["prekeys", sender, time, is_fallback, keys] => {
                let (time, is_fallback) = (time.parse().unwrap(), is_fallback.parse().unwrap());
                self.owned().prekeys.push(NewPrekeySecrets { sender: unhex(sender), time, is_fallback, keys: unhex(keys) });
            }

            ["show"] => {
                let app = &mut self.owned().app;
                let shown = Pairing::show_code(&PairingParty::new_device(keys(app.first_key), "Second".into()).unwrap()).unwrap();
                let address = PairingAddress { ip: "192.168.1.5".into(), port: 4000 };
                let text = shown.code_text(vec![address]).unwrap();
                app.pairing = Some(shown);
                return vec![hex(text.as_bytes())];
            }
            ["scan", text] => {
                let app = &mut self.owned().app;
                app.pairing = Some(Pairing::scanned(&PairingParty::existing(app.identity()).unwrap(), &unhexed(text)).unwrap());
            }
            // Typed codes. A device that has an identity adds the other to it, and one without joins.
            ["digits"] => {
                let app = &mut self.owned().app;
                let shown = version::show_digits(&party(app));
                let digits = shown.digits().unwrap();
                app.pairing = Some(shown);
                return vec![digits];
            }
            ["type", digits] => {
                let app = &mut self.owned().app;
                app.pairing = Some(version::typed(&party(app), digits));
            }
            // The connection is gone.
            ["unpair"] => self.owned().app.pairing().closed(1),
            ["pair"] | ["pair", _] => {
                let app = &mut self.owned().app;
                let steps = match words.get(1) {
                    Some(bytes) => app.pairing().received(1, &unhex(bytes)),
                    None => app.pairing().opened(1),
                };
                return vec![hex(&app.carry_out(steps))];
            }

            ["advertise"] => return vec![self.owned().app.identity().advertised_name(1_000).unwrap()],
            ["connect", name] => {
                let owned = self.owned();
                let identity = owned.app.identity();
                let secret = identity.recognize(name, 1_100).unwrap();
                let near =
                    NearbyConnection::connecting(&identity, Arc::new(TestSigner(owned.app.first_key)), secret, owned.transfers.clone()).unwrap();
                self.near = Some(near);
            }
            ["accept"] => {
                let owned = self.owned();
                let near = version::accepting(&owned.app.identity(), Arc::new(TestSigner(owned.app.first_key)), owned.transfers.clone());
                self.near = Some(near);
            }
            ["near", what @ ..] => {
                let near = self.near.clone().unwrap();
                let steps = match what {
                    ["opened"] => near.opened(),
                    ["update"] => near.update_transfers().unwrap(),
                    ["tick"] => near.tick(),
                    [bytes] => near.received(&unhex(bytes)),
                    _ => panic!("{line}"),
                };
                return self.go_on_near(&near, steps);
            }

            ["send", name, bytes] | ["any", name, bytes] => {
                let owned = self.owned();
                let identity = owned.app.identity();
                let to = identity.devices().into_iter().find(|device| !device.is_this_device).unwrap().id;
                let path = owned.folder.join("original");
                std::fs::write(&path, vec![7; bytes.parse().unwrap()]).unwrap();
                let file = FileToSend {
                    path: path.to_str().unwrap().into(),
                    name: (*name).into(),
                    media_type: "image/heic".into(),
                    thumbnail: Some(b"small".to_vec()),
                    expires_at: http::now() + 1000,
                };
                let signer = Arc::new(TestSigner(owned.app.first_key));
                if words[0] == "any" {
                    version::send_to_any(&owned.transfers, &identity, file, http::now(), signer, Arc::new(Patient));
                } else {
                    owned.transfers.send(&identity, to, file, http::now(), signer, Arc::new(Patient)).unwrap();
                }
            }
            // From now on it saves by itself.
            ["automatic"] => self.owned().saves_automatically = true,
            ["take"] => {
                for file in self.list().into_iter().filter(|file| !file.is_sending && file.status == TransferStatus::Waiting) {
                    self.owned().transfers.accept(file.id).unwrap();
                }
            }
            ["files"] => {
                let mut files: Vec<_> =
                    self.list().into_iter().map(|file| format!("{} {:?} {:?}", file.name, file.status, file.relay_copy)).collect();
                files.sort();
                return files;
            }
            // What was saved, and how large each is, if it's whole.
            ["inbox"] => {
                let files = std::fs::read_dir(self.owned().folder.join("Inbox")).unwrap().map(|file| file.unwrap());
                let read = |file: std::fs::DirEntry| (file.file_name().into_string().unwrap(), std::fs::read(file.path()).unwrap());
                let mut files: Vec<_> = files.map(read).filter(|(_, bytes)| bytes.iter().all(|byte| *byte == 7)).collect();
                files.sort();
                return files.into_iter().map(|(name, bytes)| format!("{name} {}", bytes.len())).collect();
            }
            ["devices"] => return vec![self.owned().app.identity().devices().len().to_string()],
            ["version"] => return vec![hex(&self.owned().app.identity().version())],
            // Has the recovery key replaced, which every device has to hear of.
            ["renew"] => {
                let words = self.words.clone();
                let app = &self.owned().app;
                let new = app.identity().replace_recovery_key(&words, http::now()).unwrap();
                new.change.finish(&app.store, sign(app.first_key, &new.change)).unwrap();
                self.words = new.words.join(" ");
            }
            // Removes the other device.
            ["remove"] => {
                let app = &mut self.owned().app;
                let other = app.identity().devices().into_iter().find(|device| !device.is_this_device).unwrap().id;
                let removal = app.identity().remove_device(other, http::now()).unwrap();
                app.secrets.push(removal.new_secret().unwrap().bytes);
                removal.finish(&app.store, sign(app.first_key, &removal)).unwrap();
            }

            ["register", code] => {
                let app = &self.owned().app;
                let request = RelayCode::read(&unhexed(code)).unwrap().registration(&app.identity(), Arc::new(TestSigner(app.first_key))).unwrap();
                return vec![asked(&request)];
            }
            ["use", code] => {
                let app = &self.owned().app;
                let change = RelayCode::read(&unhexed(code)).unwrap().use_relay(&app.identity(), http::now()).unwrap();
                change.finish(&app.store, sign(app.first_key, &change)).unwrap();
            }
            ["visit"] => {
                let owned = self.owned();
                let connection =
                    RelayConnection::open(&owned.app.identity(), Arc::new(TestSigner(owned.app.first_key)), owned.transfers.clone()).unwrap();
                let steps = connection.start();
                self.visiting = Some(connection.clone());
                return self.go_on_visiting(&connection, steps);
            }
            // The relay's answer to a request, an upload or a download.
            ["answer", number, status, body] => {
                let connection = self.visiting.clone().unwrap();
                let steps = connection.answered(number.parse().unwrap(), status.parse().unwrap(), &unhex(body));
                return self.go_on_visiting(&connection, steps);
            }
            ["arrived", number, status, body] => {
                let (connection, number) = (self.visiting.clone().unwrap(), number.parse().unwrap());
                let steps = connection.arrived(number, &unhex(body));
                let mut lines = self.go_on_visiting(&connection, steps);
                let steps = connection.answered(number, status.parse().unwrap(), &[]);
                lines.extend(self.go_on_visiting(&connection, steps));
                return lines;
            }

            ["relay", folder, address] => match relay(folder.into(), address) {
                Ok(relay) => self.relay = Some(relay),
                Err(error) => return vec![error],
            },
            ["invite", code, address] => {
                let code = [code.parse().unwrap(); 16];
                let mut store = SqliteStore::open(&self.relay.as_ref().unwrap().2.join("relay.sqlite")).unwrap();
                store.add_invite(hash_invite(&code), http::now() + 60).unwrap();
                return vec![hex(write_relay_code(&Invite { relay: (*address).into(), code }).as_bytes())];
            }
            ["http", method, path, body, headers @ ..] => {
                let (router, runtime, _) = self.relay.as_ref().unwrap();
                let mut sent = Request::builder().method(*method).uri(*path);
                for header in headers.chunks(2) {
                    sent = sent.header(header[0], header[1]);
                }
                let sent = sent.body(Body::from(unhex(body))).unwrap();
                return runtime.block_on(async {
                    let answer = router.clone().oneshot(sent).await.unwrap();
                    let status = answer.status().as_u16();
                    vec![format!("{status} {}", hex(&to_bytes(answer.into_body(), usize::MAX).await.unwrap()))]
                });
            }
            _ => panic!("{line}"),
        }
        vec![]
    }

    fn list(&mut self) -> Vec<TransferInfo> {
        let owned = self.owned();
        owned.transfers.list(&owned.app.identity(), http::now()).unwrap()
    }

    /// What a person would do. Bytes for the other side come out as `send`, and all else as `told`.
    fn go_on_near(&mut self, near: &NearbyConnection, steps: Vec<NearbyStep>) -> Vec<String> {
        let (mut steps, mut lines) = (VecDeque::from(steps), vec![]);
        while let Some(step) = steps.pop_front() {
            let Owned { app, folder, prekeys, saves_automatically, .. } = self.owned();
            steps.extend(match step {
                NearbyStep::Send { bytes } => {
                    lines.push(format!("send {}", hex(&bytes)));
                    vec![]
                }
                NearbyStep::Ready { .. } => {
                    lines.push("told Ready".into());
                    [near.say_prekeys_left(&app.store).unwrap(), near.update_transfers().unwrap()].concat()
                }
                NearbyStep::Save { secrets } => {
                    assert_eq!(secrets, []);
                    lines.push("told Save".into());
                    near.save(&app.store).unwrap()
                }
                NearbyStep::SavePrekeys { secrets } => {
                    prekeys.extend(secrets);
                    near.send_prekeys()
                }
                NearbyStep::KeepPrekeys => {
                    near.keep_prekeys(&app.store).unwrap();
                    vec![]
                }
                NearbyStep::OpenFileKey { key } => {
                    near.file_key_opened(key.transfer.clone(), open_file_key(app.first_key, prekeys, &key), *saves_automatically).unwrap()
                }
                NearbyStep::SendMore => near.send_more(),
                NearbyStep::PlaceFile { path, name, .. } => {
                    place_file(&path, folder.join("Inbox").to_str().unwrap(), &name).unwrap();
                    near.placed(PlaceResult::Done).unwrap()
                }
                step => {
                    lines.push(format!("told {}", name(&step)));
                    vec![]
                }
            });
        }
        lines
    }

    fn go_on_visiting(&mut self, connection: &RelayConnection, steps: Vec<RelayStep>) -> Vec<String> {
        let (mut steps, mut lines) = (VecDeque::from(steps), vec![]);
        while let Some(step) = steps.pop_front() {
            let Owned { app, folder, prekeys, saves_automatically, .. } = self.owned();
            steps.extend(match step {
                RelayStep::Ask { request } => {
                    if request.waits == 0 {
                        lines.push(asked(&request));
                    }
                    vec![]
                }
                RelayStep::Upload { upload } => {
                    let part = std::fs::read(&upload.path).unwrap();
                    lines.push(format!("put {} {} bound-part {} {}", upload.number, upload.url, upload.proof, hex(&part)));
                    vec![]
                }
                RelayStep::Download { request, from } => {
                    assert_eq!(from, 0);
                    lines.push(format!("get {} {} bound-request {}", request.number, request.url, request.proof));
                    vec![]
                }
                RelayStep::Connected => {
                    lines.push("told Connected".into());
                    connection.update_transfers(vec![])
                }
                RelayStep::Save { secrets } => {
                    assert_eq!(secrets, []);
                    connection.save(&app.store).unwrap();
                    lines.push("told Save".into());
                    vec![]
                }
                RelayStep::SavePrekeys { secrets } => {
                    prekeys.extend(secrets);
                    connection.publish_prekeys()
                }
                RelayStep::OpenFileKey { key } => {
                    let opened = open_file_key(app.first_key, prekeys, &key);
                    connection.file_key_opened(key.transfer, opened, *saves_automatically).unwrap()
                }
                RelayStep::PlaceFile { path, name, .. } => {
                    place_file(&path, folder.join("Inbox").to_str().unwrap(), &name).unwrap();
                    connection.placed(PlaceResult::Done)
                }
                RelayStep::Ended { problem } => {
                    lines.push(format!("told Ended {problem:?}"));
                    vec![]
                }
                RelayStep::Conflict => panic!("nobody changed anything apart"),
                _ => vec![],
            });
        }
        lines
    }
}

fn party(app: &App) -> Arc<PairingParty> {
    match app.store.identity(keys(app.first_key), app.secrets.clone()).unwrap() {
        Some(identity) => PairingParty::existing(identity).unwrap(),
        None => PairingParty::new_device(keys(app.first_key), "Second".into()).unwrap(),
    }
}
fn asked(request: &RelayRequest) -> String {
    format!("ask {} {} {} {} {} {}", request.number, request.method, request.url, version::header(request), request.proof, hex(&request.body))
}
fn name(step: &NearbyStep) -> String {
    format!("{step:?}").split([' ', '{']).next().unwrap().into()
}
fn relay(folder: PathBuf, address: &str) -> Result<(Router, Runtime, PathBuf), String> {
    std::fs::create_dir_all(&folder).unwrap();
    let config = Config::load(|name| match name {
        "BOUND_PUBLIC_URL" => Some(address.into()),
        "BOUND_TRUSTED_PROXIES" => Some("192.0.2.1".into()),
        "BOUND_MIN_FREE_DISK" => Some("1MB".into()),
        _ => None,
    });
    let store = SqliteStore::open(&folder.join("relay.sqlite"))?;
    let app = http::App::new(config.unwrap(), store, DiskParts::open(&folder.join("transfers")).unwrap()).unwrap();
    Ok((http::public(app), Runtime::new().unwrap(), folder))
}

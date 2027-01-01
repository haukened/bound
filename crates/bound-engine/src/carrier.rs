//! Does what connections to relays ask for: their requests, and carrying files. The rest is up to whoever knows
//! whose relay it is. `RelayCarrier.swift` has the same rules.
use std::{collections::BTreeMap, sync::Arc};

use bound_ffi::*;

use crate::{
    failure::{Done, Failure},
    log::Detail,
    net::Event,
    platform::MakesCarrier,
    web::{self, Answer, Cancel, Web},
    work::{Own, Work},
};

/// Whose relay a connection goes to.
#[derive(Clone, PartialEq, Eq)]
pub enum Whose {
    /// The one that the owner uses.
    Own,
    /// Another person's.
    Theirs,
    /// One that the owner left, with the mark of its farewell.
    Left(String),
}

impl Whose {
    /// Where the log has it.
    fn category(&self) -> &'static str {
        if *self == Self::Theirs { "people" } else { "relay" }
    }
}

/// A connection to a relay. Each of its requests has a thread.
struct Link {
    whose: Whose,
    connection: Arc<RelayConnection>,
    web: Arc<Web>,
    requests: BTreeMap<u32, Cancel>,
}

pub struct Links {
    make: MakesCarrier,
    all: BTreeMap<u64, Link>,
    last: u64,
    web: Option<Arc<Web>>,
}

impl Links {
    pub fn new(make: MakesCarrier) -> Self {
        Self { make, all: BTreeMap::new(), last: 0, web: None }
    }

    pub fn web(&mut self) -> Done<Arc<Web>> {
        if let Some(web) = &self.web {
            return Ok(web.clone());
        }
        let web = Arc::new(Web::new((self.make)()?));
        self.web = Some(web.clone());
        Ok(web)
    }

    pub fn is_open(&self, link: u64) -> bool {
        self.all.contains_key(&link)
    }

    pub fn connection(&self, link: u64) -> Option<Arc<RelayConnection>> {
        self.all.get(&link).map(|link| link.connection.clone())
    }

    /// The connections to relays that the owner left, by their marks.
    pub fn farewells(&self) -> BTreeMap<String, u64> {
        let mark = |(number, link): (&u64, &Link)| if let Whose::Left(mark) = &link.whose { Some((mark.clone(), *number)) } else { None };
        self.all.iter().filter_map(mark).collect()
    }
}

/// Hands on what the connection wants done while a request still goes on.
const NO_ANSWER: &str = "No answer";
type Say<'a> = &'a dyn Fn(Vec<RelayStep>);

impl Work {
    /// Begins to talk to a relay, and returns the number of the connection.
    pub fn open_link(&mut self, whose: Whose, connection: Arc<RelayConnection>) -> Done<u64> {
        let web = self.links.web()?;
        self.limit_relays()?;
        self.links.last += 1;
        let link = self.links.last;
        self.links.all.insert(link, Link { whose, connection, web, requests: BTreeMap::new() });
        self.ask_link(link, RelayConnection::start);
        Ok(link)
    }

    /// Ends the connection, and whatever it asked for.
    pub fn end_link(&mut self, link: u64) {
        let Some(link) = self.links.all.remove(&link) else { return };
        link.requests.into_values().for_each(|request| request.cancel());
        // It can be busy with a file. Closing it lets another connection go on with that.
        self.job(move || link.connection.close(), |_, ()| Ok(()));
    }

    /// Signing and reading answers take a moment, so a connection does its part on another thread.
    pub fn ask_link(&mut self, link: u64, act: impl FnOnce(&RelayConnection) -> Vec<RelayStep> + Send + 'static) {
        let Some(connection) = self.links.connection(link) else { return };
        self.job(
            move || act(&connection),
            move |work, steps| {
                work.go_on_at_relay(link, steps);
                Ok(())
            },
        );
    }

    fn go_on_at_relay(&mut self, link: u64, steps: Vec<RelayStep>) {
        for step in steps {
            // An earlier step may have ended it.
            let Some(whose) = self.links.all.get(&link).map(|link| link.whose.clone()) else { return };
            self.try_to(whose.category(), "Not done", |work| work.relay_step(link, whose, step));
        }
    }

    /// Does what's the same at every relay.
    fn relay_step(&mut self, link: u64, whose: Whose, step: RelayStep) -> Done {
        match step {
            RelayStep::Ask { request } => self.carry(link, request.number, NO_ANSWER, move |web, cancel, _, _| web.send(request, cancel)),
            RelayStep::Upload { upload } => self.carry(link, upload.number, NO_ANSWER, move |web, cancel, connection, say| {
                web.upload(&upload, cancel, |gone| say(connection.uploaded(upload.number, gone)))
            }),
            // It goes on in order: what isn't written yet holds up the rest.
            RelayStep::Download { request, from } => self.carry(link, request.number, "Download broke off", move |web, cancel, connection, say| {
                web.receive(&request, from, cancel, |bytes| say(connection.arrived(request.number, &bytes)))
            }),
            RelayStep::Stop { number } => {
                if let Some(request) = self.links.all.get_mut(&link).and_then(|link| link.requests.remove(&number)) {
                    request.cancel();
                }
            }
            RelayStep::Progress { transfer, bytes, .. } => self.files.note_moved(transfer, bytes),
            RelayStep::TransfersChanged => self.refresh_files(),
            RelayStep::OpenNoteKey { keys, context } => {
                // If the system refuses now, the note waits for the next connection.
                self.try_to(whose.category(), "Note not opened", |work| {
                    let opened = work.vault.open_note_key(&keys, &context)?;
                    work.ask_link(link, move |connection| connection.note_key_opened(opened));
                    Ok(())
                });
            }
            RelayStep::OpenFileKey { key } => self.try_to(whose.category(), "Not opened", |work| work.open_key_from_relay(link, key)),
            RelayStep::PlaceFile { transfer, path, name } => self.place_from_relay(link, transfer, path, name),
            step => {
                return match whose {
                    Whose::Own => self.own_relay_step(link, step),
                    Whose::Theirs => self.their_relay_step(link, step),
                    Whose::Left(mark) => self.farewell_step(link, mark, step),
                };
            }
        }
        Ok(())
    }

    /// Has a request done on a thread of its own, and goes on with the answer.
    fn carry(
        &mut self,
        link: u64,
        number: u32,
        failure: &'static str,
        talk: impl FnOnce(&Web, &Cancel, &RelayConnection, Say) -> Result<Answer, web::Failure> + Send + 'static,
    ) {
        let Some(open) = self.links.all.get_mut(&link) else { return };
        let (web, connection, cancel) = (open.web.clone(), open.connection.clone(), Cancel::default());
        open.requests.insert(number, cancel.clone());
        let (log, category, events) = (self.log.clone(), open.whose.category(), self.net.events());
        self.spawn(Box::new(move || {
            let tell = |steps: Vec<RelayStep>, is_over: bool| {
                if steps.is_empty() && !is_over {
                    return;
                }
                let _ = events.send(Event::Own(Own::Then(Box::new(move |work| {
                    if let Some(open) = work.links.all.get_mut(&link).filter(|_| is_over) {
                        open.requests.remove(&number);
                    }
                    work.go_on_at_relay(link, steps);
                    Ok(())
                }))));
            };
            // If it was cancelled, the connection doesn't wait for it any more, and ignores this.
            let steps = match talk(&web, &cancel, &connection, &|steps| tell(steps, false)) {
                Ok(answer) => connection.answered(number, answer.status, &answer.body),
                Err(why) => {
                    if !matches!(why, web::Failure::Cancelled) {
                        log.add(category, failure, &[Detail::Error(&Failure::from(why))]);
                    }
                    connection.failed(number)
                }
            };
            drop(connection);
            tell(steps, true);
        }));
    }

    fn open_key_from_relay(&mut self, link: u64, key: SealedFileKey) -> Done {
        let opened = match self.vault.open_file_key(&key) {
            Ok(opened) => opened,
            Err(error) => {
                self.try_keys_again();
                return Err(error);
            }
        };
        let Some(connection) = self.links.connection(link) else { return Ok(()) };
        let saves_automatically = self.saves_automatically();
        // This can put together a large file.
        self.job(
            move || connection.file_key_opened(key.transfer, opened, saves_automatically),
            move |work, steps| {
                work.go_on_at_relay(link, steps?);
                Ok(())
            },
        );
        Ok(())
    }

    /// The connection can end meanwhile, but the file is still put in its place once.
    fn place_from_relay(&mut self, link: u64, transfer: Vec<u8>, path: String, name: String) {
        let Some(connection) = self.links.connection(link) else { return };
        self.place(transfer, path, name, move |work, result| {
            work.job(
                move || connection.placed(result),
                move |work, steps| {
                    work.go_on_at_relay(link, steps);
                    work.refresh_files();
                    Ok(())
                },
            );
            Ok(())
        });
    }
}

use std::{sync::Arc, time::Duration};

use bound_client::{LogSync, SyncStep, Synced};
use bound_domain::{DeviceId, EntryHash, IdentityLog, OwnerSecret};
use rand_core::CryptoRng;

use crate::{Connection, Event, Role, SigningKey};

const LOG_HEAD: u8 = 1;
const LOG_ENTRIES: u8 = 2;

/// How long a stranger can hold a connection open.
const TO_OPEN: Duration = Duration::from_secs(10);
/// How long either side can say nothing.
const IDLE: Duration = Duration::from_secs(30);

/// What the platform should do next.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Step {
    /// Send these bytes.
    Send(Vec<u8>),
    /// Send what's waiting, then close the connection. Nothing follows.
    Close,
    /// Open these new owner secrets with this device's agreement key and save them, then save
    /// [`Session::log`] and call [`Session::saved`]. There may be no new secrets.
    Save {
        /// Each secret's number, and the HPKE message that holds it.
        sealed_secrets: Vec<(usize, Vec<u8>)>,
    },
    /// Both logs are compared. [`Session::other`] says which device this is.
    Synced(Synced),
    /// The other device has saved the same log as this one.
    OtherIsCurrent,
}

/// What this device brings to a connection.
#[derive(Clone)]
pub struct Me {
    /// This device.
    pub id: DeviceId,
    /// Its log.
    pub log: IdentityLog,
    /// The owner's secrets, oldest first.
    pub secrets: Vec<OwnerSecret>,
    /// Its signing key.
    pub key: Arc<dyn SigningKey>,
}

/// A direct connection to another of the owner's devices, from the first byte until it closes.
pub struct Session {
    connection: Connection,
    id: DeviceId,
    log: IdentityLog,
    other: Option<DeviceId>,
    sync: Option<LogSync>,
    other_is_current: bool,
    last_heard: Duration,
    over: bool,
}

impl Session {
    /// Starts one. `now` is on any clock that only moves forward.
    pub fn new(role: Role, me: Me, rng: &mut impl CryptoRng, now: Duration) -> (Self, Vec<Step>) {
        let (connection, events) = Connection::new(role, me.secrets, me.key, rng);
        let mut session =
            Self { connection, id: me.id, log: me.log, other: None, sync: None, other_is_current: false, last_heard: now, over: false };
        let steps = session.handle(events);
        (session, steps)
    }

    /// This device's log, with what the other device added.
    pub fn log(&self) -> &IdentityLog {
        self.sync.as_ref().map_or(&self.log, LogSync::log)
    }

    /// The other device's log, if neither can settle which is right.
    pub fn conflicting(&self) -> Option<&IdentityLog> {
        self.sync.as_ref()?.conflicting()
    }

    /// The device on the other side, once it has proved who it is.
    pub fn other(&self) -> Option<DeviceId> {
        self.other
    }

    /// The newest entry the other device is known to have saved, once it has the same as this one.
    pub fn others_head(&self) -> Option<EntryHash> {
        self.other_is_current.then(|| self.log().head())
    }

    /// Bytes arrived.
    pub fn received(&mut self, bytes: &[u8], now: Duration) -> Vec<Step> {
        if self.over {
            return Vec::new();
        }
        if self.other.is_some() {
            self.last_heard = now;
        }
        match self.connection.received(bytes) {
            Ok(events) => self.handle(events),
            Err(_) => self.close(),
        }
    }

    /// The step [`Step::Save`] is done.
    pub fn saved(&mut self) -> Vec<Step> {
        let steps = self.sync.as_mut().map(LogSync::saved).unwrap_or_default();
        self.carry_out(steps)
    }

    /// Call every second or so.
    pub fn tick(&mut self, now: Duration) -> Vec<Step> {
        let limit = if self.other.is_some() { IDLE } else { TO_OPEN };
        if self.over || now.saturating_sub(self.last_heard) < limit { Vec::new() } else { self.close() }
    }

    /// Ends it.
    pub fn close(&mut self) -> Vec<Step> {
        if core::mem::replace(&mut self.over, true) {
            return Vec::new();
        }
        let goodbye = self.connection.close();
        [(!goodbye.is_empty()).then_some(Step::Send(goodbye)), Some(Step::Close)].into_iter().flatten().collect()
    }

    fn handle(&mut self, events: Vec<Event>) -> Vec<Step> {
        let mut steps = Vec::new();
        for event in events {
            if self.over {
                break;
            }
            match event {
                Event::Send(bytes) => steps.push(Step::Send(bytes)),
                Event::Open(other) => {
                    self.other = Some(other);
                    let (sync, first) = LogSync::new(self.log.clone(), self.id, other);
                    self.sync = Some(sync);
                    steps.extend(self.carry_out(first));
                }
                Event::Message { kind, body } => {
                    let result = match (kind, &mut self.sync) {
                        (LOG_HEAD, Some(sync)) => sync.receive_head(&body),
                        (LOG_ENTRIES, Some(sync)) => sync.receive_entries(&body),
                        _ => Err(bound_client::Failed),
                    };
                    steps.extend(match result {
                        Ok(more) => self.carry_out(more),
                        Err(_) => self.close(),
                    });
                }
            }
        }
        steps
    }

    fn carry_out(&mut self, sync_steps: Vec<SyncStep>) -> Vec<Step> {
        let mut steps = Vec::new();
        for step in sync_steps {
            match step {
                SyncStep::SendHead(body) => steps.extend(self.send(LOG_HEAD, &body)),
                SyncStep::SendEntries(body) => steps.extend(self.send(LOG_ENTRIES, &body)),
                SyncStep::Save { sealed_secrets } => steps.push(Step::Save { sealed_secrets }),
                SyncStep::Synced(result) => {
                    steps.push(Step::Synced(result));
                    if result != Synced::Ready {
                        steps.extend(self.close());
                    }
                }
                SyncStep::OtherIsCurrent => {
                    self.other_is_current = true;
                    steps.push(Step::OtherIsCurrent);
                }
            }
        }
        steps
    }

    fn send(&mut self, kind: u8, body: &[u8]) -> Vec<Step> {
        if self.over {
            return Vec::new();
        }
        self.connection.send(kind, body).map_or_else(|_| self.close(), |bytes| vec![Step::Send(bytes)])
    }
}

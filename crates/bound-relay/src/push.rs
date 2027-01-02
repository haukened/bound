//! Tells phones about files, one push after the other. Uploads never wait for it.
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering::Relaxed},
    },
    time::Duration,
};

use bound_relay_core::{NextPush, PushAnswer, PushToSend, Service, Session};
use serde_json::json;
use tokio::sync::Notify;

use crate::{
    http::{App, now},
    log,
};

/// How long to wait if the records can't be changed. A push that can't be marked as sent would
/// otherwise reach the phone again and again.
const AFTER_FAULT: Duration = Duration::from_secs(10 * 60);

/// What came back.
pub struct Reply {
    /// What it means for the push.
    pub answer: PushAnswer,
    /// The service's word for the problem, or ours if it can't be reached.
    pub reason: Option<String>,
    /// Whether the service took the operator's key. Nobody knows if it can't be reached.
    pub takes_key: Option<bool>,
}

/// Apple or Google.
pub trait Messenger: Send + 'static {
    /// Which of them.
    const SERVICE: Service;
    /// Sends one push and waits for the answer.
    fn send(&mut self, push: &PushToSend, now: u64) -> impl Future<Output = Reply> + Send;
}

/// What the relay and the task that sends pushes through one service tell each other.
#[derive(Default)]
pub(crate) struct Sending {
    /// There may be more to send.
    pub news: Notify,
    /// The service refused the operator's key.
    pub has_bad_key: AtomicBool,
}

impl App {
    fn sending<M: Messenger>(&self) -> &Sending {
        match M::SERVICE {
            Service::Apple => &self.apple,
            Service::Google => &self.google,
        }
    }

    /// Sends what's waiting for this service, until the relay stops.
    pub async fn send_pushes<M: Messenger>(self: Arc<Self>, mut messenger: M) {
        tokio::select! {
            () = self.stopped() => {}
            () = async {
                loop {
                    if self.send_next(&mut messenger).await.is_err() {
                        tokio::time::sleep(AFTER_FAULT).await;
                    }
                }
            } => {}
        }
    }

    async fn send_next<M: Messenger>(&self, messenger: &mut M) -> Result<(), bound_relay_core::StoreError> {
        let Sending { news, has_bad_key } = self.sending::<M>();
        let push = match self.relay(|relay| relay.next_push(M::SERVICE, now()))? {
            NextPush::Send(push) => push,
            NextPush::Wait(until) => {
                let pause = Duration::from_secs(until.saturating_sub(now()));
                let _ = tokio::time::timeout(pause, news.notified()).await;
                return Ok(());
            }
            NextPush::Nothing => {
                news.notified().await;
                return Ok(());
            }
        };
        let Reply { answer, reason, takes_key } = messenger.send(&push, now()).await;
        let result = match answer {
            PushAnswer::Sent => "sent",
            _ if takes_key == Some(false) => "refused",
            PushAnswer::BadToken(_) | PushAnswer::Refused => "refused",
            PushAnswer::TooMany(_) | PushAnswer::NotNow(_) => "failed",
        };
        self.counters.push(M::SERVICE.name(), result);
        if let Some(takes_key) = takes_key {
            has_bad_key.store(!takes_key, Relaxed);
        }
        if let Some(reason) = reason {
            log::warn("push_failed", json!({ "service": M::SERVICE.name(), "reason": reason }));
        }
        self.relay(|relay| relay.pushed(&push, answer, now()))
    }
}

/// A request for the inbox that's open.
pub struct Listening<'a>(&'a App, Session);

impl<'a> Listening<'a> {
    /// Until this is dropped, the device can learn about files by itself.
    pub fn new(app: &'a App, session: Session) -> Self {
        app.relay(|relay| relay.listens(&session));
        Self(app, session)
    }
}

impl Drop for Listening<'_> {
    fn drop(&mut self) {
        self.0.relay(|relay| relay.stops_listening(&self.1));
    }
}

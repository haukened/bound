//! Tells phones about files, one push after the other. Uploads never wait for it.
use std::{
    sync::{Arc, atomic::Ordering::Relaxed},
    time::Duration,
};

use bound_relay_core::{NextPush, PushAnswer, Session};
use serde_json::json;

use crate::{
    apns::{Apple, Reply},
    http::{App, now},
    log,
};

/// How long to wait if the records can't be changed. A push that can't be marked as sent would
/// otherwise reach the phone again and again.
const AFTER_FAULT: Duration = Duration::from_secs(10 * 60);

impl App {
    /// Sends what's waiting, until the relay stops.
    pub async fn send_pushes(self: Arc<Self>, mut apple: Apple) {
        tokio::select! {
            () = self.stopped() => {}
            () = async {
                loop {
                    if self.send_next(&mut apple).await.is_err() {
                        tokio::time::sleep(AFTER_FAULT).await;
                    }
                }
            } => {}
        }
    }

    async fn send_next(&self, apple: &mut Apple) -> Result<(), bound_relay_core::StoreError> {
        let push = match self.relay(|relay| relay.next_push(now()))? {
            NextPush::Send(push) => push,
            NextPush::Wait(until) => {
                let pause = Duration::from_secs(until.saturating_sub(now()));
                let _ = tokio::time::timeout(pause, self.has_pushes.notified()).await;
                return Ok(());
            }
            NextPush::Nothing => {
                self.has_pushes.notified().await;
                return Ok(());
            }
        };
        let Reply { answer, reason, takes_key } = apple.send(&push, now()).await;
        self.counters.push(match answer {
            PushAnswer::Sent => "sent",
            _ if takes_key == Some(false) => "refused",
            PushAnswer::BadToken(_) | PushAnswer::Refused => "refused",
            PushAnswer::TooMany | PushAnswer::NotNow(_) => "failed",
        });
        if let Some(takes_key) = takes_key {
            self.has_bad_key.store(!takes_key, Relaxed);
        }
        if let Some(reason) = reason {
            log::warn("push_failed", json!({ "reason": reason }));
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

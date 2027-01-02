//! Status and metrics, on a port that only the operator reaches.
use std::sync::{Arc, PoisonError, atomic::Ordering::Relaxed};

use axum::{
    Router,
    extract::{RawQuery, State},
    http::StatusCode,
    routing::get,
};
use bound_relay_core::{Kept, PartStore as _, Totals};
use serde_json::json;

use crate::{
    http::{App, now},
    log,
    metrics::metric,
};

/// Everything that the state follows from.
struct Now {
    totals: Totals,
    identities: (u64, u64),
    drops: u64,
    free: u64,
}

/// The state, why, and each check with whether it's good.
struct Health {
    state: &'static str,
    reason: &'static str,
    checks: Vec<(&'static str, bool)>,
    now: Option<Now>,
}

const STATES: [&str; 5] = ["starting", "ready", "degraded", "draining", "failed"];

impl App {
    fn health(&self) -> Health {
        let (totals, counts, free) = self.relay(|relay| {
            let store = relay.store();
            let counts = store.count_identities().and_then(|identities| Ok((identities, store.count_drops()?)));
            (relay.totals(now()), counts, relay.parts().free_bytes())
        });
        let limits = &self.config.limits;
        let has_database = totals.is_ok() && counts.is_ok();
        let has_disk = free.as_ref().is_ok_and(|free| *free > limits.free_bytes);
        let has_room = totals.as_ref().is_ok_and(|totals| limits.total_bytes.is_none_or(|most| totals.reserved_bytes < most));
        let cleans_up = !self.is_broken.load(Relaxed);
        let mut checks = vec![
            ("database", has_database),
            ("data volume", free.is_ok()),
            ("free disk", has_disk),
            ("storage limit", has_room),
            ("cleanup", cleans_up),
        ];
        // Everything else works without it, so it doesn't change the state.
        if self.config.apple.is_some() {
            checks.push(("Apple push key", !self.apple.has_bad_key.load(Relaxed)));
        }
        if self.config.google_key.is_some() {
            checks.push(("Google push key", !self.google.has_bad_key.load(Relaxed)));
        }
        let (state, reason) = if self.is_stopping() {
            ("draining", "shutting down")
        } else if !has_database {
            ("failed", "the database can't be used")
        } else if free.is_err() {
            ("failed", "the data volume can't be used")
        } else if !cleans_up {
            ("failed", "old transfers can't be deleted")
        } else if !has_disk {
            ("degraded", "the disk is almost full")
        } else if !has_room {
            ("degraded", "BOUND_MAX_STORAGE is reached")
        } else {
            ("ready", "working normally")
        };
        let now = match (totals, counts, free) {
            (Ok(totals), Ok((identities, drops)), Ok(free)) => Some(Now { totals, identities, drops, free }),
            _ => None,
        };
        // Each change is logged once.
        let mut last = self.last_state.lock().unwrap_or_else(PoisonError::into_inner);
        if *last != state {
            let about = json!({"from": *last, "to": state, "reason": reason});
            if state == "failed" {
                log::error("state_changed", about)
            } else {
                log::info("state_changed", about)
            }
            *last = state;
        }
        Health { state, reason, checks, now }
    }

    /// Looks at the state again, and logs it if it changed.
    pub fn refresh_state(&self) {
        self.health();
    }

    /// Ends what's out of time and deletes it. Call it every minute.
    pub fn clean_up(&self) {
        let result = self.relay(|relay| relay.clean_up(now()));
        self.is_broken.store(result.is_err(), Relaxed);
        if let Ok(expired @ 1..) = result {
            self.counters.finished("expired", expired);
            self.tell();
        }
        self.refresh_state();
    }

    fn metrics(&self) -> String {
        let mut out = String::new();
        let health = self.health();
        metric(&mut out, "bound_build_info", "gauge", &[(concat!("{version=\"", env!("CARGO_PKG_VERSION"), "\"}"), 1)]);
        let states = STATES.map(|state| (format!("{{state=\"{state}\"}}"), u64::from(state == health.state)));
        metric(&mut out, "bound_state", "gauge", &states.each_ref().map(|(labels, is)| (labels.as_str(), *is)));
        if let Some(Now { totals, identities, drops, free }) = health.now {
            let Totals { own, people, reserved_bytes, next_expiry } = totals;
            let kept: Vec<_> = [("own", own), ("person", people)]
                .into_iter()
                .flat_map(|(source, Kept { uploading, stored, claimed })| {
                    let states = [("uploading", uploading), ("stored", stored), ("claimed", claimed)];
                    states.map(|(state, kept)| (format!("{{source=\"{source}\",state=\"{state}\"}}"), kept))
                })
                .collect();
            let values = |of: fn(&(u64, u64)) -> u64| kept.iter().map(|(labels, kept)| (labels.as_str(), of(kept))).collect::<Vec<_>>();
            metric(&mut out, "bound_transfers", "gauge", &values(|kept| kept.0));
            metric(&mut out, "bound_stored_bytes", "gauge", &values(|kept| kept.1));
            metric(&mut out, "bound_reserved_bytes", "gauge", &[("", reserved_bytes)]);
            if let Some(most) = self.config.limits.total_bytes {
                metric(&mut out, "bound_storage_limit_bytes", "gauge", &[("", most)]);
            }
            metric(&mut out, "bound_disk_free_bytes", "gauge", &[("", free)]);
            if let Some(next) = next_expiry {
                metric(&mut out, "bound_next_expiry_seconds", "gauge", &[("", next.saturating_sub(now()))]);
            }
            metric(&mut out, "bound_identities", "gauge", &[("", identities.0)]);
            metric(&mut out, "bound_drops", "gauge", &[("", drops)]);
            metric(&mut out, "bound_devices", "gauge", &[("", identities.1)]);
        }
        self.counters.write(&mut out);
        out
    }
}

async fn ready(State(app): State<Arc<App>>, RawQuery(query): RawQuery) -> (StatusCode, String) {
    let Health { state, reason, checks, .. } = app.health();
    let status = if matches!(state, "ready" | "degraded") { StatusCode::OK } else { StatusCode::SERVICE_UNAVAILABLE };
    let mut text = format!("{state}: {reason}\n");
    if query.is_some_and(|query| query == "verbose") {
        text.extend(checks.into_iter().map(|(name, is_good)| format!("[{}] {name}\n", if is_good { "+" } else { "-" })));
    }
    (status, text)
}

/// What only the operator can reach.
pub fn internal(app: Arc<App>) -> Router {
    Router::new()
        .route("/livez", get(|| async { "ok" }))
        .route("/healthz", get(|| async { "ok" }))
        .route("/readyz", get(ready))
        .route("/metrics", get(async |State(app): State<Arc<App>>| ([("content-type", "text/plain; version=0.0.4")], app.metrics())))
        .with_state(app)
}

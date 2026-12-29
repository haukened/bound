//! Slows down addresses that keep getting things wrong or ask too much.
use std::{
    collections::HashMap,
    net::IpAddr,
    sync::{Mutex, PoisonError},
    time::{Duration, Instant},
};

use crate::client_ip::shorten;

const WINDOW: Duration = Duration::from_secs(60);
/// Bad requests that one address can make in that time.
const MAX_FAILURES: u32 = 20;
/// Requests that need no signature, such as looking for a log.
const MAX_OPEN_REQUESTS: u32 = 60;
/// Addresses to keep count of.
const MAX_ADDRESSES: usize = 50_000;

#[derive(Default)]
struct Counts {
    failures: u32,
    open: u32,
}

/// Counts by address, or by network for IPv6, where one person has very many addresses.
#[derive(Default)]
pub struct Gate(Mutex<(Option<Instant>, HashMap<String, Counts>)>);

impl Gate {
    /// Whether this address has to wait.
    pub fn is_closed(&self, ip: IpAddr) -> bool {
        self.with(ip, |counts| counts.failures >= MAX_FAILURES)
    }

    /// Counts a bad request.
    pub fn failed(&self, ip: IpAddr) {
        self.with(ip, |counts| counts.failures += 1);
    }

    /// Counts a request that needs no signature. Returns whether it may go on.
    pub fn may_ask(&self, ip: IpAddr) -> bool {
        self.with(ip, |counts| {
            counts.open += 1;
            counts.open <= MAX_OPEN_REQUESTS
        })
    }

    fn with<T>(&self, ip: IpAddr, act: impl FnOnce(&mut Counts) -> T) -> T {
        let mut inner = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let (since, all) = &mut *inner;
        // Everyone's count starts again at the same time, which is simple and close enough.
        if since.is_none_or(|since| since.elapsed() >= WINDOW) || all.len() >= MAX_ADDRESSES {
            *since = Some(Instant::now());
            all.clear();
        }
        let key = if ip.is_ipv4() { ip.to_string() } else { shorten(ip) };
        act(all.entry(key).or_default())
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn each_address_counts_for_itself() {
        let gate = Gate::default();
        let [a, b] = ["203.0.113.7", "203.0.113.8"].map(|ip| ip.parse().unwrap());
        (0..MAX_FAILURES).for_each(|_| gate.failed(a));
        assert!(gate.is_closed(a) && !gate.is_closed(b));
        let [a, b, c] = ["2001:db8:1::1", "2001:db8:1:9::2", "2001:db8:2::1"].map(|ip| ip.parse().unwrap());
        (0..MAX_FAILURES).for_each(|_| gate.failed(a));
        assert!(gate.is_closed(b) && !gate.is_closed(c));
        assert_eq!((0..100).filter(|_| gate.may_ask(c)).count(), MAX_OPEN_REQUESTS as usize);
    }
}

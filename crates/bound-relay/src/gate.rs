//! Slows down addresses that keep getting things wrong or ask too much.
use std::{
    collections::{BTreeMap, HashMap},
    net::IpAddr,
    sync::{Mutex, PoisonError},
    time::{Duration, Instant},
};

use bound_domain::{DeviceId, EntryHash, Signature};

use crate::client_ip::shorten;

const WINDOW: Duration = Duration::from_secs(60);
/// Bad requests that one address can make in that time.
const MAX_FAILURES: u32 = 20;
/// How many of those a body counts as that stopped coming, because it kept a place from others.
const STALLED: u32 = 3;
/// Requests that need no signature, such as looking for a log.
const MAX_OPEN_REQUESTS: u32 = 60;
/// About how many signatures in logs are checked for one payer in that time, unless they bring something new.
/// No log has more than 768. For an identity, it's how many are checked for all addresses together.
const MAX_CHECKS: usize = 1_000;
const MAX_CHECKS_OF_IDENTITY: usize = 4_000;
/// How many times faster it is to see that entries are known.
const KNOWN: usize = 8;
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

    /// Counts a request whose body stopped coming.
    pub fn stalled(&self, ip: IpAddr) {
        self.with(ip, |counts| counts.failures += STALLED);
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
        act(all.entry(client(ip)).or_default())
    }
}

/// Who answers for the time that checking a log takes.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum Payer {
    /// An address, for a request without a signature.
    Client(String),
    /// The identity whose log it is, for all requests without a signature.
    Identity(EntryHash),
    /// A device that signed the request.
    Device(EntryHash, DeviceId),
    /// Whoever has the invite with this hash.
    Invited([u8; 32]),
}

impl Payer {
    fn most(&self) -> usize {
        if matches!(self, Self::Identity(_)) { MAX_CHECKS_OF_IDENTITY } else { MAX_CHECKS }
    }
}

/// How many signatures in logs were checked for each payer lately.
#[derive(Default)]
pub struct Checks(Mutex<(Option<Instant>, BTreeMap<Payer, usize>)>);

impl Checks {
    /// At least how many signatures a log with this many bytes holds, and a bit for reading it.
    pub fn cost(bytes: usize) -> usize {
        1 + bytes / Signature::BYTES
    }

    /// What this many bytes cost of which no signature had to be checked.
    pub fn cost_of_known(bytes: usize) -> usize {
        1 + bytes / Signature::BYTES / KNOWN
    }

    /// Whether another log is checked for all these payers now.
    pub fn may_pay(&self, payers: &[Payer]) -> bool {
        self.with(|all| can_pay(all, payers))
    }

    /// Counts a log for each payer, if it may be checked. The last one can go beyond the limit, so that a
    /// long one is never refused for its length.
    pub fn pay(&self, payers: &[Payer], cost: usize) -> bool {
        self.with(|all| {
            let may = can_pay(all, payers);
            for payer in payers.iter().filter(|_| may) {
                *all.entry(payer.clone()).or_default() += cost;
            }
            may
        })
    }

    /// The log took less than it could have. One that brings something new costs nothing, as nobody will
    /// bring it again for no reason.
    pub fn give_back(&self, payers: &[Payer], cost: usize) {
        self.with(|all| {
            for payer in payers {
                if let Some(spent) = all.get_mut(payer) {
                    *spent = spent.saturating_sub(cost);
                }
            }
        });
    }

    fn with<T>(&self, act: impl FnOnce(&mut BTreeMap<Payer, usize>) -> T) -> T {
        let mut inner = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let (since, all) = &mut *inner;
        if since.is_none_or(|since| since.elapsed() >= WINDOW) || all.len() >= MAX_ADDRESSES {
            *since = Some(Instant::now());
            all.clear();
        }
        act(all)
    }
}

fn can_pay(all: &BTreeMap<Payer, usize>, payers: &[Payer]) -> bool {
    payers.iter().all(|payer| all.get(payer).is_none_or(|spent| *spent < payer.most()))
}

/// Counts what's going on for each address or identity at the same time, so that one can't take
/// every place.
pub struct Crowd<K>(Mutex<BTreeMap<K, usize>>);

impl<K> Default for Crowd<K> {
    fn default() -> Self {
        Self(Mutex::default())
    }
}

impl<K: Ord + Clone> Crowd<K> {
    /// Takes one of `most` places, for as long as the result is kept.
    pub fn enter(&self, key: K, most: usize) -> Option<Place<'_, K>> {
        let mut all = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let count = all.entry(key.clone()).or_default();
        if *count >= most {
            return None;
        }
        *count += 1;
        Some(Place { crowd: self, key })
    }
}

/// A place in a [`Crowd`].
pub struct Place<'a, K: Ord + Clone> {
    crowd: &'a Crowd<K>,
    key: K,
}

impl<K: Ord + Clone> Drop for Place<'_, K> {
    fn drop(&mut self) {
        let mut all = self.crowd.0.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(count) = all.get_mut(&self.key) {
            *count -= 1;
            if *count == 0 {
                all.remove(&self.key);
            }
        }
    }
}

/// What counts as one client: an address, or a network for IPv6.
pub fn client(ip: IpAddr) -> String {
    if ip.is_ipv4() { ip.to_string() } else { shorten(ip) }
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

    #[test]
    fn only_useless_logs_use_up_the_checks() {
        let checks = Checks::default();
        let [a, b] = [1, 2].map(|n| [Payer::Device(EntryHash([1; 32]), DeviceId([n; 32]))]);
        for _ in 0..100 {
            assert!(checks.pay(&a, 700));
            checks.give_back(&a, 700);
        }
        assert!(checks.pay(&a, 999) && checks.pay(&a, 700) && !checks.pay(&a, 1) && !checks.may_pay(&a));
        assert!(checks.may_pay(&b) && checks.pay(&b, 5000) && !checks.pay(&b, 1));
        // The minute may be over when something is given back.
        checks.give_back(&[Payer::Client("203.0.113.7".into())], 5);
        // As many signatures as there can be in as many bytes.
        assert!(Checks::cost(3 * Signature::BYTES + 100) >= 3);
    }

    #[test]
    fn addresses_share_what_an_identity_has_but_devices_dont() {
        let checks = Checks::default();
        let identity = EntryHash([1; 32]);
        let from = |n: usize| [Payer::Client(n.to_string()), Payer::Identity(identity)];
        assert!((0..4).all(|n| checks.pay(&from(n), 1000)));
        assert!(!checks.pay(&from(4), 1) && checks.may_pay(&from(4)[..1]));
        assert!(checks.may_pay(&[Payer::Identity(EntryHash([2; 32]))]));
        assert!(checks.pay(&[Payer::Device(identity, DeviceId([1; 32]))], 1));
        checks.give_back(&from(3), 1000);
        assert!(checks.pay(&from(4), 1));
    }

    #[test]
    fn places_are_free_again() {
        let crowd = Crowd::default();
        let (a, b) = (crowd.enter("a", 2), crowd.enter("a", 2));
        assert!(a.is_some() && b.is_some() && crowd.enter("a", 2).is_none() && crowd.enter("b", 2).is_some());
        drop(a);
        assert!(crowd.enter("a", 2).is_some());
        drop(b);
        assert!(crowd.0.lock().unwrap().is_empty());
    }
}

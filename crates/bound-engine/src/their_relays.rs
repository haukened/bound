//! Brings files to other people's relays, and finds out there what became of them. The core says which to ask and
//! when, so that none of them learns when Bound is in use. `PeopleRelays.swift` has the same rules.
use std::{
    collections::BTreeSet,
    time::{Duration, Instant},
};

use bound_ffi::*;

use crate::{
    carrier::Whose,
    failure::Done,
    log::Detail,
    relay::{MOMENT, pause, random_part},
    shown::Problem,
    vault::now,
    work::Work,
};

/// The core may name a relay that it didn't name before, once a day for each.
const LOOK: Duration = Duration::from_secs(3600);

#[derive(Default)]
pub struct TheirRelays {
    /// Whether any may be asked.
    is_on: bool,
    /// Those that were tried.
    all: Vec<Place>,
    /// Which identity the connections are for.
    version: Vec<u8>,
    /// Until then, people have a moment to be found nearby, as files go to them directly.
    start: Option<Instant>,
    next_look: Option<Instant>,
    /// Whom files could go to directly when the connections last heard of that.
    near: BTreeSet<Vec<u8>>,
}

struct Place {
    to: PersonRelay,
    visit: Option<Visit>,
    /// What's wrong with it, if it was tried.
    problem: Option<RelayProblem>,
    /// How often in a row it couldn't be reached.
    failures: u32,
    /// When to try it again.
    rest: Option<Instant>,
}

/// One connection. It lasts for as long as something can become of a file there.
struct Visit {
    link: u64,
    /// When files may go, and whether they may by now.
    start: Instant,
    is_ready: bool,
    was_connected: bool,
}

impl TheirRelays {
    /// What's wrong with a person's relay. `relay` says which, if it matters.
    pub fn problem(&self, person: &[u8], relay: Option<&str>) -> Option<RelayProblem> {
        let is_it = |place: &&Place| place.to.person == person && relay.is_none_or(|relay| relay == place.to.relay);
        self.all.iter().filter(is_it).find_map(|place| place.problem)
    }

    fn at(&mut self, link: u64) -> Option<&mut Place> {
        self.all.iter_mut().find(|place| place.visit.as_ref().is_some_and(|visit| visit.link == link))
    }

    fn visit(&mut self, link: u64) -> Option<&mut Visit> {
        self.at(link)?.visit.as_mut()
    }
}

/// One lost connection is normal, for example while changing networks. Just after adding each other, the other side
/// needs a moment to tell its relay.
fn is_normal(problem: RelayProblem, failures: u32, was_connected: bool) -> bool {
    failures == 1 && (problem == RelayProblem::Offline && was_connected || problem == RelayProblem::Refused)
}

/// How long to leave a relay alone after this, in seconds.
fn rest_after(problem: RelayProblem, failures: u32) -> f64 {
    match problem {
        RelayProblem::Offline => pause(failures),
        RelayProblem::WrongTime => 60.0,
        // The core leaves it alone for almost as long.
        RelayProblem::Refused => f64::from(10 * 4_u32.pow(failures.clamp(1, 5) - 1)).min(600.0) + 2.0,
        RelayProblem::CodeUsed | RelayProblem::Damaged | RelayProblem::Unknown | RelayProblem::TooOld => 600.0,
    }
}

/// Not all devices at the same moment.
fn in_about(seconds: f64) -> Instant {
    Instant::now() + Duration::from_secs_f64(seconds * (1.0 + 0.2 * random_part()))
}

impl Work {
    /// Starts, or goes on with a newer identity or list of people.
    pub fn use_their_relays(&mut self) -> Done {
        let version = self.vault.identity()?.version();
        let relays = &mut self.their_relays;
        if !relays.is_on {
            (relays.is_on, relays.start) = (true, Some(Instant::now() + MOMENT));
        }
        let is_same = relays.version == version;
        relays.version = version;
        let people: BTreeSet<_> = self.people.all().iter().map(|person| person.id.clone()).collect();
        self.end_visits(|to| !is_same || !people.contains(&to.person));
        self.their_relays.all.retain(|place| people.contains(&place.to.person));
        self.ask_their_relays(None);
        Ok(())
    }

    pub fn stop_their_relays(&mut self) {
        self.end_visits(|_| true);
        self.their_relays = TheirRelays::default();
    }

    /// The owner sent or stopped something, or a person came near or went. With `hurry`, this person's relay doesn't
    /// wait any longer.
    pub fn ask_their_relays(&mut self, hurry: Option<Vec<u8>>) {
        if !self.their_relays.is_on {
            return;
        }
        (self.their_relays.next_look, self.their_relays.near) = (Some(Instant::now() + LOOK), self.near.people());
        const NOT_LISTED: &str = "Relays not listed";
        self.try_to("people", NOT_LISTED, |work| {
            let (identity, transfers) = (work.vault.identity()?, work.vault.transfers()?);
            let version = identity.version();
            work.job(
                move || transfers.relays_to_ask(&identity, now()),
                move |work, due| {
                    let due = match due {
                        Ok(due) => due,
                        Err(error) => {
                            work.log.add("people", NOT_LISTED, &[Detail::Error(&error.into())]);
                            return Ok(());
                        }
                    };
                    // Otherwise they're listed again for the newer one.
                    if !work.their_relays.is_on || work.their_relays.version != version {
                        return Ok(());
                    }
                    work.update_visits(hurry.as_deref());
                    for to in due {
                        let is_urgent = hurry.as_ref() == Some(&to.person);
                        work.visit(to, is_urgent)?;
                    }
                    Ok(())
                },
            );
            Ok(())
        });
    }

    /// Begins again with this person's relay, which hasn't taken a file.
    pub fn retry_their_relay(&mut self, person: Vec<u8>) {
        self.end_visits(|to| to.person == person);
        self.ask_their_relays(Some(person));
    }

    pub fn tick_their_relays(&mut self) {
        let now = Instant::now();
        let mut is_due = self.their_relays.next_look.is_some_and(|time| time <= now);
        for place in &mut self.their_relays.all {
            is_due |= place.rest.take_if(|time| *time <= now).is_some();
        }
        if is_due || self.their_relays.is_on && self.their_relays.near != self.near.people() {
            self.ask_their_relays(None);
        }
    }

    fn visit(&mut self, to: PersonRelay, is_urgent: bool) -> Done {
        let known = self.their_relays.all.iter().find(|place| place.to == to);
        if known.is_some_and(|place| place.visit.is_some() || place.rest.is_some() && !is_urgent) {
            return Ok(());
        }
        let (identity, signer, transfers) = (self.vault.identity()?, self.vault.signer()?, self.vault.transfers()?);
        let opened = match RelayConnection::to_person(&identity, signer, to.clone(), transfers) {
            Ok(connection) => self.open_link(Whose::Theirs, connection),
            Err(error) => Err(error.into()),
        };
        let now = Instant::now();
        let (visit, rest) = match opened {
            Ok(link) => {
                self.log.add("people", "Connecting", &[Detail::Person(&to.person)]);
                let start = self.their_relays.start.filter(|_| !is_urgent).unwrap_or(now);
                (Some(Visit { link, start, is_ready: false, was_connected: false }), None)
            }
            Err(error) => {
                // Something changed just now, or can't be read.
                self.log.add("people", "Not asked", &[Detail::Person(&to.person), Detail::Error(&error)]);
                (None, Some(in_about(3.0)))
            }
        };
        match self.their_relays.all.iter_mut().find(|place| place.to == to) {
            Some(place) => (place.visit, place.rest) = (visit, rest),
            None => self.their_relays.all.push(Place { to, visit, problem: None, failures: 0, rest }),
        }
        Ok(())
    }

    /// Tells the connections that something changed.
    fn update_visits(&mut self, hurry: Option<&[u8]>) {
        let now = Instant::now();
        for place in &mut self.their_relays.all {
            if let Some(visit) = place.visit.as_mut().filter(|visit| !visit.is_ready && hurry == Some(&place.to.person[..])) {
                (visit.start, visit.is_ready) = (now, visit.was_connected);
            }
        }
        let ready = self.their_relays.all.iter().filter_map(|place| place.visit.as_ref()).filter(|visit| visit.is_ready);
        for link in ready.map(|visit| visit.link).collect::<Vec<_>>() {
            self.update_visit(link);
        }
    }

    fn update_visit(&mut self, link: u64) {
        let near = self.near.people().into_iter().collect();
        self.ask_link(link, move |connection| connection.update_transfers(near));
    }

    fn end_visits(&mut self, which: impl Fn(&PersonRelay) -> bool) {
        let chosen = self.their_relays.all.iter_mut().filter(|place| which(&place.to));
        for visit in chosen.filter_map(|place| place.visit.take()).collect::<Vec<_>>() {
            self.end_link(visit.link);
        }
    }

    /// What only a connection to somebody else's relay asks for.
    pub fn their_relay_step(&mut self, link: u64, step: RelayStep) -> Done {
        match step {
            RelayStep::Connected => {
                let Some(place) = self.their_relays.at(link) else { return Ok(()) };
                (place.problem, place.failures) = (None, 0);
                let Some(visit) = &mut place.visit else { return Ok(()) };
                visit.was_connected = true;
                let wait = visit.start.saturating_duration_since(Instant::now());
                self.after(wait, move |work| {
                    if let Some(visit) = work.their_relays.visit(link).filter(|visit| !visit.is_ready) {
                        visit.is_ready = true;
                        work.update_visit(link);
                    }
                    Ok(())
                });
            }
            RelayStep::PeopleChanged => self.is_outdated = true,
            RelayStep::NotTaken { transfer, refusal } => {
                self.log.add("people", "Not taken", &[Detail::File(&transfer), Detail::State(&refusal)]);
                self.refresh_files();
            }
            // Somebody had it before the owner cancelled.
            RelayStep::TooLate { transfer } => {
                self.log.add("people", "Too late to cancel", &[Detail::File(&transfer)]);
                self.problem = Some(Problem::new("Not cancelled, already received"));
            }
            RelayStep::Done => {
                if let Some(place) = self.their_relays.at(link) {
                    place.visit = None;
                }
                self.end_link(link);
            }
            RelayStep::Ended { problem } => {
                if let Some(place) = self.their_relays.at(link) {
                    let was_connected = place.visit.take().is_some_and(|visit| visit.was_connected);
                    place.failures += 1;
                    if !is_normal(problem, place.failures, was_connected) {
                        place.problem = Some(problem);
                    }
                    place.rest = Some(in_about(rest_after(problem, place.failures)));
                    self.log.add("people", "Ended", &[Detail::Person(&place.to.person), Detail::State(&problem)]);
                }
                self.end_link(link);
            }
            // The rest is for the owner's own relay, or for the system's own uploads on an iPhone.
            _ => {}
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_relay_that_refuses_rests_longer_each_time() {
        let rests = [1, 2, 3, 4, 5, 99].map(|failures| rest_after(RelayProblem::Refused, failures));
        assert_eq!(rests, [12.0, 42.0, 162.0, 602.0, 602.0, 602.0]);
        assert_eq!(rest_after(RelayProblem::Offline, 1), 5.0);
        assert_eq!(rest_after(RelayProblem::TooOld, 1), 600.0);
    }

    #[test]
    fn says_only_what_is_not_normal() {
        assert!(is_normal(RelayProblem::Offline, 1, true) && !is_normal(RelayProblem::Offline, 1, false));
        assert!(is_normal(RelayProblem::Refused, 1, false) && !is_normal(RelayProblem::Refused, 2, false));
        assert!(!is_normal(RelayProblem::TooOld, 1, true));
    }

    #[test]
    fn a_file_stays_where_some_of_it_is() {
        let place = |relay: &str, problem| {
            let to = PersonRelay { person: vec![7], relay: relay.into(), drop: vec![] };
            Place { to, visit: None, problem, failures: 0, rest: None }
        };
        let all = vec![place("old.example", Some(RelayProblem::Offline)), place("new.example", None)];
        let relays = TheirRelays { all, ..TheirRelays::default() };
        assert_eq!(relays.problem(&[7], Some("new.example")), None);
        assert_eq!(relays.problem(&[7], None), Some(RelayProblem::Offline));
        assert_eq!(relays.problem(&[8], None), None);
    }
}

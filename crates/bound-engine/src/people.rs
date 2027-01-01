//! The people that the owner added. `AppModel.swift` and `PeopleView.swift` have the same rules and words.
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

use bound_ffi::*;

use crate::{
    failure::{Done, Failure},
    near::OtherSide,
    settings::Settings,
    shown::*,
    vault::{hex, unhex},
    work::Work,
};

/// Set if the owner doesn't want people nearby to see this device.
const HIDDEN: &str = "hidden-from-people";
/// Which changes to each person's devices the owner has seen.
const SEEN: &str = "seen-devices";

/// Marks of changes to a person's devices, by the person's ID.
type Seen = BTreeMap<Vec<u8>, BTreeSet<String>>;

pub struct OwnersPeople {
    /// As they were last read.
    list: Option<People>,
    /// How often they were read. Something about them may have changed that isn't shown, such as their keys.
    pub reads: u32,
    /// Whether to ask what people should call the owner, before the first one is added.
    pub asks_own_name: bool,
    /// Somebody who was just added.
    pub just_added: Option<AddedPerson>,
    seen: Seen,
}

impl OwnersPeople {
    pub fn new(settings: &Settings) -> Self {
        Self { list: None, reads: 0, asks_own_name: false, just_added: None, seen: read_seen(settings.get(SEEN).unwrap_or_default()) }
    }

    pub fn all(&self) -> &[PersonInfo] {
        self.list.as_ref().map_or(&[], |list| &list.people)
    }
    pub fn find(&self, id: &[u8]) -> Option<&PersonInfo> {
        self.all().iter().find(|person| person.id == id)
    }
    pub fn is_empty(&self) -> bool {
        self.all().is_empty()
    }
    /// Whether one of the owner's devices may still show somebody who was removed.
    pub fn is_outdated_on(&self, device: &[u8]) -> bool {
        self.list.as_ref().is_some_and(|list| list.devices_not_updated.iter().any(|one| one == device))
    }

    /// The newest of a person's devices that the owner hasn't seen yet, but first one that came with the recovery
    /// key.
    fn new_device(&self, person: &PersonInfo) -> Option<PersonDeviceChange> {
        let seen = self.seen.get(&person.id)?;
        let newest = |kind| person.changes.iter().rev().find(|change| change.kind == kind && !seen.contains(&mark(change))).copied();
        newest(PersonDeviceChangeKind::AddedWithRecoveryKey).or_else(|| newest(PersonDeviceChangeKind::Added))
    }

    /// Two can have the same name. Then their rows say when each was added.
    pub fn has_namesake(&self, person: &PersonInfo) -> bool {
        self.all().iter().any(|other| other.id != person.id && other.name.to_lowercase() == person.name.to_lowercase())
    }
}

/// Tells a change apart from the others. Settling two histories can replace some of them, so their number says too
/// little.
fn mark(change: &PersonDeviceChange) -> String {
    format!("{:?}-{}", change.kind, change.time)
}

fn marks(person: &PersonInfo) -> BTreeSet<String> {
    person.changes.iter().map(mark).collect()
}

fn read_seen(text: &str) -> Seen {
    let one = |person: &str| {
        let mut parts = person.split(',');
        Some((unhex(parts.next()?)?, parts.map(Into::into).collect()))
    };
    text.split_whitespace().filter_map(one).collect()
}

fn write_seen(seen: &Seen) -> String {
    let one = |(id, marks): (&Vec<u8>, &BTreeSet<String>)| [hex(id)].into_iter().chain(marks.iter().cloned()).collect::<Vec<_>>().join(",");
    seen.iter().map(one).collect::<Vec<_>>().join(" ")
}

impl Work {
    /// Also makes new keys for people if a device was removed, so it comes before the other devices hear about that.
    pub fn load_people(&mut self) {
        self.try_to("app", "People not listed", |work| {
            let list = work.vault.with_people(|identity, store, signer| identity.people(store, signer))?;
            // What was there from the start isn't news.
            let seen = |person: &PersonInfo| (person.id.clone(), work.people.seen.get(&person.id).cloned().unwrap_or_else(|| marks(person)));
            let seen = list.people.iter().map(seen).collect();
            (work.people.list, work.people.reads) = (Some(list), work.people.reads.wrapping_add(1));
            work.keep_seen(seen)
        });
        self.send_awaited();
    }

    /// There's no owner here any more.
    pub fn forget_people(&mut self) -> Done {
        (self.people.list, self.people.asks_own_name, self.people.just_added) = (None, false, None);
        self.keep_seen(Seen::new())
    }

    fn keep_seen(&mut self, seen: Seen) -> Done {
        if seen != self.people.seen {
            self.people.seen = seen;
            let text = write_seen(&self.people.seen);
            self.vault.settings.set(SEEN, Some(text.as_str()).filter(|text| !text.is_empty()))?;
        }
        Ok(())
    }

    /// The owner left a person's screen, which says what's new.
    pub fn saw_person(&mut self, person: &[u8]) -> Done {
        let Some(marks) = self.people.find(person).map(marks) else { return Ok(()) };
        let mut seen = self.people.seen.clone();
        seen.insert(person.into(), marks);
        self.keep_seen(seen)
    }

    // MARK: Being seen

    pub fn is_shown_to_people(&self) -> bool {
        !self.vault.settings.is_on(HIDDEN)
    }

    pub fn show_to_people(&mut self, on: bool) -> Done {
        self.vault.settings.turn(HIDDEN, !on)?;
        self.is_outdated = true;
        Ok(())
    }

    /// How two people get near each other. `reason` says why they have to, if that's known.
    pub fn near_advice(&self, reason: &str) -> String {
        let advice = if self.is_shown_to_people() {
            "Open Bound near each other."
        } else {
            "Turn on \"Show me to people nearby\" in Settings, then open Bound near each other."
        };
        // Turning it on comes first.
        if reason.is_empty() || !self.is_shown_to_people() { advice.into() } else { format!("{reason} {advice}") }
    }

    // MARK: Changing who's there

    /// Starts adding a person. The first time, it asks what to call the owner.
    pub fn add_person(&mut self) {
        let Some(identity) = self.identity.clone().filter(|identity| identity.can_change_devices()) else { return };
        if !self.can_confirm() {
            return;
        }
        if identity.conflict().is_some() {
            self.problem = Some(Problem::new("Sending paused, devices changed twice"));
            return;
        }
        if self.people.list.as_ref().is_none_or(|list| list.own_name.is_none()) {
            self.people.asks_own_name = true;
            return;
        }
        self.attempt("Not added", |work| {
            let party = work.vault.person_party()?;
            work.begin_adding(Purpose::Person, party);
            Ok(())
        });
    }

    /// Changes what other people call the owner. Goes on with adding somebody, if that asked for it.
    pub fn set_own_name(&mut self, name: String) {
        if self.change_people("Not saved", |identity, store, signer| identity.set_own_name(store, signer, name))
            && std::mem::take(&mut self.people.asks_own_name)
        {
            self.add_person();
        }
    }

    /// Calls a person something else on the owner's devices, or by their own name again.
    pub fn rename_person(&mut self, person: Vec<u8>, name: Option<String>) {
        let name = name.filter(|name| self.people.find(&person).is_none_or(|person| person.their_name != *name));
        self.change_people("Not saved", |identity, store, signer| identity.rename_person(store, signer, person, name));
    }

    pub fn use_new_name(&mut self, person: Vec<u8>) {
        self.change_people("Not saved", |identity, store, signer| identity.use_new_name(store, signer, person));
    }

    /// Needs no confirmation, so that it's quick. Nobody tells the person.
    pub fn remove_person(&mut self, person: Vec<u8>) {
        let is_gone = self.change_people("Not removed", |identity, store, signer| identity.remove_person(store, signer, person.clone()));
        // Whoever was just added took their place.
        if is_gone && self.people.just_added.as_ref().is_some_and(|added| added.id == person || added.same_name.contains(&person)) {
            self.people.just_added = None;
        }
    }

    /// Keeps everybody who was added by a device that's gone or limited now.
    pub fn approve_people(&mut self) {
        self.confirm("keep these people", "Not kept", |work, asking| {
            work.vault.approve_people(asking)?;
            work.load();
            Ok(())
        });
    }

    /// After a recovery, keeps everybody who's shown. Files can go to them and come from them again.
    pub fn keep_people(&mut self) {
        let shown: Vec<_> = self.people.all().iter().map(|person| person.id.clone()).collect();
        let keep = |work: &mut Self| {
            match work.vault.with_people(|identity, store, signer| identity.people_checked(store, signer, shown)) {
                // There's somebody whom the owner hasn't seen yet. They're shown now.
                Ok(()) | Err(Failure::Bound(BoundError::Changed)) => {}
                Err(error) => return Err(error),
            }
            work.load();
            Ok(())
        };
        match self.vault.needs_approval() {
            Ok(true) => self.confirm("keep these people", "Not kept", |work, asking| {
                work.vault.approve_people(asking)?;
                keep(work)
            }),
            Ok(false) => self.attempt("Not kept", keep),
            Err(error) => self.fail("Not kept", &error),
        }
    }

    /// Returns whether it worked.
    fn change_people(
        &mut self,
        failure: &'static str,
        act: impl FnOnce(&Identity, &BoundStore, Arc<dyn DeviceSigner>) -> Result<(), BoundError>,
    ) -> bool {
        match self.vault.with_people(act) {
            Ok(()) => self.load(),
            Err(error) => {
                self.is_outdated = true;
                self.fail(failure, &error);
                return false;
            }
        }
        true
    }

    // MARK: Sending to them

    /// Everybody that this device could send to: those nearby first, then by when something last went to them.
    /// Sending to some can be paused.
    pub fn receiving_people(&self) -> Vec<&PersonInfo> {
        let may_send = self.own_rules().is_some_and(|rules| rules.sends);
        let (near, mut people) = (self.near.people(), if may_send { self.people.all().iter().collect() } else { vec![] });
        people.sort_by_cached_key(|person| (!near.contains(&person.id), std::cmp::Reverse(self.files.last_sent(&person.id))));
        people
    }

    /// What the owner lets this device do.
    pub fn own_rules(&self) -> Option<DeviceRules> {
        self.identity.as_ref()?.devices().into_iter().find(|device| device.is_this_device).map(|device| device.rules)
    }

    pub fn can_send_to(&self, person: &[u8]) -> bool {
        self.receiving_people().iter().any(|one| one.id == person && one.status == PersonStatus::Ready)
    }

    // MARK: What's shown

    pub fn shown_people(&self, identity: &Identity) -> ShownPeople {
        let (people, near) = (&self.people, self.near.people());
        let (can_change, ready): (_, BTreeSet<_>) = (identity.can_change_devices(), {
            self.receiving_people().into_iter().filter(|person| person.status == PersonStatus::Ready).map(|person| &person.id).collect()
        });
        let waiting: Vec<_> = people.all().iter().filter(|person| person.status == PersonStatus::NeedsApproval).collect();
        let to_approve = match &waiting[..] {
            _ if !can_change => None,
            [] => None,
            [only] => Some(format!("Keep {}?", only.name)),
            _ => Some("Keep these people?".into()),
        };
        ShownPeople {
            own_name: people.list.as_ref().and_then(|list| list.own_name.clone()),
            asks_own_name: people.asks_own_name,
            can_change,
            to_approve,
            needs_check: people.list.as_ref().is_some_and(|list| list.needs_check),
            just_added: people.just_added.as_ref().map(|added| JustAdded {
                id: added.id.clone(),
                name: added.name.clone(),
                same_name: added.same_name.iter().filter(|id| people.find(id).is_some()).cloned().collect(),
            }),
            all: people.all().iter().map(|person| self.shown_person(person, near.contains(&person.id), ready.contains(&person.id))).collect(),
        }
    }

    fn shown_person(&self, person: &PersonInfo, is_nearby: bool, can_send: bool) -> ShownPerson {
        let (name, new) = (&person.name, self.people.new_device(person));
        let status = if person.status != PersonStatus::Ready {
            Some("Sending paused")
        } else if new.is_some() {
            Some("Added a device")
        } else if person.new_name.is_some() {
            Some("New name")
        } else {
            is_nearby.then_some("Nearby")
        };
        let why_paused = match person.status {
            PersonStatus::Ready => None,
            PersonStatus::NeedsApproval => Some(format!("The device that added {name} was removed or limited.")),
            PersonStatus::ChangedTwice => Some(format!("{name}'s devices changed twice. {name} has to settle it in Bound.")),
            PersonStatus::ChangedForGood => Some(format!("Remove {name}, then add each other again.")),
        };
        let news = |change: PersonDeviceChange| {
            let how = if change.kind == PersonDeviceChangeKind::AddedWithRecoveryKey { " with the recovery key" } else { "" };
            Dated { text: format!("Added a device{how}"), time: change.time }
        };
        ShownPerson {
            id: person.id.clone(),
            name: name.clone(),
            their_name: person.their_name.clone(),
            new_name: person.new_name.clone(),
            status: status.map(Into::into),
            paused: why_paused.map(|why| Problem::with(format!("Sending to {name} paused"), why)),
            needs_approval: person.status == PersonStatus::NeedsApproval,
            is_nearby,
            can_send,
            added: person.added,
            has_namesake: self.people.has_namesake(person),
            last_contact: person.last_contact,
            sends_through: person.relay.clone().unwrap_or_else(|| "Only nearby".into()),
            devices: if person.devices == 1 { "1 device".into() } else { format!("{} devices", person.devices) },
            news: new.map(news),
            changes: person.changes.iter().rev().map(shown_change).collect(),
            if_removed: if_removed(name, self.files.waiting_from(&person.id)),
        }
    }
}

fn shown_change(change: &PersonDeviceChange) -> Dated {
    let text = match change.kind {
        PersonDeviceChangeKind::Added => "Device added",
        PersonDeviceChangeKind::AddedWithRecoveryKey => "Device added with the recovery key",
        PersonDeviceChangeKind::Removed => "Device removed",
        PersonDeviceChangeKind::RecoveryKeyReplaced => "Recovery key replaced",
    };
    Dated { text: text.into(), time: change.time }
}

/// What the owner reads before they remove somebody.
fn if_removed(name: &str, waiting: usize) -> String {
    let files = match waiting {
        0 => String::new(),
        1 => format!(" 1 file from {name} is waiting and will be gone."),
        more => format!(" {more} files from {name} are waiting and will be gone."),
    };
    format!("You can't send each other files any more. Files already saved stay.{files}")
}

/// Why nothing can be sent to somebody, in a few words.
pub fn why_paused(status: PersonStatus) -> Option<&'static str> {
    match status {
        PersonStatus::Ready => None,
        PersonStatus::NeedsApproval => Some("Sending paused, needs your approval"),
        PersonStatus::ChangedTwice => Some("Sending paused, their devices changed twice"),
        PersonStatus::ChangedForGood => Some("Sending paused, add each other again"),
    }
}

/// Whoever is on the other side of a file.
pub fn other_side(file: &TransferInfo) -> OtherSide {
    file.person.clone().map_or_else(|| OtherSide::Device(file.device.clone()), OtherSide::Person)
}

#[cfg(test)]
pub mod tests {
    use super::*;

    pub fn person(id: u8, name: &str) -> PersonInfo {
        PersonInfo {
            id: vec![id; 32],
            name: name.into(),
            their_name: name.into(),
            new_name: None,
            status: PersonStatus::Ready,
            added: 1,
            last_contact: None,
            relay: None,
            devices: 1,
            changes: vec![],
        }
    }

    fn people(people: Vec<PersonInfo>, seen: Seen) -> OwnersPeople {
        let list = People { own_name: None, people, devices_not_updated: vec![], needs_check: false };
        OwnersPeople { list: Some(list), reads: 0, asks_own_name: false, just_added: None, seen }
    }

    #[test]
    fn says_what_is_new_about_devices() {
        use PersonDeviceChangeKind::*;
        let change = |kind, time| PersonDeviceChange { kind, time };
        let sam =
            PersonInfo { changes: vec![change(Added, 1), change(AddedWithRecoveryKey, 2), change(Added, 3), change(Removed, 4)], ..person(1, "Sam") };
        let seen = |marks: &[&PersonDeviceChange]| Seen::from([(sam.id.clone(), marks.iter().map(|change| mark(change)).collect())]);
        let new = |seen| people(vec![], seen).new_device(&sam).map(|change| change.time);
        assert_eq!(new(Seen::new()), None, "What was there from the start isn't news");
        assert_eq!(new(seen(&[])), Some(2), "The recovery key comes first");
        assert_eq!(new(seen(&[&change(AddedWithRecoveryKey, 2)])), Some(3), "Then the newest");
        assert_eq!(new(Seen::from([(sam.id.clone(), marks(&sam))])), None);
    }

    #[test]
    fn seen_changes_are_kept() {
        let seen = Seen::from([(vec![1, 255], BTreeSet::from(["Added-5".into(), "Removed-7".into()])), (vec![2], BTreeSet::new())]);
        assert_eq!(read_seen(&write_seen(&seen)), seen);
        assert!(read_seen("").is_empty());
    }

    #[test]
    fn two_with_the_same_name_are_told_apart() {
        let all = people(vec![person(1, "Sam"), person(2, "sam"), person(3, "Kim")], Seen::new());
        assert_eq!(all.all().iter().map(|person| all.has_namesake(person)).collect::<Vec<_>>(), [true, true, false]);
    }

    #[test]
    fn says_what_is_lost_with_a_person() {
        assert_eq!(if_removed("Sam", 0), "You can't send each other files any more. Files already saved stay.");
        assert!(if_removed("Sam", 1).ends_with("stay. 1 file from Sam is waiting and will be gone."));
        assert!(if_removed("Sam", 2).ends_with("stay. 2 files from Sam are waiting and will be gone."));
    }
}

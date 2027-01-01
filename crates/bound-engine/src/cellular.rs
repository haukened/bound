//! What may go over a network that costs something, which only phones have. `CellularRule.swift` has the same rules.
//! It's only about relays: what goes directly to a device nearby costs nothing.
use bound_ffi::{RelayLimit, TransferInfo, TransferStatus};

use crate::{
    failure::Done,
    files::is_sent,
    shown::Cellular,
    vault::{hex, unhex},
    work::Work,
};

const CELLULAR: &str = "cellular";
/// The files that went all the same.
const EXCEPTIONS: &str = "cellular-exceptions";
/// Older ones are of no use, as those files are long over.
const MOST_EXCEPTIONS: usize = 100;
const MB: u64 = 1_000_000;
const ALL: [Cellular; 5] = [Cellular::Off, Cellular::UpTo50MB, Cellular::UpTo200MB, Cellular::UpTo1GB, Cellular::AnySize];

/// What it's called in the settings.
fn name(most: Cellular) -> &'static str {
    match most {
        Cellular::Off => "off",
        Cellular::UpTo50MB => "50",
        Cellular::UpTo200MB => "200",
        Cellular::UpTo1GB => "1000",
        Cellular::AnySize => "any",
    }
}

impl Work {
    /// What the owner chose. `None` on a PC.
    pub fn cellular(&self) -> Option<Cellular> {
        self.platform.phone.as_ref()?;
        let chosen = self.vault.settings.get(CELLULAR);
        Some(ALL.into_iter().find(|most| Some(name(*most)) == chosen).unwrap_or(Cellular::UpTo200MB))
    }

    /// What may go through relays now. `None` if everything may.
    pub fn relay_limit(&self) -> Option<RelayLimit> {
        let chosen = self.cellular().filter(|_| self.is_metered)?;
        let most = match chosen {
            Cellular::Off => None,
            Cellular::UpTo50MB => Some(50 * MB),
            Cellular::UpTo200MB => Some(200 * MB),
            Cellular::UpTo1GB => Some(1000 * MB),
            Cellular::AnySize => return None,
        };
        Some(RelayLimit { most, except: self.exceptions().filter_map(unhex).collect() })
    }

    fn exceptions(&self) -> impl Iterator<Item = &str> {
        self.vault.settings.get(EXCEPTIONS).unwrap_or_default().split(' ').filter(|file| !file.is_empty())
    }

    /// Hands the limit to the core. No connection may begin before that.
    pub fn limit_relays(&mut self) -> Done {
        let limit = self.relay_limit();
        self.vault.transfers()?.limit_relays(limit);
        Ok(())
    }

    /// Stops what may no longer go, and goes on with what may again.
    fn limit_changed(&mut self) {
        if self.identity.is_some() {
            self.note(Self::limit_relays);
            self.update_transfers();
        }
    }

    /// The device went to or left a network that costs something.
    pub fn note_metered(&mut self, on: bool) {
        if self.platform.phone.is_some() && self.is_metered != on {
            self.is_metered = on;
            self.log.add("app", if on { "On cellular" } else { "Not on cellular" }, &[]);
            self.limit_changed();
        }
    }

    pub fn use_cellular(&mut self, most: Cellular) -> Done {
        if self.platform.phone.is_some() {
            self.vault.settings.set(CELLULAR, Some(name(most)))?;
            self.limit_changed();
        }
        Ok(())
    }

    /// Whether the owner can have this file go or come all the same. Not if they turned cellular use off.
    pub fn can_go_now(&self, file: &TransferInfo) -> bool {
        let is_on_its_way =
            if file.is_sending { file.status == TransferStatus::Waiting && !is_sent(file) } else { file.status == TransferStatus::Accepted };
        is_on_its_way && self.cellular().is_some_and(|most| most != Cellular::Off)
    }

    /// Sends or gets a file that waited for Wi-Fi.
    pub fn go_now(&mut self, file: &[u8]) -> Done {
        let Some(known) = self.files.all.iter().find(|known| known.id == file && self.can_go_now(known)) else { return Ok(()) };
        let person = known.person.clone().filter(|_| known.is_sending);
        let id = hex(file);
        let mut all: Vec<_> = self.exceptions().filter(|one| *one != id).map(str::to_owned).collect();
        all.push(id);
        let old = all.len().saturating_sub(MOST_EXCEPTIONS);
        self.vault.settings.set(EXCEPTIONS, Some(&all.split_off(old).join(" ")))?;
        self.limit_changed();
        if person.is_some() {
            self.ask_their_relays(person);
        }
        Ok(())
    }

    pub fn forget_exceptions(&mut self) -> Done {
        self.vault.settings.set(EXCEPTIONS, None)
    }
}

//! What a device brings when it joins, and what it's given.
use alloc::{string::String, vec::Vec};
use core::fmt;

use crate::{Device, KeyProtection, SealingKey, VerifyingKey, without_invisible};

/// A device name that's safe to show in a question such as "Add My Mac?".
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeviceName(String);

impl DeviceName {
    /// The longest name, in characters.
    pub const MAX_CHARACTERS: usize = 64;

    /// Accepts a name from another device only if it's already clean. What this refuses can't change, as names
    /// that were saved or signed must stay readable. [`DeviceName::shown`] is stricter.
    pub fn new(name: &str) -> Option<Self> {
        Self::trimmed(name.chars().filter(|c| !misleads(*c)).collect()).filter(|clean| clean.0 == name)
    }

    /// Makes a usable name from what the system calls this device. `None` if nothing is left.
    pub fn cleaned(name: &str) -> Option<Self> {
        Self::trimmed(visible(name).chars().filter(|c| !misleads(*c)).collect())
    }

    fn trimmed(name: String) -> Option<Self> {
        let name: String = name.trim().chars().take(Self::MAX_CHARACTERS).collect();
        let name = name.trim_end();
        (!name.is_empty()).then(|| Self(name.into()))
    }

    /// The name, as it was saved or signed.
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// The name for people to read, without anything that draws as nothing.
    pub fn shown(&self) -> String {
        let shown = String::from(visible(&self.0).trim());
        if shown.is_empty() { "?".into() } else { shown }
    }
}

/// The blank of Braille looks like a space, so it becomes one.
fn visible(name: &str) -> String {
    without_invisible(&name.replace('\u{2800}', " "))
}

/// Characters that are invisible, break lines or reverse the text around them, and so could change
/// what a question seems to ask. Joiners stay, because names and emoji need them.
fn misleads(c: char) -> bool {
    c.is_control()
        || matches!(c, '\u{ad}' | '\u{61c}' | '\u{115f}' | '\u{1160}' | '\u{3164}' | '\u{ffa0}' | '\u{200b}' | '\u{200e}' | '\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}' | '\u{fff9}'..='\u{fffb}')
}

/// A device that asks to join an identity.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewDevice {
    /// Signs transfers, receipts and requests.
    pub signing_key: VerifyingKey,
    /// Opens file keys.
    pub agreement_key: SealingKey,
    /// Signs log entries, with the user present.
    pub admin_key: VerifyingKey,
    /// Where the device says its keys are.
    pub protection: KeyProtection,
}

impl NewDevice {
    /// The device as the log will list it.
    pub fn with_sealed_name(&self, sealed_name: Vec<u8>) -> Device {
        Device {
            signing_key: self.signing_key.clone(),
            agreement_key: self.agreement_key.clone(),
            admin_key: self.admin_key.clone(),
            protection: self.protection,
            sealed_name,
        }
    }

    /// Whether a log entry describes this device.
    pub fn is(&self, device: &Device) -> bool {
        *device == self.with_sealed_name(device.sealed_name.clone())
    }
}

/// A random value that all of an owner's devices share. It's replaced when a device is removed.
/// The discovery key and the key for names and relay details in the log come from it.
#[derive(Clone, PartialEq, Eq)]
pub struct OwnerSecret(pub [u8; 32]);

impl fmt::Debug for OwnerSecret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("OwnerSecret(hidden)")
    }
}

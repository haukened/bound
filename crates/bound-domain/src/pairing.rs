//! What a pairing code says, and how long it can be used.
use alloc::vec::Vec;
use core::{fmt, net::IpAddr, time::Duration};

use crate::PublicKey;

/// The code one of the owner's devices shows to add a device to their identity.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeviceCode {
    /// Which side the showing device is on.
    pub role: Role,
    /// How to reach it.
    pub invitation: Invitation,
}

/// The code someone shows so another person can add them.
///
/// It's a separate type so it can never be used where a [`DeviceCode`] is expected.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PersonCode {
    /// How to reach the showing device.
    pub invitation: Invitation,
}

/// A device's side when adding a device.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    /// Already in the identity.
    Existing,
    /// Asking to join it.
    New,
}

/// How to reach the showing device, and how to prove its screen was seen.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Invitation {
    /// Made for this session only.
    pub key: PublicKey,
    /// The secret on the screen now.
    pub secret: Secret,
    /// Also finds the device over Bluetooth.
    pub session: SessionId,
    addresses: Vec<Address>,
}

/// More addresses than a code has room for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TooManyAddresses;

impl Invitation {
    /// The most addresses a code can carry.
    pub const MAX_ADDRESSES: usize = 2;

    /// With no addresses, the device can only be reached over Bluetooth.
    pub fn new(key: PublicKey, secret: Secret, session: SessionId, addresses: Vec<Address>) -> Result<Self, TooManyAddresses> {
        if addresses.len() > Self::MAX_ADDRESSES {
            return Err(TooManyAddresses);
        }
        Ok(Self { key, secret, session, addresses })
    }

    /// Every address in the code. To connect, use [`Self::nearby`].
    pub fn addresses(&self) -> &[Address] {
        &self.addresses
    }

    /// The addresses this device may connect to: those on a network it's directly attached to.
    pub fn nearby(&self, attached: &[Network]) -> impl Iterator<Item = Address> {
        self.addresses.iter().copied().filter(|address| attached.iter().any(|network| network.contains(address.ip)))
    }
}

/// The random secret in a code. Its value is never printed.
#[derive(Clone, PartialEq, Eq)]
pub struct Secret(pub [u8; 32]);

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Secret(hidden)")
    }
}

/// Names one pairing session. Random, and used once.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SessionId(pub [u8; 16]);

/// Where one device can be reached on a local network.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Address {
    ip: IpAddr,
    port: u16,
}

/// Not the address of a single other device.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NotAnAddress;

impl Address {
    /// Refuses addresses that name this device, a group of devices or nothing, and IPv4 addresses written as IPv6.
    pub fn new(ip: IpAddr, port: u16) -> Result<Self, NotAnAddress> {
        let unusable = match ip {
            IpAddr::V4(ip) => ip.is_broadcast(),
            IpAddr::V6(ip) => ip.to_ipv4_mapped().is_some(),
        };
        if unusable || port == 0 || ip.is_loopback() || ip.is_multicast() || ip.is_unspecified() {
            return Err(NotAnAddress);
        }
        Ok(Self { ip, port })
    }

    /// The IP address.
    pub fn ip(&self) -> IpAddr {
        self.ip
    }

    /// The port, never 0.
    pub fn port(&self) -> u16 {
        self.port
    }
}

/// A Wi-Fi or wired network this device is directly attached to. Never a VPN or cellular one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Network {
    ip: IpAddr,
    prefix: u8,
}

/// The prefix length is 0 or too long.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NotANetwork;

impl Network {
    /// Takes this device's address on the network and the prefix length.
    pub fn new(ip: IpAddr, prefix: u8) -> Result<Self, NotANetwork> {
        let longest = if ip.is_ipv4() { 32 } else { 128 };
        // A prefix of 0 would make the whole internet nearby.
        if prefix == 0 || prefix > longest {
            return Err(NotANetwork);
        }
        Ok(Self { ip, prefix })
    }

    fn contains(&self, ip: IpAddr) -> bool {
        let same_bits = match (self.ip, ip) {
            (IpAddr::V4(a), IpAddr::V4(b)) => (a.to_bits() ^ b.to_bits()).leading_zeros(),
            (IpAddr::V6(a), IpAddr::V6(b)) => (a.to_bits() ^ b.to_bits()).leading_zeros(),
            _ => return false,
        };
        same_bits >= u32::from(self.prefix)
    }
}

/// The secrets that still work: the one on the screen and the one before it.
///
/// Times are measured from any fixed moment, on a clock that never goes back.
#[derive(Clone, Debug)]
pub struct ShownSecrets {
    current: (Secret, Duration),
    previous: Option<(Secret, Duration)>,
}

impl ShownSecrets {
    /// How often the screen gets a new secret.
    pub const CHANGE_EVERY: Duration = Duration::from_secs(5);
    /// How long each one works after it first appears.
    pub const VALID_FOR: Duration = Duration::from_secs(10);

    /// Starts with the first secret shown.
    pub fn start(secret: Secret, now: Duration) -> Self {
        Self { current: (secret, now), previous: None }
    }

    /// Replaces the secret on the screen. The one before the last stops working at once.
    pub fn change(&mut self, secret: Secret, now: Duration) {
        self.previous = Some(core::mem::replace(&mut self.current, (secret, now)));
    }

    /// When to show the next one.
    pub fn next_change(&self) -> Duration {
        self.current.1.saturating_add(Self::CHANGE_EVERY)
    }

    /// Those that work now, newest first. A secret expires even if no new one replaced it.
    pub fn accepted(&self, now: Duration) -> impl Iterator<Item = &Secret> {
        core::iter::once(&self.current)
            .chain(&self.previous)
            .filter(move |(_, shown)| now.checked_sub(*shown).is_some_and(|age| age < Self::VALID_FOR))
            .map(|(secret, _)| secret)
    }

    /// The last two, whether they still work or not. Only for noticing that someone else saw the code.
    pub fn last_two(&self) -> impl Iterator<Item = &Secret> {
        core::iter::once(&self.current).chain(&self.previous).map(|(secret, _)| secret)
    }

    /// The one on the screen.
    pub fn current(&self) -> &Secret {
        &self.current.0
    }
}

/// Eight digits to type when nothing can scan. Never printed, because six of them are secret.
#[derive(Clone, PartialEq, Eq)]
pub struct TypedCode([u8; 8]);

impl TypedCode {
    /// Turns any number below 100,000,000 into a code.
    pub fn from_number(number: u32) -> Option<Self> {
        if number >= 100_000_000 {
            return None;
        }
        let mut left = number;
        let mut digits = [b'0'; 8];
        for digit in digits.iter_mut().rev() {
            // A remainder below 10 always fits.
            *digit += (left % 10) as u8;
            left /= 10;
        }
        Some(Self(digits))
    }

    /// Reads what someone typed: eight digits, with spaces anywhere.
    pub fn parse(text: &str) -> Option<Self> {
        let mut digits = text.bytes().filter(|c| *c != b' ');
        let mut code = [0; 8];
        for digit in &mut code {
            *digit = digits.next().filter(u8::is_ascii_digit)?;
        }
        digits.next().is_none().then_some(Self(code))
    }

    /// The first two digits, which find the other device. Anyone nearby can see them.
    pub fn public(&self) -> &[u8] {
        self.0.split_at(2).0
    }

    /// The other six.
    pub fn secret(&self) -> &[u8] {
        self.0.split_at(2).1
    }

    /// All eight, for the screen.
    pub fn digits(&self) -> &[u8; 8] {
        &self.0
    }
}

impl fmt::Debug for TypedCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("TypedCode(hidden)")
    }
}

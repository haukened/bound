//! Where a pairing code may lead, and how long it works.
#![allow(clippy::unwrap_used)]

use core::time::Duration;

use bound_domain::*;

fn address(ip: &str) -> Result<Address, NotAnAddress> {
    Address::new(ip.parse().unwrap(), 4000)
}
fn network(ip: &str, prefix: u8) -> Network {
    Network::new(ip.parse().unwrap(), prefix).unwrap()
}
/// The P-256 generator, a key that's certainly valid.
const KEY: [u8; 33] =
    *b"\x03\x6b\x17\xd1\xf2\xe1\x2c\x42\x47\xf8\xbc\xe6\xe5\x63\xa4\x40\xf2\x77\x03\x7d\x81\x2d\xeb\x33\xa0\xf4\xa1\x39\x45\xd8\x98\xc2\x96";
/// Whether a code with this address leads anywhere from these networks.
fn reachable(ip: &str, attached: &[Network]) -> bool {
    let key = PublicKey::from_compressed(KEY).unwrap();
    let invitation = Invitation::new(key, Secret([1; 32]), SessionId([2; 16]), vec![address(ip).unwrap()]).unwrap();
    invitation.nearby(attached).count() == 1
}

#[test]
fn only_addresses_on_an_attached_network_are_nearby() {
    let home = [network("192.168.1.20", 24), network("fe80::1", 64), network("10.0.0.5", 23)];
    for ip in ["192.168.1.1", "192.168.1.254", "fe80::abcd", "10.0.1.9"] {
        assert!(reachable(ip, &home), "{ip}");
    }
    for ip in ["192.168.2.1", "10.0.2.1", "8.8.8.8", "fe80:0:0:1::1", "2606:4700::1111"] {
        assert!(!reachable(ip, &home), "{ip}");
    }
    assert!(!reachable("192.168.1.1", &[]));
}

#[test]
fn a_network_never_covers_the_whole_internet() {
    for (ip, prefix) in [("192.168.1.1", 0), ("fe80::1", 0), ("192.168.1.1", 33), ("fe80::1", 129)] {
        assert_eq!(Network::new(ip.parse().unwrap(), prefix), Err(NotANetwork));
    }
}

#[test]
fn addresses_name_one_other_device() {
    for ip in ["127.0.0.1", "::1", "0.0.0.0", "::", "224.0.0.251", "ff02::fb", "255.255.255.255", "::ffff:192.168.1.1"] {
        assert_eq!(address(ip), Err(NotAnAddress), "{ip}");
    }
    assert_eq!(Address::new("192.168.1.1".parse().unwrap(), 0), Err(NotAnAddress));
}

#[test]
fn a_secret_works_for_ten_seconds() {
    let at = Duration::from_millis;
    let secret = |n| Secret([n; 32]);
    let accepted = |s: &ShownSecrets, ms| s.accepted(at(ms)).map(|s| s.0[0]).collect::<Vec<_>>();

    let mut shown = ShownSecrets::start(secret(1), at(1_000));
    assert_eq!(shown.next_change(), at(6_000));
    assert_eq!(accepted(&shown, 6_000), [1]);
    shown.change(secret(2), at(6_000));
    assert_eq!(accepted(&shown, 10_999), [2, 1]);
    assert_eq!(accepted(&shown, 11_000), [2]);

    // Changing early drops the oldest at once, and a stalled screen doesn't keep a secret alive.
    shown.change(secret(3), at(7_000));
    assert_eq!(accepted(&shown, 7_000), [3, 2]);
    assert_eq!(accepted(&shown, 17_000), [0_u8; 0]);
    // A clock that went back accepts nothing.
    assert_eq!(accepted(&shown, 0), [0_u8; 0]);
}

#[test]
fn secrets_are_never_printed() {
    assert_eq!(format!("{:?}", Secret([7; 32])), "Secret(hidden)");
    assert_eq!(format!("{:?}", TypedCode::from_number(1)), "Some(TypedCode(hidden))");
}

#[test]
fn typed_codes_are_eight_digits() {
    let code = TypedCode::from_number(1_203_405).unwrap();
    assert_eq!((code.digits(), code.public(), code.secret()), (b"01203405", &b"01"[..], &b"203405"[..]));
    assert_eq!(TypedCode::from_number(99_999_999).unwrap().digits(), b"99999999");
    assert_eq!(TypedCode::from_number(100_000_000), None);
    for typed in ["01203405", "0120 3405", " 01 20 34 05 "] {
        assert_eq!(TypedCode::parse(typed), Some(code.clone()), "{typed}");
    }
    for typed in ["", "0120340", "012034055", "0120340a", "0120-3405", "\u{661}1203405"] {
        assert_eq!(TypedCode::parse(typed), None, "{typed}");
    }
}

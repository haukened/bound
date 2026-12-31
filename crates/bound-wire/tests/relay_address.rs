//! The relay that a note names is where the reader's devices send requests.
#![allow(clippy::unwrap_used)]

use bound_domain::{DeviceId, DeviceName, DropAt, DropSeed, EntryHash, NearbyKey, Number, NumberedKey};
use bound_wire::{LogHead, Malformed, NoteContents, decode_note_contents, encode_note_contents, is_relay_address};

fn note(relay: &str) -> NoteContents {
    NoteContents {
        device: DeviceId([1; 32]),
        number: 1,
        time: 1,
        name: DeviceName::new("Sam").unwrap(),
        log: None,
        drop: DropAt { relay: Some(relay.into()), seed: DropSeed([2; 32]) },
        nearby: NumberedKey { number: Number::new(1).unwrap(), key: NearbyKey([3; 32]) },
        prekeys: vec![],
        fallbacks: vec![],
        seen_log: LogHead { sequence: 0, hash: EntryHash([4; 32]) },
        seen_nearby: None,
    }
}

#[test]
fn a_note_names_a_relay_by_its_host_and_port() {
    for relay in ["https://relay.example", "https://relay.example:8443", "https://[fd00::1]:8443", "https://192.168.1.5"] {
        assert!(is_relay_address(relay));
        assert_eq!(decode_note_contents(&encode_note_contents(&note(relay))), Ok(note(relay)));
    }
}

#[test]
fn a_note_cannot_name_anything_else() {
    for relay in [
        "http://relay.example",
        "https://",
        "https://relay.example@other.example",
        "https://other.example/api/restart#",
        "https://other.example/delete?id=7&x=",
        "https://Relay.example",
        "https://relay.example\u{202e}elpmaxe.live",
        "https://relay.example\r\nX-Injected: 1",
    ] {
        assert!(!is_relay_address(relay));
        assert_eq!(decode_note_contents(&encode_note_contents(&note(relay))), Err(Malformed::Invalid), "{relay:?}");
    }
}

//! Pairing codes: exactly one accepted form, and exactly one purpose each.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use bound_domain::*;
use bound_wire::*;

const BOTH: &[&str] = &["fe80::1c2d:3e4f:5a6b:7c8d", "192.168.1.20"];

fn invitation(ips: &[&str]) -> Invitation {
    // The generator of P-256.
    let x = b"\x6b\x17\xd1\xf2\xe1\x2c\x42\x47\xf8\xbc\xe6\xe5\x63\xa4\x40\xf2\x77\x03\x7d\x81\x2d\xeb\x33\xa0\xf4\xa1\x39\x45\xd8\x98\xc2\x96";
    let key = [&[3], x.as_slice()].concat().try_into().unwrap();
    let addresses = ips.iter().map(|ip| Address::new(ip.parse().unwrap(), 50_123).unwrap()).collect();
    Invitation::new(CodeKey::from_compressed(key).unwrap(), Secret([8; 32]), SessionId([9; 16]), addresses).unwrap()
}
fn device(role: Role, ips: &[&str]) -> DeviceCode {
    DeviceCode { role, invitation: invitation(ips) }
}
fn person(ips: &[&str]) -> PersonCode {
    PersonCode { invitation: invitation(ips) }
}

/// Base45, written separately from the one under test.
fn base45(bytes: &[u8]) -> String {
    let c = |n: u32| char::from(b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ $%*+-./:"[n as usize % 45]);
    let mut text = String::new();
    for pair in bytes.chunks(2) {
        if let [a, b] = *pair {
            let n = u32::from(a) * 256 + u32::from(b);
            text.extend([c(n), c(n / 45), c(n / 2025)]);
        } else {
            let n = u32::from(pair[0]);
            text.extend([c(n), c(n / 45)]);
        }
    }
    text
}
/// A device code's fields as the protocol describes them, so tests can change single bytes.
fn device_fields(addresses: &[&[u8]]) -> Vec<u8> {
    let i = invitation(&[]);
    let mut b = vec![0x85, 0, 0x58, 33];
    b.extend(i.key.as_bytes());
    b.extend([0x58, 32]);
    b.extend(i.secret.0);
    b.push(0x50);
    b.extend(i.session.0);
    b.push(0x80 + addresses.len() as u8);
    for a in addresses {
        b.push(0x40 + a.len() as u8);
        b.extend(*a);
    }
    b
}
fn read_fields(fields: &[u8]) -> Result<DeviceCode, UnreadableCode> {
    read_device_code(&format!("BOUND2D:{}", base45(fields)))
}

#[test]
fn codes_survive_a_round_trip() {
    for ips in [&[][..], &["10.0.0.2"], BOTH, &["fe80::1", "fd00::2"]] {
        for role in [Role::Existing, Role::New] {
            let code = device(role, ips);
            assert_eq!(read_device_code(&write_device_code(&code)), Ok(code));
        }
        let code = person(ips);
        assert_eq!(read_person_code(&write_person_code(&code)), Ok(code));
    }
}

#[test]
fn a_code_for_one_purpose_never_serves_the_other() {
    let (d, p) = (write_device_code(&device(Role::New, BOTH)), write_person_code(&person(BOTH)));
    assert_eq!(read_person_code(&d), Err(UnreadableCode::OtherPurpose));
    assert_eq!(read_device_code(&p), Err(UnreadableCode::OtherPurpose));
    // Changing the prefix doesn't help.
    assert_eq!(read_person_code(&d.replacen("2D:", "2P:", 1)), Err(UnreadableCode::Damaged));
    assert_eq!(read_device_code(&p.replacen("2P:", "2D:", 1)), Err(UnreadableCode::Damaged));
}

#[test]
fn other_codes_are_not_bound_codes() {
    let lowercase = write_device_code(&device(Role::New, BOTH)).to_lowercase();
    for text in [
        "",
        "BOUND",
        "BOUND2D",
        "BOUND2X:00",
        "BOUND0D:00",
        "BOUND01D:00",
        "BOUND+2D:00",
        "BOUNDD:00",
        " BOUND2D:00",
        "https://example.com/BOUND2D:00",
        &lowercase,
    ] {
        assert_eq!(read_device_code(text), Err(UnreadableCode::NotBound), "{text}");
        assert_eq!(read_person_code(text), Err(UnreadableCode::NotBound), "{text}");
    }
    for text in ["BOUND3D:anything", "BOUND3P:", "BOUND13D:00"] {
        assert_eq!(read_device_code(text), Err(UnreadableCode::NewerVersion), "{text}");
        assert_eq!(read_person_code(text), Err(UnreadableCode::NewerVersion), "{text}");
    }
    for text in ["BOUND1D:anything", "BOUND1P:", "BOUND1R:00"] {
        assert_eq!(read_device_code(text), Err(UnreadableCode::OlderVersion), "{text}");
        assert_eq!(read_person_code(text), Err(UnreadableCode::OlderVersion), "{text}");
        assert_eq!(read_relay_code(text).err(), Some(UnreadableCode::OlderVersion), "{text}");
    }
}

#[test]
fn damaged_codes_are_refused() {
    let text = write_device_code(&device(Role::Existing, BOTH));
    for end in "BOUND2D:".len()..text.len() {
        assert_eq!(read_device_code(&text[..end]), Err(UnreadableCode::Damaged), "cut at {end}");
    }
    for extra in ["0", "00", "000", " ", "é"] {
        assert_eq!(read_device_code(&format!("{text}{extra}")), Err(UnreadableCode::Damaged));
    }
    assert_eq!(read_device_code(&format!("BOUND2D:{}", "0".repeat(100_000))), Err(UnreadableCode::Damaged));
}

#[test]
fn fields_must_be_valid_and_in_their_one_form() {
    let v4: &[u8] = &[192, 168, 1, 20, 0xc3, 0xcb];
    let good = device_fields(&[v4]);
    assert_eq!(read_fields(&good), Ok(device(Role::Existing, &["192.168.1.20"])));

    let changed = |at: usize, to: u8| {
        let mut bytes = good.clone();
        bytes[at] = to;
        read_fields(&bytes)
    };
    assert_eq!(changed(1, 2), Err(UnreadableCode::Damaged), "unknown role");
    assert_eq!(changed(4, 5), Err(UnreadableCode::Damaged), "not a key");

    // The role as a two-byte number, which means the same.
    let mut longer = good.clone();
    longer.splice(1..2, [0x18, 0]);
    assert_eq!(read_fields(&longer), Err(UnreadableCode::Damaged));

    let bad: [&[u8]; 6] = [&[], &[1], &[10, 0, 0, 1], &[127, 0, 0, 1, 1, 1], &[10, 0, 0, 1, 0, 0], &[10, 0, 0, 1, 5, 1, 1]];
    for address in bad {
        assert_eq!(read_fields(&device_fields(&[address])), Err(UnreadableCode::Damaged), "{address:?}");
    }
    assert_eq!(read_fields(&device_fields(&[v4, v4, v4])), Err(UnreadableCode::Damaged), "three addresses");
}

#[test]
fn the_longest_code_fits() {
    let text = write_device_code(&device(Role::New, &["fe80::1", "fd00::2"]));
    assert_eq!(text.len(), MAX_CODE_CHARACTERS);
}

/// The file other implementations test against. If the format changes on purpose, run the tests with
/// BOUND_WRITE_VECTORS=1 to write it again.
#[test]
fn shared_vectors_match() {
    let d = write_device_code(&device(Role::Existing, BOTH));
    let p = write_person_code(&person(BOTH));
    let cases = [
        ("existing device, two addresses", "device", d.clone()),
        ("new device, Bluetooth only", "device", write_device_code(&device(Role::New, &[]))),
        ("person", "person", p.clone()),
        ("person's code while adding a device", "device", p.clone()),
        ("device's code while adding a person", "person", d.clone()),
        ("person's code with a device's prefix", "device", p.replacen("2P:", "2D:", 1)),
        ("newer version", "device", d.replacen("BOUND2", "BOUND3", 1)),
        ("older version", "device", d.replacen("BOUND2", "BOUND1", 1)),
        ("last character missing", "device", d[..d.len() - 1].into()),
        ("a link", "device", "https://example.com".into()),
    ];
    let hex = |b: &[u8]| b.iter().map(|b| format!("{b:02x}")).collect::<String>();
    let describe = |role: &str, i: &Invitation| {
        let addresses: Vec<_> = i.addresses().iter().map(|a| format!("\"{}\"", std::net::SocketAddr::new(a.ip(), a.port()))).collect();
        format!(
            "\"valid\": true, {role}\"key\": \"{}\", \"secret\": \"{}\", \"session\": \"{}\", \"addresses\": [{}]",
            hex(i.key.as_bytes()),
            hex(&i.secret.0),
            hex(&i.session.0),
            addresses.join(", ")
        )
    };
    let lines: Vec<_> = cases
        .iter()
        .map(|(name, adding, text)| {
            let result = if *adding == "device" {
                read_device_code(text).map(|c| describe(&format!("\"role\": \"{:?}\", ", c.role), &c.invitation))
            } else {
                read_person_code(text).map(|c| describe("", &c.invitation))
            };
            let result = result.unwrap_or_else(|why| format!("\"valid\": false, \"reason\": \"{why:?}\""));
            format!("    {{\"name\": \"{name}\", \"adding\": \"{adding}\", {result},\n     \"code\": \"{text}\"}}")
        })
        .collect();
    let json = format!("{{\n  \"format\": \"pairing-code\",\n  \"version\": 2,\n  \"cases\": [\n{}\n  ]\n}}\n", lines.join(",\n"));

    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../test-vectors/pairing-code.json");
    if std::env::var_os("BOUND_WRITE_VECTORS").is_some() {
        std::fs::write(path, &json).unwrap();
    }
    assert_eq!(std::fs::read_to_string(path).unwrap(), json);
}

#[test]
fn a_relay_code_is_never_a_pairing_code() {
    let invite = Invite { relay: "https://relay.example".into(), code: [7; 16] };
    // An invite can't be printed, so that its code never ends up in a log.
    let read = |text: &str| read_relay_code(text).map(|invite| encode_invite(&invite));
    let text = write_relay_code(&invite);
    assert_eq!(text, format!("BOUND2R:{}", base45(&encode_invite(&invite))));
    assert_eq!(read(&text), Ok(encode_invite(&invite)));
    assert_eq!(read_device_code(&text), Err(UnreadableCode::OtherPurpose));
    assert_eq!(read_person_code(&text), Err(UnreadableCode::OtherPurpose));
    assert_eq!(read(&write_person_code(&person(BOTH))), Err(UnreadableCode::OtherPurpose));
    assert_eq!(read(&text.replace("BOUND2R", "BOUND3R")), Err(UnreadableCode::NewerVersion));
    assert_eq!(read("https://relay.example"), Err(UnreadableCode::NotBound));
    assert_eq!(read(&text[..text.len() - 3]), Err(UnreadableCode::Damaged));
    let longest = Invite { relay: format!("https://{}", "a".repeat(MAX_RELAY_ADDRESS_BYTES - 8)), code: [7; 16] };
    assert_eq!(read(&write_relay_code(&longest)), Ok(encode_invite(&longest)));
    // A code can't send requests elsewhere than its address seems to say.
    for relay in ["https://relay.example@other.example", "https://relay.example/path", "https://relay.example#", "https://Relay.example"] {
        assert_eq!(read(&write_relay_code(&Invite { relay: relay.into(), code: [7; 16] })), Err(UnreadableCode::Damaged), "{relay}");
    }
}

#[test]
fn batches_of_prekeys_have_one_form() {
    for batches in [vec![], vec![vec![1; 300]], vec![vec![1; 40_000], vec![2; 200]]] {
        let bytes = encode_batches(&batches);
        assert_eq!(decode_batches(&bytes), Ok(batches));
        assert!(decode_batches(&bytes[..bytes.len() - 1]).is_err());
    }
    assert!(decode_batches(&encode_batches(&vec![vec![1]; 3])).is_err());
}

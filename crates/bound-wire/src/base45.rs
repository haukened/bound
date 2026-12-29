//! Base45 (RFC 9285): bytes as the characters QR codes store most compactly.
use alloc::{string::String, vec::Vec};

const ALPHABET: &[u8; 45] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ $%*+-./:";

pub(crate) fn encode(bytes: &[u8]) -> String {
    let mut text = String::new();
    for chunk in bytes.chunks(2) {
        let mut value = chunk.iter().fold(0, |value, byte| value * 256 + usize::from(*byte));
        for _ in 0..=chunk.len() {
            text.extend(ALPHABET.get(value % 45).map(|c| char::from(*c)));
            value /= 45;
        }
    }
    text
}

pub(crate) fn decode(text: &str) -> Option<Vec<u8>> {
    let mut bytes = Vec::new();
    for chunk in text.as_bytes().chunks(3) {
        let mut value = 0;
        for character in chunk.iter().rev() {
            value = value * 45 + ALPHABET.iter().position(|c| c == character)?;
        }
        match chunk.len() {
            3 => bytes.extend(u16::try_from(value).ok()?.to_be_bytes()),
            2 => bytes.push(u8::try_from(value).ok()?),
            _ => return None,
        }
    }
    Some(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_the_rfc_examples() {
        for (plain, encoded) in [("AB", "BB8"), ("Hello!!", "%69 VD92EX0"), ("base-45", "UJCLQE7W581"), ("ietf!", "QED8WEX0"), ("", "")] {
            assert_eq!(encode(plain.as_bytes()), encoded);
            assert_eq!(decode(encoded).as_deref(), Some(plain.as_bytes()));
        }
    }

    #[test]
    fn refuses_what_no_bytes_encode_to() {
        // Too large for two bytes, too large for one, a lone character, lowercase, and not ASCII.
        for text in ["GGW", ":::", "::", "A", "BB8A", "bb8", "é0"] {
            assert_eq!(decode(text), None, "{text}");
        }
        assert_eq!(decode("FGW"), Some([0xff, 0xff].into()));
    }
}

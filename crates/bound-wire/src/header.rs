//! Base64 for URLs (RFC 4648, section 5) without padding: bytes in an HTTP header.
use alloc::{string::String, vec::Vec};

const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

/// Writes bytes as the value of a header.
pub fn write_header(bytes: &[u8]) -> String {
    let mut text = String::new();
    for chunk in bytes.chunks(3) {
        let value = chunk.iter().fold(0, |value, byte| value << 8 | usize::from(*byte)) << (8 * (3 - chunk.len()));
        for place in 0..=chunk.len() {
            text.extend(ALPHABET.get(value >> (18 - 6 * place) & 63).map(|c| char::from(*c)));
        }
    }
    text
}

/// Reads what [`write_header`] wrote, and nothing else.
pub fn read_header(text: &str) -> Option<Vec<u8>> {
    let mut bytes = Vec::new();
    for chunk in text.as_bytes().chunks(4) {
        let mut value: u32 = 0;
        for character in chunk {
            value = value << 6 | u32::try_from(ALPHABET.iter().position(|c| c == character)?).ok()?;
        }
        value <<= 6 * (4 - chunk.len());
        bytes.extend(value.to_be_bytes().iter().skip(1).take(chunk.len() - 1));
    }
    // A lone character, or bits that say nothing.
    if write_header(&bytes) == text { Some(bytes) } else { None }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_the_rfc_examples() {
        for (plain, encoded) in [("", ""), ("f", "Zg"), ("fo", "Zm8"), ("foo", "Zm9v"), ("foob", "Zm9vYg"), ("fooba", "Zm9vYmE")] {
            assert_eq!(write_header(plain.as_bytes()), encoded);
            assert_eq!(read_header(encoded).as_deref(), Some(plain.as_bytes()));
        }
        assert_eq!(write_header(&[0xfb, 0xff]), "-_8");
    }

    #[test]
    fn refuses_other_ways_to_write_the_same() {
        for text in ["Zg==", "Zh", "Z", "Zm9vY", "+/8", "Zm 9v", "\u{e9}"] {
            assert_eq!(read_header(text), None, "{text}");
        }
    }
}

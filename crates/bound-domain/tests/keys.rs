//! One key has one form, so one device has one ID.
use bound_domain::*;

/// The x coordinate of the P-256 generator.
const X: [u8; 32] =
    *b"\x6b\x17\xd1\xf2\xe1\x2c\x42\x47\xf8\xbc\xe6\xe5\x63\xa4\x40\xf2\x77\x03\x7d\x81\x2d\xeb\x33\xa0\xf4\xa1\x39\x45\xd8\x98\xc2\x96";

#[test]
fn only_the_compressed_form_is_a_key() {
    for tag in 0..=u8::MAX {
        let mut bytes = [tag; 33];
        bytes[1..].copy_from_slice(&X);
        assert_eq!(PublicKey::from_compressed(bytes).is_ok(), tag == 2 || tag == 3, "tag {tag}");
    }
}

#[test]
fn points_off_the_curve_are_not_keys() {
    assert_eq!(PublicKey::from_compressed([0xff; 33]), Err(InvalidKey));
    let mut bytes = [0xff; 33];
    bytes[0] = 2;
    assert_eq!(PublicKey::from_compressed(bytes), Err(InvalidKey));
}

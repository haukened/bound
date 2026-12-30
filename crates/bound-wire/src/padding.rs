//! Hiding how long something is, before it's encrypted.
use alloc::vec::Vec;

use crate::cbor::Malformed;

/// The length in 4 bytes, highest first, then the bytes, then zeros up to a multiple of `to`.
pub fn pad(bytes: &[u8], to: usize) -> Result<Vec<u8>, Malformed> {
    let length = u32::try_from(bytes.len()).map_err(|_| Malformed::TooLarge)?;
    let mut padded = [length.to_be_bytes().as_slice(), bytes].concat();
    padded.resize(padded.len().next_multiple_of(to), 0);
    Ok(padded)
}

/// Finds what [`pad`] was given. There's one way to pad, so anything else is refused.
pub fn unpad(padded: &[u8], to: usize) -> Result<&[u8], Malformed> {
    let (length, rest) = padded.split_first_chunk::<4>().ok_or(Malformed::Invalid)?;
    let length = usize::try_from(u32::from_be_bytes(*length)).map_err(|_| Malformed::TooLarge)?;
    let (bytes, zeros) = rest.split_at_checked(length).ok_or(Malformed::Invalid)?;
    if padded.len() != (4 + length).next_multiple_of(to) || zeros.iter().any(|byte| *byte != 0) {
        return Err(Malformed::NotCanonical);
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::indexing_slicing)]
    use super::*;

    #[test]
    fn there_is_one_way_to_pad() {
        for (length, padded) in [(0, 8), (3, 8), (4, 8), (5, 16), (12, 16)] {
            let bytes = [7; 12];
            let long = pad(&bytes[..length], 8).unwrap();
            assert_eq!((long.len(), unpad(&long, 8)), (padded, Ok(&bytes[..length])));
        }
        for bad in [&[0; 3][..], &[0; 9], &[0; 16], &[0, 0, 0, 5, 0, 0, 0, 0], &[0, 0, 0, 0, 0, 0, 0, 1], &[255; 8]] {
            assert!(unpad(bad, 8).is_err(), "{bad:?}");
        }
    }
}

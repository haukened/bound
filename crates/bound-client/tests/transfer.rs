//! Encrypting a file and its manifest.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

mod common;

use bound_client::*;
use bound_domain::*;
use bound_wire::*;
use common::{public, rng, sign};

const MIB: usize = 1024 * 1024;

fn sample(size: u64) -> (Preamble, Vec<WrappedKey>, Manifest) {
    let manifest =
        Manifest { name: "Ünï.HEIC".into(), media_type: "image/heic".into(), size, hash: [7; 32], thumbnail: Some(vec![5; 3000]) };
    let preamble = Preamble {
        transfer: TransferId([1; 16]),
        sender: DeviceId::of(&public(1)),
        recipient: EntryHash([2; 32]),
        expires_at: 1_800_000_000,
        payload_bytes: encrypted_bytes(size).unwrap(),
        manifest_bytes: sealed_manifest_bytes(&manifest).unwrap(),
        part_bytes: (64 * MIB as u64).try_into().unwrap(),
    };
    (preamble, vec![WrappedKey { device: DeviceId([3; 32]), prekey: PrekeyId([4; 16]), sealed: vec![9; 162] }], manifest)
}

#[test]
fn files_of_every_length_come_back_whole() {
    for size in [0, 1, MIB - 1, MIB, MIB + 1, 2 * MIB] {
        let file: Vec<u8> = (0..size).map(|i| (i % 251) as u8).collect();
        let payload = Payload::new(&FileKey::new(&mut rng()), size as u64).unwrap();
        let pieces: Vec<&[u8]> = if size == 0 { vec![&[]] } else { file.chunks(MIB).collect() };
        assert_eq!(pieces.len() as u64, payload.chunks());
        let sealed: Vec<_> = pieces.iter().zip(0..).map(|(piece, n)| payload.seal(n, piece).unwrap()).collect();
        assert_eq!(sealed.iter().map(Vec::len).sum::<usize>() as u64, encrypted_bytes(size as u64).unwrap());
        let opened: Vec<u8> = sealed.iter().zip(0..).flat_map(|(piece, n)| payload.open(n, piece).unwrap()).collect();
        assert!(opened == file);
    }
    assert_eq!(encrypted_bytes(u64::MAX), None);
    assert!(Payload::new(&FileKey([0; 32]), u64::MAX).is_err());
}

#[test]
fn altered_moved_or_missing_chunks_are_refused() {
    let key = FileKey::new(&mut rng());
    let three = Payload::new(&key, 3 * MIB as u64).unwrap();
    let mut sealed = three.seal(1, &vec![1; MIB]).unwrap();
    assert!(three.open(0, &sealed).is_err() && three.open(2, &sealed).is_err() && three.open(3, &sealed).is_err());
    // Claiming that the file ends early doesn't work either.
    assert!(Payload::new(&key, 2 * MIB as u64).unwrap().open(1, &sealed).is_err());
    assert!(three.open(1, &sealed[..MIB]).is_err());
    assert!(Payload::new(&FileKey::new(&mut rng()), 3 * MIB as u64).unwrap().open(1, &sealed).is_err());
    assert!(three.open(1, &sealed).is_ok());
    sealed[500] ^= 1;
    assert!(three.open(1, &sealed).is_err());
    assert!(three.seal(3, &[]).is_err() && three.seal(0, &[1]).is_err());
}

#[test]
fn a_manifest_belongs_to_one_sender_and_transfer() {
    let key = FileKey::new(&mut rng());
    let (preamble, keys, manifest) = sample(5);
    let signature = sign(1, &manifest_to_sign(&preamble, &keys, &manifest).unwrap());
    let sealed = seal_manifest(&key, &manifest, &signature).unwrap();
    assert_eq!(sealed.len() as u32, preamble.manifest_bytes);
    let open = |preamble: &Preamble, keys: &[WrappedKey], sender| open_manifest(&key, preamble, keys, &public(sender), &sealed);
    assert_eq!(open(&preamble, &keys, 1), Ok(manifest.clone()));

    assert_eq!(open(&preamble, &keys, 2), Err(Refused));
    for change in [
        |p: &mut Preamble| p.recipient = EntryHash([8; 32]),
        |p: &mut Preamble| p.transfer = TransferId([8; 16]),
        |p: &mut Preamble| p.expires_at += 1,
        |p: &mut Preamble| p.payload_bytes += 1,
    ] {
        let mut other = preamble.clone();
        change(&mut other);
        assert_eq!(open(&other, &keys, 1), Err(Refused));
    }
    let others = [WrappedKey { device: DeviceId([8; 32]), ..keys[0].clone() }];
    assert_eq!(open(&preamble, &others, 1), Err(Refused));

    // A signature that lets a relay accept the upload says nothing about the file.
    let wrong = seal_manifest(&key, &manifest, &sign(1, &upload_to_sign(&preamble, &keys))).unwrap();
    assert_eq!(open_manifest(&key, &preamble, &keys, &public(1), &wrong), Err(Refused));
    // A size that doesn't match the payload.
    let lying = Manifest { size: 6, ..manifest };
    let signature = sign(1, &manifest_to_sign(&preamble, &keys, &lying).unwrap());
    let sealed = seal_manifest(&key, &lying, &signature).unwrap();
    assert_eq!(open_manifest(&key, &preamble, &keys, &public(1), &sealed), Err(Refused));
}

#[test]
fn lengths_hide_the_name_and_do_not_depend_on_the_hash() {
    let (.., manifest) = sample(5);
    let length = sealed_manifest_bytes(&manifest).unwrap();
    assert_eq!(sealed_manifest_bytes(&Manifest { name: "a.heic".into(), hash: [0; 32], ..manifest.clone() }), Ok(length));
    assert!(sealed_manifest_bytes(&Manifest { name: "a".repeat(2000), ..manifest.clone() }).is_err());
    assert!(sealed_manifest_bytes(&Manifest { thumbnail: Some(vec![0; 70_000]), ..manifest }).is_err());
}

#[test]
fn headers_have_one_encoding() {
    let (preamble, keys, manifest) = sample(200 * MIB as u64);
    assert_eq!(preamble.parts(), 4);
    let bytes = encode_preamble(&preamble);
    assert_eq!(decode_preamble(&bytes), Ok(preamble));
    let mut newer = bytes.clone();
    newer[1] = 2;
    assert_eq!(decode_preamble(&newer), Err(Malformed::UnknownVersion));
    assert!(decode_preamble(&[bytes.as_slice(), &[0]].concat()).is_err() && decode_preamble(&bytes[..40]).is_err());

    assert_eq!(decode_wrapped_keys(&encode_wrapped_keys(&keys)), Ok(keys.clone()));
    let twice = encode_wrapped_keys(&[keys[0].clone(), keys[0].clone()]);
    assert!(decode_wrapped_keys(&twice).is_err() && decode_wrapped_keys(&encode_wrapped_keys(&[])).is_err());

    let encoded = encode_manifest(&manifest).unwrap();
    assert_eq!(decode_manifest(&encoded), Ok(manifest));
    let mut padded = write_signed_manifest(&encoded, &Signature([1; 64])).unwrap();
    assert_eq!(read_signed_manifest(&padded), Ok((encoded.as_slice(), Signature([1; 64]))));
    *padded.last_mut().unwrap() = 1;
    assert!(read_signed_manifest(&padded).is_err());
}

//! Prekeys, and locking a file key with them.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

mod common;

use bound_client::*;
use bound_domain::*;
use bound_wire::encode_preamble;
use common::{public, rng, sign};
use hpke::{Deserializable, OpModeR, aead::AesGcm256, kdf::HkdfSha256, kem::DhP256HkdfSha256, setup_receiver};

const MAC: u8 = 4;

fn id(n: u8) -> DeviceId {
    DeviceId::of(&public(n))
}
fn preamble() -> Preamble {
    Preamble {
        transfer: TransferId([1; 16]),
        sender: id(1).into(),
        recipient: EntryHash([2; 32]),
        expires_at: 1_800_000_000,
        payload_bytes: 16,
        manifest_bytes: 1040,
        part_bytes: 1024.try_into().unwrap(),
    }
}
/// What the Mac's secure hardware would do.
fn open_outer(sealed: &[u8], preamble: &Preamble, key: u8) -> Option<Vec<u8>> {
    type Kem = DhP256HkdfSha256;
    let key = <Kem as hpke::Kem>::PrivateKey::from_bytes(&[key; 32]).unwrap();
    let share = <Kem as hpke::Kem>::EncappedKey::from_bytes(&sealed[..65]).unwrap();
    let mut receiver = setup_receiver::<AesGcm256, HkdfSha256, Kem>(&OpModeR::Base, &key, &share, WRAPPING_INFO).unwrap();
    receiver.open(&sealed[65..], &encode_preamble(preamble)).ok()
}

#[test]
fn a_batch_is_for_one_sender_from_one_device() {
    let new = NewPrekeys::one_time(id(MAC), id(1), 100, &mut rng()).unwrap();
    let (bytes, signature) = (new.encoded(), sign(MAC, &new.to_sign()));
    let batch = PrekeyBatch::read(&bytes, &signature, &public(MAC), id(1)).unwrap();
    assert_eq!((batch.time, batch.is_fallback, batch.prekeys.len()), (100, false, BATCH_PREKEYS));
    for (secret, prekey) in new.secrets.iter().zip(&batch.prekeys) {
        assert_eq!(secret.public().unwrap(), *prekey);
    }
    assert!(PrekeyBatch::read(&bytes, &signature, &public(MAC), id(2)).is_err(), "for someone else");
    assert!(PrekeyBatch::read(&bytes, &signature, &public(5), id(1)).is_err(), "from someone else");
    assert!(PrekeyBatch::read(&bytes, &sign(5, &new.to_sign()), &public(MAC), id(1)).is_err());
    assert!(PrekeyBatch::read(&bytes[..bytes.len() - 1], &signature, &public(MAC), id(1)).is_err());

    let fallback = NewPrekeys::fallback(id(MAC), id(1), 100, &mut rng()).unwrap();
    let batch = PrekeyBatch::read(&fallback.encoded(), &sign(MAC, &fallback.to_sign()), &public(MAC), id(1)).unwrap();
    assert!(batch.is_fallback && batch.prekeys.len() == 1);
}

#[test]
fn opening_a_file_key_takes_the_hardware_key_and_the_prekey() {
    let secrets = NewPrekeys::one_time(id(MAC), id(1), 100, &mut rng()).unwrap().secrets;
    let (file_key, preamble) = (FileKey::new(&mut rng()), preamble());
    let prekey = secrets[0].public().unwrap();
    let wrapped = wrap_key(&file_key, &preamble, id(MAC), &public(MAC + 1), &prekey, &mut rng()).unwrap();
    assert_eq!((wrapped.device, wrapped.prekey, wrapped.sealed.len()), (id(MAC), prekey.id(), 194));

    let inner = open_outer(&wrapped.sealed, &preamble, MAC + 1).unwrap();
    assert_eq!(unwrap_key(&inner, &preamble, &secrets[0]), Ok(file_key));
    assert_eq!(unwrap_key(&inner, &preamble, &secrets[1]), Err(Refused));
    assert_eq!(open_outer(&wrapped.sealed, &preamble, MAC), None);
    // It can't be moved to another transfer.
    let other = Preamble { transfer: TransferId([9; 16]), ..preamble };
    assert_eq!(open_outer(&wrapped.sealed, &other, MAC + 1), None);
    assert_eq!(unwrap_key(&inner, &other, &secrets[0]), Err(Refused));
}

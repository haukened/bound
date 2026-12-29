//! Creating an identity, removing devices, and what the recovery key can and can't do.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

mod common;

use bound_client::*;
use bound_domain::*;
use bound_wire::UnsignedEntry;
use common::{Counting, check_vectors, device, hex, name, public, rng, sign};
use hpke::{Deserializable, OpModeR, aead::AesGcm256, kdf::HkdfSha256, kem::DhP256HkdfSha256, setup_receiver};

/// The phone has keys 1 to 3, the Mac 4 to 6, and a new phone 7 to 9.
const PHONE: u8 = 1;
const MAC: u8 = 4;
const TABLET: u8 = 13;
const NEW_PHONE: u8 = 7;

fn id(first: u8) -> DeviceId {
    DeviceId::of(&public(first))
}
/// Signs with the device's admin key.
fn finish(pending: PendingChange, first: u8) -> Result<IdentityLog, Refused> {
    let signature = sign(first + 2, pending.to_sign());
    pending.finish(signature)
}

struct Owner {
    log: IdentityLog,
    recovery: RecoveryKey,
    secrets: Vec<OwnerSecret>,
}
impl Owner {
    fn new() -> Self {
        let new = NewIdentity::new(&device(PHONE), &name("My iPhone"), 100, &mut rng()).unwrap();
        Self { log: finish(new.pending, PHONE).unwrap(), recovery: new.recovery, secrets: vec![new.secret] }
    }
    /// Adds the Mac, using the recovery key because it's shorter than pairing.
    fn with_mac() -> Self {
        let mut owner = Self::new();
        owner.log = owner.recovered(MAC, "My Mac").0;
        owner
    }
    fn recovered(&self, first: u8, called: &str) -> (IdentityLog, Vec<OwnerSecret>) {
        let (pending, secrets) = recover(&self.log, &self.recovery, &device(first), &name(called), 200, &mut rng()).unwrap();
        (finish(pending, first).unwrap(), secrets)
    }
    fn remove(&mut self, by: u8, removed: u8) {
        let (pending, secret) = remove_device(&self.log, id(by), id(removed), 300, &mut rng()).unwrap();
        self.log = finish(pending, by).unwrap();
        self.secrets.push(secret);
    }
}
/// What a device's secure hardware would do with a sealed secret.
fn open_as(first: u8, sealed: &[u8]) -> Option<Vec<u8>> {
    type Kem = DhP256HkdfSha256;
    let key = <Kem as hpke::Kem>::PrivateKey::from_bytes(&[first + 1; 32]).unwrap();
    let encapped = <Kem as hpke::Kem>::EncappedKey::from_bytes(&sealed[..65]).unwrap();
    let info = b"bound/v1/owner-secrets";
    let mut context = setup_receiver::<AesGcm256, HkdfSha256, Kem>(&OpModeR::Base, &key, &encapped, info).unwrap();
    context.open(&sealed[65..], &[]).ok()
}

#[test]
fn an_identity_starts_with_one_named_device() {
    let owner = Owner::new();
    let phone = owner.log.active(&id(PHONE)).unwrap();
    assert_eq!(open_name(&owner.secrets[0], &id(PHONE), &phone.device.sealed_name), Ok(name("My iPhone")));
    assert_eq!(owner.log.recovery(), &owner.recovery.public().unwrap());
    // Without the device's own signature there is no identity.
    let new = NewIdentity::new(&device(PHONE), &name("My iPhone"), 100, &mut rng()).unwrap();
    assert!(finish(new.pending, MAC).is_err());
}

#[test]
fn removing_a_device_replaces_the_secret_for_everyone_else() {
    let mut owner = Owner::with_mac();
    owner.log = owner.recovered(NEW_PHONE, "New iPhone").0;
    owner.remove(PHONE, MAC);
    assert!(owner.log.active(&id(MAC)).is_none());

    let entry = owner.log.entries().last().unwrap().content();
    let sealed = secret_for(entry, id(NEW_PHONE)).unwrap();
    assert_eq!(open_as(NEW_PHONE, sealed).unwrap(), owner.secrets[1].0);
    assert_eq!(open_as(MAC, sealed), None);
    assert_eq!(secret_for(entry, id(MAC)), None);
    assert_ne!(discovery_key(&owner.secrets[0]), discovery_key(&owner.secrets[1]));
}

#[test]
fn removal_needs_the_admin_key_of_an_active_device() {
    let mut owner = Owner::with_mac();
    let (pending, _) = remove_device(&owner.log, id(PHONE), id(MAC), 300, &mut rng()).unwrap();
    assert!(finish(pending, MAC).is_err(), "signed by another device");
    owner.remove(PHONE, MAC);
    let (pending, _) = remove_device(&owner.log, id(MAC), id(PHONE), 300, &mut rng()).unwrap();
    assert!(finish(pending, MAC).is_err(), "already removed");
}

#[test]
fn recovery_restores_every_secret_and_name() {
    let mut owner = Owner::with_mac();
    owner.remove(PHONE, MAC);
    // The words are all the owner has left, besides the log from the relay.
    owner.recovery = RecoveryKey::from_words(&owner.recovery.words().join(" ")).unwrap();
    let (log, secrets) = owner.recovered(NEW_PHONE, "New iPhone");
    assert_eq!(secrets, owner.secrets);

    // Each name was sealed with the newest secret at that point in the log.
    let names: Vec<_> = log
        .entries()
        .iter()
        .enumerate()
        .filter_map(|(at, entry)| match &entry.content().change {
            Change::Create { device, .. } | Change::Enroll { device, .. } => {
                Some(open_name(&secrets[log.secret_number(at)], &device.id(), &device.sealed_name).unwrap())
            }
            _ => None,
        })
        .collect();
    assert_eq!(names, [name("My iPhone"), name("My Mac"), name("New iPhone")]);

    // Then the lost phone can go.
    let (pending, _) = remove_device(&log, id(NEW_PHONE), id(PHONE), 400, &mut rng()).unwrap();
    assert!(finish(pending, NEW_PHONE).unwrap().active(&id(PHONE)).is_none());
}

/// A thief who has the Mac removes the tablet, with rubbish in place of the new secret.
#[test]
fn rubbish_in_a_removal_doesnt_lock_the_owner_out() {
    let mut owner = Owner::with_mac();
    owner.log = owner.recovered(TABLET, "Tablet").0;
    let sealed_secrets = owner.log.readers_without(&id(TABLET)).map(|to| SealedSecret { to, sealed: vec![0; 113] }).collect();
    let change = Change::Revoke { device: id(TABLET), sealed_secrets };
    let content = EntryContent { sequence: owner.log.entries().len() as u64, previous: owner.log.head(), claimed_time: 300, change };
    let entry = UnsignedEntry::new(content);
    let signature = sign(MAC + 2, entry.signed_bytes());
    owner.log.append(entry.with_signatures(vec![Signed { by: Signer::Device(id(MAC)), signature }])).unwrap();

    // The words still work, and removing the thief gives everyone a good secret again.
    let (log, secrets) = owner.recovered(NEW_PHONE, "New iPhone");
    assert_eq!((secrets.len(), &secrets[0]), (2, &owner.secrets[0]));
    let (pending, secret) = remove_device(&log, id(NEW_PHONE), id(MAC), 400, &mut rng()).unwrap();
    let log = finish(pending, NEW_PHONE).unwrap();
    let sealed = sealed_secrets_of(&log, PHONE);
    assert_eq!(open_as(PHONE, &sealed), Some(secret.0.to_vec()));
}

/// The newest secret, sealed for this device.
fn sealed_secrets_of(log: &IdentityLog, first: u8) -> Vec<u8> {
    sealed_secrets(log, id(first), log.secret_number(log.entries().len()) - 1).unwrap().remove(0).1
}

#[test]
fn a_replaced_recovery_key_opens_and_changes_nothing() {
    let mut owner = Owner::with_mac();
    owner.remove(PHONE, MAC);
    let old = owner.recovery.clone();
    let (pending, new) = replace_recovery_key(&owner.log, id(PHONE), &old, &owner.secrets, 400, &mut rng()).unwrap();
    owner.log = finish(pending, PHONE).unwrap();
    owner.recovery = new;
    owner.log = owner.recovered(MAC + 10, "Second Mac").0;
    owner.remove(PHONE, MAC + 10);
    assert_eq!(owner.recovered(NEW_PHONE, "New iPhone").1, owner.secrets, "from before and after the change");

    let refused = recover(&owner.log, &old, &device(NEW_PHONE), &name("Thief"), 500, &mut rng());
    assert!(refused.is_err());
    assert!(replace_recovery_key(&owner.log, id(PHONE), &old, &owner.secrets, 500, &mut rng()).is_err());
}

#[test]
fn policy_and_relay_changes_are_checked_like_the_rest() {
    let mut owner = Owner::with_mac();
    let restricted = Policy { may_use_relay: false, ..Policy::UNRESTRICTED };
    owner.log = finish(set_policy(&owner.log, id(PHONE), id(MAC), restricted, 300), PHONE).unwrap();
    assert!(finish(set_policy(&owner.log, id(MAC), id(MAC), Policy::UNRESTRICTED, 300), MAC).is_err());

    let sealed = seal_relay(&owner.secrets[0], b"relay.example", &mut rng()).unwrap();
    owner.log = finish(set_relay(&owner.log, id(PHONE), Some(sealed), 300), PHONE).unwrap();
    assert_eq!(open_relay(&owner.secrets[0], owner.log.sealed_relay().unwrap()), Ok(b"relay.example".to_vec()));
    owner.log = finish(set_relay(&owner.log, id(PHONE), None, 300), PHONE).unwrap();
    assert_eq!(owner.log.sealed_relay(), None);
}

#[test]
fn sealed_values_only_open_where_they_belong() {
    let (secret, other) = (new_secret(&mut rng()), new_secret(&mut rng()));
    let sealed = seal_name(&secret, &id(PHONE), &name("My iPhone"), &mut rng()).unwrap();
    assert_eq!(open_name(&secret, &id(MAC), &sealed), Err(Refused), "another device's");
    assert_eq!(open_name(&other, &id(PHONE), &sealed), Err(Refused), "another secret");
    assert_eq!(open_relay(&secret, &sealed), Err(Refused), "not a relay");
    assert_eq!(open_name(&secret, &id(PHONE), &sealed[..11]), Err(Refused));
}

#[test]
fn words_are_checked_before_use() {
    let key = RecoveryKey::new(&mut rng());
    let words = key.words();
    assert_eq!(words.len(), 24);
    assert_eq!(RecoveryKey::from_words(&format!("  {}\n", words.join("\n ").to_uppercase())), Ok(key));

    assert_eq!(RecoveryKey::from_words(&words[..12].join(" ")), Err(WrongWords::Count(12)));
    assert_eq!(RecoveryKey::from_words(""), Err(WrongWords::Count(0)));
    let mut unknown = words.clone();
    unknown[5] = "bound";
    assert_eq!(RecoveryKey::from_words(&unknown.join(" ")), Err(WrongWords::Unknown(5)));
    // The standard's own examples: all zeros ends in "art", so "zoo" can't be right.
    let zeros = [["abandon"; 23].join(" "), "art".into()].join(" ");
    assert!(RecoveryKey::from_words(&zeros).is_ok());
    assert_eq!(RecoveryKey::from_words(&zeros.replace("art", "zoo")), Err(WrongWords::Mistyped));
    assert_eq!(format!("{:?}", RecoveryKey::from_words(&zeros)), "Ok(RecoveryKey(hidden))");
}

/// The file other implementations test against.
#[test]
fn shared_vectors_match() {
    let zeros = [["abandon"; 23].join(" "), "art".into()].join(" ");
    let keys = [RecoveryKey::from_words(&zeros).unwrap(), RecoveryKey::new(&mut Counting(0))];
    let mut cases: Vec<_> = keys
        .iter()
        .map(|key| {
            let public = key.public().unwrap();
            format!(
                "    {{\"name\": \"recovery key\", \"words\": \"{}\",\n     \"signing_key\": \"{}\", \"agreement_key\": \"{}\"}}",
                key.words().join(" "),
                hex(public.signing_key.as_bytes()),
                hex(public.agreement_key.as_bytes())
            )
        })
        .collect();
    let secret = OwnerSecret([7; 32]);
    cases.push(format!(
        "    {{\"name\": \"owner secret\", \"secret\": \"{}\", \"discovery_key\": \"{}\",\n     \"device\": \"{}\", \"device_name\": \"My Mac\", \"sealed_name\": \"{}\",\n     \"relay\": \"{}\", \"sealed_relay\": \"{}\"}}",
        hex(&secret.0), hex(&discovery_key(&secret).unwrap()),
        hex(&id(MAC).0), hex(&seal_name(&secret, &id(MAC), &name("My Mac"), &mut Counting(0)).unwrap()),
        hex(b"relay.example"), hex(&seal_relay(&secret, b"relay.example", &mut Counting(0)).unwrap()),
    ));
    let new = NewIdentity::new(&device(PHONE), &name("My iPhone"), 100, &mut Counting(0)).unwrap();
    let (words, secret) = (new.recovery.words().join(" "), hex(&new.secret.0));
    let log = finish(new.pending, PHONE).unwrap();
    cases.push(format!(
        "    {{\"name\": \"new identity\", \"words\": \"{words}\", \"secret\": \"{secret}\",\n     \"log\": \"{}\"}}",
        hex(&bound_wire::encode_log(log.entries()))
    ));
    let owner = Owner::with_mac();
    let (removal, secret) = remove_device(&owner.log, id(PHONE), id(MAC), 300, &mut Counting(0)).unwrap();
    let sealed = sealed_secrets(&finish(removal, PHONE).unwrap(), id(PHONE), 0).unwrap().remove(0).1;
    assert_eq!(open_as(PHONE, &sealed).unwrap(), secret.0);
    cases.push(format!(
        "    {{\"name\": \"secret sealed for a device\", \"agreement_private_key\": \"{}\", \"secret\": \"{}\",\n     \"sealed\": \"{}\"}}",
        hex(&[PHONE + 1; 32]),
        hex(&secret.0),
        hex(&sealed)
    ));
    check_vectors("identity-secrets", &cases);
}

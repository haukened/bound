//! Adding a device, from the first hello to both devices holding the same log.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

mod common;

use bound_client::*;
use bound_domain::*;
use bound_wire::{
    EnrollmentMessage as Message, MAX_ENROLLMENT_BYTES, Malformed, UnsignedEntry, decode_enrollment, encode_enrollment, read_device_code,
};
use common::{Counting, at, check_vectors, device, hex, name, public, rng, sign};

/// The phone has keys 1 to 3, and the Mac 4 to 6.
const PHONE_ADMIN: u8 = 3;
const MAC_ADMIN: u8 = 6;
const PHONE_SIGNING: u8 = 1;
const MAC_SIGNING: u8 = 4;

fn phone_id() -> DeviceId {
    DeviceId::of(&public(1))
}
fn phones_log() -> IdentityLog {
    let new = NewIdentity::new(&device(1), &name("My iPhone"), 100, &mut Counting(0)).unwrap();
    common::finished(new.pending, 1)
}
fn secrets() -> Vec<OwnerSecret> {
    vec![OwnerSecret([7; 32]), OwnerSecret([8; 32])]
}

/// Both devices after saying hello.
struct Pair {
    phone: Approval,
    mac: Joining,
    log: IdentityLog,
}
impl Pair {
    fn new(mac_showed_code: bool) -> Self {
        let mut pair = Self { phone: Approval::new(phone_id()), mac: Joining::new(device(4), mac_showed_code), log: phones_log() };
        let asked = pair.phone.receive(&pair.mac.hello(name("My Mac")), &pair.log).unwrap();
        assert_eq!(asked, ApprovalStep::Ask { name: name("My Mac"), protection: KeyProtection::Hardware });
        let step = pair.mac.receive(&Approval::hello(name("My iPhone"))).unwrap();
        assert_eq!(step, if mac_showed_code { JoiningStep::Ask(name("My iPhone")) } else { JoiningStep::Wait(name("My iPhone")) });
        pair
    }
    /// The phone's user approves.
    fn offer(&mut self) -> Vec<u8> {
        let to_sign = self.phone.approve(&self.log, Policy::UNRESTRICTED, &secrets()[1], 200, &mut Counting(0)).unwrap();
        self.phone.signed(&self.log, sign(PHONE_ADMIN, &to_sign)).unwrap()
    }
    /// The Mac signs the offer.
    fn accept(&mut self, offer: &[u8]) -> Vec<u8> {
        let JoiningStep::Sign(to_sign) = self.mac.receive(offer).unwrap() else { panic!("nothing to sign") };
        let proof = sign(MAC_SIGNING, &self.mac.to_prove().unwrap());
        self.mac.signed(sign(MAC_ADMIN, &to_sign), proof).unwrap()
    }
}

#[test]
fn both_devices_end_with_the_same_log() {
    let mut pair = Pair::new(false);
    let offer = pair.offer();
    let accepted = pair.accept(&offer);
    let ApprovalStep::Save(log) = pair.phone.receive(&accepted, &pair.log).unwrap() else { panic!("not saved") };
    let welcome = pair.phone.welcome(secrets()).unwrap();
    assert_eq!(pair.mac.receive(&welcome), Ok(JoiningStep::Save { log: log.clone(), secrets: secrets() }));
    assert_eq!(pair.phone.receive(&pair.mac.done().unwrap(), &log), Ok(ApprovalStep::Finished));

    let mac = log.active(&DeviceId::of(&public(4))).unwrap();
    assert_eq!((mac.policy, log.devices().count()), (Policy::UNRESTRICTED, 2));
    let id = mac.device.id();
    assert_eq!(open_name(&secrets()[1], &id, &mac.device.sealed_name), Ok(name("My Mac")));
}

#[test]
fn a_device_that_showed_the_code_signs_only_after_its_user_agrees() {
    // The offer comes first, then the user agrees.
    let mut pair = Pair::new(true);
    let offer = pair.offer();
    assert_eq!(pair.mac.receive(&offer), Ok(JoiningStep::AwaitingUser));
    assert_eq!(pair.mac.to_prove(), None);
    assert!(pair.mac.signed(sign(MAC_ADMIN, b""), sign(MAC_SIGNING, b"")).is_err());
    let mut pair = Pair::new(true);
    let offer = pair.offer();
    pair.mac.receive(&offer).unwrap();
    assert!(matches!(pair.mac.confirm(), Ok(Some(JoiningStep::Sign(_)))));
    assert_eq!(pair.mac.confirm(), Err(Failed), "only once");

    // The user agrees first.
    let mut pair = Pair::new(true);
    assert_eq!(pair.mac.confirm(), Ok(None));
    let offer = pair.offer();
    let accepted = pair.accept(&offer);
    assert!(matches!(pair.phone.receive(&accepted, &pair.log), Ok(ApprovalStep::Save(_))));
}

#[test]
fn nothing_is_added_without_approval() {
    let mut pair = Pair::new(false);
    assert!(pair.phone.signed(&pair.log, sign(PHONE_ADMIN, b"")).is_err(), "nothing approved");
    assert!(pair.phone.welcome(secrets()).is_err());
    // The new device can't push ahead.
    let accepted = encode_enrollment(&Message::Accepted { admin: sign(MAC_ADMIN, b""), proof: sign(MAC_SIGNING, b"") });
    assert_eq!(pair.phone.receive(&accepted, &pair.log), Err(Failed));
    assert!(pair.phone.approve(&pair.log, Policy::UNRESTRICTED, &secrets()[1], 0, &mut rng()).is_err(), "over after that");
}

#[test]
fn either_side_can_say_no() {
    let mut pair = Pair::new(false);
    let no = pair.phone.decline().unwrap();
    assert_eq!(pair.mac.receive(&no), Ok(JoiningStep::Declined));
    assert!(pair.phone.approve(&pair.log, Policy::UNRESTRICTED, &secrets()[1], 0, &mut rng()).is_err());

    let mut pair = Pair::new(true);
    pair.offer();
    let no = pair.mac.decline().unwrap();
    assert_eq!(pair.phone.receive(&no, &pair.log), Ok(ApprovalStep::Declined));
    assert_eq!(pair.mac.confirm(), Err(Failed));
}

#[test]
fn nobody_can_say_no_after_it_is_done() {
    let mut pair = Pair::new(false);
    let offer = pair.offer();
    let accepted = pair.accept(&offer);
    assert_eq!(pair.mac.decline(), Err(Failed));
    pair.phone.receive(&accepted, &pair.log).unwrap();
    assert_eq!(pair.phone.decline(), Err(Failed));
    // The other side's "no" is too late as well.
    assert_eq!(pair.phone.receive(&encode_enrollment(&Message::Declined), &pair.log), Err(Failed));
}

#[test]
fn the_new_device_checks_what_it_signs() {
    let mut pair = Pair::new(false);
    let good = pair.offer();
    let Message::Offer { log, entry } = decode_enrollment(&good).unwrap() else { panic!() };
    let with = |change: Change| UnsignedEntry::new(EntryContent { change, ..entry.content().clone() }).with_signatures(vec![]);
    let enroll = |device: Device| Change::Enroll { device, policy: Policy::UNRESTRICTED };
    let other_admin = Device { admin_key: public(9), ..device(4).with_sealed_name(vec![]) };

    // Refused before signing.
    let unsignable = [
        Message::Offer { log: vec![], entry: entry.clone() },
        Message::Offer { log: log.clone(), entry: log[0].clone() },
        Message::Offer { log: log.clone(), entry: with(enroll(device(7).with_sealed_name(vec![]))) },
        Message::Offer { log: log.clone(), entry: with(enroll(other_admin)) },
        Message::Offer { log: log.clone(), entry: with(Change::Revoke { device: phone_id(), sealed_secrets: vec![] }) },
        Message::Welcome(sign(PHONE_ADMIN, b""), secrets()),
        Message::ExistingHello(name("Again")),
    ];
    for message in unsignable {
        let mut mac = Joining::new(device(4), false);
        mac.receive(&Approval::hello(name("My iPhone"))).unwrap();
        assert_eq!(mac.receive(&encode_enrollment(&message)), Err(Failed), "{message:?}");
        assert_eq!(mac.receive(&good), Err(Failed), "over after that");
    }
    // It joins only once a device in the log has signed.
    let mut pair = Pair::new(false);
    let offer = pair.offer();
    pair.accept(&offer);
    let forged = encode_enrollment(&Message::Welcome(sign(9, entry.signed_bytes()), secrets()));
    assert_eq!(pair.mac.receive(&forged), Err(Failed));
}

/// Whoever took the code can't use the offer once the owner was told that nothing was added.
#[test]
fn an_offer_alone_is_worth_nothing() {
    let mut pair = Pair::new(false);
    let Message::Offer { entry, .. } = decode_enrollment(&pair.offer()).unwrap() else { panic!() };
    assert_eq!(entry.signatures(), []);
}

#[test]
fn the_existing_device_checks_the_answer() {
    // The new device needs both its keys, and signs something else with each.
    for (is_right, admin, signing, proves) in [
        (true, MAC_ADMIN, MAC_SIGNING, true),
        (false, MAC_SIGNING, MAC_SIGNING, true),
        (false, MAC_ADMIN, MAC_ADMIN, true),
        (false, MAC_ADMIN, MAC_SIGNING, false),
    ] {
        let mut pair = Pair::new(false);
        let Message::Offer { entry, .. } = decode_enrollment(&pair.offer()).unwrap() else { panic!("no offer") };
        let bytes = entry.signed_bytes();
        let proof = sign(signing, &if proves { new_device_to_sign(bytes) } else { bytes.to_vec() });
        let accepted = encode_enrollment(&Message::Accepted { admin: sign(admin, bytes), proof });
        assert_eq!(pair.phone.receive(&accepted, &pair.log).is_ok(), is_right, "{admin} {signing} {proves}");
    }

    // Its own keys, from a device that's already in the log.
    let mut phone = Approval::new(phone_id());
    let (log, copy) = (phones_log(), Joining::new(device(1), false));
    phone.receive(&copy.hello(name("Copy")), &log).unwrap();
    let to_sign = phone.approve(&log, Policy::UNRESTRICTED, &secrets()[1], 0, &mut rng()).unwrap();
    phone.signed(&log, sign(PHONE_ADMIN, &to_sign)).unwrap();
    let accepted =
        encode_enrollment(&Message::Accepted { admin: sign(PHONE_ADMIN, &to_sign), proof: sign(PHONE_SIGNING, &new_device_to_sign(&to_sign)) });
    assert_eq!(phone.receive(&accepted, &log), Err(Failed));
}

#[test]
fn a_log_that_changed_meanwhile_stops_it() {
    let mut pair = Pair::new(false);
    let offer = pair.offer();
    let accepted = pair.accept(&offer);
    let relay = UnsignedEntry::new(EntryContent {
        sequence: 1,
        previous: pair.log.head(),
        claimed_time: 150,
        change: Change::SetRelay { sealed_relay: None },
    });
    let signature = sign(PHONE_ADMIN, relay.signed_bytes());
    pair.log.append(relay.with_signatures(vec![Signed { by: Signer::Device(phone_id()), signature }])).unwrap();
    assert_eq!(pair.phone.receive(&accepted, &pair.log), Err(Failed));
}

fn every_message() -> Vec<(&'static str, Message)> {
    let mut pair = Pair::new(false);
    vec![
        ("existing device's hello", Message::ExistingHello(name("Zoë’s iPhone"))),
        ("new device's hello", Message::NewHello(name("My Mac"), device(4))),
        ("offer", decode_enrollment(&pair.offer()).unwrap()),
        ("accepted", Message::Accepted { admin: sign(MAC_ADMIN, b"entry"), proof: sign(MAC_SIGNING, b"entry") }),
        ("welcome", Message::Welcome(sign(PHONE_ADMIN, b"entry"), secrets())),
        ("done", Message::Done),
        ("declined", Message::Declined),
        ("code used twice", Message::CodeUsedTwice),
    ]
}

#[test]
fn messages_have_one_form() {
    for (_, message) in every_message() {
        let bytes = encode_enrollment(&message);
        assert_eq!(decode_enrollment(&bytes), Ok(message.clone()));
        for end in 0..bytes.len() {
            assert!(decode_enrollment(&bytes[..end]).is_err(), "{message:?} cut at {end}");
        }
        assert!(decode_enrollment(&[bytes, vec![0]].concat()).is_err());
    }
    // Unknown type, number written longer than needed, and a name that could mislead.
    for bad in [&[0x81, 8][..], &[0x81, 0x18, 5], &[0x82, 0, 0x62, b'a', b'\n']] {
        assert!(decode_enrollment(bad).is_err());
    }
    assert_eq!(decode_enrollment(&vec![0; MAX_ENROLLMENT_BYTES + 1]), Err(Malformed::TooLarge));
}

/// The file other implementations test against.
#[test]
fn shared_vectors_match() {
    let cases: Vec<_> = every_message()
        .iter()
        .map(|(name, message)| format!("    {{\"name\": \"{name}\", \"message\": \"{}\"}}", hex(&encode_enrollment(message))))
        .collect();
    check_vectors("enrollment", &cases);
}

/// Everything together: the phone scans the Mac's code, and every byte goes through the channel.
#[test]
fn a_scan_ends_with_both_devices_in_the_log() {
    let log = phones_log();
    let mut shown = ShownCode::new(Purpose::AddDevice(Role::New), &mut rng(), at(0)).unwrap();
    let code = read_device_code(&shown.text(vec![], at(0)).unwrap().unwrap()).unwrap();
    assert_eq!(code.role, Role::New);

    let mut phone = Approval::new(phone_id());
    let (mut phones_end, first) = join_device(&code, &mut rng()).unwrap();
    let Ok(Connected::Joined(mut macs_end)) = shown.receive_first(&first, &mut rng(), at(1)) else { panic!() };
    assert_eq!(phones_end.open(&macs_end.sent()[0]), Ok(None));

    let mut mac = Joining::new(device(4), true);
    let hello = send(&mut phones_end, &mut macs_end, &Approval::hello(name("My iPhone")));
    assert_eq!(mac.receive(&hello), Ok(JoiningStep::Ask(name("My iPhone"))));
    let macs_hello = send(&mut macs_end, &mut phones_end, &mac.hello(name("My Mac")));
    phone.receive(&macs_hello, &log).unwrap();
    mac.confirm().unwrap();

    let to_sign = phone.approve(&log, Policy::UNRESTRICTED, &secrets()[1], 200, &mut Counting(0)).unwrap();
    let offer = phone.signed(&log, sign(PHONE_ADMIN, &to_sign)).unwrap();
    let Ok(JoiningStep::Sign(to_sign)) = mac.receive(&send(&mut phones_end, &mut macs_end, &offer)) else { panic!() };
    let proof = sign(MAC_SIGNING, &mac.to_prove().unwrap());
    let accepted = send(&mut macs_end, &mut phones_end, &mac.signed(sign(MAC_ADMIN, &to_sign), proof).unwrap());
    let Ok(ApprovalStep::Save(phones_copy)) = phone.receive(&accepted, &log) else { panic!() };
    let welcome = send(&mut phones_end, &mut macs_end, &phone.welcome(secrets()).unwrap());
    let Ok(JoiningStep::Save { log: macs_copy, .. }) = mac.receive(&welcome) else { panic!() };
    let done = send(&mut macs_end, &mut phones_end, &mac.done().unwrap());
    assert_eq!(phone.receive(&done, &phones_copy), Ok(ApprovalStep::Finished));
    assert_eq!(phones_copy, macs_copy);
}

fn send(from: &mut Channel, to: &mut Channel, message: &[u8]) -> Vec<u8> {
    to.open(&from.seal(message).unwrap()).unwrap().unwrap()
}

//! Two of an owner's devices, from connecting to holding the same log.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use std::{sync::Arc, time::Duration};

use bound_client::*;
use bound_domain::*;
use bound_lan::{Connection, Event, Me, Role, Session, SigningKey, Step};
use p256::ecdsa::{SigningKey as Key, signature::Signer as _};
use rand_core::UnwrapErr;

const PHONE: u8 = 1;
const MAC: u8 = 4;
const START: Duration = Duration::from_secs(100);

struct TestKey(Key);
impl SigningKey for TestKey {
    fn public(&self) -> PublicKey {
        PublicKey::from_compressed(self.0.verifying_key().to_sec1_point(true).as_bytes().try_into().unwrap()).unwrap()
    }
    fn sign(&self, message: &[u8]) -> Option<Signature> {
        let signature: p256::ecdsa::Signature = self.0.sign(message);
        Some(Signature(signature.to_bytes().into()))
    }
}
fn key(n: u8) -> TestKey {
    TestKey(Key::from_slice(&[n; 32]).unwrap())
}
fn id(first: u8) -> DeviceId {
    DeviceId::of(&key(first).public())
}
fn device(first: u8) -> NewDevice {
    NewDevice {
        signing_key: key(first).public(),
        agreement_key: key(first + 1).public(),
        admin_key: key(first + 2).public(),
        protection: KeyProtection::Hardware,
    }
}
fn rng() -> UnwrapErr<getrandom::SysRng> {
    UnwrapErr(getrandom::SysRng)
}
fn finish(pending: PendingChange, by: u8) -> IdentityLog {
    let signature = key(by + 2).sign(pending.to_sign()).unwrap();
    pending.finish(signature).unwrap()
}
/// A phone and a Mac.
fn start() -> (IdentityLog, Vec<OwnerSecret>) {
    let name = |text| DeviceName::new(text).unwrap();
    let new = NewIdentity::new(&device(PHONE), &name("Phone"), 100, &mut rng()).unwrap();
    let recovery = new.recovery;
    let log = finish(new.pending, PHONE);
    let (pending, secrets) = recover(&log, &recovery, &device(MAC), &name("Mac"), 200, &mut rng()).unwrap();
    (finish(pending, MAC), secrets)
}
fn me(first: u8, log: &IdentityLog, secrets: &[OwnerSecret]) -> Me {
    Me { id: id(first), log: log.clone(), secrets: secrets.to_vec(), people: vec![], key: Arc::new(key(first)) }
}

/// Passes messages on until both sides have nothing to say. Returns the other steps.
fn talk(sides: &mut [Session; 2], mut waiting: [Vec<Step>; 2]) -> [Vec<Step>; 2] {
    let mut done = [vec![], vec![]];
    while let Some(from) = waiting.iter().position(|steps| !steps.is_empty()) {
        match waiting[from].remove(0) {
            Step::Send(bytes) => {
                let more = sides[1 - from].received(&bytes, START);
                waiting[1 - from].extend(more);
            }
            other => done[from].push(other),
        }
    }
    done
}

/// Runs a connection from the phone to the Mac until both have nothing to say. Returns what each did.
fn run(phone: Me, mac: Me) -> ([Session; 2], [Vec<Step>; 2]) {
    let (phone, hello) = Session::new(Role::Connecting(0), phone, &mut rng(), START);
    let (mac, answer) = Session::new(Role::Listening, mac, &mut rng(), START);
    let (mut sides, mut waiting, mut done) = ([phone, mac], [hello, answer], [vec![], vec![]]);
    loop {
        let from = usize::from(waiting[0].is_empty());
        if waiting[from].is_empty() {
            return (sides, done);
        }
        match waiting[from].remove(0) {
            Step::Send(bytes) => {
                let more = sides[1 - from].received(&bytes, START);
                waiting[1 - from].extend(more);
            }
            other => {
                if matches!(other, Step::Save { .. }) {
                    let more = sides[from].saved();
                    waiting[from].extend(more);
                }
                done[from].push(other);
            }
        }
    }
}

#[test]
fn a_change_reaches_the_other_device_and_the_connection_stays_until_it_is_idle() {
    let (log, secrets) = start();
    let newer = finish(set_relay(&log, id(PHONE), Some(vec![1; 50]), 300), PHONE);
    let (mut sides, done) = run(me(PHONE, &newer, &secrets), me(MAC, &log, &secrets));
    assert_eq!(done[0], [Step::Synced(Synced::Ready), Step::OtherIsCurrent]);
    assert_eq!(done[1], [Step::Save { sealed_secrets: vec![] }, Step::Synced(Synced::Ready), Step::OtherIsCurrent]);
    assert_eq!(sides[1].log(), &newer);
    for (side, other) in sides.iter_mut().zip([MAC, PHONE]) {
        assert_eq!((side.other(), side.others_head()), (Some(id(other)), Some(newer.head())));
        assert_eq!(side.tick(START + Duration::from_secs(29)), []);
        assert_eq!(side.tick(START + Duration::from_secs(30)).last(), Some(&Step::Close));
        assert_eq!(side.received(b"more", START), []);
    }
}

#[test]
fn a_removed_device_is_told_and_disconnected() {
    let (log, mut secrets) = start();
    let old = secrets.clone();
    let (pending, secret) = remove_device(&log, id(PHONE), id(MAC), 300, &mut rng()).unwrap();
    secrets.push(secret);
    let (sides, done) = run(me(PHONE, &finish(pending, PHONE), &secrets), me(MAC, &log, &old));
    assert_eq!(done[0], [Step::Synced(Synced::OtherRemoved), Step::Close]);
    assert_eq!(done[1], [Step::Save { sealed_secrets: vec![] }, Step::Synced(Synced::ThisRemoved), Step::Close]);
    assert!(sides[1].log().active(&id(MAC)).is_none());
}

#[test]
fn a_silent_stranger_is_cut_off() {
    let (log, secrets) = start();
    let (mut mac, _) = Session::new(Role::Listening, me(MAC, &log, &secrets), &mut rng(), START);
    // Dribbling bytes doesn't help.
    assert_eq!(mac.received(&[24, 0], START + Duration::from_secs(9)), []);
    assert_eq!(mac.tick(START + Duration::from_secs(9)), []);
    assert_eq!(mac.tick(START + Duration::from_secs(10)), [Step::Close]);
}

#[test]
fn an_unknown_message_ends_it() {
    let (log, secrets) = start();
    // This phone speaks TLS but not the rest.
    let (mut phone, hello) = Connection::new(Role::Connecting(0), secrets.clone(), Arc::new(key(PHONE)), &mut rng());
    let (mut mac, answer) = Session::new(Role::Listening, me(MAC, &log, &secrets), &mut rng(), START);
    let mut to_mac: Vec<_> = hello.into_iter().filter_map(|e| if let Event::Send(bytes) = e { Some(bytes) } else { None }).collect();
    let mut to_phone: Vec<_> = answer;
    while !to_mac.is_empty() || !to_phone.is_empty() {
        for step in std::mem::take(&mut to_phone) {
            let Step::Send(bytes) = step else { panic!("{step:?}") };
            let events = phone.received(&bytes).unwrap();
            to_mac.extend(events.into_iter().filter_map(|e| if let Event::Send(bytes) = e { Some(bytes) } else { None }));
        }
        for bytes in std::mem::take(&mut to_mac) {
            to_phone.extend(mac.received(&bytes, START));
        }
    }
    let bytes = phone.send(99, b"?").unwrap();
    assert_eq!(mac.received(&bytes, START).last(), Some(&Step::Close));
}

#[test]
fn a_device_that_runs_out_of_prekeys_gets_more_once_per_connection() {
    let (log, secrets) = start();
    let (mut sides, _) = run(me(PHONE, &log, &secrets), me(MAC, &log, &secrets));
    let none = PrekeysLeft { one_time: 0, fallback: None };
    let asked = sides[0].say_prekeys_left(none);
    assert_eq!(talk(&mut sides, [asked, vec![]]), [vec![], vec![Step::TopUp]]);
    let made: Vec<_> = sides[1].make_prekeys(1_000_000, &mut rng()).iter().flat_map(|new| new.secrets.clone()).collect();
    assert_eq!(made.len(), BATCH_PREKEYS + 1);
    let sent = sides[1].send_prekeys();
    let [phone, mac] = talk(&mut sides, [vec![], sent]);
    let kept = phone.iter().flat_map(|step| if let Step::KeepPrekeys(batch) = step { batch.prekeys.clone() } else { panic!() });
    assert_eq!(kept.collect::<Vec<_>>(), made.iter().map(|secret| secret.public().unwrap()).collect::<Vec<_>>());
    assert!(mac.is_empty() && sides[1].send_prekeys().is_empty());

    // Asking again on the same connection would make keys without end.
    let again = sides[0].say_prekeys_left(none);
    assert_eq!(talk(&mut sides, [again, vec![]])[1], [Step::Close]);
}

#[test]
fn enough_prekeys_are_left_alone() {
    let (log, secrets) = start();
    let made = |left| {
        let (mut sides, _) = run(me(PHONE, &log, &secrets), me(MAC, &log, &secrets));
        let asked = sides[0].say_prekeys_left(left);
        talk(&mut sides, [asked, vec![]]);
        sides[1].make_prekeys(1_000_000, &mut rng()).iter().map(|new| new.is_fallback()).collect::<Vec<_>>()
    };
    assert_eq!(made(PrekeysLeft { one_time: 50, fallback: Some(1_000_000) }), []);
    assert_eq!(made(PrekeysLeft { one_time: 49, fallback: Some(1_000_000) }), [false]);
    assert_eq!(made(PrekeysLeft { one_time: 50, fallback: Some(1_000_000 - 7 * 86_400) }), [true]);
}

fn connected() -> [Session; 2] {
    let (log, secrets) = start();
    run(me(PHONE, &log, &secrets), me(MAC, &log, &secrets)).0
}
fn offer(n: u8) -> Offer {
    let preamble = Preamble {
        transfer: TransferId([n; 16]),
        sender: id(PHONE).into(),
        recipient: EntryHash([2; 32]),
        expires_at: 1,
        payload_bytes: 16,
        manifest_bytes: 5,
        part_bytes: 1024.try_into().unwrap(),
    };
    Offer { preamble, keys: vec![WrappedKey { device: id(MAC), prekey: PrekeyId([4; 16]), sealed: vec![9; 194] }], manifest: vec![0; 5] }
}
fn receipt(offer: &Offer) -> Vec<u8> {
    let (receipt, to_sign) = write_receipt(offer, id(MAC), Outcome::Delivered, 1);
    bound_wire::encode_signed_receipt(&receipt, &key(MAC).sign(&to_sign).unwrap())
}

#[test]
fn a_file_goes_over_chunk_by_chunk() {
    let (mut sides, offer) = (connected(), offer(1));
    let transfer = offer.preamble.transfer;
    let offered = sides[0].offer(&offer);
    assert_eq!(talk(&mut sides, [offered, vec![]]), [vec![], vec![Step::Offered(Box::new(offer.clone()))]]);
    let accepted = sides[1].accept(transfer, 3);
    assert_eq!(talk(&mut sides, [vec![], accepted]), [vec![Step::Accepted { transfer, first: 3 }], vec![]]);
    let largest = vec![7; (CHUNK_BYTES + CHUNK_OVERHEAD) as usize];
    for number in 3..5 {
        let sent = sides[0].chunk(number, &largest, START);
        assert_eq!(talk(&mut sides, [sent, vec![]])[1], [Step::Chunk { transfer, sealed: largest.clone() }]);
    }
    let signed = receipt(&offer);
    let sent = sides[1].receipt(transfer, &signed, false);
    assert_eq!(talk(&mut sides, [vec![], sent]), [vec![Step::Receipt { transfer, signed }], vec![]]);
    // Nothing more is expected.
    let sent = sides[0].chunk(5, &largest, START);
    assert_eq!(talk(&mut sides, [sent, vec![]])[1], [Step::Close]);
}

#[test]
fn a_long_file_keeps_the_connection_open() {
    let (mut sides, offer) = (connected(), offer(1));
    let offered = sides[0].offer(&offer);
    talk(&mut sides, [offered, vec![]]);
    let accepted = sides[1].accept(offer.preamble.transfer, 0);
    talk(&mut sides, [vec![], accepted]);
    let later = |seconds| START + Duration::from_secs(seconds);
    sides[0].chunk(0, &[1], later(25));
    assert_eq!(sides[0].tick(later(50)), []);
    assert_eq!(sides[0].tick(later(55)).last(), Some(&Step::Close));
}

#[test]
fn answers_without_a_question_end_it() {
    let transfer = TransferId([1; 16]);
    let attempts: [fn(&mut Session) -> Vec<Step>; 3] = [
        |mac| mac.accept(TransferId([1; 16]), 0),
        |mac| mac.receipt(TransferId([1; 16]), &receipt(&offer(1)), false),
        |mac| mac.chunk(0, &[1], START),
    ];
    for attempt in attempts {
        let mut sides = connected();
        let sent = attempt(&mut sides[1]);
        assert_eq!(talk(&mut sides, [vec![], sent])[0], [Step::Close]);
    }
    // A wrong number is refused too.
    let mut sides = connected();
    let offered = sides[0].offer(&offer(1));
    talk(&mut sides, [offered, vec![]]);
    let accepted = sides[1].accept(transfer, 0);
    talk(&mut sides, [vec![], accepted]);
    let sent = sides[0].chunk(1, &[1], START);
    assert_eq!(talk(&mut sides, [sent, vec![]])[1], [Step::Close]);
}

#[test]
fn either_side_can_stop() {
    let transfer = TransferId([1; 16]);
    let begin = || {
        let mut sides = connected();
        let offered = sides[0].offer(&offer(1));
        talk(&mut sides, [offered, vec![]]);
        let accepted = sides[1].accept(transfer, 0);
        talk(&mut sides, [vec![], accepted]);
        sides
    };
    let mut sides = begin();
    let cancelled = sides[0].cancel(transfer);
    assert_eq!(talk(&mut sides, [cancelled, vec![]])[1], [Step::Cancelled(transfer)]);
    assert_eq!(sides[1].receiving(), None);
    // It may have been saved already. Then the sender hears that.
    let sent = sides[1].receipt(transfer, &receipt(&offer(1)), false);
    assert!(matches!(talk(&mut sides, [vec![], sent])[0][..], [Step::Receipt { .. }]));

    let mut sides = begin();
    let sent = sides[1].receipt(transfer, &receipt(&offer(1)), true);
    let done = talk(&mut sides, [vec![], sent]);
    assert!(matches!(done[0][..], [Step::Receipt { .. }]) && done[1] == [Step::Close], "{done:?}");
}

#[test]
fn an_offer_waits_until_the_log_is_saved() {
    let (log, secrets) = start();
    let newer = finish(set_relay(&log, id(PHONE), Some(vec![1; 50]), 300), PHONE);
    let (phone, hello) = Session::new(Role::Connecting(0), me(PHONE, &newer, &secrets), &mut rng(), START);
    let (mac, answer) = Session::new(Role::Listening, me(MAC, &log, &secrets), &mut rng(), START);
    let mut sides = [phone, mac];
    let done = talk(&mut sides, [hello, answer]);
    assert_eq!(done, [vec![Step::Synced(Synced::Ready)], vec![Step::Save { sealed_secrets: vec![] }]]);
    let steps = [sides[0].offer(&offer(1)), sides[0].offer(&offer(2)), sides[0].cancel(TransferId([2; 16]))].concat();
    assert_eq!(talk(&mut sides, [steps, vec![]]), [vec![], vec![]]);
    let saved = sides[1].saved();
    let [_, told] = talk(&mut sides, [vec![], saved]);
    let [Step::Synced(Synced::Ready), Step::Offered(one), Step::Offered(two), Step::Cancelled(_), ..] = told.as_slice() else { panic!("{told:?}") };
    assert_eq!([&**one, &**two], [&offer(1), &offer(2)]);
}

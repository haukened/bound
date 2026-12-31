//! Two devices on one connection, and what others get to see.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use std::sync::Arc;

use bound_client::{Advertisement, recognize};
use bound_domain::{DeviceId, NearbyKey, OwnerSecret, PublicKey, Signature};
use bound_lan::*;
use p256::ecdsa::{SigningKey as Key, signature::Signer};
use rand_core::UnwrapErr;

const OLD: OwnerSecret = OwnerSecret([1; 32]);
const NEW: OwnerSecret = OwnerSecret([2; 32]);

/// A key in memory. `works` is false for one that's locked away.
struct TestKey {
    key: Key,
    works: bool,
}
impl SigningKey for TestKey {
    fn public(&self) -> PublicKey {
        PublicKey::from_compressed(self.key.verifying_key().to_sec1_point(true).as_bytes().try_into().unwrap()).unwrap()
    }
    fn sign(&self, message: &[u8]) -> Option<Signature> {
        let signature: p256::ecdsa::Signature = self.key.sign(message);
        self.works.then(|| Signature(signature.to_bytes().into()))
    }
}
fn key(n: u8) -> Arc<TestKey> {
    Arc::new(TestKey { key: Key::from_slice(&[n; 32]).unwrap(), works: true })
}
fn id(n: u8) -> DeviceId {
    DeviceId::of(&key(n).public())
}
fn side(role: Role, secrets: &[OwnerSecret], key: Arc<TestKey>) -> (Connection, Vec<Event>) {
    Connection::new(role, secrets.to_vec(), key, &mut UnwrapErr(getrandom::SysRng))
}

/// Passes bytes both ways, at most `size` at a time. Returns what else happened on each side, and
/// everything that crossed the network.
type Outcome = ([Vec<Event>; 2], Vec<u8>, Result<(), Broken>);
fn exchange(sides: &mut [Connection; 2], first: [Vec<Event>; 2], size: usize) -> Outcome {
    let (mut seen, mut wire) = ([vec![], vec![]], vec![]);
    let mut waiting = first.map(|events| events);
    loop {
        let from = if !waiting[0].is_empty() { 0 } else { 1 };
        if waiting[from].is_empty() {
            return (seen, wire, Ok(()));
        }
        match waiting[from].remove(0) {
            Event::Send(bytes) => {
                wire.extend_from_slice(&bytes);
                for part in bytes.chunks(size) {
                    match sides[1 - from].received(part) {
                        Ok(events) => waiting[1 - from].extend(events),
                        Err(broken) => return (seen, wire, Err(broken)),
                    }
                }
            }
            other => seen[from].push(other),
        }
    }
}
fn pair(phone: (Role, &[OwnerSecret]), mac: &[OwnerSecret], keys: [u8; 2], size: usize) -> ([Connection; 2], Outcome) {
    let (phone, hello) = side(phone.0, phone.1, key(keys[0]));
    let (mac, answer) = side(Role::Listening, mac, key(keys[1]));
    let mut sides = [phone, mac];
    let outcome = exchange(&mut sides, [hello, answer], size);
    (sides, outcome)
}

#[test]
fn both_sides_learn_who_the_other_is_and_can_talk() {
    for size in [1, 7, 100_000] {
        let (mut sides, (seen, _, result)) = pair((Role::Connecting(0), &[OLD]), &[OLD, NEW], [1, 2], size);
        assert_eq!((seen, result), ([vec![Event::Open(id(2))], vec![Event::Open(id(1))]], Ok(())));
        for from in [0, 1] {
            let bytes = sides[from].send(7, b"hello").unwrap();
            assert!(!bytes.windows(5).any(|w| w == b"hello"));
            assert_eq!(sides[1 - from].received(&bytes), Ok(vec![Event::Message { kind: 7, body: b"hello".into() }]));
        }
    }
}

#[test]
fn a_whole_chunk_fits_in_a_message_and_no_more() {
    let (mut sides, _) = pair((Role::Connecting(0), &[OLD]), &[OLD], [1, 2], 5000);
    let body: Vec<u8> = (0..MAX_BODY_BYTES).map(|n| n as u8).collect();
    let bytes = sides[0].send(7, &body).unwrap();
    let mut events = Vec::new();
    for part in bytes.chunks(65_536) {
        events.extend(sides[1].received(part).unwrap());
    }
    assert_eq!(events, [Event::Message { kind: 7, body }]);
    assert_eq!(sides[0].send(7, &[0; MAX_BODY_BYTES + 1]), Err(Broken));
}

#[test]
fn a_stranger_sees_no_key() {
    let (_, (seen, wire, result)) = pair((Role::Connecting(0), &[NEW]), &[OLD], [1, 2], 1000);
    assert_eq!((seen, result), ([vec![], vec![]], Err(Broken)));
    // Two nonces and one proof, and then nothing.
    assert_eq!(wire.len(), 3 * (5 + 32));

    // Even with the right secret, permanent keys are only sent encrypted.
    let (_, (_, wire, result)) = pair((Role::Connecting(0), &[OLD]), &[OLD], [1, 2], 1000);
    assert_eq!(result, Ok(()));
    for n in [1, 2] {
        let public = key(n).public().to_uncompressed();
        assert!(!wire.windows(32).any(|w| w == &public[1..33]));
    }
}

/// A removed device keeps the secret from before. Once that stopped counting, it's a stranger's.
#[test]
fn a_device_with_a_secret_that_stopped_counting_learns_nothing() {
    let now = 1_900_000_000;
    let name = Advertisement::new(&OLD, now, &mut UnwrapErr(getrandom::SysRng)).unwrap();
    for (counting, finds_out) in [([OLD, NEW].as_slice(), true), (&[NEW], false)] {
        assert_eq!(recognize(&name.0, counting, now).is_some(), finds_out);
        let (_, (seen, wire, result)) = pair((Role::Connecting(0), &[OLD]), counting, [9, 2], 1000);
        if finds_out {
            assert_eq!(seen[0], [Event::Open(id(2))]);
        } else {
            assert_eq!((seen, result), ([vec![], vec![]], Err(Broken)));
            assert_eq!(wire.len(), 3 * (5 + 32), "two nonces and its own proof");
        }
    }
}

/// Somebody in between can pass the proofs on, but can't make any.
#[test]
fn nobody_in_between_can_speak_tls_with_either_side() {
    for (role, people) in [(Role::Connecting(0), false), (Role::ToPerson(0), true)] {
        let secrets = || Secrets { own: if people { vec![] } else { vec![OLD] }, people: if people { vec![NearbyKey([7; 32])] } else { vec![] } };
        let side = |role, n| Connection::new(role, secrets(), key(n), &mut UnwrapErr(getrandom::SysRng));
        let bytes = |events: Vec<Event>| -> Vec<Vec<u8>> {
            events.into_iter().map(|event| if let Event::Send(bytes) = event { bytes } else { panic!("{event:?}") }).collect()
        };

        // Proofs that are passed on lead to an envelope that only the two can open.
        let ((mut phone, hello), (mut mac, answer)) = (side(role, 1), side(Role::Listening, 2));
        let proof = bytes(phone.received(&bytes(answer)[0]).unwrap());
        assert_eq!(mac.received(&bytes(hello)[0]), Ok(vec![]));
        let proof = bytes(mac.received(&proof[0]).unwrap());
        let sent = bytes(phone.received(&proof[0]).unwrap());
        assert_eq!(sent.len(), 1);
        assert_ne!(sent[0][2..4], [0x16, 3], "bare TLS");
        assert!(!sent[0].windows(7).any(|part| part == b"bound/2" || part == b"bound-p"));
        // The start of TLS, and enough after it that it would be a whole record.
        let own_hello = [&[0x16, 3, 1][..], &[0; 6000]].concat();
        assert_eq!(phone.received(&own_hello), Err(Broken));
        assert_eq!(mac.received(&own_hello), Err(Broken));

        // Making both sides look like an older version spoils the proofs.
        let ((mut phone, hello), (mut mac, answer)) = (side(role, 1), side(Role::Listening, 2));
        let older = |events| {
            let mut hello = bytes(events).remove(0);
            *hello.last_mut().unwrap() ^= 1;
            hello
        };
        let proof = bytes(phone.received(&older(answer)).unwrap());
        mac.received(&older(hello)).unwrap();
        assert_eq!(mac.received(&proof[0]), Err(Broken));
    }
}

#[test]
fn an_impostor_on_the_listening_side_is_refused() {
    // It answers with a different secret than the one its name was made with.
    let (mut phone, _) = side(Role::Connecting(0), &[OLD, NEW], key(1));
    let (mut other, answer) = side(Role::Connecting(1), &[OLD, NEW], key(2));
    let Event::Send(nonce) = &answer[0] else { panic!() };
    phone.received(nonce).unwrap();
    assert_eq!(phone.received(nonce), Err(Broken), "a second nonce");
    assert_eq!(phone.received(b""), Err(Broken), "closed for good");
    assert_eq!(other.received(&[25, 0, 0, 0, 32]).map(|e| e.len()), Ok(0));
    assert_eq!(other.received(&[0; 32]), Err(Broken), "a wrong proof");
}

#[test]
fn changed_bytes_and_a_locked_key_end_it() {
    let (mut sides, _) = pair((Role::Connecting(0), &[OLD]), &[OLD], [1, 2], 1000);
    let mut bytes = sides[0].send(7, b"hello").unwrap();
    *bytes.last_mut().unwrap() ^= 1;
    assert_eq!(sides[1].received(&bytes), Err(Broken));

    let locked = Arc::new(TestKey { key: Key::from_slice(&[2; 32]).unwrap(), works: false });
    let (phone, hello) = side(Role::Connecting(0), &[OLD], key(1));
    let (mac, answer) = side(Role::Listening, &[OLD], locked);
    assert_eq!(exchange(&mut [phone, mac], [hello, answer], 1000).2, Err(Broken));
}

#[test]
fn a_device_does_not_talk_to_itself() {
    let (_, (seen, _, result)) = pair((Role::Connecting(0), &[OLD]), &[OLD], [1, 1], 1000);
    assert_eq!((seen, result), ([vec![], vec![]], Err(Broken)));
}

#[test]
fn nothing_can_be_sent_before_it_is_open_or_after_it_closed() {
    let (mut phone, _) = side(Role::Connecting(0), &[OLD], key(1));
    assert_eq!(phone.send(1, b""), Err(Broken));
    let (mut sides, _) = pair((Role::Connecting(0), &[OLD]), &[OLD], [1, 2], 1000);
    assert!(!sides[0].close().is_empty());
    assert_eq!(sides[0].send(1, b""), Err(Broken));
}

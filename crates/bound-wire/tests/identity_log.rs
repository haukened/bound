//! The identity log's rules, tested through the wire format with real signatures.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use bound_domain::*;
use bound_wire::*;
use ml_dsa::{
    MlDsa65, SigningKey,
    signature::{Keypair as _, Signer as _},
};
use std::sync::OnceLock;

/// Test keys come from one number, so the same test always produces the same bytes.
fn key(n: u8) -> &'static SigningKey<MlDsa65> {
    static KEYS: [OnceLock<SigningKey<MlDsa65>>; 256] = [const { OnceLock::new() }; 256];
    KEYS[usize::from(n)].get_or_init(|| SigningKey::from_seed(&[n; 32].into()))
}
fn public(n: u8) -> VerifyingKey {
    VerifyingKey::new(&key(n).verifying_key().encode()).unwrap()
}
fn sign_with(n: u8, bytes: &[u8]) -> Signature {
    Signature::new(&key(n).sign(bytes).encode()).unwrap()
}

/// Nothing is encrypted here, so nobody needs to know how to open what's for these keys. They only have to be
/// valid: numbers that ML-KEM knows, and any point.
fn sealing(n: u8) -> SealingKey {
    sealing_from(n, n)
}
fn sealing_from(ml_kem: u8, p256: u8) -> SealingKey {
    // About every second number is the x coordinate of a point.
    let point = |last| {
        let mut compressed = [0; 33];
        (compressed[0], compressed[1], compressed[32]) = (2, p256, last);
        CodeKey::from_compressed(compressed).ok()
    };
    let point = (0..=255).find_map(point).unwrap().to_uncompressed();
    SealingKey::new(&[&[ml_kem, 0, 0].repeat(384)[..], &[ml_kem; 32], &point].concat()).unwrap()
}

/// Device `n` has keys 3n, 3n+1 and 3n+2.
fn device(n: u8) -> Device {
    Device {
        signing_key: public(3 * n),
        agreement_key: sealing(3 * n + 1),
        admin_key: public(3 * n + 2),
        protection: KeyProtection::Hardware,
        sealed_name: vec![n; 40],
    }
}

#[derive(Clone, Copy)]
enum By {
    Dev(u8),
    /// The recovery key made from this number.
    Rec(u8),
    /// The same, as the one that an entry brings.
    New(u8),
    /// A new device, with its signing key.
    Own(u8),
}
use By::*;

const REC: u8 = 200;
const NEW_REC: u8 = 201;

/// A new device that signs also proves its signing key.
fn sign(content: EntryContent, by: &[By]) -> Entry {
    let mut by = by.to_vec();
    if let Change::Create { device: new, .. } | Change::Enroll { device: new, .. } = &content.change {
        let own = by.iter().find_map(|b| if let Dev(n) = b { (device(*n).id() == new.id()).then_some(Own(*n)) } else { None });
        by.extend(own);
    }
    sign_only(content, &by)
}
fn sign_only(content: EntryContent, by: &[By]) -> Entry {
    let unsigned = UnsignedEntry::new(content);
    let signatures = by
        .iter()
        .map(|b| {
            let (by, key) = match b {
                Dev(n) => (Signer::Device(device(*n).id()), 3 * n + 2),
                Rec(n) => (Signer::Recovery, *n),
                New(n) => (Signer::NewRecovery, *n),
                Own(n) => return Signed { by: Signer::NewDevice, signature: sign_with(3 * n, &unsigned.device_to_sign()) },
            };
            Signed { by, signature: sign_with(key, unsigned.signed_bytes()) }
        })
        .collect();
    unsigned.with_signatures(signatures)
}

fn next(log: &IdentityLog, mut change: Change, by: &[By]) -> Entry {
    if let Change::Revoke { device, sealed_secrets } = &mut change
        && sealed_secrets.is_empty()
    {
        *sealed_secrets = log.readers_without(device).map(|to| SealedSecret { to, sealed: vec![9; 1201] }).collect();
    }
    if let Change::ReplaceRecoveryKey { sealed_secrets, .. } = &mut change
        && sealed_secrets.is_empty()
    {
        *sealed_secrets = vec![8; 1201 + 32 * log.secret_number(log.entries().len())];
    }
    let sequence = log.entries().len() as u64;
    sign(EntryContent { sequence, previous: log.head(), claimed_time: 1_800_000_000 + sequence, change }, by)
}

fn create(n: u8) -> Entry {
    let change = Change::Create { device: device(n), recovery: recovery(REC), sealed_secrets: vec![8; 1201] };
    sign(EntryContent { sequence: 0, previous: EntryHash::NONE, claimed_time: 1_800_000_000, change }, &[Dev(n), Rec(REC)])
}

/// Recovery key `n` signs with key n, and opens secrets with key n + 10.
fn recovery(n: u8) -> RecoveryKeys {
    RecoveryKeys { signing_key: public(n), agreement_key: sealing(n + 10) }
}

fn enroll(n: u8) -> Change {
    Change::Enroll { device: device(n), policy: Policy::UNRESTRICTED }
}
/// Without readers, which [`next`] fills in.
fn revoke(n: u8) -> Change {
    Change::Revoke { device: device(n).id(), sealed_secrets: vec![] }
}
fn restrict(n: u8) -> Change {
    Change::SetPolicy { device: device(n).id(), policy: Policy { may_use_relay: false, ..Policy::UNRESTRICTED } }
}
fn replace_recovery() -> Change {
    Change::ReplaceRecoveryKey { recovery: recovery(NEW_REC), sealed_secrets: vec![] }
}

/// Device 1, plus each step in turn.
fn log(steps: &[(Change, &[By])]) -> IdentityLog {
    let mut log = IdentityLog::start(create(1)).unwrap();
    for (change, by) in steps {
        log = with(&log, change.clone(), by);
    }
    log
}
fn with(log: &IdentityLog, change: Change, by: &[By]) -> IdentityLog {
    let mut log = log.clone();
    log.append(next(&log, change, by)).unwrap();
    log
}
fn two_devices() -> IdentityLog {
    log(&[(enroll(2), &[Dev(1), Dev(2)])])
}

#[track_caller]
fn rejects(log: &IdentityLog, change: Change, by: &[By], why: RejectedEntry) {
    let mut copy = log.clone();
    assert_eq!(copy.append(next(log, change, by)), Err(why));
    assert_eq!(&copy, log, "a rejected entry must change nothing");
}

#[test]
fn devices_join_change_and_leave() {
    let log = two_devices();
    assert!(log.active(&device(2).id()).is_some());
    assert_eq!(log.active(&device(2).id()).unwrap().claimed_added, 1_800_000_001);
    let log = with(&log, restrict(2), &[Dev(1)]);
    assert!(log.active(&device(2).id()).unwrap().policy.is_restricted());
    let log = with(&log, revoke(2), &[Dev(1)]);
    assert!(log.active(&device(2).id()).is_none());
    assert_eq!(log.devices().count(), 2, "removed devices stay visible");
}

#[test]
fn recovery_key_replaces_every_device() {
    let log = log(&[(enroll(3), &[Rec(REC), Dev(3)]), (revoke(1), &[Rec(REC)]), (restrict(3), &[Rec(REC)])]);
    assert!(log.active(&device(3).id()).is_some() && log.active(&device(1).id()).is_none());
}

#[test]
fn changes_need_the_right_signers() {
    use RejectedEntry::*;
    let log = two_devices();
    rejects(&log, enroll(3), &[Dev(1)], WrongSigners); // the new device didn't agree
    rejects(&log, enroll(3), &[Dev(3)], WrongSigners); // nobody approved
    rejects(&log, enroll(3), &[Dev(4), Dev(3)], InactiveSigner);
    rejects(&log, enroll(3), &[Rec(NEW_REC), Dev(3)], BadSignature);
    rejects(&log, revoke(2), &[], WrongSigners);
    rejects(&log, revoke(2), &[Dev(1), Dev(2)], WrongSigners); // one too many
    rejects(&log, revoke(2), &[Dev(1), Dev(1)], WrongSigners);
    rejects(&log, revoke(3), &[Dev(1)], NoSuchDevice);
    rejects(&log, restrict(2), &[Rec(NEW_REC)], BadSignature);
    rejects(&log, replace_recovery(), &[Dev(1)], WrongSigners);
    rejects(&log, replace_recovery(), &[Rec(REC), New(NEW_REC)], WrongSigners);
    // Nobody can pass off a key that they don't have.
    rejects(&log, replace_recovery(), &[Dev(1), Rec(REC)], WrongSigners);
    rejects(&log, replace_recovery(), &[Dev(1), Rec(REC), New(REC)], BadSignature);
    rejects(&log, replace_recovery(), &[Dev(1), Rec(NEW_REC), New(NEW_REC)], BadSignature);
}

#[test]
fn removed_and_restricted_devices_lose_their_powers() {
    use RejectedEntry::*;
    let removed = with(&two_devices(), revoke(2), &[Dev(1)]);
    rejects(&removed, revoke(1), &[Dev(2)], InactiveSigner);
    rejects(&removed, revoke(2), &[Dev(1)], NoSuchDevice);
    rejects(&removed, enroll(2), &[Dev(1), Dev(2)], KeyReused); // needs new keys

    let restricted = with(&two_devices(), restrict(2), &[Dev(1)]);
    let lift = Change::SetPolicy { device: device(2).id(), policy: Policy::UNRESTRICTED };
    rejects(&restricted, lift, &[Dev(2)], RestrictedSigner);
    rejects(&restricted, enroll(3), &[Dev(2), Dev(3)], RestrictedSigner);
    rejects(&restricted, revoke(1), &[Dev(2)], RestrictedSigner);
    rejects(&restricted, Change::SetRelay { sealed_relay: None }, &[Dev(2)], RestrictedSigner);
}

#[test]
fn old_recovery_key_stops_working() {
    let log = with(&two_devices(), replace_recovery(), &[Dev(1), Rec(REC), New(NEW_REC)]);
    assert_eq!(*log.recovery(), recovery(NEW_REC));
    rejects(&log, revoke(1), &[Rec(REC)], RejectedEntry::BadSignature);
    with(&log, revoke(1), &[Rec(NEW_REC)]);
    let back = Change::ReplaceRecoveryKey { recovery: recovery(REC), sealed_secrets: vec![] };
    rejects(&log, back, &[Dev(1), Rec(NEW_REC), New(REC)], RejectedEntry::KeyReused);
}

#[test]
fn a_removal_gives_the_new_secret_to_everyone_who_stays() {
    let log = with(&two_devices(), enroll(3), &[Dev(1), Dev(3)]);
    let good = next(&log, revoke(2), &[Dev(1)]);
    let Change::Revoke { sealed_secrets: good, .. } = &good.content().change else { panic!() };
    assert_eq!(good.len(), 3, "devices 1 and 3, and the recovery key");
    let removed = SealedSecret { to: Signer::Device(device(2).id()), sealed: vec![] };
    let wrong = [
        good[..2].to_vec(),
        good[1..].to_vec(),
        [good.clone(), vec![removed.clone()]].concat(),
        [vec![removed], good[1..].to_vec()].concat(),
        [good.clone(), good[..1].to_vec()].concat(),
        good.iter().rev().cloned().collect(),
    ];
    for sealed_secrets in wrong {
        let change = Change::Revoke { device: device(2).id(), sealed_secrets };
        rejects(&log, change, &[Dev(1)], RejectedEntry::WrongReaders);
    }
    let after = with(&log, revoke(2), &[Dev(1)]);
    assert_eq!([0, 3, 4].map(|at| after.secret_number(at)), [0, 0, 1]);
}

/// The other point with the same x coordinate. Whoever has the private key of one has that of both.
fn mirrored(key: &SealingKey) -> SealingKey {
    let (ml_kem, point) = key.as_bytes().split_at(1184);
    let mut compressed = [3; 33];
    compressed[1..].copy_from_slice(&point[1..33]);
    let mirrored = CodeKey::from_compressed(compressed).unwrap().to_uncompressed();
    assert_ne!(mirrored.as_slice(), point);
    SealingKey::new(&[ml_kem, &mirrored].concat()).unwrap()
}

#[test]
fn keys_cannot_be_shared_between_roles_or_devices() {
    let log = two_devices();
    for spoil in [
        |d: &mut Device| d.admin_key = d.signing_key.clone(),
        |d: &mut Device| d.agreement_key = device(1).agreement_key,
        |d: &mut Device| d.agreement_key = sealing_from(4, 100),
        |d: &mut Device| d.agreement_key = sealing_from(100, 4),
        |d: &mut Device| d.agreement_key = mirrored(&sealing_from(100, 4)),
        |d: &mut Device| d.agreement_key = sealing_from(100, REC + 10),
        |d: &mut Device| d.admin_key = device(1).admin_key,
        |d: &mut Device| d.admin_key = public(REC),
        |d: &mut Device| d.agreement_key = sealing(REC + 10),
    ] {
        let mut d = device(3);
        spoil(&mut d);
        rejects(&log, Change::Enroll { device: d, policy: Policy::UNRESTRICTED }, &[Dev(1), Dev(3)], RejectedEntry::KeyReused);
    }
}

#[test]
fn a_removed_device_needs_new_keys_to_return() {
    let log = with(&two_devices(), revoke(2), &[Dev(1)]);
    for agreement_key in [sealing(7), sealing_from(7, 100), sealing_from(100, 7)] {
        let back = Device { agreement_key, ..device(3) };
        rejects(&log, Change::Enroll { device: back, policy: Policy::UNRESTRICTED }, &[Dev(1), Dev(3)], RejectedEntry::KeyReused);
    }
    with(&log, enroll(3), &[Dev(1), Dev(3)]);
}

#[test]
fn sealed_secrets_have_the_length_for_their_number() {
    let log = with(&two_devices(), revoke(2), &[Dev(1)]);
    for length in [0, 1200, 1201, 1201 + 31, 1201 + 64, 40_000] {
        let change = Change::ReplaceRecoveryKey { recovery: recovery(NEW_REC), sealed_secrets: vec![8; length] };
        let mut content = next(&log, replace_recovery(), &[]).content().clone();
        content.change = change;
        let entry = sign(content, &[Dev(1), Rec(REC), New(NEW_REC)]);
        assert_eq!(log.clone().append(entry), Err(RejectedEntry::WrongSecrets), "{length}");
    }
    with(&log, replace_recovery(), &[Dev(1), Rec(REC), New(NEW_REC)]);

    for length in [0, 1200, 1202] {
        let sealed_secrets = log.readers_without(&device(1).id()).map(|to| SealedSecret { to, sealed: vec![9; length] }).collect();
        rejects(&log, Change::Revoke { device: device(1).id(), sealed_secrets }, &[Rec(REC)], RejectedEntry::WrongSecrets);
    }
    let mut first = create(1).content().clone();
    let Change::Create { sealed_secrets, .. } = &mut first.change else { panic!() };
    sealed_secrets.extend([8; 32]);
    assert_eq!(IdentityLog::start(sign(first, &[Dev(1), Rec(REC)])), Err(RejectedEntry::WrongSecrets));
}

/// Otherwise somebody could fill a log up to its limit in bytes, and the owner couldn't remove them.
#[test]
fn every_log_that_the_rules_allow_has_room() {
    // Each kind of entry at its largest. The recovery key's signatures take a little less than
    // a device's.
    let signed = |change, signatures: usize| {
        let content = EntryContent { sequence: 255, previous: EntryHash::NONE, claimed_time: u64::MAX, change };
        let signed = Signed { by: Signer::Device(device(1).id()), signature: sign_with(1, b"") };
        let entry = UnsignedEntry::new(content).with_signatures(vec![signed; signatures]);
        let encoded = encode_entry(&entry).len();
        assert!(encoded <= entry.size() && entry.size() < encoded + 64 && encoded <= MAX_ENTRY_BYTES, "{encoded}");
        entry.size()
    };
    let largest = || Device { sealed_name: vec![1; 512], ..device(1) };
    let secret = |n| SealedSecret { to: Signer::Device(device(n).id()), sealed: vec![9; 1201] };
    let first = signed(Change::Create { device: largest(), recovery: recovery(REC), sealed_secrets: vec![8; 1201] }, 3);
    let addition = signed(Change::Enroll { device: largest(), policy: Policy::UNRESTRICTED }, 3);
    // From this many devices to one less. That leaves as many readers, with the recovery key.
    let removal: Vec<_> = (0..=32).map(|n| signed(Change::Revoke { device: device(1).id(), sealed_secrets: vec![secret(2); n] }, 1)).collect();
    let relay = signed(Change::SetRelay { sealed_relay: Some(vec![1; 512]) }, 1);

    // The largest log for each number of devices, whoever signs. Every entry could
    // replace the recovery key after as many removals as there are entries before it, so real ones are smaller.
    let mut largest: Vec<Option<usize>> = vec![None; 33];
    largest[1] = Some(first);
    for removed in 0..MAX_LOG_ENTRIES - 1 {
        let replaced = signed(Change::ReplaceRecoveryKey { recovery: recovery(REC), sealed_secrets: vec![8; 1201 + 32 * removed] }, 3);
        largest = (0..=32)
            .map(|devices: usize| {
                let added = devices.checked_sub(1).and_then(|before| largest[before]).map(|size| size + addition);
                let removed = largest.get(devices + 1).copied().flatten().map(|size| size + removal[devices + 1]);
                let same = largest[devices].map(|size| size + replaced.max(relay));
                added.max(removed).max(same)
            })
            .collect();
    }
    let largest = largest.into_iter().flatten().max().unwrap();
    assert!(largest < MAX_LOG_BYTES, "{largest}");
    println!("The largest log takes {largest} bytes.");
}

#[test]
fn a_log_that_gets_too_long_is_refused() {
    // Not one that can be decoded, as it only allows short names.
    let long = Device { sealed_name: vec![1; MAX_LOG_BYTES], ..device(3) };
    rejects(&two_devices(), Change::Enroll { device: long, policy: Policy::UNRESTRICTED }, &[Dev(1), Dev(3)], RejectedEntry::Full);
}

#[test]
fn entries_must_continue_the_log() {
    let log = two_devices();
    let mut skipped = next(&log, revoke(2), &[Dev(1)]).content().clone();
    skipped.sequence += 1;
    assert_eq!(log.clone().append(sign(skipped, &[Dev(1)])), Err(RejectedEntry::WrongSequence));
    let mut elsewhere = next(&log, revoke(2), &[Dev(1)]).content().clone();
    elsewhere.previous = log.id();
    assert_eq!(log.clone().append(sign(elsewhere, &[Dev(1)])), Err(RejectedEntry::WrongPrevious));
    let second_create = Change::Create { device: device(5), recovery: recovery(NEW_REC), sealed_secrets: vec![] };
    rejects(&log, second_create, &[Dev(5), Rec(NEW_REC)], RejectedEntry::MisplacedCreate);
    assert_eq!(IdentityLog::from_entries([]), Err(RejectedLog::Empty));
    assert_eq!(IdentityLog::from_entries(log.entries()[1..].iter().cloned()), Err(RejectedLog::Entry(0, RejectedEntry::MisplacedCreate)));
}

/// Merges both ways round and returns what happened to each side.
fn merge(a: &IdentityLog, b: &IdentityLog) -> [(MergeOutcome, IdentityLog); 2] {
    [(a, b), (b, a)].map(|(ours, theirs)| {
        let mut ours = ours.clone();
        (ours.merge(theirs), ours)
    })
}

#[test]
fn a_copy_is_checked_from_where_it_differs() {
    let ours = with(&two_devices(), restrict(2), &[Dev(1)]);
    let longer = with(&ours, revoke(2), &[Dev(1)]);
    let other = with(&two_devices(), revoke(2), &[Rec(REC)]);
    for theirs in [&longer, &other] {
        for after in 0..=2 {
            assert_eq!(ours.branch(after, theirs.entries()[after..].iter().cloned()).as_ref(), Ok(theirs));
        }
    }
    assert_eq!(ours.branch(3, []), Ok(ours.clone()));
    assert_eq!(ours.branch(0, []), Err(RejectedLog::Empty));
    assert_eq!(ours.branch(4, []), Err(RejectedLog::Entry(4, RejectedEntry::WrongSequence)));
    // Everything that isn't here with the same signatures is checked.
    for at in 0..longer.entries().len() {
        let mut entries = longer.entries().to_vec();
        let mut signatures = entries[at].signatures().to_vec();
        signatures[0].signature = sign_with(1, b"something else");
        entries[at] = UnsignedEntry::new(entries[at].content().clone()).with_signatures(signatures);
        assert_eq!(ours.branch(0, entries), Err(RejectedLog::Entry(at, RejectedEntry::BadSignature)));
    }
    // Known entries after one that's missing don't fit.
    let gap = [ours.entries()[0].clone(), ours.entries()[2].clone()];
    assert_eq!(ours.branch(0, gap), Err(RejectedLog::Entry(1, RejectedEntry::WrongSequence)));
}

#[test]
fn a_newer_copy_extends_an_older_one() {
    use MergeOutcome::*;
    let old = two_devices();
    let new = with(&old, revoke(2), &[Dev(1)]);
    assert_eq!(merge(&old, &new), [(Extended, new.clone()), (Unchanged, new.clone())]);
    assert_eq!(new.clone().merge(&new), Unchanged);
}

#[test]
fn two_devices_disagreeing_is_a_conflict() {
    use MergeOutcome::*;
    let base = two_devices();
    let a = with(&base, revoke(2), &[Dev(1)]);
    let b = with(&base, revoke(1), &[Dev(2)]);
    assert_eq!(merge(&a, &b), [(Conflict, a.clone()), (Conflict, b.clone())]);
    // The recovery key settles it, from the last point both agree on.
    let settled = with(&a.first(2).unwrap(), revoke(2), &[Rec(REC)]);
    assert_eq!(merge(&b, &settled), [(Replaced, settled.clone()), (KeptOurs, settled.clone())]);
}

#[test]
fn signing_the_same_change_again_is_not_a_conflict() {
    let base = two_devices();
    let a = with(&base, revoke(2), &[Dev(1)]);
    let content = a.entries()[2].content().clone();
    let unsigned = UnsignedEntry::new(content);
    // Hardware mixes randomness into every signature, so signing twice gives different bytes.
    let signature = key(5).expanded_key().sign_internal(&[&[0, 0], unsigned.signed_bytes()], &[1; 32].into());
    let signature = Signature::new(&signature.encode()).unwrap();
    let mut b = base.clone();
    b.append(unsigned.with_signatures(vec![Signed { by: Signer::Device(device(1).id()), signature }])).unwrap();
    assert_ne!(a, b);
    assert_eq!(a.clone().merge(&b), MergeOutcome::Unchanged);
}

#[test]
fn a_replaced_recovery_key_cannot_undo_its_replacement() {
    use MergeOutcome::*;
    let base = two_devices();
    let replaced = with(&base, replace_recovery(), &[Dev(1), Rec(REC), New(NEW_REC)]);
    let thief = with(&base, revoke(1), &[Rec(REC)]);
    let mut ours = replaced.clone();
    assert_eq!(ours.merge(&thief), KeptOurs);
    assert_eq!(ours, replaced);
    // Someone who only saw the thief's branch must stop rather than pick a side.
    assert_eq!(thief.clone().merge(&replaced), Conflict);
}

#[test]
fn a_recovery_entry_does_not_carry_a_thiefs_entries_with_it() {
    let base = two_devices();
    let ours = with(&base, revoke(2), &[Dev(1)]);
    let theirs = with(&with(&base, enroll(3), &[Dev(2), Dev(3)]), revoke(1), &[Rec(REC)]);
    for (outcome, _) in merge(&ours, &theirs) {
        assert_eq!(outcome, MergeOutcome::Conflict);
    }
}

#[test]
fn different_people_never_merge() {
    let other = IdentityLog::start(create(7)).unwrap();
    assert_eq!(two_devices().merge(&other), MergeOutcome::DifferentIdentity);
}

fn every_kind() -> IdentityLog {
    log(&[
        (enroll(2), &[Dev(1), Dev(2)]),
        (restrict(2), &[Dev(1)]),
        (Change::SetRelay { sealed_relay: Some(vec![7; 80]) }, &[Dev(1)]),
        (Change::SetRelay { sealed_relay: None }, &[Dev(1)]),
        (replace_recovery(), &[Dev(1), Rec(REC), New(NEW_REC)]),
        (revoke(2), &[Rec(NEW_REC)]),
    ])
}

#[test]
fn logs_survive_encoding() {
    let log = every_kind();
    let bytes = encode_log(log.entries());
    assert_eq!(IdentityLog::from_entries(decode_log(&bytes).unwrap()).unwrap(), log);
}

#[test]
fn no_changed_or_shortened_entry_is_accepted() {
    let log = every_kind();
    let last = log.entries().len() - 1;
    for (i, entry) in log.entries().iter().enumerate() {
        let bytes = encode_entry(entry);
        for cut in 0..bytes.len() {
            assert!(decode_entry(&bytes[..cut]).is_err());
        }
        assert!(decode_entry(&[&bytes[..], &[0]].concat()).is_err());
        // Verifying is slow, so entries past the first two try every third byte.
        let step = if i < 2 { 1 } else { 3 };
        std::thread::scope(|threads| {
            for first in 0..4 {
                let (log, bytes) = (&log, &bytes);
                threads.spawn(move || {
                    for at in (first * step..bytes.len()).step_by(4 * step) {
                        let mut changed = bytes.clone();
                        changed[at] ^= 1;
                        let Ok(changed) = decode_entry(&changed) else { continue };
                        let mut entries = log.entries()[..=i].to_vec();
                        entries[i] = changed;
                        assert!(IdentityLog::from_entries(entries).is_err(), "entry {i} of {last} accepted with byte {at} changed");
                    }
                });
            }
        });
    }
}

#[test]
fn only_one_encoding_is_accepted() {
    let bytes = encode_entry(&create(1));
    // The version, written in two bytes instead of one: 02 becomes 18 02.
    assert_eq!(bytes[..3], [0x82, 0x86, 2]);
    let longer = [&bytes[..2], &[0x18, 2], &bytes[3..]].concat();
    assert_eq!(decode_entry(&longer), Err(Malformed::NotCanonical));
    for other in [1, 3] {
        let mut changed = bytes.clone();
        changed[2] = other;
        assert_eq!(decode_entry(&changed), Err(Malformed::UnknownVersion));
    }
    assert_eq!(decode_entry(&vec![0; MAX_ENTRY_BYTES + 1]), Err(Malformed::TooLarge));
    // Claims 4 billion entries without having any.
    assert_eq!(decode_log(&[0x9a, 0xff, 0xff, 0xff, 0xff]), Err(Malformed::TooLarge));
}

/// Every implementation must give these results. After a deliberate format change, run with
/// BOUND_WRITE_VECTORS=1 to write them again.
#[test]
fn a_new_device_proves_its_signing_key() {
    use RejectedEntry::*;
    let log = two_devices();
    let content = next(&log, enroll(3), &[Dev(1)]).content().clone();
    let add = |entry: Entry| log.clone().append(entry);
    for (by, answer) in [
        (&[Dev(1), Dev(3), Own(3)][..], Ok(())),
        (&[Rec(REC), Own(3), Dev(3)], Ok(())),
        (&[Dev(1), Dev(3)], Err(WrongSigners)),
        (&[Rec(REC), Dev(3)], Err(WrongSigners)),
        (&[Dev(1), Own(3)], Err(WrongSigners)),
        (&[Dev(1), Dev(3), Own(3), Own(3)], Err(WrongSigners)),
        (&[Dev(1), Dev(3), Own(4)], Err(BadSignature)),
    ] {
        assert_eq!(add(sign_only(content.clone(), by)), answer);
    }
    // What the others sign isn't enough.
    let both = sign_only(content.clone(), &[Dev(1), Dev(3)]);
    let unlabelled = Signed { by: Signer::NewDevice, signature: sign_with(9, both.signed_bytes()) };
    let signatures = [both.signatures(), &[unlabelled]].concat();
    assert_eq!(add(UnsignedEntry::new(content).with_signatures(signatures)), Err(BadSignature));
    // It says nothing in other entries.
    let removal = next(&log, revoke(2), &[Dev(1)]).content().clone();
    assert_eq!(add(sign_only(removal, &[Dev(1), Own(1)])), Err(WrongSigners));

    let first = create(1).content().clone();
    for (by, why) in [(&[Dev(1), Rec(REC)][..], WrongSigners), (&[Dev(1), Rec(REC), Own(2)], BadSignature)] {
        assert_eq!(IdentityLog::start(sign_only(first.clone(), by)).err(), Some(why));
    }
}

#[test]
fn shared_vectors_match() {
    let base = two_devices();
    let unapproved = next(&base, enroll(3), &[Dev(3)]);
    let approved = next(&base, enroll(3), &[]).content().clone();
    let unproved = sign_only(approved.clone(), &[Dev(1), Dev(3)]);
    let other_key = sign_only(approved, &[Dev(1), Dev(3), Own(4)]);
    let fewer = with(&base, revoke(2), &[Dev(1)]);
    let replaced = |log: &IdentityLog, length| {
        let change = Change::ReplaceRecoveryKey { recovery: recovery(NEW_REC), sealed_secrets: vec![8; length] };
        next(log, change, &[Dev(1), Rec(REC), New(NEW_REC)])
    };
    let (too_few, too_many) = (replaced(&fewer, 1201), replaced(&base, 1201 + 32));
    let half = Device { agreement_key: sealing_from(10, 7), ..device(3) };
    let half = next(&base, Change::Enroll { device: half, policy: Policy::UNRESTRICTED }, &[Dev(1), Dev(3)]);
    let forged = next(&base, revoke(2), &[Rec(NEW_REC)]);
    let restricted = with(&base, restrict(2), &[Dev(1)]);
    let lifted = next(&restricted, Change::SetPolicy { device: device(2).id(), policy: Policy::UNRESTRICTED }, &[Dev(2)]);
    let add = |log: &IdentityLog, e: Entry| [log.entries(), &[e]].concat();
    let every = every_kind();
    let mut swapped = every.entries().to_vec();
    swapped.swap(1, 2);
    let good = encode_log(base.entries());
    // The log and its first entry are lists, and so is the entry's content, which starts with its version.
    let mut newer = good.clone();
    assert_eq!(newer[..4], [0x82, 0x82, 0x86, 2]);
    newer[3] = 3;
    let mut older = good.clone();
    older[3] = 1;
    let full = (3..=MAX_DEVICES as u8).fold(two_devices(), |log, n| with(&log, enroll(n), &[Dev(1), Dev(n)]));
    let newcomer = MAX_DEVICES as u8 + 1;
    let one_more = |by| add(&full, next(&full, enroll(newcomer), &[by, Dev(newcomer)]));
    let short = base.readers_without(&device(2).id()).map(|to| SealedSecret { to, sealed: vec![9; 1200] }).collect();
    let short = next(&base, Change::Revoke { device: device(2).id(), sealed_secrets: short }, &[Dev(1)]);
    let logs = [
        ("every kind of entry", every.entries().to_vec()),
        ("enrollment nobody approved", add(&base, unapproved)),
        ("new device without proof of its signing key", add(&base, unproved)),
        ("new device that proves another signing key", add(&base, other_key)),
        ("new device with half of another's agreement key", add(&base, half)),
        ("signed by the wrong recovery key", add(&base, forged)),
        ("restricted device lifts its own restriction", add(&restricted, lifted)),
        ("first entry missing", base.entries()[1..].to_vec()),
        ("two entries swapped", swapped),
        ("a device adds a 17th", one_more(Dev(1))),
        ("the recovery key adds a 17th", one_more(Rec(REC))),
        ("new recovery key without the secret of a removal", add(&fewer, too_few)),
        ("new recovery key with a secret too many", add(&base, too_many)),
        ("removal whose secrets are a byte short", add(&base, short)),
    ];
    let mut cases = logs.map(|(name, entries)| (name, encode_log(&entries))).to_vec();
    cases.extend([
        ("newer version", newer),
        ("older version", older),
        ("last byte missing", good[..good.len() - 1].to_vec()),
        ("another encoding of the same log", [&[0x98, 2], &good[1..]].concat()),
    ]);
    let hex = |b: &[u8]| b.iter().map(|b| format!("{b:02x}")).collect::<String>();
    let mut json = String::from("{\n  \"format\": \"identity-log\",\n  \"version\": 2,\n  \"cases\": [\n");
    for (i, (name, bytes)) in cases.iter().enumerate() {
        let result = match decode_log(bytes).map(IdentityLog::from_entries) {
            Err(why) => format!("\"valid\": false, \"reason\": \"{why:?}\""),
            Ok(Ok(l)) => format!("\"valid\": true, \"id\": \"{}\", \"head\": \"{}\"", hex(&l.id().0), hex(&l.head().0)),
            Ok(Err(RejectedLog::Entry(at, why))) => format!("\"valid\": false, \"entry\": {at}, \"reason\": \"{why:?}\""),
            Ok(Err(RejectedLog::Empty)) => unreachable!(),
        };
        let comma = if i + 1 < cases.len() { "," } else { "" };
        json += &format!("    {{\"name\": \"{name}\", {result},\n     \"log\": \"{}\"}}{comma}\n", hex(bytes));
    }
    json += "  ]\n}\n";
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../test-vectors/identity-log.json");
    if std::env::var_os("BOUND_WRITE_VECTORS").is_some() {
        std::fs::write(path, &json).unwrap();
    }
    assert_eq!(std::fs::read_to_string(path).unwrap(), json);
}

#[test]
fn a_device_cant_fill_the_log_to_stay_in_it() {
    let relay = || Change::SetRelay { sealed_relay: None };
    let mut log = two_devices();
    while log.entries().len() < MAX_LOG_ENTRIES / 2 {
        log = with(&log, relay(), &[Dev(2)]);
    }
    rejects(&log, relay(), &[Dev(2)], RejectedEntry::Full);
    rejects(&log, enroll(3), &[Dev(1), Dev(3)], RejectedEntry::Full);
    with(&log, relay(), &[Rec(REC)]);
    let log = with(&log, replace_recovery(), &[Dev(1), Rec(REC), New(NEW_REC)]);
    with(&log, revoke(2), &[Dev(1)]);
}

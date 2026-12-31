//! Bodies that stop halfway, from several addresses.
use super::*;

/// A relay that believes this test about where requests come from, as it would believe a proxy.
async fn behind_proxy(folder: &Path) -> (Server, IdentityLog) {
    let proxy = |name: &str| (name == "BOUND_TRUSTED_PROXIES").then(|| "127.0.0.1".into());
    let (server, log) = (start_with(folder, proxy).await, two_devices());
    invite(folder, [1; 16]);
    assert_eq!(server.register(&log, [1; 16]).await.status, 201);
    (server, log)
}

fn from(address: &str) -> (&'static str, String) {
    ("X-Forwarded-For", address.into())
}

fn log_path(log: &IdentityLog) -> String {
    format!("/v2/identities/{}/log", hex(&log.id().0))
}

/// Starts a request from this address, of which one byte comes.
async fn stall(server: &Server, address: &str, method: &str, path: &str, proof: &str) -> TcpStream {
    let proof = format!("{proof}\r\nX-Forwarded-For: {address}");
    begin(server.outside, method, path, ("Bound-Request", &proof), 1024 * 1024, b"x").await
}

#[tokio::test(flavor = "multi_thread")]
async fn stalled_bodies_keep_nobody_out() {
    let folder = Folder::new("stalled");
    let (server, log) = behind_proxy(&folder.0).await;
    let path = log_path(&log);
    let mut open = Vec::new();
    // Strangers, somebody who knows who is here, and a sort of request that needs no signature.
    let mut names = vec!["AAAA".to_owned()];
    names.push(write_header(&long_proof(log.id(), 2, now(), nonce(), ("PUT", "/v2/people", b"other"))));
    names.push(write_header(&long_proof(common::started(9).id(), 9, now(), nonce(), ("POST", "/v2/identities", b"other"))));
    for address in ["203.0.113.1", "203.0.113.2"] {
        for _ in 0..4 {
            for name in &names {
                open.push(stall(&server, address, "PUT", "/v2/people", name).await);
            }
            open.push(stall(&server, address, "POST", "/v2/identities", &names[2]).await);
            open.push(stall(&server, address, "POST", &path, "AAAA").await);
        }
    }
    tokio::time::sleep(Duration::from_millis(1500)).await;

    // Everything still works from elsewhere, also for the same identity.
    let there = || vec![from("198.51.100.9")];
    let large = encode_people_update(&PeopleUpdate { previous: None, list: vec![1; 1024 * 1024] });
    server.signed_with(&log, 1, "PUT", "/v2/people", &large, there()).await.is(204, "");
    let drop = format!("/v2/drops/{}", hex(&common::drop_id(100).0));
    server.signed_with(&log, 1, "PUT", &drop, &encode_new_drop(&common::public(100)), there()).await.is(204, "");
    server.signed_with(&log, 1, "PUT", &format!("{drop}/notes/{}", hex(&[1; 16])), &[1; 100_000], there()).await.is(204, "");
    invite(&folder.0, [2; 16]);
    let new = common::started(9);
    let body = encode_registration(&[2; 16], &encode_log(new.entries()));
    server.signed_with(&new, 9, "POST", "/v2/identities", &body, there()).await.is(201, "");
    let removed = common::entries(&common::revoke(&log, 2, Some(1)), 2);
    ask(server.outside, "POST", &path, &there(), &removed).await.is(204, "");
    server.signed(&log, 2, "GET", "/v2/inbox", b"").await.is(401, "removed");
}

#[tokio::test(flavor = "multi_thread")]
async fn strangers_are_refused_before_they_send_anything() {
    let folder = Folder::new("early");
    let (server, log) = behind_proxy(&folder.0).await;
    let stranger = write_header(&long_proof(EntryHash([5; 32]), 2, now(), nonce(), ("PUT", "/v2/people", b"")));
    let unknown = format!("/v2/identities/{}/log", "ab".repeat(32));
    for (method, path, proof, answer) in
        [("PUT", "/v2/people", "AAAA", "malformed"), ("PUT", "/v2/people", &stranger, "unauthorized"), ("POST", &unknown, "AAAA", "not_found")]
    {
        let started = Instant::now();
        let mut reply = String::new();
        stall(&server, "203.0.113.1", method, path, proof).await.read_to_string(&mut reply).await.unwrap();
        assert!(reply.ends_with(answer) && started.elapsed() < Duration::from_secs(5), "{reply}");
    }
    // What only the device itself may hear still needs its signature.
    let old = write_header(&long_proof(log.id(), 1, now() - 1000, nonce(), ("PUT", "/v2/people", b"x")));
    ask(server.outside, "PUT", "/v2/people", &[("Bound-Request", old.clone())], b"x").await.is(401, "wrong_time");
    ask(server.outside, "PUT", "/v2/people", &[("Bound-Request", old)], b"y").await.is(401, "unauthorized");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_slow_phone_gets_through() {
    let folder = Folder::new("slow-phone");
    let (server, log) = with_identity(&folder.0).await;
    let entries = common::entries(&common::revoke(&log, 2, Some(1)), 2);
    let mut stream = begin(server.outside, "POST", &log_path(&log), ("Connection", "close"), entries.len(), b"").await;
    for piece in entries.chunks(entries.len().div_ceil(8)) {
        tokio::time::sleep(Duration::from_millis(400)).await;
        stream.write_all(piece).await.unwrap();
    }
    let mut reply = String::new();
    stream.read_to_string(&mut reply).await.unwrap();
    assert!(reply.starts_with("HTTP/1.1 204"), "{reply}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_good_signature_gets_past_the_failures_of_others() {
    let folder = Folder::new("shared");
    let (server, log) = with_identity(&folder.0).await;
    let made = format!("/v2/drops/{}", hex(&common::drop_id(100).0));
    server.signed(&log, 1, "PUT", &made, &encode_new_drop(&common::public(100))).await.is(204, "");
    for _ in 0..20 {
        assert_eq!(server.signed(&log, 5, "GET", "/v2/inbox", b"").await.status, 401);
    }
    server.signed(&log, 5, "GET", "/v2/inbox", b"").await.is(429, "too_many");
    ask(server.outside, "GET", "/v2/inbox", &[], b"").await.is(429, "too_many");

    assert_eq!(server.signed(&log, 2, "GET", "/v2/inbox", b"").await.status, 200);
    let file = File::new(&log, 7, 1000);
    server.put(&file, 1, file.body(1)).await.is(202, "");
    server.put(&file, 0, file.body(0)).await.is(201, "");
    server.signed(&log, 2, "POST", &format!("{}/claim", file.path()), b"").await;
    assert_eq!(server.fetch(&log, 2, &file, 1).await.status, 200);
    let visit = [("Bound-Drop", write_header(&common::drop_proof(100, now(), nonce(), ("GET", &made, b""))))];
    assert_eq!(ask(server.outside, "GET", &made, &visit, b"").await.status, 200);

    // Log entries need no signature otherwise, but here they do.
    let removed = common::entries(&common::revoke(&log, 2, Some(1)), 2);
    ask(server.outside, "POST", &log_path(&log), &[], &removed).await.is(429, "too_many");
    let other = [("Bound-Request", write_header(&long_proof(log.id(), 1, now(), nonce(), ("GET", "/v2/inbox", b""))))];
    ask(server.outside, "POST", &log_path(&log), &other, &removed).await.is(401, "unauthorized");
    server.signed(&log, 1, "POST", &log_path(&log), &removed).await.is(204, "");
}

/// The entries of a log that begins with this one, and in which the recovery key changes this many times. The
/// last signature is wrong.
fn spoilt(log: &IdentityLog, changes: u8) -> Vec<Entry> {
    changed(log, 100..100 + changes, true)
}

/// The same with these new keys.
fn changed(log: &IdentityLog, keys: std::ops::Range<u8>, is_spoilt: bool) -> Vec<Entry> {
    let mut entries = log.entries().to_vec();
    let mut before = common::RECOVERY;
    for new in keys.clone() {
        let recovery = RecoveryKeys { signing_key: common::public(new), agreement_key: common::sealing(new) };
        let change = Change::ReplaceRecoveryKey { recovery, sealed_secrets: vec![1; 1201] };
        let content = EntryContent { sequence: entries.len() as u64, previous: entries.last().unwrap().hash(), claimed_time: 1, change };
        let entry = UnsignedEntry::new(content);
        let last = if is_spoilt && new + 1 == keys.end { common::RECOVERY } else { new };
        let signers = [(Signer::Device(common::id(1)), 5), (Signer::Recovery, before), (Signer::NewRecovery, last)];
        let signatures = signers.map(|(by, key)| Signed { by, signature: sign_with(key, entry.signed_bytes()) });
        entries.push(entry.with_signatures(signatures.into()));
        before = new;
    }
    entries
}

#[tokio::test(flavor = "multi_thread")]
async fn useless_logs_count_for_whoever_brings_them() {
    let folder = Folder::new("useless-logs");
    let (server, log) = behind_proxy(&folder.0).await;
    let path = log_path(&log);
    let body = encode_log_entries(&LogEntries { first: 0, is_last: true, entries: spoilt(&log, 60) });
    let (here, there) = (|| vec![from("203.0.113.1")], || vec![from("198.51.100.9")]);
    // First for the address, then for the device that signs. Known entries are no use either.
    let known = common::entries(&log, 0);
    let mut answers = Vec::new();
    for _ in 0..10 {
        answers.push(server.signed_with(&log, 1, "POST", &path, &body, here()).await.status);
    }
    assert_eq!(answers, [400, 400, 400, 400, 400, 400, 400, 400, 429, 429], "{}", body.len());
    server.signed_with(&log, 1, "POST", &path, &known, here()).await.is(429, "too_many");
    ask(server.outside, "POST", &path, &here(), &known).await.is(429, "too_many");
    // A device that the relay doesn't know yet should try again, unless the recovery key speaks for it.
    server.signed_with(&log, 7, "POST", &path, &body[..body.len() / 2], here()).await.is(429, "too_many");
    server.signed_with(&log, 7, "POST", &path, &known, here()).await.is(204, "");

    // It goes on with everything else. Another device, or another address, isn't held up at all.
    assert_eq!(server.signed_with(&log, 1, "GET", "/v2/inbox", b"", here()).await.status, 200);
    server.signed_with(&log, 2, "POST", &path, &known, here()).await.is(204, "");
    ask(server.outside, "POST", &path, &there(), &known).await.is(204, "");
    let longer = common::enroll(&log, 3, Policy::UNRESTRICTED);
    server.signed_with(&log, 2, "POST", &path, &common::entries(&longer, 2), here()).await.is(204, "");
    assert_eq!(server.signed_with(&log, 3, "GET", "/v2/inbox", b"", here()).await.status, 200);
}

#[tokio::test(flavor = "multi_thread")]
async fn logs_that_conflict_count_too() {
    let folder = Folder::new("conflicts");
    let (server, log) = behind_proxy(&folder.0).await;
    let path = log_path(&log);
    let encoded = |entries: Vec<Entry>, first: usize| {
        encode_log_entries(&LogEntries { first: first as u64, is_last: true, entries: entries[first..].to_vec() })
    };
    // Whatever comes instead of a new recovery key is refused, but only after a look at all of it.
    ask(server.outside, "POST", &path, &[from("198.51.100.9")], &encoded(changed(&log, 99..100, false), 2)).await.is(204, "");
    let other = encoded(changed(&log, 100..160, false), 2);
    let mut answers = Vec::new();
    for _ in 0..9 {
        answers.push(server.signed_with(&log, 1, "POST", &path, &other, vec![from("203.0.113.1")]).await.status);
    }
    assert_eq!(answers, [409, 409, 409, 409, 409, 409, 409, 409, 429]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_device_that_the_recovery_key_brought_back_is_always_heard() {
    let folder = Folder::new("brought-back");
    let (server, log) = behind_proxy(&folder.0).await;
    let path = log_path(&log);
    // Many addresses use up what the identity has.
    let body = encode_log_entries(&LogEntries { first: 0, is_last: true, entries: spoilt(&log, 60) });
    for n in 0..15 {
        ask(server.outside, "POST", &path, &[from(&format!("203.0.113.{}", n % 4))], &body).await.is(400, "malformed");
    }
    let here = || vec![from("198.51.100.9")];
    let known = common::entries(&log, 0);
    ask(server.outside, "POST", &path, &here(), &known).await.is(429, "too_many");
    // Its own devices still have their share.
    let longer = common::enroll(&log, 3, Policy::UNRESTRICTED);
    server.signed_with(&log, 1, "POST", &path, &common::entries(&longer, 2), here()).await.is(204, "");

    // A new device goes through the whole log, in more requests than an address can make without a signature.
    let enroll = Change::Enroll { device: common::device(7), policy: Policy::UNRESTRICTED };
    let recovered = common::and(&longer, enroll, &[None, Some(7)]);
    for _ in 0..70 {
        server.signed_with(&log, 7, "POST", &path, &common::entries(&longer, 0), here()).await.is(204, "");
    }
    assert_eq!(server.signed_with(&log, 7, "GET", "/v2/inbox", b"", here()).await.status, 401);
    server.signed_with(&log, 7, "POST", &path, &common::entries(&recovered, 3), here()).await.is(204, "");
    assert_eq!(server.signed_with(&log, 7, "GET", "/v2/inbox", b"", here()).await.status, 200);
}

#[tokio::test(flavor = "multi_thread")]
async fn wrong_signatures_count_when_a_log_needs_one() {
    let folder = Folder::new("needs-one");
    let (server, log) = behind_proxy(&folder.0).await;
    let path = log_path(&log);
    let here = || vec![from("203.0.113.1")];
    let body = encode_log_entries(&LogEntries { first: 0, is_last: true, entries: spoilt(&log, 60) });
    for _ in 0..4 {
        ask(server.outside, "POST", &path, &here(), &body).await.is(400, "malformed");
    }
    let removed = common::entries(&common::revoke(&log, 2, Some(1)), 2);
    let wrong = || {
        let proof = long_proof(log.id(), 1, now(), nonce(), ("GET", "/v2/inbox", b""));
        [&here()[..], &[("Bound-Request", write_header(&proof))]].concat()
    };
    let mut asked = 0;
    while ask(server.outside, "POST", &path, &wrong(), &removed).await.status == 429 && asked < 30 {
        asked += 1;
    }
    // From then on, the address needs a good signature for everything.
    assert!((10..20).contains(&asked), "{asked}");
    ask(server.outside, "GET", "/v2/inbox", &here(), b"").await.is(429, "too_many");
    server.signed_with(&log, 1, "POST", &path, &removed, here()).await.is(204, "");
}

#[tokio::test(flavor = "multi_thread")]
async fn useless_registrations_count_for_their_invite() {
    let folder = Folder::new("useless-registrations");
    let (server, _) = behind_proxy(&folder.0).await;
    let new = common::started(9);
    let register = async |code: u8, entries: &[Entry]| {
        let body = encode_registration(&[code; 16], &encode_log(entries));
        server.signed_with(&new, 9, "POST", "/v2/identities", &body, vec![from("203.0.113.1")]).await
    };
    invite(&folder.0, [2; 16]);
    invite(&folder.0, [3; 16]);
    let wrong = spoilt(&common::started(9), 60);
    for status in [400, 400, 400, 400, 429] {
        assert_eq!(register(2, &wrong).await.status, status);
    }
    register(2, new.entries()).await.is(429, "too_many");
    register(3, new.entries()).await.is(201, "");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_wrong_clock_holds_nobody_back() {
    let folder = Folder::new("clock");
    let (server, log) = with_identity(&folder.0).await;
    for _ in 0..25 {
        let old = write_header(&long_proof(log.id(), 1, now() - 1000, nonce(), ("GET", "/v2/inbox", b"")));
        ask(server.outside, "GET", "/v2/inbox", &[("Bound-Request", old)], b"").await.is(401, "wrong_time");
    }
    ask(server.outside, "GET", "/v2/inbox", &[], b"").await.is(401, "unauthorized");
}

#[tokio::test(flavor = "multi_thread")]
async fn an_address_that_keeps_stalling_has_to_wait() {
    let folder = Folder::new("stalling");
    let (server, log) = with_identity(&folder.0).await;
    let mut open = Vec::new();
    for _ in 0..4 {
        open.push(begin(server.outside, "POST", &log_path(&log), ("Connection", "close"), 1000, b"x").await);
        let name = write_header(&long_proof(common::started(9).id(), 9, now(), nonce(), ("POST", "/v2/identities", b"")));
        open.push(begin(server.outside, "POST", "/v2/identities", ("Bound-Request", &name), 1000, b"x").await);
    }
    // The places are free again long before a minute has passed.
    let started = Instant::now();
    let mut start = [0; 12];
    open[0].read_exact(&mut start).await.unwrap();
    assert_eq!(&start, b"HTTP/1.1 429");
    assert!((15..30).contains(&started.elapsed().as_secs()));
    tokio::time::sleep(Duration::from_secs(1)).await;
    ask(server.outside, "GET", "/v2/inbox", &[], b"").await.is(429, "too_many");
    assert_eq!(server.signed(&log, 1, "GET", "/v2/inbox", b"").await.status, 200);
}

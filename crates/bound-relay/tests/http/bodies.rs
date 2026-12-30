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
    format!("/v1/identities/{}/log", hex(&log.id().0))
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
    names.push(write_header(&long_proof(log.id(), 2, now(), nonce(), ("PUT", "/v1/people", b"other"))));
    names.push(write_header(&long_proof(common::started(9).id(), 9, now(), nonce(), ("POST", "/v1/identities", b"other"))));
    for address in ["203.0.113.1", "203.0.113.2"] {
        for _ in 0..4 {
            for name in &names {
                open.push(stall(&server, address, "PUT", "/v1/people", name).await);
            }
            open.push(stall(&server, address, "POST", "/v1/identities", &names[2]).await);
            open.push(stall(&server, address, "POST", &path, "AAAA").await);
        }
    }
    tokio::time::sleep(Duration::from_millis(1500)).await;

    // Everything still works from elsewhere, also for the same identity.
    let there = || vec![from("198.51.100.9")];
    let large = encode_people_update(&PeopleUpdate { previous: None, list: vec![1; 1024 * 1024] });
    server.signed_with(&log, 1, "PUT", "/v1/people", &large, there()).await.is(204, "");
    let drop = format!("/v1/drops/{}", hex(&common::drop_id(100).0));
    server.signed_with(&log, 1, "PUT", &drop, &encode_new_drop(&common::public(100)), there()).await.is(204, "");
    server.signed_with(&log, 1, "PUT", &format!("{drop}/notes/{}", hex(&[1; 16])), &[1; 100_000], there()).await.is(204, "");
    invite(&folder.0, [2; 16]);
    let new = common::started(9);
    let body = encode_registration(&[2; 16], &encode_log(new.entries()));
    server.signed_with(&new, 9, "POST", "/v1/identities", &body, there()).await.is(201, "");
    let removed = common::entries(&common::revoke(&log, 2, Some(1)), 2);
    ask(server.outside, "POST", &path, &there(), &removed).await.is(204, "");
    server.signed(&log, 2, "GET", "/v1/inbox", b"").await.is(401, "removed");
}

#[tokio::test(flavor = "multi_thread")]
async fn strangers_are_refused_before_they_send_anything() {
    let folder = Folder::new("early");
    let (server, log) = behind_proxy(&folder.0).await;
    let stranger = write_header(&long_proof(EntryHash([5; 32]), 2, now(), nonce(), ("PUT", "/v1/people", b"")));
    let unknown = format!("/v1/identities/{}/log", "ab".repeat(32));
    for (method, path, proof, answer) in
        [("PUT", "/v1/people", "AAAA", "malformed"), ("PUT", "/v1/people", &stranger, "unauthorized"), ("POST", &unknown, "AAAA", "not_found")]
    {
        let started = Instant::now();
        let mut reply = String::new();
        stall(&server, "203.0.113.1", method, path, proof).await.read_to_string(&mut reply).await.unwrap();
        assert!(reply.ends_with(answer) && started.elapsed() < Duration::from_secs(5), "{reply}");
    }
    // What only the device itself may hear still needs its signature.
    let old = write_header(&long_proof(log.id(), 1, now() - 1000, nonce(), ("PUT", "/v1/people", b"x")));
    ask(server.outside, "PUT", "/v1/people", &[("Bound-Request", old.clone())], b"x").await.is(401, "wrong_time");
    ask(server.outside, "PUT", "/v1/people", &[("Bound-Request", old)], b"y").await.is(401, "unauthorized");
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
    let made = format!("/v1/drops/{}", hex(&common::drop_id(100).0));
    server.signed(&log, 1, "PUT", &made, &encode_new_drop(&common::public(100))).await.is(204, "");
    for _ in 0..20 {
        assert_eq!(server.signed(&log, 5, "GET", "/v1/inbox", b"").await.status, 401);
    }
    server.signed(&log, 5, "GET", "/v1/inbox", b"").await.is(429, "too_many");
    ask(server.outside, "GET", "/v1/inbox", &[], b"").await.is(429, "too_many");

    assert_eq!(server.signed(&log, 2, "GET", "/v1/inbox", b"").await.status, 200);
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
    let other = [("Bound-Request", write_header(&long_proof(log.id(), 1, now(), nonce(), ("GET", "/v1/inbox", b""))))];
    ask(server.outside, "POST", &log_path(&log), &other, &removed).await.is(401, "unauthorized");
    server.signed(&log, 1, "POST", &log_path(&log), &removed).await.is(204, "");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_wrong_clock_holds_nobody_back() {
    let folder = Folder::new("clock");
    let (server, log) = with_identity(&folder.0).await;
    for _ in 0..25 {
        let old = write_header(&long_proof(log.id(), 1, now() - 1000, nonce(), ("GET", "/v1/inbox", b"")));
        ask(server.outside, "GET", "/v1/inbox", &[("Bound-Request", old)], b"").await.is(401, "wrong_time");
    }
    ask(server.outside, "GET", "/v1/inbox", &[], b"").await.is(401, "unauthorized");
}

#[tokio::test(flavor = "multi_thread")]
async fn an_address_that_keeps_stalling_has_to_wait() {
    let folder = Folder::new("stalling");
    let (server, log) = with_identity(&folder.0).await;
    let mut open = Vec::new();
    for _ in 0..4 {
        open.push(begin(server.outside, "POST", &log_path(&log), ("Connection", "close"), 1000, b"x").await);
        let name = write_header(&long_proof(common::started(9).id(), 9, now(), nonce(), ("POST", "/v1/identities", b"")));
        open.push(begin(server.outside, "POST", "/v1/identities", ("Bound-Request", &name), 1000, b"x").await);
    }
    // The places are free again long before a minute has passed.
    let started = Instant::now();
    let mut start = [0; 12];
    open[0].read_exact(&mut start).await.unwrap();
    assert_eq!(&start, b"HTTP/1.1 429");
    assert!((15..30).contains(&started.elapsed().as_secs()));
    tokio::time::sleep(Duration::from_secs(1)).await;
    ask(server.outside, "GET", "/v1/inbox", &[], b"").await.is(429, "too_many");
    assert_eq!(server.signed(&log, 1, "GET", "/v1/inbox", b"").await.status, 200);
}

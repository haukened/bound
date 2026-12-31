//! An owner deletes the identity at a real relay.
use common::{deletion_proof, two_devices};

use super::{people::*, *};

impl Server {
    /// Device 1 asks for it, with its admin key.
    async fn delete(&self, log: &IdentityLog) -> Reply {
        self.delete_with(log, 5).await
    }
    async fn delete_with(&self, log: &IdentityLog, key: u8) -> Reply {
        let header = write_header(&deletion_proof(log.id(), 1, key, now(), nonce()));
        ask(self.outside, "DELETE", &identity_path(log), &[("Bound-Request", header)], b"").await
    }
}
fn identity_path(log: &IdentityLog) -> String {
    format!("/v1/identities/{}", hex(&log.id().0))
}
/// Whether any file in this folder has these bytes.
fn is_on_disk(folder: &Path, bytes: &[u8]) -> bool {
    std::fs::read_dir(folder).unwrap().any(|entry| {
        let path = entry.unwrap().path();
        if path.is_dir() { is_on_disk(&path, bytes) } else { std::fs::read(path).unwrap().windows(bytes.len()).any(|found| found == bytes) }
    })
}

#[tokio::test(flavor = "multi_thread")]
async fn an_owner_leaves_nothing_behind() {
    let folder = Folder::new("deleted");
    let (server, log) = with_people(&folder.0, |_| None).await;
    let file = File::new(&log, 7, 1000);
    for number in [0, 1] {
        server.put(&file, number, file.body(number)).await;
    }
    server.send_from(ANA, &file_from(&log, ANA, 8, 1000, &[2])).await;
    server.visit(ANA, "PUT", &note_path(ANA, 1), &[0xab; 300]).await;
    std::fs::write(folder.0.join("before-upgrade.sqlite"), log.id().0).unwrap();
    assert!(is_on_disk(&folder.0, &log.id().0) && folder.files() == 4);

    // Two are waiting for news, one of them somebody else.
    let status = format!("{}?after={}&wait=30", drop_path(ANA), now() + 99);
    let started = Instant::now();
    let (own, theirs, answer) =
        tokio::join!(server.signed(&log, 2, "GET", "/v1/inbox?after=99&wait=30", b""), server.visit(ANA, "GET", &status, b""), async {
            tokio::time::sleep(Duration::from_millis(300)).await;
            server.delete_with(&log, 3).await.is(401, "unauthorized");
            server.delete(&log).await
        });
    answer.is(204, "");
    own.is(401, "unauthorized");
    theirs.is(401, "unauthorized");
    assert!(started.elapsed() < Duration::from_secs(10), "at once");

    assert_eq!(std::fs::read_dir(folder.0.join("transfers")).unwrap().count(), 0);
    assert!(care::list(&folder.0).unwrap().is_empty());
    for trace in [&log.id().0, &common::id(1).0, &common::drop_id(ANA).0] {
        assert!(!is_on_disk(&folder.0, trace));
    }
    let metrics = ask(server.inside, "GET", "/metrics", &[], b"").await;
    assert!(metrics.text().contains("bound_transfers_finished_total{result=\"cancelled\"} 2\n"), "{}", metrics.text());
}

#[tokio::test(flavor = "multi_thread")]
async fn afterwards_it_is_unknown() {
    let folder = Folder::new("unknown");
    let (was_here, log) = with_people(&folder.0, |_| None).await;
    let file = File::new(&log, 7, 1000);
    was_here.put(&file, 1, file.body(1)).await.is(202, "");
    was_here.delete(&log).await.is(204, "");
    // The other relay never heard of any of them.
    let elsewhere = Folder::new("never");
    let never_was = start(&elsewhere.0).await;

    let mut answers = Vec::new();
    for server in [&was_here, &never_was] {
        let (log, by, drop, path) = (&log, 1, ANA, identity_path(&log));
        let recovery: [u8; 32] = Sha256::digest(log.recovery().signing_key.as_bytes()).into();
        let recovery_path = format!("/v1/recovery/{}?from=0", hex(&recovery));
        let signature = sign_with(common::RECOVERY, &recovery_to_sign(ADDRESS, &recovery, 0, now()));
        let recovery_header = [("Bound-Request", write_header(&encode_recovery(now(), &signature)))];
        let registration = encode_registration(&[1; 16], &encode_log(log.entries()));
        let deletion = [("Bound-Request", write_header(&deletion_proof(log.id(), by, 3 * by + 2, now(), nonce())))];
        let note = note_path(drop, 1);
        let fetch = |by| server.fetch(log, by, &file, 1);
        answers.push(
            [
                server.signed(log, by, "GET", "/v1/inbox?after=0&wait=0", b"").await,
                server.signed(log, by, "GET", "/v1/usage", b"").await,
                server.signed(log, by, "GET", &format!("{path}/log?from=0"), b"").await,
                server.signed(log, by, "PUT", "/v1/people", b"x").await,
                server.signed(log, by, "PUT", &drop_path(drop), b"x").await,
                ask(server.outside, "POST", &format!("{path}/log"), &[], &common::entries(log, 0)).await,
                ask(server.outside, "GET", &recovery_path, &recovery_header, b"").await,
                server.signed(log, by, "POST", "/v1/identities", &registration).await,
                ask(server.outside, "DELETE", &path, &deletion, b"").await,
                fetch(by).await,
                server.put(&file, 1, file.body(1)).await,
                server.visit(drop, "GET", &drop_path(drop), b"").await,
                server.visit(drop, "PUT", &note, &[1; 300]).await,
                server.visit(drop, "GET", &format!("{}/status", file.path()), b"").await,
            ]
            .map(|reply| {
                // Only the time differs.
                let head: Vec<_> = reply.head.lines().filter(|line| !line.starts_with("date:")).map(String::from).collect();
                (reply.status, head, reply.body)
            }),
        );
    }
    let [was_here, never_was] = answers.try_into().unwrap();
    assert_eq!(was_here, never_was);
    let statuses = was_here.map(|(status, ..)| status);
    assert_eq!(statuses, [401, 401, 401, 401, 401, 404, 404, 403, 401, 401, 401, 401, 401, 401]);
}

#[tokio::test(flavor = "multi_thread")]
async fn what_is_on_its_way_stops() {
    let folder = Folder::new("on-its-way");
    let (server, log) = with_identity(&folder.0).await;
    // Longer than what the network keeps, so that the download can't be over.
    let file = File::new(&log, 7, 60_000_000);
    for number in 0..=1 {
        assert!(server.put(&file, number, file.body(number)).await.status < 300);
    }
    server.signed(&log, 2, "POST", &format!("{}/claim", file.path()), b"").await;
    let path = format!("{}/payload", file.path());
    let header = write_header(&long_proof(log.id(), 2, now(), nonce(), ("GET", &path, b"")));
    let mut download = begin(server.outside, "GET", &path, ("Bound-Request", &header), 0, b"").await;
    let mut start = [0; 1000];
    download.read_exact(&mut start).await.unwrap();

    let other = File::new(&log, 8, 50_000);
    let part = other.part(1);
    let header = write_header(&encode_upload_part(&part, &sign_with(3, &part_to_sign(&part))));
    let path = format!("{}/parts/1", other.path());
    let mut upload = begin(server.outside, "PUT", &path, ("Bound-Part", &header), 50_000, &other.bytes[..20_000]).await;
    folder.soon_has(3).await;

    server.delete(&log).await.is(204, "");
    let mut rest = Vec::new();
    let _ = tokio::time::timeout(Duration::from_secs(20), download.read_to_end(&mut rest)).await.unwrap();
    assert!(rest.len() < file.bytes.len(), "it broke off");
    // The answer comes once the rest of the part was sent, or after a while.
    upload.write_all(&other.bytes[20_000..]).await.unwrap();
    let mut answer = [0; 12];
    upload.read_exact(&mut answer).await.unwrap();
    assert_eq!(&answer, b"HTTP/1.1 401");
    for _ in 0..100 {
        if std::fs::read_dir(folder.0.join("transfers")).unwrap().count() == 0 {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("something is left");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_new_invite_lets_it_in_again() {
    let folder = Folder::new("again-in");
    let (server, log) = with_identity(&folder.0).await;
    let sent = [("Bound-Request", write_header(&deletion_proof(log.id(), 1, 5, now(), nonce())))];
    ask(server.outside, "DELETE", &identity_path(&log), &sent, b"").await.is(204, "");
    invite(&folder.0, [3; 16]);
    assert_eq!(server.register(&log, [3; 16]).await.status, 201);
    ask(server.outside, "DELETE", &identity_path(&log), &sent, b"").await.is(401, "replayed");
    ask(server.outside, "DELETE", &identity_path(&two_devices()), &[], b"").await.is(401, "unauthorized");
    ask(server.outside, "DELETE", &identity_path(&log), &sent, b"x").await.is(400, "malformed");
}

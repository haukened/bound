//! Other people at a real relay.
use std::process::Command;

use common::{drop_id, drop_proof, enroll};

use super::*;

/// The keys of two drops, as in the tests of the relay's rules.
pub const ANA: u8 = 100;
const BEN: u8 = 101;

pub fn drop_path(drop: u8) -> String {
    format!("/v1/drops/{}", hex(&drop_id(drop).0))
}
pub fn note_path(drop: u8, slot: u8) -> String {
    format!("{}/notes/{}", drop_path(drop), hex(&[slot; 16]))
}
pub fn visit_header(drop: u8, method: &str, path: &str, body: &[u8]) -> (&'static str, String) {
    ("Bound-Drop", write_header(&drop_proof(drop, now(), nonce(), (method, path, body))))
}

impl Server {
    /// Makes a request with a drop's key.
    pub async fn visit(&self, drop: u8, method: &str, path: &str, body: &[u8]) -> Reply {
        ask(self.outside, method, path, &[visit_header(drop, method, path, body)], body).await
    }
    async fn make_drop(&self, log: &IdentityLog, drop: u8) -> Reply {
        self.signed(log, 1, "PUT", &drop_path(drop), &encode_new_drop(&common::public(drop))).await
    }
    async fn put_from(&self, drop: u8, file: &File, number: u64) -> Reply {
        let header = write_header(&Upload::person_header(&file.part(number), drop));
        ask(self.outside, "PUT", &format!("{}/parts/{number}", file.path()), &[("Bound-Part", header)], file.body(number)).await
    }
    pub async fn send_from(&self, drop: u8, file: &File) {
        self.put_from(drop, file, 0).await.is(202, "");
        self.put_from(drop, file, 1).await.is(201, "");
    }
    async fn drop_status(&self, drop: u8, query: &str) -> DropStatus {
        let reply = self.visit(drop, "GET", &format!("{}{query}", drop_path(drop)), b"").await;
        assert_eq!(reply.status, 200);
        decode_drop_status(&reply.body).unwrap()
    }
    async fn people_inbox(&self, log: &IdentityLog, by: u8, after: u64, wait: u64) -> (Inbox, PeopleInbox) {
        let reply = self.signed(log, by, "GET", &format!("/v1/inbox?after={after}&wait={wait}&people=1"), b"").await;
        assert_eq!(reply.status, 200);
        decode_people_inbox(&reply.body).unwrap()
    }
    async fn metrics(&self) -> String {
        ask(self.inside, "GET", "/metrics", &[], b"").await.text().into()
    }
}

/// A file from whoever has this drop's key.
pub fn file_from(log: &IdentityLog, drop: u8, n: u8, length: usize, to: &[u8]) -> File {
    let mut file = File::new(log, n, length);
    let preamble = Preamble { sender: Sender::Drop(drop_id(drop)), ..file.upload.preamble };
    file.upload = Upload::with_keys(preamble, to);
    file
}

/// A relay that knows an owner with devices 1 to 3, and has a drop for two people.
pub async fn with_people(folder: &Path, more: impl Fn(&str) -> Option<String>) -> (Server, IdentityLog) {
    let (server, log) = (start_with(folder, more).await, enroll(&two_devices(), 3, Policy::UNRESTRICTED));
    invite(folder, [1; 16]);
    assert_eq!(server.register(&log, [1; 16]).await.status, 201);
    for drop in [ANA, BEN] {
        server.make_drop(&log, drop).await.is(204, "");
    }
    (server, log)
}

#[tokio::test(flavor = "multi_thread")]
async fn a_file_from_a_person_arrives() {
    let folder = Folder::new("person");
    let (server, log) = with_people(&folder.0, |_| None).await;
    let file = file_from(&log, ANA, 7, 100_000, &[2, 3]);
    server.put_from(ANA, &file, 1).await.is(202, "");
    server.put_from(ANA, &file, 1).await.is(200, "");
    let status = format!("{}/status", file.path());
    assert_eq!(decode_relay_status(&server.visit(ANA, "GET", &status, b"").await.body), Ok(RelayStatus::Uploading(vec![0])));
    // Both devices of the owner are waiting.
    let (two, three, last) = tokio::join!(server.people_inbox(&log, 2, 0, 30), server.people_inbox(&log, 3, 0, 30), async {
        tokio::time::sleep(Duration::from_millis(300)).await;
        server.put_from(ANA, &file, 0).await
    });
    last.is(201, "");
    assert_eq!((two.0.waiting.as_slice(), three.0.waiting.as_slice()), ([file.upload.id()].as_slice(), [file.upload.id()].as_slice()));
    assert_eq!(server.inbox(&log, 2, 0, 0).await.waiting, [], "an older app couldn't read it");

    let path = file.path();
    server.signed(&log, 2, "POST", &format!("{path}/claim"), b"").await;
    let (_, people) = server.people_inbox(&log, 3, 9, 0).await;
    assert_eq!(people.settled, [Settled { transfer: file.upload.id(), device: common::id(2), fate: Fate::Claimed }]);
    assert_eq!(server.signed(&log, 2, "GET", &format!("{path}/payload"), b"").await.body, file.bytes);
    // Ana waits for what becomes of it.
    let before = server.drop_status(ANA, "").await;
    let query = format!("?after={}&wait=30", before.newest);
    let (after, answer) = tokio::join!(server.drop_status(ANA, &query), async {
        tokio::time::sleep(Duration::from_millis(300)).await;
        let receipt = file.upload.receipt(Outcome::Delivered, 2);
        server.signed(&log, 2, "POST", &format!("{path}/receipt"), &receipt).await
    });
    answer.is(204, "");
    assert_eq!((before.over, after.over), (0, 1));
    let answered = RelayStatus::Answered(file.upload.receipt(Outcome::Delivered, 2));
    assert_eq!(decode_relay_status(&server.visit(ANA, "GET", &status, b"").await.body), Ok(answered));
    let (_, people) = server.people_inbox(&log, 3, 9, 0).await;
    assert_eq!(people.settled, [Settled { transfer: file.upload.id(), device: common::id(2), fate: Fate::Delivered }]);
}

/// Something ends after a device was answered and before it asks again. It hears at once, not after its wait.
#[tokio::test(flavor = "multi_thread")]
async fn nothing_is_missed_between_two_requests() {
    let folder = Folder::new("person-between");
    let (server, log) = with_people(&folder.0, |_| None).await;
    let file = file_from(&log, ANA, 7, 1000, &[2, 3]);
    server.send_from(ANA, &file).await;
    server.signed(&log, 2, "POST", &format!("{}/claim", file.path()), b"").await;
    let (inbox, _) = server.people_inbox(&log, 3, 0, 0).await;
    let before = server.drop_status(ANA, "").await;
    let receipt = file.upload.receipt(Outcome::Delivered, 2);
    server.signed(&log, 2, "POST", &format!("{}/receipt", file.path()), &receipt).await.is(204, "");

    let start = Instant::now();
    let (inbox, people) = server.people_inbox(&log, 3, inbox.newest, 30).await;
    assert_eq!((inbox.waiting.as_slice(), people.settled[0].fate), ([].as_slice(), Fate::Delivered));
    assert_eq!(server.drop_status(ANA, &format!("?after={}&wait=30", before.newest)).await.over, 1);
    assert!(start.elapsed() < Duration::from_secs(5));
    // From here on there's nothing new, so it waits.
    let start = Instant::now();
    server.people_inbox(&log, 3, inbox.newest, 1).await;
    assert!(start.elapsed() >= Duration::from_secs(1));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_drops_key_opens_nothing_else() {
    let folder = Folder::new("person-only");
    let (server, log) = with_people(&folder.0, |_| None).await;
    let file = file_from(&log, ANA, 7, 1000, &[2]);
    server.send_from(ANA, &file).await;
    let own = File::new(&log, 8, 1000);
    server.put(&own, 1, own.body(1)).await.is(202, "");
    server.signed(&log, 1, "PUT", &note_path(ANA, 1), b"for Ana").await.is(204, "");
    server.signed(&log, 1, "PUT", &note_path(BEN, 1), b"for Ben").await.is(204, "");

    let (id, device) = (hex(&log.id().0), hex(&common::id(2).0));
    let path = file.path();
    // A signature that's good, but for what only devices may do. Few enough that the address isn't held back.
    for (method, path) in [
        ("GET", "/v1/inbox?people=1".into()),
        ("GET", "/v1/usage".into()),
        ("GET", "/v1/people".into()),
        ("PUT", "/v1/people".into()),
        ("GET", format!("/v1/identities/{id}/log")),
        ("GET", format!("/v1/devices/{device}/prekeys")),
        ("PUT", format!("/v1/devices/{device}/push")),
        ("GET", format!("{path}/offer")),
        ("POST", format!("{path}/claim")),
        ("GET", format!("{path}/payload")),
        ("GET", format!("{path}/parts/1")),
        ("POST", format!("{path}/receipt")),
        ("PUT", drop_path(ANA)),
        ("DELETE", drop_path(ANA)),
    ] {
        server.visit(ANA, method, &path, b"").await.is(401, "unauthorized");
    }
    // The drops and files of others.
    for (method, path) in [
        ("GET", drop_path(ANA)),
        ("GET", note_path(ANA, 1)),
        ("PUT", note_path(ANA, 1)),
        ("GET", format!("{path}/status")),
        ("DELETE", path.clone()),
        ("GET", format!("{}/status", own.path())),
        ("DELETE", own.path()),
    ] {
        let body: &[u8] = if method == "PUT" { b"x" } else { b"" };
        server.visit(BEN, method, &path, body).await.is(404, "not_found");
    }
    assert_eq!(server.visit(ANA, "GET", &note_path(ANA, 1), b"").await.body, b"for Ana");
    assert_eq!(server.visit(BEN, "GET", &note_path(BEN, 1), b"").await.body, b"for Ben");

    // The same request twice, and one for another path.
    let header = visit_header(ANA, "GET", &drop_path(ANA), b"");
    assert_eq!(ask(server.outside, "GET", &drop_path(ANA), std::slice::from_ref(&header), b"").await.status, 200);
    ask(server.outside, "GET", &drop_path(ANA), &[header], b"").await.is(401, "replayed");
    let old = ("Bound-Drop", write_header(&drop_proof(ANA, now() - 400, nonce(), ("GET", &drop_path(ANA), b""))));
    ask(server.outside, "GET", &drop_path(ANA), &[old], b"").await.is(401, "wrong_time");
    let query = format!("{}?wait=5", drop_path(ANA));
    ask(server.outside, "GET", &query, &[visit_header(ANA, "GET", &drop_path(ANA), b"")], b"").await.is(401, "unauthorized");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_removed_person_is_refused_at_the_door_and_not_banned() {
    let folder = Folder::new("person-removed");
    let (server, log) = with_people(&folder.0, |_| None).await;
    let file = file_from(&log, ANA, 7, 50_000, &[2]);
    server.send_from(ANA, &file).await;
    server.visit(ANA, "PUT", &note_path(ANA, 1), b"hers").await.is(204, "");
    // Ana is waiting while it happens.
    let newest = server.drop_status(ANA, "").await.newest;
    let query = format!("{}?after={newest}&wait=30", drop_path(ANA));
    let (waiting, deleted) = tokio::join!(server.visit(ANA, "GET", &query, b""), async {
        tokio::time::sleep(Duration::from_millis(300)).await;
        server.signed(&log, 2, "DELETE", &drop_path(ANA), b"").await
    });
    deleted.is(204, "");
    waiting.is(401, "removed");
    assert_eq!(folder.files(), 0);
    let records = rusqlite::Connection::open(folder.0.join("relay.sqlite")).unwrap();
    assert_eq!(records.query_row("SELECT count(*) FROM note", [], |row| row.get::<_, u32>(0)).unwrap(), 0);

    // More often than the 20 failures that close the door for an address.
    for _ in 0..30 {
        server.visit(ANA, "GET", &drop_path(ANA), b"").await.is(401, "removed");
    }
    server.put_from(ANA, &file, 1).await.is(401, "removed");
    // The answer to a note comes without its body.
    let path = note_path(ANA, 1);
    let (name, value) = visit_header(ANA, "PUT", &path, &[1; 5000]);
    let mut stream = begin(server.outside, "PUT", &path, (name, &value), 5000, b"").await;
    let mut reply = [0; 12];
    tokio::time::timeout(Duration::from_secs(5), stream.read_exact(&mut reply)).await.unwrap().unwrap();
    assert_eq!(&reply, b"HTTP/1.1 401");

    server.visit(BEN, "GET", &drop_path(BEN), b"").await;
    let metrics = server.metrics().await;
    assert!(metrics.contains("bound_security_events_total{event=\"device_removed\"} 33\n"), "{metrics}");
    assert!(!metrics.contains("auth_failed"));
    assert!(metrics.contains("bound_transfers_finished_total{result=\"cancelled\"} 1\n"));
}

#[tokio::test(flavor = "multi_thread")]
async fn with_people_off_only_devices_upload() {
    let folder = Folder::new("person-off");
    let off = |name: &str| (name == "BOUND_PEOPLE").then(|| "off".into());
    let (server, log) = with_people(&folder.0, |_| None).await;
    let (before, unfinished) = (file_from(&log, ANA, 7, 1000, &[2]), file_from(&log, ANA, 8, 1000, &[2]));
    server.send_from(ANA, &before).await;
    server.put_from(ANA, &unfinished, 1).await.is(202, "");
    server.app.stop();
    drop(server);

    let server = start_with(&folder.0, off).await;
    server.make_drop(&log, 102).await.is(403, "forbidden");
    server.put_from(ANA, &unfinished, 0).await.is(403, "forbidden");
    server.visit(ANA, "PUT", &note_path(ANA, 1), b"x").await.is(403, "forbidden");
    let own = File::new(&log, 9, 1000);
    server.put(&own, 1, own.body(1)).await.is(202, "");
    // What's here can still be fetched, and people can be removed.
    assert_eq!(server.people_inbox(&log, 2, 0, 0).await.0.waiting, [before.upload.id()]);
    assert_eq!(server.signed(&log, 2, "GET", &format!("{}/offer", before.path()), b"").await.status, 200);
    server.signed(&log, 1, "DELETE", &drop_path(ANA), b"").await.is(204, "");
}

/// `logs_say_nothing_about_people` reads what this writes.
#[tokio::test(flavor = "multi_thread")]
async fn people_come_and_go_with_a_log() {
    let folder = Folder::new("person-log");
    let (server, log) = with_people(&folder.0, |name| (name == "BOUND_LOG_LEVEL").then(|| "info".into())).await;
    let file = file_from(&log, ANA, 7, 1000, &[2]);
    server.send_from(ANA, &file).await;
    server.visit(ANA, "PUT", &note_path(ANA, 9), b"hers").await.is(204, "");
    server.visit(ANA, "GET", &format!("{}/status", file.path()), b"").await;
    server.visit(ANA, "GET", &drop_path(ANA), b"").await;
    server.visit(BEN, "GET", &drop_path(ANA), b"").await.is(404, "not_found");
    server.signed(&log, 1, "DELETE", &drop_path(ANA), b"").await.is(204, "");
    server.visit(ANA, "GET", &drop_path(ANA), b"").await.is(401, "removed");
    let metrics = server.metrics().await;
    assert!(metrics.contains("route=\"/v1/drops/{id}/notes/{slot}\""), "{metrics}");
    println!("{metrics}");
}

#[test]
fn logs_say_nothing_about_people() {
    let mut relay = Command::new(std::env::current_exe().unwrap());
    let output = relay.args(["--exact", "people::people_come_and_go_with_a_log", "--nocapture"]).output().unwrap();
    let log = String::from_utf8([output.stdout, output.stderr].concat()).unwrap();
    assert!(output.status.success(), "{log}");
    for expected in ["\"event\":\"device_removed\"", "\"route\":\"/v1/drops/{id}\"", "\"route\":\"/v1/transfers/{id}/status\""] {
        assert!(log.contains(expected), "the relay didn't log {expected}");
    }
    let requests = || log.lines().filter(|line| line.contains("\"event\":\"request\""));
    assert!(requests().all(|line| !line.contains("127.0.0.1\"")), "only a part of the address");
    let visits = requests().filter(|line| line.contains("/v1/drops/{id}/notes") || line.contains("/status"));
    assert!(visits.inspect(|line| assert!(line.contains("\"device\":null"), "{line}")).count() >= 2);
    let key = common::public(ANA);
    let secrets = [&drop_id(ANA).0[..], &drop_id(BEN).0, &key.as_bytes()[..], &[7; 16], &[9; 16], &common::id(2).0];
    for secret in secrets {
        let base64 = write_header(&secret[..secret.len() / 3 * 3]);
        assert!(!log.contains(&hex(secret)) && !log.contains(&base64), "{}", hex(secret));
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn one_of_two_claims_at_once_wins_1000_times() {
    let folder = Folder::new("person-claims");
    let (server, log) = with_people(&folder.0, |_| None).await;
    let file = file_from(&log, ANA, 7, 1000, &[2, 3]);
    server.send_from(ANA, &file).await;
    let claim = format!("{}/claim", file.path());
    let mut wins = [0; 2];
    for round in 0..1000 {
        let ask = |by| server.signed(&log, by, "POST", &claim, b"");
        let (two, three) = tokio::join!(ask(2), ask(3));
        let winner = match (two.status, three.status) {
            (200, 409) => 0,
            (409, 200) => 1,
            both => panic!("{both:?}"),
        };
        wins[winner] += 1;
        if round % 100 == 0 {
            // Only the one that has it can fetch it.
            let payload = format!("{}/payload", file.path());
            assert_eq!(server.signed(&log, 3 - winner as u8, "GET", &payload, b"").await.status, 409);
            assert_eq!(server.signed(&log, 2 + winner as u8, "GET", &payload, b"").await.status, 200);
        }
        assert_eq!(server.signed(&log, 2 + winner as u8, "DELETE", &claim, b"").await.status, 204);
    }
    println!("device 2 won {} times and device 3 {}", wins[0], wins[1]);
}

/// Starts five uploads from each of these people at the same moment, and returns how many the relay
/// took.
async fn rush(server: &Server, log: &IdentityLog, drops: std::ops::Range<u8>, first: u8) -> usize {
    let mut uploads = tokio::task::JoinSet::new();
    for (drop, n) in drops.flat_map(|drop| (0..5).map(move |n| (drop, n))) {
        let file = file_from(log, drop, first + (drop - ANA) * 5 + n, 1000, &[2]);
        let (outside, header) = (server.outside, write_header(&Upload::person_header(&file.part(1), drop)));
        uploads.spawn(async move {
            let path = format!("{}/parts/1", file.path());
            let reply = ask(outside, "PUT", &path, &[("Bound-Part", header)], file.body(1)).await;
            (reply.status, reply.text().to_owned())
        });
    }
    let replies = uploads.join_all().await;
    let expected = [(202, String::new()), (507, "full".into()), (429, "too_many".into())];
    assert!(replies.iter().all(|reply| expected.contains(reply)), "{replies:?}");
    replies.iter().filter(|(status, _)| *status == 202).count()
}

fn metric(metrics: &str, name: &str) -> u64 {
    let line = metrics.lines().find_map(|line| line.strip_prefix(name)?.strip_prefix(' '));
    line.unwrap_or_else(|| panic!("no {name}:\n{metrics}")).parse().unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn many_uploads_at_once_stay_within_the_share_of_people() {
    let folder = Folder::new("person-limits");
    let with = |share: &'static str| {
        move |name: &str| match name {
            "BOUND_IDENTITY_QUOTA" => Some("20MB".into()),
            "BOUND_PEOPLE_QUOTA" => Some(share.to_owned()),
            "BOUND_MAX_FILE_SIZE" => Some("9MB".into()),
            "BOUND_MAX_CONCURRENT" => Some("100".into()),
            _ => None,
        }
    };
    let (server, log) = with_people(&folder.0, with("10MB")).await;
    for drop in 102..106 {
        server.make_drop(&log, drop).await.is(204, "");
    }
    // Each sets aside a mebibyte and its 1,000 bytes.
    assert_eq!(rush(&server, &log, ANA..106, 1).await, 9);
    let metrics = server.metrics().await;
    assert_eq!(metric(&metrics, "bound_transfers{source=\"person\",state=\"uploading\"}"), 9);
    assert_eq!(metric(&metrics, "bound_stored_bytes{source=\"person\",state=\"uploading\"}"), 9000);
    assert_eq!(metric(&metrics, "bound_transfers{source=\"own\",state=\"uploading\"}"), 0);
    assert_eq!(metric(&metrics, "bound_drops"), 6);
    assert!(metric(&metrics, "bound_reserved_bytes") <= 10_000_000);
    // Notes don't wait for files that may never come.
    for note in [&[1; 600_000][..], b"x"] {
        server.visit(ANA, "PUT", &note_path(ANA, 1), note).await.is(204, "");
    }
    // Own devices have what they were promised.
    let own = File::new(&log, 200, 8_900_000);
    server.put(&own, 1, own.body(1)).await.is(202, "");

    // The new limits count after a restart, with what's here already.
    server.app.stop();
    drop(server);
    let server = start_with(&folder.0, with("11MB")).await;
    assert_eq!(rush(&server, &log, ANA..106, 50).await, 0, "own devices have the rest");
    server.signed(&log, 1, "DELETE", &own.path(), b"").await.is(204, "");
    // Whoever has five unfinished ones already gets another answer.
    for drop in 106..108 {
        server.make_drop(&log, drop).await.is(204, "");
    }
    assert_eq!(rush(&server, &log, 106..108, 100).await, 1);
    server.app.stop();
    drop(server);
    let server = start_with(&folder.0, with("5MB")).await;
    server.make_drop(&log, 108).await.is(204, "");
    assert_eq!(rush(&server, &log, 108..109, 200).await, 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn slow_people_leave_places_for_own_devices() {
    let folder = Folder::new("person-places");
    let (server, log) = with_people(&folder.0, |name| (name == "BOUND_MAX_CONCURRENT").then(|| "8".into())).await;
    server.make_drop(&log, 102).await.is(204, "");
    // Nobody sends more than the start of a part. One person has 2 of the 8 places, and all have 4.
    let mut open = vec![];
    for (n, drop) in [(1, ANA), (2, ANA), (3, BEN), (4, BEN)] {
        let file = file_from(&log, drop, n, 1000, &[2]);
        let header = write_header(&Upload::person_header(&file.part(1), drop));
        open.push(begin(server.outside, "PUT", &format!("{}/parts/1", file.path()), ("Bound-Part", &header), 1000, &[0; 10]).await);
        tokio::time::sleep(Duration::from_millis(200)).await;
        let again = file_from(&log, drop, 10 + n, 1000, &[2]);
        let expected = if n % 2 == 0 { (429, "too_many") } else { (202, "") };
        server.put_from(drop, &again, 1).await.is(expected.0, expected.1);
    }
    server.put_from(102, &file_from(&log, 102, 20, 1000, &[2]), 1).await.is(429, "too_many");
    let own = File::new(&log, 30, 1000);
    server.put(&own, 1, own.body(1)).await.is(202, "");
    drop(open);
}

fn update(previous: Option<&[u8]>, list: &[u8]) -> Vec<u8> {
    encode_people_update(&PeopleUpdate { previous: previous.map(|list| Sha256::digest(list).into()), list: list.into() })
}

/// The app merges two lists. For the relay, adding a line does the same.
async fn add_to_list(server: &Server, log: &IdentityLog, by: u8, line: &str) -> u32 {
    for tries in 1.. {
        let before = decode_people_answer(&server.signed(log, by, "GET", "/v1/people", b"").await.body).unwrap();
        let list = [before.as_deref().unwrap_or_default(), line.as_bytes()].concat();
        match server.signed(log, by, "PUT", "/v1/people", &update(before.as_deref(), &list)).await.status {
            204 => return tries,
            status => assert_eq!(status, 409),
        }
    }
    unreachable!()
}

#[tokio::test(flavor = "multi_thread")]
async fn two_devices_change_the_list_and_nothing_is_lost() {
    let folder = Folder::new("person-list");
    let (server, log) = with_people(&folder.0, |_| None).await;
    let (_, before) = server.people_inbox(&log, 3, 0, 0).await;
    assert_eq!(before.list, None);
    // Device 3 hears of it while it waits.
    let ((_, after), _) = tokio::join!(server.people_inbox(&log, 3, 0, 30), async {
        tokio::time::sleep(Duration::from_millis(300)).await;
        add_to_list(&server, &log, 1, "start;").await
    });
    assert_eq!(after.list, Some(Sha256::digest(b"start;").into()));

    let both = [update(Some(b"start;"), b"start;one;"), update(Some(b"start;"), b"start;two;")];
    let (one, two) = tokio::join!(server.signed(&log, 1, "PUT", "/v1/people", &both[0]), server.signed(&log, 2, "PUT", "/v1/people", &both[1]));
    assert_eq!((one.status.min(two.status), one.status.max(two.status)), (204, 409));
    let (loser, line) = if one.status == 409 { (1, "one;") } else { (2, "two;") };
    assert_eq!(add_to_list(&server, &log, loser, line).await, 1);
    for n in 0..5 {
        let lines = [1, 2].map(|by| format!("{by}-{n};"));
        tokio::join!(add_to_list(&server, &log, 1, &lines[0]), add_to_list(&server, &log, 2, &lines[1]));
    }
    server.app.stop();
    let server = start_with(&folder.0, |name| (name == "BOUND_PEOPLE").then(|| "off".into())).await;
    let list = decode_people_answer(&server.signed(&log, 3, "GET", "/v1/people", b"").await.body).unwrap().unwrap();
    let list = String::from_utf8(list).unwrap();
    let mut lines: Vec<_> = list.split_terminator(';').collect();
    lines.sort_unstable();
    assert_eq!(lines, ["1-0", "1-1", "1-2", "1-3", "1-4", "2-0", "2-1", "2-2", "2-3", "2-4", "one", "start", "two"]);

    let too_large = update(Some(list.as_bytes()), &vec![1; MAX_PEOPLE_BYTES + 1]);
    server.signed(&log, 1, "PUT", "/v1/people", &too_large).await.is(413, "too_large");
}

#[tokio::test(flavor = "multi_thread")]
async fn drops_and_lists_are_in_backups_and_gone_with_their_owner() {
    let (folder, elsewhere) = (Folder::new("person-backup"), Folder::new("person-restored"));
    let (server, log) = with_people(&folder.0, |_| None).await;
    server.signed(&log, 1, "DELETE", &drop_path(BEN), b"").await.is(204, "");
    server.visit(ANA, "PUT", &note_path(ANA, 1), b"a note from Ana").await.is(204, "");
    server.send_from(ANA, &file_from(&log, ANA, 7, 1000, &[2])).await;
    server.signed(&log, 1, "PUT", "/v1/people", &update(None, b"an encrypted list")).await.is(204, "");
    let newest = server.drop_status(ANA, "").await.newest;
    let mut backup = Vec::new();
    care::back_up(&folder.0, &mut backup).unwrap();
    let has = |bytes: &[u8], what: &[u8]| bytes.windows(what.len()).any(|some| some == what);
    assert!(!has(&backup, b"a note from Ana") && has(&backup, &drop_id(ANA).0));

    care::restore(&elsewhere.0, &mut &backup[..]).unwrap();
    let restored = start(&elsewhere.0).await;
    let (_, people) = restored.people_inbox(&log, 2, 0, 0).await;
    assert_eq!((people.list, people.notes), (Some(Sha256::digest(b"an encrypted list").into()), vec![]));
    let list = restored.signed(&log, 2, "GET", "/v1/people", b"").await;
    assert_eq!(decode_people_answer(&list.body).unwrap().unwrap(), b"an encrypted list");
    restored.visit(BEN, "GET", &drop_path(BEN), b"").await.is(401, "removed");
    tokio::time::sleep(Duration::from_secs(1)).await;
    restored.visit(ANA, "PUT", &note_path(ANA, 1), b"again").await.is(204, "");
    assert!(restored.drop_status(ANA, "").await.newest > newest);

    care::remove(&folder.0, &hex(&log.id().0)).unwrap();
    server.visit(ANA, "GET", &drop_path(ANA), b"").await.is(401, "unauthorized");
    assert_eq!(folder.files(), 0);
    let records = std::fs::read(folder.0.join("relay.sqlite")).unwrap();
    assert!(!has(&records, b"an encrypted list"));
    assert!(!has(&records, b"a note from Ana") && !has(&records, &drop_id(ANA).0) && !has(&records, &drop_id(BEN).0));
}

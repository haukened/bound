//! Files for any of the owner's devices at a real relay.
use common::enroll;

use super::*;

/// A file from device 1 for devices 2 and 3.
fn file_for_any(log: &IdentityLog, n: u8, length: usize) -> File {
    let mut file = File::new(log, n, length);
    let preamble = Preamble { sender: Sender::ForAny(common::id(1)), ..file.upload.preamble };
    file.upload = Upload::with_keys(preamble, &[2, 3]);
    file
}

/// A relay that knows an owner with devices 1 to 3.
async fn with_three(folder: &Path) -> (Server, IdentityLog) {
    let (server, log) = (start(folder).await, enroll(&two_devices(), 3, Policy::UNRESTRICTED));
    invite(folder, [1; 16]);
    assert_eq!(server.register(&log, [1; 16]).await.status, 201);
    (server, log)
}

impl Server {
    async fn send_any(&self, log: &IdentityLog, n: u8) -> File {
        let file = file_for_any(log, n, 1000);
        self.put(&file, 0, file.body(0)).await.is(202, "");
        self.put(&file, 1, file.body(1)).await.is(201, "");
        file
    }
    async fn any_inbox(&self, log: &IdentityLog, by: u8, after: u64, wait: u64) -> (Inbox, AnyInbox) {
        let reply = self.signed(log, by, "GET", &format!("/v1/inbox?after={after}&wait={wait}&people=1&any=1"), b"").await;
        assert_eq!(reply.status, 200);
        let (inbox, _, any) = decode_any_inbox(&reply.body).unwrap();
        (inbox, any)
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn every_device_hears_at_once_who_has_it() {
    let folder = Folder::new("any");
    let (server, log) = with_three(&folder.0).await;
    let file = file_for_any(&log, 7, 1000);
    server.put(&file, 1, file.body(1)).await.is(202, "");
    let (two, three, last) = tokio::join!(server.any_inbox(&log, 2, 0, 30), server.any_inbox(&log, 3, 0, 30), async {
        tokio::time::sleep(Duration::from_millis(300)).await;
        server.put(&file, 0, file.body(0)).await
    });
    last.is(201, "");
    assert_eq!((two.1.waiting.as_slice(), three.1.waiting.as_slice()), ([file.upload.id()].as_slice(), [file.upload.id()].as_slice()));
    assert_eq!(folder.files(), 2, "it's there once");

    let path = file.path();
    assert_eq!(server.signed(&log, 2, "GET", &format!("{path}/offer?any=1"), b"").await.body, file.upload.offer);
    let started = Instant::now();
    let ((_, claimed), answer) = tokio::join!(server.any_inbox(&log, 3, two.0.newest, 30), async {
        tokio::time::sleep(Duration::from_millis(300)).await;
        server.signed(&log, 2, "POST", &format!("{path}/claim?for=background&any=1"), b"").await
    });
    // Until the file's own time is up and 10 minutes, since that's sooner than a day.
    assert!(answer.status == 200 && (4000..=4200).contains(&answer.text().parse::<u64>().unwrap()));
    let settled = |fate| [Settled { transfer: file.upload.id(), device: common::id(2), fate }];
    assert_eq!((claimed.settled.as_slice(), claimed.waiting.len()), (settled(Fate::Claimed).as_slice(), 1));
    server.signed(&log, 3, "POST", &format!("{path}/receipt"), &file.upload.receipt(Outcome::Declined, 3)).await.is(409, "conflict");
    assert_eq!(server.fetch(&log, 2, &file, 1).await.body, file.bytes);
    let ((_, over), answer) = tokio::join!(server.any_inbox(&log, 3, two.0.newest, 30), async {
        tokio::time::sleep(Duration::from_millis(300)).await;
        server.signed(&log, 2, "POST", &format!("{path}/receipt"), &file.upload.receipt(Outcome::Delivered, 2)).await
    });
    answer.is(204, "");
    assert_eq!(over, AnyInbox { waiting: vec![], settled: settled(Fate::Delivered).into() });
    assert!(started.elapsed() < Duration::from_secs(10));
    assert_eq!(server.status(&log, &file).await, RelayStatus::Answered(file.upload.receipt(Outcome::Delivered, 2)));
    assert_eq!(folder.files(), 0);
}

/// What a device with v0.2 or v0.3 asks for, and what it hears.
#[tokio::test(flavor = "multi_thread")]
async fn an_older_device_hears_nothing_and_cannot_take_it() {
    let folder = Folder::new("any-old");
    let (server, log) = with_three(&folder.0).await;
    let queries = ["/v1/inbox?after=0&wait=0", "/v1/inbox?after=0&wait=0&people=1"];
    let mut before = vec![];
    for query in queries {
        before.push(server.signed(&log, 2, "GET", query, b"").await.body);
    }
    // One is waiting for news while it comes and goes.
    let started = Instant::now();
    let (reply, path) = tokio::join!(server.signed(&log, 2, "GET", "/v1/inbox?after=0&wait=2&people=1", b""), async {
        tokio::time::sleep(Duration::from_millis(200)).await;
        let file = server.send_any(&log, 7).await;
        for (method, path) in [("GET", "offer"), ("POST", "claim"), ("POST", "claim?for=background"), ("POST", "claim?any=0")] {
            server.signed(&log, 2, method, &format!("{}/{path}", file.path()), b"").await.is(404, "not_found");
        }
        file.path()
    });
    assert!(started.elapsed() >= Duration::from_secs(2), "it wasn't woken");
    assert_eq!(reply.body, before[1]);
    for (query, before) in queries.iter().zip(&before) {
        assert_eq!(&server.signed(&log, 2, "GET", query, b"").await.body, before);
    }
    assert_eq!(server.fetch(&log, 2, &file_for_any(&log, 7, 1000), 1).await.status, 409);
    // After its update, it's there.
    assert_eq!(server.any_inbox(&log, 2, 0, 0).await.1.waiting.len(), 1);
    assert_eq!(server.signed(&log, 2, "POST", &format!("{path}/claim?any=1"), b"").await.status, 200);
}

#[tokio::test(flavor = "multi_thread")]
async fn one_of_two_claims_at_once_wins_1000_times() {
    let folder = Folder::new("any-claims");
    let (server, log) = with_three(&folder.0).await;
    let file = server.send_any(&log, 7).await;
    let claim = format!("{}/claim?any=1", file.path());
    for round in 0..1000 {
        let ask = |by| server.signed(&log, by, "POST", &claim, b"");
        let (two, three) = tokio::join!(ask(2), ask(3));
        let winner = match (two.status, three.status) {
            (200, 409) => 2,
            (409, 200) => 3,
            both => panic!("{both:?}"),
        };
        if round % 100 == 0 {
            assert_eq!(server.any_inbox(&log, 5 - winner, 0, 0).await.1.settled[0].device, common::id(winner));
            let payload = format!("{}/payload", file.path());
            assert_eq!(server.signed(&log, 5 - winner, "GET", &payload, b"").await.status, 409);
            assert_eq!(server.signed(&log, winner, "GET", &payload, b"").await.status, 200);
        }
        assert_eq!(server.signed(&log, winner, "DELETE", &format!("{}/claim", file.path()), b"").await.status, 204);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_database_of_v03_keeps_the_files_that_wait() {
    let folder = Folder::new("upgrade-v03");
    let (server, log) = people::with_people(&folder.0, |_| None).await;
    let own = File::new(&log, 7, 1000);
    for number in [0, 1] {
        server.put(&own, number, own.body(number)).await;
    }
    let [waiting, answered] = [8, 9].map(|n| people::file_from(&log, people::ANA, n, 1000, &[2, 3]));
    for file in [&waiting, &answered] {
        server.send_from(people::ANA, file).await;
    }
    let receipt = answered.upload.receipt(Outcome::Declined, 3);
    server.signed(&log, 3, "POST", &format!("{}/receipt", answered.path()), &receipt).await.is(204, "");
    server.app.stop();

    let records = rusqlite::Connection::open(folder.0.join("relay.sqlite")).unwrap();
    let undo = "DROP INDEX answered_for_any; ALTER TABLE transfer DROP COLUMN any_to; ALTER TABLE push_token DROP COLUMN knows_any;
        INSERT INTO push_token SELECT id, zeroblob(32), x'01', 5 FROM identity; PRAGMA user_version = 3;";
    records.execute_batch(undo).unwrap();
    let rows = |sql: &str| {
        let mut query = records.prepare(sql).unwrap();
        let columns = query.column_count();
        let read = |row: &rusqlite::Row| (0..columns).map(|n| row.get::<_, rusqlite::types::Value>(n)).collect::<Result<Vec<_>, _>>();
        query.query_map([], read).unwrap().collect::<Result<Vec<_>, _>>().unwrap()
    };
    let tables = [
        "SELECT id, sender, preamble, expires_at, recipients, stored, claimed_by, ended_at, ending, receipt, person_to FROM transfer",
        "SELECT * FROM part",
        "SELECT identity, device, token, saved_at FROM push_token",
        "SELECT * FROM drop_box",
        "SELECT * FROM identity",
    ];
    let before = tables.map(rows);
    assert_eq!(before.each_ref().map(Vec::len), [3, 6, 1, 2, 1]);

    let server = start(&folder.0).await;
    assert_eq!(tables.map(rows), before);
    assert_eq!(rows("SELECT knows_any FROM push_token"), [[rusqlite::types::Value::Integer(0)]], "no app from before knows them");
    let reply = server.signed(&log, 2, "GET", "/v1/inbox?after=0&wait=0&people=1", b"").await;
    let (inbox, people) = decode_people_inbox(&reply.body).unwrap();
    assert_eq!((inbox.waiting, people.settled.len()), (vec![own.upload.id(), waiting.upload.id()], 1));
    for file in [&own, &waiting] {
        assert_eq!(server.signed(&log, 2, "POST", &format!("{}/claim", file.path()), b"").await.status, 200);
        assert_eq!(server.signed(&log, 2, "GET", &format!("{}/payload", file.path()), b"").await.body, file.bytes);
    }
    // And now it takes the new sort too, and keeps it over a restart.
    let file = server.send_any(&log, 10).await;
    let again = start(&folder.0).await;
    assert_eq!(again.any_inbox(&log, 3, 0, 0).await.1.waiting, [file.upload.id()]);
}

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
        let (inbox, _, any) = self.whole_inbox(log, by, after, wait).await;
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
    assert_eq!(server.signed(&log, 2, "GET", &format!("{path}/offer"), b"").await.body, file.upload.offer);
    let started = Instant::now();
    let ((_, claimed), answer) = tokio::join!(server.any_inbox(&log, 3, two.0.newest, 30), async {
        tokio::time::sleep(Duration::from_millis(300)).await;
        server.signed(&log, 2, "POST", &format!("{path}/claim?for=background"), b"").await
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

#[tokio::test(flavor = "multi_thread")]
async fn one_of_two_claims_at_once_wins_1000_times() {
    let folder = Folder::new("any-claims");
    let (server, log) = with_three(&folder.0).await;
    let file = server.send_any(&log, 7).await;
    let claim = format!("{}/claim", file.path());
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

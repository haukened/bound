//! A phone whose system downloads parts while the app is closed, as iOS does.
use super::*;

/// The phone's app and its system. Its keys are those of the tests' Mac.
struct Pocket<'a> {
    app: Mac<'a>,
    connection: Arc<RelayConnection>,
    /// What the system still has to get.
    system: Vec<(Vec<u8>, RelayDownload)>,
    valid_until: u64,
    space: u64,
    /// Which parts were ever handed over.
    asked: Vec<u64>,
    placed: Vec<Vec<u8>>,
    /// How often the hardware key was used.
    opened: usize,
}

impl<'a> Pocket<'a> {
    fn new(app: Mac<'a>) -> Self {
        let connection = Self::connection(&app, &[]);
        Self { app, connection, system: vec![], valid_until: 0, space: 0, asked: vec![], placed: vec![], opened: 0 }
    }
    fn connection(app: &Mac, system: &[(Vec<u8>, RelayDownload)]) -> Arc<RelayConnection> {
        let connection = RelayConnection::open(&app.app.identity(), Arc::new(TestSigner(4)), app.inbox.transfers.clone()).unwrap();
        connection.use_system_downloads(system.iter().map(|(id, _)| id.clone()).collect());
        connection
    }
    /// The app is closed, and opens again. The system went on meanwhile.
    fn reopen(&mut self) {
        self.connection.close();
        self.app.inbox.transfers = Transfers::new(self.app.app.store.clone(), self.app.inbox.folder.to_str().unwrap()).unwrap();
        self.connection = Self::connection(&self.app, &self.system);
        self.asked.clear();
    }
    /// The app only connects again.
    fn reconnect(&mut self) {
        self.connection.close();
        self.connection = Self::connection(&self.app, &self.system);
    }
    fn start(&mut self) {
        self.carry_out(self.connection.start());
    }
    fn update(&mut self) {
        self.carry_out(self.connection.update_transfers(vec![]));
    }
    /// Does everything but the downloads.
    fn carry_out(&mut self, mut steps: Vec<RelayStep>) {
        while !steps.is_empty() {
            match steps.remove(0) {
                RelayStep::Ask { request } if request.waits > 0 => {}
                RelayStep::Ask { request } => {
                    let (status, body) = self.app.relay.ask(&request);
                    steps.extend(self.connection.answered(request.number, status, &body));
                }
                RelayStep::Connected => steps.extend(self.connection.update_transfers(vec![])),
                RelayStep::OpenFileKey { key } => {
                    self.opened += 1;
                    let opened = open_file_key(4, &self.app.prekeys, &key);
                    steps.extend(self.connection.file_key_opened(key.transfer, opened, self.app.saves_automatically).unwrap());
                }
                RelayStep::HandOverDownloads { transfer, downloads, valid_until, space } => {
                    assert!(!self.system.iter().any(|(id, _)| *id == transfer), "never twice");
                    (self.valid_until, self.space) = (valid_until, space);
                    self.asked.extend(downloads.iter().map(|download| download.part));
                    self.system.extend(downloads.into_iter().map(|download| (transfer.clone(), download)));
                }
                RelayStep::TakeBack { transfer } => self.system.retain(|(id, _)| *id != transfer),
                RelayStep::PlaceFile { path, .. } => {
                    if self.app.place == PlaceResult::Done {
                        self.placed.push(std::fs::read(path).unwrap());
                    }
                    steps.extend(self.connection.placed(self.app.place));
                }
                RelayStep::SavePrekeys { secrets } => {
                    self.app.prekeys.extend(secrets);
                    steps.extend(self.connection.publish_prekeys());
                }
                RelayStep::Download { .. } | RelayStep::Progress { .. } => panic!("only the system downloads"),
                RelayStep::Ended { problem } => panic!("{problem:?}"),
                _ => {}
            }
        }
    }
    /// The system gets its next part, and moves it to its place. The app may not be running.
    fn system_gets_one(&mut self, change: impl FnOnce(&mut Vec<u8>)) -> (Vec<u8>, u64, u16, u32) {
        let (id, download) = self.system.remove(0);
        let (status, mut body) = self.app.relay.fetch(&download);
        if status == 200 {
            assert_eq!(body.len() as u64, download.bytes);
            change(&mut body);
            std::fs::write(download.path, body).unwrap();
        }
        let left = self.system.iter().filter(|(other, _)| *other == id).count();
        (id, download.part, status, left as u32)
    }
    fn get_one(&mut self) {
        self.get_one_with(|_| {});
    }
    fn get_one_with(&mut self, change: impl FnOnce(&mut Vec<u8>)) {
        let (id, part, status, left) = self.system_gets_one(change);
        self.carry_out(self.connection.system_downloaded(id, part, Some(status), left));
    }
    /// The system gives up on its next part, or some proxy answers.
    fn lose_one(&mut self, status: Option<u16>) {
        let (id, download) = self.system.remove(0);
        let left = self.system.iter().filter(|(other, _)| *other == id).count();
        self.carry_out(self.connection.system_downloaded(id, download.part, status, left as u32));
    }
    fn parts(&self) -> Vec<u64> {
        self.system.iter().map(|(_, download)| download.part).collect()
    }
    /// What's in the folder for files that arrive.
    fn arriving(&self) -> usize {
        std::fs::read_dir(self.app.inbox.folder.join("Arriving")).unwrap().count()
    }
}

/// Sends a file, and brings it to the relay.
fn send(relay: &TestRelay, (phone, outbox): (&App, &Outbox), to: &App, bytes: usize) -> Vec<u8> {
    let id = outbox.send(phone, to, bytes).unwrap().id;
    sync(relay, (phone, outbox));
    id
}
fn sync(relay: &TestRelay, (phone, outbox): (&App, &Outbox)) {
    relay.visit_with(phone, &outbox.transfers, vec![], usize::MAX);
}
fn sent(outbox: &Outbox, id: &[u8]) -> TransferStatus {
    outbox.transfers.list(&outbox.identity, http::now()).unwrap().into_iter().find(|file| file.id == id).unwrap().status
}

const DAMAGED: TransferStatus = TransferStatus::Failed { problem: TransferProblem::Damaged };
const NO_SPACE: TransferStatus = TransferStatus::Failed { problem: TransferProblem::NoSpace };

#[test]
fn the_system_downloads_while_the_app_is_closed() {
    let relay = TestRelay::new("fetch");
    let (from, outbox, app) = ready(&relay, "fetch");
    let id = send(&relay, (&from, &outbox), &app.app, 65 * MIB);
    let mut phone = Pocket::new(app);
    phone.start();
    assert_eq!((phone.parts(), phone.opened), (vec![1, 2], 1));
    let end = phone.app.inbox.transfers.received(id.clone()).unwrap().unwrap().expires_at;
    assert!((end + 595..=end + 605).contains(&phone.valid_until), "ten minutes after the end");
    assert_eq!(phone.space, (65 + 64 + 1) * MIB as u64 + 65 * 16);
    phone.update();
    assert_eq!((phone.parts(), phone.opened), (vec![1, 2], 1), "nothing twice");

    // A part comes while the app is closed. The next launch has no network.
    phone.system_gets_one(|_| {});
    phone.reopen();
    let parts = phone.app.inbox.folder.join("Arriving").join(format!("{}.parts", bound_relay::hex(&id)));
    assert_eq!(std::fs::read_dir(&parts).unwrap().count(), 1);
    phone.update();
    // One of its chunks ends in the next part.
    assert_eq!(std::fs::metadata(parts.with_extension("")).unwrap().len(), 63 * MIB as u64, "put together as far as possible");
    assert_eq!(phone.app.status(), [TransferStatus::Accepted]);
    // The last one is lost, because the owner closed the app by force.
    phone.system.clear();
    phone.reopen();
    phone.start();
    assert_eq!(phone.asked, [2], "only what's missing");
    phone.get_one();
    assert!(phone.placed == [vec![7; 65 * MIB]]);
    assert_eq!((phone.app.status(), parts_at(&relay), phone.arriving()), (vec![TransferStatus::Delivered], 0, 0));
    sync(&relay, (&from, &outbox));
    assert_eq!(sent(&outbox, &id), TransferStatus::Delivered);
    phone.reopen();
    phone.start();
    assert_eq!((phone.placed.len(), phone.parts()), (1, vec![]));
}

#[test]
fn everything_can_come_while_the_app_is_closed() {
    let relay = TestRelay::new("fetch-all");
    let (from, outbox, app) = ready(&relay, "fetch-all");
    // An empty file has a part as well.
    let ids = [65 * MIB, 5, 0].map(|bytes| send(&relay, (&from, &outbox), &app.app, bytes));
    let mut phone = Pocket::new(app);
    phone.start();
    assert_eq!(phone.parts(), [1, 2, 1, 1], "all of them at once");
    while !phone.system.is_empty() {
        phone.system_gets_one(|_| {});
    }
    phone.reopen();
    phone.update();
    let mut sizes: Vec<_> = phone.placed.iter().map(Vec::len).collect();
    sizes.sort_unstable();
    assert_eq!(sizes, [0, 5, 65 * MIB], "before the relay answered anything but the receipts");
    assert_eq!((phone.arriving(), parts_at(&relay)), (0, 0));
    sync(&relay, (&from, &outbox));
    assert!(ids.iter().all(|id| sent(&outbox, id) == TransferStatus::Delivered));
}

#[test]
fn a_damaged_part_is_fetched_once_more() {
    let relay = TestRelay::new("fetch-damaged");
    let (from, outbox, app) = ready(&relay, "fetch-damaged");
    let good = send(&relay, (&from, &outbox), &app.app, 65 * MIB);
    let mut phone = Pocket::new(app);
    phone.start();
    phone.asked.clear();
    phone.get_one_with(|part| part[MIB * 3] ^= 1);
    assert_eq!((phone.parts(), phone.placed.len()), (vec![2], 0));
    phone.get_one();
    assert_eq!((phone.parts(), phone.asked.clone()), (vec![1], vec![1]), "the other part is still good");
    phone.get_one();
    assert!(phone.placed == [vec![7; 65 * MIB]]);

    // The same place is damaged again. Nothing is saved, and the sender hears.
    let bad = send(&relay, (&from, &outbox), &phone.app.app, 5);
    phone.reopen();
    phone.start();
    phone.get_one_with(|part| part[9] ^= 1);
    phone.get_one_with(|part| part[9] ^= 1);
    assert_eq!((phone.app.status()[0], phone.placed.len(), phone.arriving(), phone.parts()), (DAMAGED, 1, 0, vec![]));
    sync(&relay, (&from, &outbox));
    assert_eq!((sent(&outbox, &good), sent(&outbox, &bad)), (TransferStatus::Delivered, DAMAGED));
}

#[test]
fn the_system_doesnt_try_forever() {
    let relay = TestRelay::new("fetch-tries");
    let (from, outbox, app) = ready(&relay, "fetch-tries");
    let id = send(&relay, (&from, &outbox), &app.app, 5);
    let mut phone = Pocket::new(app);
    phone.start();
    let mut tries = 0;
    while !phone.system.is_empty() {
        phone.lose_one([None, Some(502), Some(200)][tries % 3]);
        tries += 1;
        assert!(tries < 20);
    }
    assert_eq!(tries, 3);
    phone.update();
    assert!(phone.parts().is_empty());
    sync(&relay, (&from, &outbox));
    outbox.transfers.cancel(id).unwrap();
    sync(&relay, (&from, &outbox));
    assert_eq!(parts_at(&relay), 0, "the claim was given back");

    // The claim lapsed while there was no network. It's made again, and what's here stays.
    let id = send(&relay, (&from, &outbox), &phone.app.app, 65 * MIB);
    phone.reopen();
    phone.start();
    phone.get_one();
    let lapse = "UPDATE transfer SET claimed_until = 1 WHERE claimed_until IS NOT NULL";
    assert_eq!(rusqlite::Connection::open(relay.folder.join("relay.sqlite")).unwrap().execute(lapse, []).unwrap(), 1);
    assert_eq!(relay.fetch(&phone.system[0].1).0, 409);
    phone.get_one();
    assert_eq!((phone.parts(), phone.asked.clone()), (vec![2], vec![1, 2, 2]));
    phone.get_one();
    assert_eq!(phone.placed.len(), 1);
    sync(&relay, (&from, &outbox));
    assert_eq!(sent(&outbox, &id), TransferStatus::Delivered);
}

#[test]
fn a_process_with_little_memory_prepares_downloads() {
    let relay = TestRelay::new("fetch-light");
    let (from, outbox, mut app) = ready(&relay, "fetch-light");
    app.saves_automatically = false;
    let [other, first, second, third] = [5, 65 * MIB, 5, 5].map(|bytes| send(&relay, (&from, &outbox), &app.app, bytes));
    let mut phone = Pocket::new(app);
    let light = |phone: &mut Pocket, id: &[u8]| {
        phone.reopen();
        phone.carry_out(phone.connection.start_with(id.to_vec()));
    };
    assert_eq!(phone.app.inbox.transfers.received(first.clone()), Ok(None));
    light(&mut phone, &first);
    let file = phone.app.inbox.transfers.received(first.clone()).unwrap().unwrap();
    assert_eq!((file.name.as_str(), file.size, file.media_type.as_str()), ("Holiday.mov", 65 * MIB as u64, "video/quicktime"));
    assert_eq!((file.status, phone.parts()), (TransferStatus::Waiting, vec![]), "the owner is asked");
    assert_eq!(phone.app.inbox.transfers.received(other), Ok(None), "nothing else was looked at");

    // The owner says yes, there and then. What's here is left to the app.
    phone.app.inbox.transfers.accept(first.clone()).unwrap();
    phone.update();
    assert_eq!((phone.parts(), phone.arriving()), (vec![1, 2], 1));
    phone.system_gets_one(|_| {});
    phone.opened = 0;
    light(&mut phone, &first);
    phone.update();
    let folder = phone.app.inbox.folder.join("Arriving").join(bound_relay::hex(&first));
    assert_eq!((phone.opened, folder.exists(), phone.parts()), (0, false, vec![2]));

    // Another file is wanted without asking.
    phone.app.saves_automatically = true;
    light(&mut phone, &second);
    assert_eq!(phone.parts(), [2, 1]);

    // One is declined from its notification, and another is gone.
    phone.app.saves_automatically = false;
    light(&mut phone, &third);
    phone.app.inbox.transfers.decline(&phone.app.app.identity(), Arc::new(TestSigner(4)), third.clone(), http::now()).unwrap();
    light(&mut phone, &third);
    sync(&relay, (&from, &outbox));
    assert_eq!(sent(&outbox, &third), TransferStatus::Declined);
    light(&mut phone, &[9; 16]);
    light(&mut phone, &[9; 3]);

    // The app goes on with all of it.
    phone.reopen();
    phone.start();
    phone.get_one();
    phone.get_one();
    assert_eq!(phone.placed.len(), 2);
}

#[test]
fn a_file_that_cant_be_placed_now_is_kept() {
    let relay = TestRelay::new("fetch-locked");
    let (from, outbox, mut app) = ready(&relay, "fetch-locked");
    app.place = PlaceResult::Unavailable;
    send(&relay, (&from, &outbox), &app.app, 5);
    let mut phone = Pocket::new(app);
    phone.start();
    phone.get_one();
    assert_eq!((phone.app.status(), phone.placed.len()), (vec![TransferStatus::Accepted], 0));
    // The transfer ends at the relay, and its time runs out before the phone is unlocked.
    rusqlite::Connection::open(relay.folder.join("relay.sqlite")).unwrap().execute("DELETE FROM transfer", []).unwrap();
    phone.reopen();
    let week = http::now() + 7 * 86400;
    assert_eq!(phone.app.inbox.transfers.list(&phone.app.app.identity(), week).unwrap()[0].status, TransferStatus::Accepted);
    phone.app.place = PlaceResult::Done;
    phone.start();
    assert!(phone.placed == [vec![7; 5]]);
    assert_eq!((phone.app.status(), phone.arriving()), (vec![TransferStatus::Delivered], 0));
}

#[test]
fn too_little_space_leaves_nothing_behind() {
    let relay = TestRelay::new("fetch-full");
    let (from, outbox, app) = ready(&relay, "fetch-full");
    let id = send(&relay, (&from, &outbox), &app.app, 65 * MIB);
    let mut phone = Pocket::new(app);
    phone.start();
    phone.get_one();
    phone.carry_out(phone.connection.no_space_for(id.clone()));
    assert_eq!((phone.app.status(), phone.arriving(), phone.parts()), (vec![NO_SPACE], 0, vec![]));
    assert_eq!(parts_at(&relay), 3, "the relay keeps it");
    phone.reconnect();
    phone.start();
    assert_eq!(phone.parts(), [1, 2], "from the start");
    while !phone.system.is_empty() {
        phone.get_one();
    }
    assert_eq!(phone.placed.len(), 1);
}

#[test]
fn the_system_stops_with_what_isnt_wanted() {
    let relay = TestRelay::new("fetch-stop");
    let (from, outbox, app) = ready(&relay, "fetch-stop");
    let id = send(&relay, (&from, &outbox), &app.app, 65 * MIB);
    let mut phone = Pocket::new(app);
    phone.start();
    phone.system_gets_one(|_| {});
    // Its time runs out. The parts that came get a day more, and then nothing is left.
    let list = |phone: &Pocket, later| phone.app.inbox.transfers.list(&phone.app.app.identity(), http::now() + later).unwrap()[0].status;
    assert_eq!(list(&phone, 86400), TransferStatus::Accepted);
    assert_eq!(list(&phone, 86400 + 4000), TransferStatus::Expired);
    phone.update();
    assert_eq!((phone.parts(), phone.arriving()), (vec![], 0));

    // The relay says that it's over.
    let gone = send(&relay, (&from, &outbox), &phone.app.app, 5);
    phone.reconnect();
    phone.start();
    assert_eq!(phone.parts(), [1]);
    rusqlite::Connection::open(relay.folder.join("relay.sqlite")).unwrap().execute("DELETE FROM transfer", []).unwrap();
    phone.get_one();
    assert_eq!((phone.parts(), phone.app.status()[0], phone.placed.len()), (vec![], TransferStatus::Accepted, 0), "only the relay says so");
    assert_ne!(gone, id);
}

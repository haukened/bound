//! Devices that are never near each other, and a real relay between them. Each device is a program of its own, and
//! the relay is the one that owners run, on this same computer. Codes, words and files are made up for this.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]
#[allow(dead_code, missing_docs)]
#[path = "../../bound-ffi/tests/common/mod.rs"]
mod common;

use std::{
    io::{BufRead as _, BufReader, Read, Write},
    net::{Shutdown, TcpListener, TcpStream},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering::SeqCst},
    },
    thread,
};

use bound_relay::{http::now, store::SqliteStore};
use bound_relay_core::{RelayStore as _, hash_invite};
use bound_wire::{Invite, write_relay_code};
use common::relay::TestRelay;

/// A network between devices and the relay that can break off.
#[derive(Default)]
struct Network {
    /// After this many bytes from the relay, a connection ends. Once.
    breaks_after: AtomicU64,
    /// From which bytes on files were asked for.
    resumed: Mutex<Vec<u64>>,
}

impl Network {
    /// Returns where devices reach the relay.
    fn open(self: &Arc<Self>, relay: &str) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        let (network, relay) = (self.clone(), relay.trim_start_matches("http://").to_owned());
        thread::spawn(move || {
            for device in listener.incoming().flatten() {
                let Ok(relay) = TcpStream::connect(&relay) else { continue };
                let (from_device, to_relay, heard) = (device.try_clone().unwrap(), relay.try_clone().unwrap(), network.clone());
                thread::spawn(move || carry(from_device, to_relay, |bytes| heard.look_for_range(bytes)));
                let network = network.clone();
                thread::spawn(move || {
                    let mut count = 0;
                    carry(relay, device, |bytes| {
                        count += bytes.len() as u64;
                        let most = network.breaks_after.load(SeqCst);
                        most == 0 || count < most || network.breaks_after.swap(0, SeqCst) == 0
                    });
                });
            }
        });
        address
    }

    fn look_for_range(&self, bytes: &[u8]) -> bool {
        let text = String::from_utf8_lossy(bytes).to_lowercase();
        let from: Option<u64> = text.split_once("range: bytes=").and_then(|(_, rest)| rest.split_once('-')?.0.parse().ok());
        self.resumed.lock().unwrap().extend(from);
        true
    }
}

/// Carries bytes until either side ends it, or `goes_on` says no.
fn carry(mut from: TcpStream, mut to: TcpStream, mut goes_on: impl FnMut(&[u8]) -> bool) {
    let mut bytes = vec![0; 1 << 16];
    while let Ok(count @ 1..) = from.read(&mut bytes) {
        if !goes_on(&bytes[..count]) || to.write_all(&bytes[..count]).is_err() {
            let _ = from.shutdown(Shutdown::Both);
            let _ = to.shutdown(Shutdown::Both);
            return;
        }
    }
    let _ = to.shutdown(Shutdown::Write);
}

/// What lets one owner in.
fn code(relay: &TestRelay) -> String {
    let mut store = SqliteStore::open(&relay.folder.join("relay.sqlite")).unwrap();
    store.add_invite(hash_invite(&[7; 16]), now() + 600).unwrap();
    write_relay_code(&Invite { relay: relay.address.clone(), code: [7; 16] })
}

struct World {
    folder: PathBuf,
    relay: TestRelay,
    network: Arc<Network>,
    address: String,
    /// Somebody else's relay, and where devices reach it. It takes only small files.
    theirs: TestRelay,
    their_address: String,
}

impl World {
    fn new(test: &str) -> Self {
        let folder = std::env::temp_dir().join(format!("bound-engine-{test}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).unwrap();
        let (relay, network) = (TestRelay::new(&format!("engine-{test}")), Arc::new(Network::default()));
        let address = network.open(&relay.serve());
        let theirs = TestRelay::named(&format!("engine-{test}-small"), "theirs");
        let their_address = theirs.serve();
        Self { folder, relay, network, address, theirs, their_address }
    }

    /// What lets one owner in.
    fn code(&self) -> String {
        code(&self.relay)
    }

    fn start(&self, device: &str, arguments: &[&str], input: &str) -> Child {
        let mut child = Command::new(env!("CARGO_BIN_EXE_bound-engine"))
            .arg(self.folder.join(device))
            .args(arguments)
            .current_dir(&self.folder)
            .env("BOUND_TEST_RELAY", &self.address)
            .env("BOUND_TEST_THEIR_RELAY", &self.their_address)
            .env("BOUND_MARK", format!("relay-{}-", std::process::id()))
            .env("BOUND_TEST_APART", "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        child.stdin.take().unwrap().write_all(input.as_bytes()).unwrap();
        child
    }

    /// Waits until the program is done, and returns what it said.
    fn end(&self, device: &str, child: Child, works: bool) -> String {
        let output = child.wait_with_output().unwrap();
        let text = String::from_utf8_lossy(&output.stdout).into_owned();
        let log = std::fs::read_to_string(self.folder.join(device).join("debug-log/Bound log.txt")).unwrap_or_default();
        println!("== {device}\n{text}{log}");
        // It may end up in a public report.
        for private in [" PC", ".bin", "relay.example", "Sam", "Ana", "127.0", "::1", "/", "\\"] {
            assert!(!log.contains(private), "the log has {private}");
        }
        assert_eq!(output.status.success(), works, "{device}: {text}");
        text
    }

    fn run(&self, device: &str, arguments: &[&str], input: &str) -> String {
        self.end(device, self.start(device, arguments, input), true)
    }

    /// What's wrong, which something has to be.
    fn fails(&self, device: &str, arguments: &[&str], input: &str) -> String {
        self.end(device, self.start(device, arguments, input), false)
    }

    /// Has the owners of two devices add each other.
    fn meet(&self, (one, name): (&str, &str), (two, other): (&str, &str)) {
        let mut first = self.start(one, &["meet", name], "");
        let mut lines = BufReader::new(first.stdout.take().unwrap()).lines();
        let digits = lines.find_map(|line| Some(line.unwrap().strip_prefix("Digits: ")?.to_owned())).unwrap();
        assert!(self.run(two, &["meet", other, &digits], "").contains(&format!("Added {name}.")));
        let rest = lines.map(Result::unwrap).collect::<Vec<_>>().join("\n");
        assert!(first.wait().unwrap().success() && rest.contains(&format!("Added {other}.")), "{rest}");
    }

    fn file(&self, name: &str, length: usize) -> Vec<u8> {
        let mut content = vec![0; length];
        getrandom::fill(&mut content).unwrap();
        std::fs::write(self.folder.join(name), &content).unwrap();
        content
    }

    fn received(&self, device: &str, name: &str) -> Vec<u8> {
        std::fs::read(Path::new(&self.folder).join(device).join("Received").join(name)).unwrap()
    }
}

impl Drop for World {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.folder);
    }
}

#[test]
fn files_and_lost_devices_go_through_a_relay() {
    let world = World::new("files");
    world.run("one", &["setup", "First PC", "words"], "");
    let words = std::fs::read_to_string(world.folder.join("words")).unwrap();
    let added = world.run("one", &["relay"], &world.code());
    assert!(added.contains("Use relay.example? Yes.") && added.contains("Relay: Online"));

    // The second device only ever knows the words and the relay.
    let found = world.run("two", &["recover", "Second PC", "relay.example"], &words);
    assert!(found.contains("Found First PC.") && found.contains("Devices: Second PC, First PC"));

    // The receiver is off until all of it is at the relay, and then the sender is.
    let content = world.file("One way.bin", 3_000_000);
    assert!(world.run("one", &["leave", "One way.bin"], "").contains("Sent."));
    assert!(world.run("one", &["look"], "").contains("One way.bin: Sent"));
    world.run("two", &["receive"], "");
    assert!(world.received("two", "One way.bin") == content);
    assert!(world.run("one", &["look"], "").contains("One way.bin: Delivered"));
    assert!(world.network.resumed.lock().unwrap().is_empty());

    // The other way, and the network breaks off in the middle.
    let content = world.file("And back.bin", 20_000_000);
    assert!(world.run("two", &["leave", "And back.bin"], "").contains("Sent."));
    world.network.breaks_after.store(8_000_000, SeqCst);
    world.run("one", &["receive"], "");
    assert!(world.received("one", "And back.bin") == content);
    assert_eq!(world.network.breaks_after.load(SeqCst), 0);
    let resumed = world.network.resumed.lock().unwrap().clone();
    assert!(matches!(resumed[..], [from] if from > 1_000_000), "{resumed:?}");

    // The relay keeps nothing that has arrived.
    let after = world.run("two", &["look"], "");
    assert!(after.contains("And back.bin: Delivered") && after.contains("Relay: Online, 0 of"));
    assert_eq!(world.relay.parts(), 0);

    // A third device replaces the first, which the relay lets in no more.
    let found = world.run("three", &["recover", "Third PC", "relay.example", "First PC"], &words);
    assert!(found.contains("Found First PC, Second PC.") && found.contains("Devices: Third PC, Second PC"));
    world.run("one", &["until", "Not allowed"], "");
    assert!(world.run("two", &["look"], "").contains("Devices: Second PC, Third PC"));

    // One of them leaves the relay, and the other hears there that it isn't used any more.
    world.run("three", &["no-relay"], "");
    world.run("two", &["until", "No relay"], "");
}

#[test]
fn says_what_is_wrong() {
    let mut world = World::new("wrong");
    world.run("one", &["setup", "First PC", "words"], "");
    let words = std::fs::read_to_string(world.folder.join("words")).unwrap();
    assert!(world.fails("one", &["relay"], "hello").contains("Not a code from a relay"));
    assert!(world.fails("two", &["recover", "Second PC", "not an address"], &words).contains("Not an address"));
    assert!(world.fails("two", &["recover", "Second PC", "relay.example"], "hello").contains("Wrong words"));
    // The relay doesn't know these words yet.
    assert!(world.fails("two", &["recover", "Second PC", "relay.example"], &words).contains("No devices found"));

    // A code works once.
    let code = world.code();
    world.run("one", &["relay"], &code);
    world.run("other", &["setup", "Other PC"], "");
    assert!(world.fails("other", &["relay"], &code).contains("Not added, code expired"));

    // Nobody answers.
    let gone = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap();
    world.address = format!("http://{gone}");
    world.run("one", &["until", "Offline"], "");
    assert!(world.fails("other", &["relay"], &code).contains("Not added, relay offline"));
    assert!(world.fails("two", &["recover", "Second PC", "relay.example"], &words).contains("Relay offline"));
}

/// Ana has no relay at first, and Sam has one.
#[test]
fn people_reach_each_other_through_relays() {
    let mut world = World::new("people");
    world.run("ana", &["setup", "Ana's PC", "words"], "");
    let words = std::fs::read_to_string(world.folder.join("words")).unwrap();
    world.run("sam", &["setup", "Sam's PC"], "");
    world.run("sam", &["relay"], &code(&world.theirs));
    world.meet(("ana", "Ana"), ("sam", "Sam"));

    // Sam's PC is off when she sends, and hers is when he takes it.
    let content = world.file("To Sam.bin", 300_000);
    assert!(world.run("ana", &["post", "To Sam.bin"], "").contains("Sent."));
    assert!(world.run("sam", &["take"], "").contains("To Sam.bin from Ana"));
    assert!(world.received("sam", "To Sam.bin") == content);
    world.run("ana", &["status", "To Sam.bin", "Delivered"], "");

    world.file("Unwanted.bin", 1000);
    world.run("ana", &["post", "Unwanted.bin"], "");
    world.run("sam", &["refuse"], "");
    world.run("ana", &["status", "Unwanted.bin", "Not delivered, declined"], "");
    world.file("Huge.bin", 5_000_000);
    assert!(world.run("ana", &["post", "Huge.bin"], "").contains("Not sent, too large."));
    world.run("ana", &["cancel", "Huge.bin"], "");

    // She gets a relay too, which his hears of with her next file. But his is gone for a while.
    world.run("ana", &["relay"], &world.code());
    let place = std::mem::replace(&mut world.their_address, format!("http://{}", TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap()));
    world.file("Later.bin", 1000);
    assert!(world.run("ana", &["post", "Later.bin"], "").contains("Not sent, Sam's relay is offline."));
    world.their_address = place;
    world.run("ana", &["status", "Later.bin", "Sent"], "");
    world.run("sam", &["take"], "");

    // By now he knows that files for her go to hers.
    let content = world.file("To Ana.bin", 400_000);
    let taking = world.start("ana", &["take"], "");
    assert!(world.run("sam", &["post", "To Ana.bin"], "").contains("Sent."));
    world.end("ana", taking, true);
    assert!(world.received("ana", "To Ana.bin") == content);
    world.run("sam", &["status", "To Ana.bin", "Delivered"], "");
    assert_eq!((world.relay.parts(), world.theirs.parts()), (0, 0));

    // She loses her PC. The new one learns from the relay whom she knew, and asks her before anything goes to them.
    world.run("new", &["recover", "New PC", "relay.example", "Ana's PC"], &words);
    let kept = world.run("new", &["keep"], "");
    assert!(kept.contains("Sam: Sending to Sam paused") && kept.contains("Kept."));
    let content = world.file("Again.bin", 2000);
    let taking = world.start("sam", &["take"], "");
    assert!(world.run("new", &["post", "Again.bin"], "").contains("Sent."));
    world.end("sam", taking, true);
    assert!(world.received("sam", "Again.bin") == content);

    // He removes her, and his relay takes nothing from her any more.
    world.file("Last.bin", 1000);
    world.run("new", &["post", "Last.bin"], "");
    world.run("sam", &["part"], "");
    world.run("sam", &["look"], "");
    world.run("new", &["status", "Last.bin", "Not sent, no longer available"], "");

    // Her relay can't be asked, so it may still have her identity. Later it can.
    let place = std::mem::replace(&mut world.address, format!("http://{}", TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap()));
    assert!(world.fails("new", &["delete"], "").contains("relay.example: Offline"));
    world.address = place;
    assert!(world.run("new", &["delete"], "").contains("Deleted."));
    assert!(world.fails("newer", &["recover", "Newer PC", "relay.example"], &words).contains("No devices found"));
    // Nothing of hers was saved on that PC, so nothing is left.
    let mut folders = vec![world.folder.join("new")];
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(folder).unwrap().flatten() {
            assert!(entry.path().is_dir(), "{:?}", entry.path());
            folders.push(entry.path());
        }
    }
}

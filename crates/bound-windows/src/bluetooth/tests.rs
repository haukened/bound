//! Streams between two ends in this process. The radio here loses, repeats and delays what it's told to, and takes
//! few values at once. It says nothing about a real one.
use std::{
    sync::{
        atomic::{AtomicU8, AtomicUsize, Ordering::SeqCst},
        mpsc::{Sender, channel},
    },
    time::Instant,
};

use super::*;

#[derive(Clone, Copy, Debug)]
enum Harm {
    Lost,
    Twice,
    /// Arrives after the next one.
    Late,
}

/// One direction. Values arrive later, on a thread of their own.
struct Air {
    size: usize,
    values: SyncSender<(Vec<u8>, Option<Sender<bool>>)>,
    longest: Arc<AtomicUsize>,
}

impl Air {
    /// The harm is done to the piece with bytes that so many come before.
    fn new(size: usize, harm: Option<(Harm, usize)>, arrived: impl Fn(&[u8]) -> bool + Send + 'static) -> Self {
        let (values, waiting) = sync_channel::<(Vec<u8>, Option<Sender<bool>>)>(3);
        thread::spawn(move || {
            let (mut count, mut late) = (0, None::<Vec<u8>>);
            for (value, answer) in waiting {
                thread::sleep(Duration::from_micros(20));
                let harm = harm.filter(|(_, after)| value.first() == Some(&BYTES) && count == *after);
                count += usize::from(value.first() == Some(&BYTES));
                match harm {
                    Some((Harm::Lost, _)) => continue,
                    Some((Harm::Late, _)) => {
                        late = Some(value);
                        continue;
                    }
                    Some((Harm::Twice, _)) => _ = arrived(&value),
                    None => {}
                }
                let is_taken = arrived(&value);
                late.take().iter().for_each(|late| _ = arrived(late));
                if let Some(answer) = answer {
                    let _ = answer.send(is_taken);
                }
            }
        });
        Self { size, values, longest: Arc::default() }
    }
}

impl Line for Air {
    fn size(&self) -> usize {
        self.size
    }

    fn put(&self, value: &[u8], is_answered: bool) -> bool {
        self.longest.fetch_max(value.len(), SeqCst);
        if !is_answered {
            return self.values.send((value.into(), None)).is_ok();
        }
        let (answer, answered) = channel();
        self.values.send((value.into(), Some(answer))).is_ok() && answered.recv() == Ok(true)
    }
}

/// A device that shows a code, and the streams that others opened to it.
fn showing() -> (Arc<Doors>, Receiver<Stream>) {
    let (opened, streams) = channel();
    (Doors::new(move |stream| drop(opened.send(stream))), streams)
}

/// The one before may still have something to say, so each has another.
static LAST: AtomicU8 = AtomicU8::new(0);

type Harms = (Option<(Harm, usize)>, Option<(Harm, usize)>);

fn open(doors: &Arc<Doors>, device: &'static str, size: usize, (there, back): Harms) -> Result<Stream, String> {
    let doors = doors.clone();
    Stream::begin(LAST.fetch_add(1, SeqCst), move |inbox| {
        let line = Air::new(size, there, move |value| {
            let inbox = inbox.clone();
            doors.wrote(device, 0, value, || {
                Some(Box::new(Air::new(size, back, move |value| {
                    inbox.arrived(value);
                    true
                })))
            })
        });
        Ok(Box::new(line))
    })
}

fn all(mut reader: Reader) -> Vec<u8> {
    std::iter::from_fn(|| reader.read()).flatten().collect()
}

fn some_bytes(count: u32) -> Vec<u8> {
    (0..count).map(|number| (number / 100) as u8).collect()
}

/// A line that takes everything and remembers it.
#[derive(Clone, Default)]
struct Notes(Arc<Mutex<Vec<Vec<u8>>>>);

impl Line for Notes {
    fn size(&self) -> usize {
        LONGEST
    }

    fn put(&self, value: &[u8], _: bool) -> bool {
        self.0.lock().unwrap().push(value.into());
        true
    }
}

fn wrote(doors: &Arc<Doors>, device: &str, value: &[u8]) -> bool {
    doors.wrote(device, 0, value, || Some(Box::new(Notes::default())))
}

#[test]
fn reads_pieces_as_everyone_does() {
    let file = std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/../../test-vectors/bluetooth-pieces.json")).unwrap();
    let file: serde_json::Value = serde_json::from_slice(&file).unwrap();
    let cases = file["cases"].as_array().unwrap();
    assert!(!cases.is_empty());
    for case in cases {
        let bytes = |field: &str| crate::vault::unhex(case[field].as_str().unwrap()).unwrap();
        let (value, piece) = (bytes("value"), bytes("value"));
        let piece = read(&piece);
        if case["valid"] == false {
            assert_eq!(piece, None, "{case}");
            continue;
        }
        let (number, carried) = (case["number"].as_u64().unwrap() as u8, bytes("bytes"));
        let expected = match case["kind"].as_str().unwrap() {
            "begin" => Piece::Begin,
            "bytes" => Piece::Bytes(number, &carried),
            "end" => Piece::End(number),
            _ => Piece::Room(number),
        };
        let stream = case["stream"].as_u64().unwrap() as u8;
        assert_eq!(expected.value(stream), value, "{case}");
        assert_eq!(piece, Some((stream, expected)), "{case}");
    }
}

#[test]
fn carries_bytes_both_ways_then_ends() {
    for (size, count) in [(20, 20_000), (182, 200_000), (2000, 2_000_000)] {
        let (doors, opened) = showing();
        let one = open(&doors, "one", size, (None, None)).unwrap();
        let two = opened.recv().unwrap();
        let bytes = some_bytes(count);
        let say = |mut writer: Writer| {
            let bytes = bytes.clone();
            move || {
                assert!(writer.write(&bytes));
                writer
            }
        };
        thread::scope(|scope| {
            let (from_one, from_two) = (scope.spawn(say(one.writer)), scope.spawn(say(two.writer)));
            let (to_one, to_two) = (scope.spawn(|| all(one.reader)), scope.spawn(|| all(two.reader)));
            // Whoever ends it has said everything by then. So has the other one.
            let (one, two) = (from_one.join().unwrap(), from_two.join().unwrap());
            thread::sleep(Duration::from_millis(200));
            one.finish();
            assert!(to_two.join().unwrap() == bytes && to_one.join().unwrap() == bytes, "{size}");
            drop(two);
        });
        assert_eq!(doors.lock().used, 0);
    }
}

#[test]
fn a_stream_with_a_gap_is_over_and_the_next_one_works() {
    let bytes = some_bytes(30_000);
    for harm in [Harm::Lost, Harm::Twice, Harm::Late] {
        for is_written in [true, false] {
            let (doors, opened) = showing();
            let harms = if is_written { (Some((harm, 20)), None) } else { (None, Some((harm, 20))) };
            let one = open(&doors, "one", 182, harms).unwrap();
            let two = opened.recv().unwrap();
            let (says, hears) = if is_written { (one, two) } else { (two, one) };
            let mut writer = says.writer;
            let writing = thread::spawn({
                let bytes = bytes.clone();
                move || writer.write(&bytes)
            });
            let heard = all(hears.reader);
            assert!(!heard.is_empty() && heard.len() < bytes.len() && bytes.starts_with(&heard), "{harm:?}");
            drop(hears.writer);
            // It hears of it, and doesn't wait for room.
            assert!(!writing.join().unwrap(), "{harm:?}");
            drop(says.reader);

            let one = open(&doors, "one", 182, (None, None)).unwrap();
            let (mut writer, two) = (one.writer, opened.recv().unwrap());
            let heard = thread::spawn(|| all(two.reader));
            assert!(writer.write(&bytes));
            writer.finish();
            assert!(heard.join().unwrap() == bytes);
        }
    }
}

/// What a stranger writes can't reach another device's stream, and ends its own.
#[test]
fn refuses_everything_else() {
    let (doors, opened) = showing();
    // Nothing has begun.
    wrote(&doors, "one", &[BYTES, 5, 0, 1]);
    wrote(&doors, "one", &[END, 5, 0]);
    assert!(opened.try_recv().is_err());
    // It doesn't listen.
    assert!(!doors.wrote("one", 0, &[BEGIN, 5, 0], || None));
    let too_long = [&[BYTES, 5, 1][..], &[0; 510]].concat();
    let no_pieces = [(&[][..], 0), (&[7, 5, 1], 0), (&[BYTES, 5, 1, 1], 3), (&too_long, 0)];
    // One is missing, came already, or ends too early. Room that's no more than before, and more than anyone has.
    let wrong = [&[BYTES, 5, 2, 1][..], &[BYTES, 5, 0, 1], &[END, 5, 2], &[ROOM, 5, 8], &[ROOM, 5, 7], &[ROOM, 5, 33], &[ROOM, 5, 255]];
    for (value, offset, is_piece) in no_pieces.map(|(value, offset)| (value, offset, false)).into_iter().chain(wrong.map(|value| (value, 0, true))) {
        assert!(wrote(&doors, "one", &[BEGIN, 5, 0]));
        wrote(&doors, "one", &[BYTES, 5, 0, 1]);
        // Of another device, and of another stream.
        wrote(&doors, "two", &[BYTES, 5, 1, 2]);
        wrote(&doors, "one", &[BYTES, 4, 1, 3]);
        let stream = opened.recv().unwrap();
        assert!(!stream.writer.inbox.is_over());
        assert_eq!(doors.wrote("one", offset, value, || None), is_piece, "{value:?}");
        assert!(stream.writer.inbox.is_over(), "{value:?}");
        drop(stream.writer);
        assert_eq!(all(stream.reader), [1], "{value:?}");
    }
    assert_eq!(doors.lock().used, 0);
}

/// A stranger gets 4 KiB of room, and no more by not waiting for it.
#[test]
fn gives_room_only_for_what_was_taken() {
    let (doors, opened) = showing();
    let notes = Notes::default();
    assert!(doors.wrote("one", 0, &[BEGIN, 1, 0], || Some(Box::new(notes.clone()))));
    let Stream { mut reader, writer } = opened.recv().unwrap();
    for number in 0..8 {
        wrote(&doors, "one", &[&[BYTES, 1, number][..], &[1; 509]].concat());
    }
    assert!(!writer.inbox.is_over() && notes.0.lock().unwrap().is_empty());
    let taken: usize = (0..4).map(|_| reader.read().unwrap().len()).sum();
    assert_eq!(taken, 4 * 509);
    // For those that were taken, which the fourth wasn't yet.
    assert_eq!(*notes.0.lock().unwrap(), [[ROOM, 1, 10]]);
    wrote(&doors, "one", &[BYTES, 1, 8, 1]);
    wrote(&doors, "one", &[BYTES, 1, 9, 1]);
    assert!(!writer.inbox.is_over());
    wrote(&doors, "one", &[BYTES, 1, 10, 1]);
    assert!(writer.inbox.is_over());
}

#[test]
fn a_device_that_takes_nothing_holds_up_nobody() {
    let (doors, opened) = showing();
    let notes = Notes::default();
    assert!(doors.wrote("stalled", 0, &[BEGIN, 1, 0], || Some(Box::new(notes.clone()))));
    let mut stalled = opened.recv().unwrap();
    let begun = Instant::now();
    let stalling = thread::spawn(move || (stalled.writer.write(&[1; 100_000]), stalled.reader.read()));
    let one = open(&doors, "one", 182, (None, None)).unwrap();
    let (mut writer, two) = (one.writer, opened.recv().unwrap());
    let heard = thread::spawn(|| all(two.reader));
    assert!(writer.write(&[2; 100_000]));
    writer.finish();
    assert_eq!(heard.join().unwrap(), [2; 100_000]);
    assert!(begun.elapsed() < STALLED);
    assert!(!stalling.is_finished());
    // It only got what it had room for, and is given up after a while.
    assert_eq!(stalling.join().unwrap(), (false, None));
    let sent = notes.0.lock().unwrap();
    assert_eq!(sent.iter().filter(|value| value.first() == Some(&BYTES)).count(), 8);
    assert_eq!(sent.last(), Some(&vec![END, 1, 8]));
}

#[test]
fn takes_only_a_few_and_one_from_each() {
    let (doors, opened) = showing();
    let names = ["a", "b", "c", "d", "e"];
    for name in names {
        assert_eq!(wrote(&doors, name, &[BEGIN, 1, 0]), name != "e");
    }
    let mut streams: Vec<_> = opened.try_iter().collect();
    // Whoever is refused knows at once.
    assert!(open(&doors, "f", 182, (None, None)).is_err());
    // Beginning again ends the one before, whose place is free once it's gone.
    assert!(!wrote(&doors, "a", &[BEGIN, 2, 0]));
    assert!(streams.remove(0).writer.inbox.is_over());
    assert!(wrote(&doors, "a", &[BEGIN, 3, 0]));
    streams.extend(opened.try_iter());
    // Some stop listening.
    doors.keep(|name| name == "a");
    assert_eq!(streams.iter().map(|stream| stream.writer.inbox.is_over()).collect::<Vec<_>>(), [true, true, true, false]);
    streams.truncate(0);
    assert_eq!(doors.lock().used, 0);
    doors.lock().are_closed = true;
    assert!(!wrote(&doors, "a", &[BEGIN, 4, 0]));
}

//! Streams between two ends in this process. The radio here loses, repeats and delays what it's told to, and takes
//! few values at once. It says nothing about a real one.
use std::{
    sync::mpsc::{Sender, channel},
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
    values: SyncSender<(Vec<u8>, Option<Sender<()>>)>,
}

impl Air {
    /// The harm is done to the piece with bytes that so many come before.
    fn new(size: usize, harm: Option<(Harm, usize)>, arrived: impl Fn(&[u8]) + Send + 'static) -> Self {
        let (values, waiting) = sync_channel::<(Vec<u8>, Option<Sender<()>>)>(3);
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
                    Some((Harm::Twice, _)) => arrived(&value),
                    None => {}
                }
                arrived(&value);
                late.take().iter().for_each(|late| arrived(late));
                if let Some(answer) = answer {
                    let _ = answer.send(());
                }
            }
        });
        Self { size, values }
    }
}

impl Line for Air {
    fn size(&self) -> usize {
        self.size
    }

    fn put(&self, value: &[u8], is_answered: bool) -> bool {
        // The system would send it in parts.
        assert!(value.len() <= self.size.min(LONGEST));
        if !is_answered {
            return self.values.send((value.into(), None)).is_ok();
        }
        let (answer, answered) = channel();
        self.values.send((value.into(), Some(answer))).is_ok() && answered.recv().is_ok()
    }
}

/// What goes wrong on the way there and back.
type Harms = (Option<(Harm, usize)>, Option<(Harm, usize)>);

/// Both ends of a stream.
fn open(size: usize, (there, back): Harms) -> (Stream, Stream) {
    let mut far = None;
    let near = Stream::begin(255, |inbox| {
        let line = Air::new(size, back, {
            let inbox = inbox.clone();
            move |value| inbox.arrived(value)
        });
        let (inbox, stream) = Stream::answer(&inbox, Box::new(line));
        far = Some(stream);
        Ok(Box::new(Air::new(size, there, move |value| {
            if read(value) != Some((255, Piece::Begin)) {
                inbox.arrived(value);
            }
        })))
    });
    (near.unwrap_or_else(|why| panic!("{why}")), far.unwrap())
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

/// A stream to a device that says only what the test does, and what that hears.
fn alone() -> (Stream, Arc<Inbox>, Notes) {
    let (notes, mut ours) = (Notes::default(), None);
    let stream = Stream::begin(5, |inbox| {
        ours = Some(inbox);
        Ok(Box::new(notes.clone()))
    });
    assert_eq!(std::mem::take(&mut *notes.0.lock().unwrap()), [[BEGIN, 5, 0]]);
    (stream.unwrap_or_else(|why| panic!("{why}")), ours.unwrap(), notes)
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
        let (one, two) = open(size, (None, None));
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
    }
}

#[test]
fn a_stream_with_a_gap_is_over() {
    let bytes = some_bytes(30_000);
    for harm in [Harm::Lost, Harm::Twice, Harm::Late] {
        for is_written in [true, false] {
            let harms = if is_written { (Some((harm, 20)), None) } else { (None, Some((harm, 20))) };
            let (one, two) = open(182, harms);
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
        }
    }
}

#[test]
fn refuses_everything_else() {
    let too_long = [&[BYTES, 5, 1][..], &[0; 510]].concat();
    // Neither a piece, nor short enough for one. One is missing, came already, or begins again. Room that's no more than
    // before, and more than anyone has.
    let wrong = [
        &[][..],
        &[7, 5, 1],
        &too_long,
        &[BYTES, 5, 2, 1],
        &[BYTES, 5, 0, 1],
        &[BEGIN, 5, 0],
        &[ROOM, 5, 8],
        &[ROOM, 5, 7],
        &[ROOM, 5, 33],
        &[ROOM, 5, 255],
    ];
    for value in wrong {
        let (stream, inbox, notes) = alone();
        inbox.arrived(&[BYTES, 5, 0, 1]);
        // Of the stream before.
        inbox.arrived(&[BYTES, 4, 1, 3]);
        inbox.arrived(&[END, 4, 1]);
        assert!(!inbox.is_over());
        inbox.arrived(value);
        assert!(inbox.is_over(), "{value:?}");
        drop(stream.writer);
        // What came before is right, and the other device hears that it's over.
        assert_eq!(all(stream.reader), [1], "{value:?}");
        assert_eq!(*notes.0.lock().unwrap(), [[END, 5, 0]], "{value:?}");
    }
}

/// Before the code was proved, there's 4 KiB of room, and no more by not waiting for it.
#[test]
fn gives_room_only_for_what_was_taken() {
    let (Stream { mut reader, writer }, inbox, notes) = alone();
    for number in 0..8 {
        inbox.arrived(&[&[BYTES, 5, number][..], &[1; 509]].concat());
    }
    assert!(!inbox.is_over() && notes.0.lock().unwrap().is_empty());
    let taken: usize = (0..4).map(|_| reader.read().unwrap().len()).sum();
    assert_eq!(taken, 4 * 509);
    // For those that were taken, which the fourth wasn't yet.
    assert_eq!(*notes.0.lock().unwrap(), [[ROOM, 5, 10]]);
    inbox.arrived(&[BYTES, 5, 8, 1]);
    inbox.arrived(&[BYTES, 5, 9, 1]);
    assert!(!inbox.is_over());
    inbox.arrived(&[BYTES, 5, 10, 1]);
    assert!(inbox.is_over());
    drop(writer);
}

#[test]
fn gives_up_on_a_device_that_takes_nothing() {
    let (mut stream, _, notes) = alone();
    let begun = Instant::now();
    assert!(!stream.writer.write(&[1; 100_000]));
    assert!(begun.elapsed() >= STALLED);
    assert_eq!(stream.reader.read(), None);
    drop(stream.writer);
    // It only got what it had room for.
    let sent = notes.0.lock().unwrap();
    assert_eq!(sent.iter().filter(|value| value.first() == Some(&BYTES)).count(), 8);
    assert_eq!(sent.last(), Some(&vec![END, 5, 8]));
}

#[test]
fn a_closed_stream_ends_soon_whatever_the_other_device_does() {
    // It takes nothing.
    let (stream, _, _) = alone();
    let mut net = crate::net::Net::<()>::new(crate::tests::platform().system);
    let number = net.start_bluetooth(stream).unwrap();
    net.send(number, vec![1; 100_000]);
    net.close(number);
    let begun = Instant::now();
    while !matches!(net.next(STALLED * 3).unwrap(), Event::Closed(_)) {}
    assert!(begun.elapsed() < STALLED - Duration::from_secs(2));
}

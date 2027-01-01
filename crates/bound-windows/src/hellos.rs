//! Whom to connect to nearby when nothing is to be sent, and which tags to advertise for people. `Hellos.swift`
//! and `NearbyLink.swift` have the same rules.
use std::{
    collections::{BTreeMap, BTreeSet},
    time::{Duration, Instant},
};

/// Decides which people nearby to connect to when there's no file for them. A connection brings news, such as a
/// new relay, but in a crowd of people who know each other there would be far too many.
///
/// Whoever's near is recognized without one, by the tags. So with more than a few people near, each gets one
/// connection after another, and then none until this device has news.
#[derive(Default)]
pub struct Hellos {
    /// Who got a connection since there were news.
    greeted: BTreeSet<Vec<u8>>,
    /// The names that this device waits for, with who it is and since when.
    awaited: BTreeMap<String, (Vec<u8>, Instant)>,
    /// The one in a crowd who's being connected to, by name and ID.
    current: Option<(String, Vec<u8>)>,
    /// People who connected and whose name wasn't there yet, and when.
    early: BTreeMap<Vec<u8>, Instant>,
    /// When to try somebody in a crowd again who didn't answer, or was too busy.
    later: BTreeMap<Vec<u8>, Instant>,
}

/// Up to this many people, a device connects at once, and again to every new name.
pub const FEW: usize = 8;
/// How long the side with the higher name waits for the other to connect.
const PATIENCE: Duration = Duration::from_secs(3);
/// Before somebody in a crowd who didn't answer is tried again.
const PAUSE: Duration = Duration::from_secs(60);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Decision {
    Connect,
    /// The other side connects. If it hasn't by then, ask again.
    Wait,
    /// They connected before this device saw the name.
    Met,
    /// Not now. They count as nearby all the same.
    Leave,
}

impl Hellos {
    /// `people` is how many different ones are near, this one too.
    pub fn decide(&mut self, name: &str, person: &[u8], people: usize, own: &str, now: Instant) -> Decision {
        if people > FEW {
            self.awaited.remove(name);
            let is_due = self.current.is_none() && self.later.get(person).is_none_or(|time| *time <= now);
            if !is_due || !self.greeted.insert(person.into()) {
                return Decision::Leave;
            }
            self.current = Some((name.into(), person.into()));
            return Decision::Connect;
        }
        // One connection is enough for both sides, so only one makes it.
        if own >= name && self.early.remove(person).is_some_and(|time| now.duration_since(time) < PATIENCE) {
            return Decision::Met;
        }
        let since = self.awaited.get(name).map_or(now, |(_, since)| *since);
        if own >= name && now.duration_since(since) < PATIENCE {
            self.awaited.insert(name.into(), (person.into(), since));
            return Decision::Wait;
        }
        self.connect_now(name, person)
    }

    /// There's a file, so nobody waits.
    pub fn connect_now(&mut self, name: &str, person: &[u8]) -> Decision {
        self.awaited.remove(name);
        self.greeted.insert(person.into());
        Decision::Connect
    }

    /// Somebody connected to this device. Returns the name that it needn't connect to any more. With several
    /// devices, it can be another one's, but each of them connects or is waited for.
    pub fn heard(&mut self, person: &[u8], now: Instant) -> Option<String> {
        self.greeted.insert(person.into());
        let name = self.awaited.iter().find(|(_, (awaited, _))| awaited == person).map(|(name, _)| name.clone());
        match &name {
            Some(name) => drop(self.awaited.remove(name)),
            None => drop(self.early.insert(person.into(), now)),
        }
        name
    }

    /// The connection to this name is over, or the next person needn't wait for it any more. `has_met` is whether
    /// the other side proved who it is.
    pub fn ended(&mut self, name: &str, has_met: bool, now: Instant) {
        let Some((_, person)) = self.current.take_if(|(current, _)| current == name) else { return };
        if !has_met {
            self.greeted.remove(&person);
            self.later.insert(person, now + PAUSE);
        }
    }

    /// This name is gone from the network.
    pub fn forget(&mut self, name: &str) {
        self.awaited.remove(name);
        self.current.take_if(|(current, _)| current == name);
    }

    /// This device has something new to say to everybody.
    pub fn has_news(&mut self) {
        self.greeted.clear();
        self.later.clear();
    }

    /// The names that this device waits for, and whose they are.
    pub fn awaited(&self) -> impl Iterator<Item = (&String, &Vec<u8>)> {
        self.awaited.iter().map(|(name, (person, _))| (name, person))
    }
    pub fn awaits(&self, name: &str) -> bool {
        self.awaited.contains_key(name)
    }
    pub fn is_current(&self, name: &str) -> bool {
        self.current.as_ref().is_some_and(|(current, _)| current == name)
    }
}

/// What goes into the entries `0` to `3` of a TXT record, or fewer.
pub type Tags = Vec<Vec<u8>>;

/// Which of its records a name has. One is enough for 240 people. With more, each has its turn.
#[derive(Default)]
pub struct Turns {
    records: Vec<Tags>,
    place: usize,
    ends: Option<Instant>,
}

/// How long each record has its turn.
const TURN: Duration = Duration::from_secs(5);
/// The core makes no more records than this.
pub const MOST_RECORDS: usize = 5;

impl Turns {
    pub fn new(records: Vec<Tags>, now: Instant) -> Self {
        Self { records, place: 0, ends: Some(now + TURN) }
    }

    pub fn current(&self) -> Tags {
        self.records.get(self.place).cloned().unwrap_or_default()
    }

    /// The next one, if it's time and there is another.
    pub fn next(&mut self, now: Instant) -> Option<Tags> {
        if self.records.len() < 2 || self.ends.is_none_or(|ends| now < ends) {
            return None;
        }
        (self.place, self.ends) = ((self.place + 1) % self.records.len(), Some(now + TURN));
        Some(self.current())
    }
}

#[cfg(test)]
#[allow(clippy::indexing_slicing)]
mod tests {
    use super::*;

    struct Device {
        name: String,
        hellos: Hellos,
        /// Names that need no more thought, as in `Near`.
        settled: BTreeSet<String>,
        open: usize,
    }
    struct Connection {
        from: usize,
        to: usize,
        name: String,
        end: u64,
    }

    /// Numbers in no order, and the same ones in every run.
    struct Dice(u64);
    impl Dice {
        fn next(&mut self) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0
        }
        fn below(&mut self, limit: u64) -> u64 {
            self.next() % limit
        }
        fn name(&mut self) -> String {
            format!("{:016x}", self.next())
        }
        fn shuffled(&mut self, count: usize) -> Vec<usize> {
            let mut all: Vec<_> = (0..count).map(|one| (self.next(), one)).collect();
            all.sort_unstable();
            all.into_iter().map(|(_, one)| one).collect()
        }
    }

    fn person(number: usize) -> Vec<u8> {
        number.to_string().into_bytes()
    }

    /// Everybody has added everybody. Every quarter of an hour, all take new names within two minutes. Returns how
    /// many connections there were in each, how many at most at once on a device, and how many pairs met.
    fn run(count: usize, seconds: u64) -> (Vec<usize>, usize, usize) {
        let (mut dice, start) = (Dice(0x5eed), Instant::now());
        let new = |dice: &mut Dice| Device { name: dice.name(), hellos: Hellos::default(), settled: BTreeSet::new(), open: 0 };
        let mut devices: Vec<_> = (0..count).map(|_| new(&mut dice)).collect();
        let mut renames: Vec<_> = (0..count).map(|_| 900 + dice.below(121)).collect();
        let (mut open, mut made) = (Vec::<Connection>::new(), vec![0; seconds as usize / 900 + 1]);
        let (mut most_open, mut met, mut last_change) = (0, BTreeSet::new(), 0);
        for second in 0..seconds {
            if renames.iter().any(|time| *time <= second) {
                last_change = second;
            }
            // Nothing is due any more until the next new name.
            if second - last_change > 90 && open.is_empty() {
                continue;
            }
            let now = start + Duration::from_secs(second);
            for over in open.extract_if(.., |connection| connection.end <= second) {
                devices[over.from].hellos.ended(&over.name, true, now);
                devices[over.from].open -= 1;
                devices[over.to].open -= 1;
            }
            for at in 0..count {
                if renames[at] <= second {
                    (devices[at].name, renames[at]) = (dice.name(), renames[at] + 900);
                }
            }
            for from in dice.shuffled(count) {
                for to in dice.shuffled(count) {
                    let name = devices[to].name.clone();
                    if to == from || devices[from].settled.contains(&name) {
                        continue;
                    }
                    let own = devices[from].name.clone();
                    let decision = devices[from].hellos.decide(&name, &person(to), count - 1, &own, now);
                    if decision == Decision::Met {
                        devices[from].settled.insert(name.clone());
                    }
                    if decision != Decision::Connect {
                        continue;
                    }
                    // `Near` refuses more.
                    if devices[to].open >= crate::near::MOST_CONNECTIONS {
                        devices[from].hellos.ended(&name, false, now);
                        continue;
                    }
                    if count - 1 <= FEW {
                        devices[from].settled.insert(name.clone());
                    }
                    if let Some(heard) = devices[to].hellos.heard(&person(from), now) {
                        devices[to].settled.insert(heard);
                    }
                    // In a crowd they hang up soon, and otherwise after half a minute of silence.
                    open.push(Connection { from, to, name, end: second + if count - 1 > FEW { 6 } else { 30 } });
                    devices[from].open += 1;
                    devices[to].open += 1;
                    made[second as usize / 900] += 1;
                    last_change = second;
                    met.insert((from.min(to), from.max(to)));
                    most_open = most_open.max(devices[from].open).max(devices[to].open);
                }
            }
        }
        (made, most_open, met.len())
    }

    #[test]
    fn an_office_where_everybody_knows_everybody() {
        let (made, most_open, met) = run(150, 2700);
        assert!(most_open < 32, "{most_open}");
        assert_eq!(met, 150 * 149 / 2, "Everybody still hears the news");
        assert!(made.iter().sum::<usize>() < 150 * 149 * 3 / 4, "Hardly more than one for each pair: {made:?}");
        assert_eq!(made.last(), Some(&0), "Then it's quiet, whatever the names");
    }

    #[test]
    fn a_few_people_connect_once_for_each_name() {
        let (made, most_open, met) = run(9, 900);
        assert_eq!((made, met), (vec![36, 0], 36), "One for each pair");
        assert!(most_open <= 8);
    }

    #[test]
    fn only_one_side_connects() {
        let (mut hellos, start) = (Hellos::default(), Instant::now());
        let at = |seconds| start + Duration::from_secs(seconds);
        assert_eq!(hellos.decide("b", b"Sam", 1, "a", at(0)), Decision::Connect);
        assert_eq!(hellos.decide("a", b"Sam", 1, "b", at(0)), Decision::Wait);
        assert_eq!(hellos.decide("a", b"Sam", 1, "b", at(2)), Decision::Wait);
        assert_eq!(hellos.decide("a", b"Sam", 1, "b", at(3)), Decision::Connect, "The other may not see this device");
        assert_eq!(hellos.decide("a", b"Sam", 1, "b", at(4)), Decision::Wait);
        assert_eq!(hellos.heard(b"Sam", at(4)).as_deref(), Some("a"));
        assert_eq!(hellos.heard(b"Sam", at(4)), None);
        assert_eq!(hellos.decide("a", b"Sam", 1, "b", at(5)), Decision::Met, "Sam was faster than the name");
        assert_eq!(hellos.decide("a", b"Sam", 1, "b", at(5)), Decision::Wait);
        assert_eq!(hellos.connect_now("a", b"Sam"), Decision::Connect, "A file doesn't wait");
        assert_eq!(hellos.awaited().count(), 0);
    }

    #[test]
    fn news_go_to_a_crowd_one_by_one() {
        let (mut hellos, now) = (Hellos::default(), Instant::now());
        let round = |hellos: &mut Hellos, now| -> Vec<usize> {
            (0..20).filter(|at| hellos.decide(&at.to_string(), &person(*at), 20, "", now) == Decision::Connect).collect()
        };
        for at in 0..20 {
            assert_eq!(round(&mut hellos, now), [at]);
            assert!(round(&mut hellos, now).is_empty(), "One at a time");
            hellos.ended(&at.to_string(), true, now);
        }
        assert!(round(&mut hellos, now).is_empty());
        hellos.has_news();
        assert_eq!(round(&mut hellos, now), [0]);
        hellos.forget("0");
        assert_eq!(round(&mut hellos, now), [1], "Whoever left doesn't hold up the others");
        for at in 1..20 {
            hellos.ended(&at.to_string(), at != 7, now);
            assert_eq!(round(&mut hellos, now), if at == 19 { vec![] } else { vec![at + 1] });
        }
        assert_eq!(round(&mut hellos, now + Duration::from_secs(61)), [7], "Whoever was too busy is tried again");
    }

    #[test]
    fn records_take_turns() {
        let (records, start) = ((0..3).map(|one| vec![vec![one]]).collect::<Vec<_>>(), Instant::now());
        let at = |seconds| start + Duration::from_secs(seconds);
        let mut turns = Turns::new(records.clone(), start);
        assert_eq!(turns.current(), records[0]);
        assert_eq!(turns.next(at(4)), None);
        for (time, record) in [(5, 1), (10, 2), (15, 0), (20, 1)] {
            assert_eq!(turns.next(at(time)).as_ref(), Some(&records[record]));
        }
        assert_eq!(Turns::new(records[..1].to_vec(), start).next(at(60)), None);
    }
}

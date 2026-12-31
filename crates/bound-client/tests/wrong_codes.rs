//! When this device takes no more typed codes, and for how long.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

mod common;

use bound_client::{Moment, WrongCodes};
use common::Dice;

const HOUR: u64 = 3_600;

/// Kept and read again, as after a restart.
fn kept(codes: &WrongCodes) -> WrongCodes {
    let again = WrongCodes::from_bytes(&codes.to_bytes());
    assert_eq!(&again, codes);
    again
}
/// One at each of these moments.
fn wrong_at(moments: impl IntoIterator<Item = Moment>) -> WrongCodes {
    moments.into_iter().fold(WrongCodes::default(), |mut codes, moment| {
        assert!(codes.may_type(&moment) && codes.count(moment));
        kept(&codes)
    })
}

#[test]
fn five_within_an_hour_are_the_most() {
    let now = |uptime| Moment::new("one", uptime, 1_000_000 + uptime);
    let mut codes = wrong_at([0, 10, 20, 30, 3_599].map(now));
    assert!(!codes.may_type(&now(HOUR - 1)) && !codes.count(now(HOUR - 1)));
    // The first is an hour old, so there's room for one.
    assert!(codes.may_type(&now(HOUR)) && codes.count(now(HOUR)));
    assert!(!codes.may_type(&now(HOUR + 9)) && codes.may_type(&now(HOUR + 10)));
    codes.take_back();
    assert!(codes.may_type(&now(HOUR + 9)), "it was right");
}

#[test]
fn setting_the_clock_changes_nothing() {
    let day = 24 * HOUR;
    let codes = wrong_at([100, 110, 120, 130, 140].map(|uptime| Moment::new("one", uptime, 100 * day)));
    for time in [0, 1, 99 * day, 100 * day, 101 * day, u64::MAX] {
        assert!(!codes.may_type(&Moment::new("one", 100 + HOUR - 1, time)), "{time}");
        assert!(codes.may_type(&Moment::new("one", 100 + HOUR, time)), "{time}");
    }
}

#[test]
fn a_restart_changes_nothing() {
    let start = 1_000_000;
    let codes = wrong_at([0, 1, 2, 3, 4].map(|later| Moment::new("one", 50_000 + later, start + later)));
    for uptime in [0, 60, 1_800] {
        assert!(!codes.may_type(&Moment::new("two", uptime, start + HOUR - 1)));
        assert!(codes.may_type(&Moment::new("two", uptime, start + HOUR)));
    }
    // The clock was set back too. Nobody waits for longer than an hour after the restart.
    assert!(!codes.may_type(&Moment::new("two", HOUR - 1, 5)));
    assert!(codes.may_type(&Moment::new("two", HOUR, 5)));
    // Even without a name for it, less time since the start means that there was a restart.
    let unnamed = wrong_at([0, 1, 2, 3, 4].map(|later| Moment::new("", 50_000 + later, start + later)));
    assert!(unnamed.may_type(&Moment::new("", 10, start + HOUR)));
}

/// Against a device that knows the real time, with a clock that's set or a device that restarts.
#[test]
fn it_always_agrees_with_the_real_time() {
    let mut dice = Dice(7);
    for restarts in [false, true] {
        let (mut now, mut started, mut off) = (HOUR, 0, 0);
        let mut real: Vec<u64> = vec![];
        let mut codes = WrongCodes::default();
        let mut refused = 0;
        for _ in 0..10_000 {
            now += dice.roll(900);
            match (dice.roll(4), restarts) {
                (0, true) => started = now - dice.roll(60).min(now - started),
                (0, false) => off = dice.roll(100 * HOUR),
                _ => {}
            }
            let moment = Moment::new(&started.to_string(), now - started, 50 * HOUR + now - off.min(50 * HOUR));
            let expected = real.iter().filter(|then| now - **then < HOUR).count() < 5;
            assert_eq!(codes.may_type(&moment), expected);
            assert_eq!(codes.count(moment), expected);
            codes = kept(&codes);
            if expected { real.push(now) } else { refused += 1 }
        }
        assert!(refused > 1_000 && real.len() > 1_000);
    }
}

#[test]
fn anything_else_counts_as_none() {
    let codes = wrong_at((0..5).map(|n| Moment::new("one", n, n)));
    let bytes = codes.to_bytes();
    for bad in [&bytes[..159], &[&bytes[..], &bytes[..32]].concat()] {
        assert_eq!(WrongCodes::from_bytes(bad), WrongCodes::default());
    }
    assert_eq!(WrongCodes::default().to_bytes(), []);
}

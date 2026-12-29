//! Parts that are arriving now.
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex, PoisonError},
};

use bound_domain::TransferId;
use tokio::sync::{Mutex as Queue, OwnedMutexGuard, watch};

type Which = (TransferId, u64);

#[derive(Default)]
struct Line {
    newest: watch::Sender<u64>,
    turn: Arc<Queue<()>>,
}

/// Lets each part be written by one request at a time. The newest one wins: when a device tries
/// again, its first connection is probably dead, though the relay can't see that yet.
#[derive(Default)]
pub struct Turns(Mutex<BTreeMap<Which, Arc<Line>>>);

impl Turns {
    /// Stops whoever is writing this part, and waits until they have. `None` if someone newer came
    /// meanwhile.
    pub async fn take(&self, which: Which) -> Option<Turn<'_>> {
        let line = self.0.lock().unwrap_or_else(PoisonError::into_inner).entry(which).or_default().clone();
        let mut number = 0;
        line.newest.send_modify(|newest| {
            *newest += 1;
            number = *newest;
        });
        let mut turn = Turn { turns: self, which, number, line, guard: None };
        let queue = turn.line.turn.clone();
        tokio::select! {
            biased;
            () = turn.lost() => return None,
            guard = queue.lock_owned() => turn.guard = Some(guard),
        }
        Some(turn)
    }
}

/// The right to write a part, until someone newer comes.
pub struct Turn<'a> {
    turns: &'a Turns,
    which: Which,
    number: u64,
    line: Arc<Line>,
    guard: Option<OwnedMutexGuard<()>>,
}

impl Turn<'_> {
    /// Returns once someone newer came.
    pub async fn lost(&self) {
        let _ = self.line.newest.subscribe().wait_for(|newest| *newest != self.number).await;
    }
}

impl Drop for Turn<'_> {
    fn drop(&mut self) {
        self.guard = None;
        let mut all = self.turns.0.lock().unwrap_or_else(PoisonError::into_inner);
        // Only this one and the map know the line, so nobody waits in it.
        if Arc::strong_count(&self.line) == 2 {
            all.remove(&self.which);
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn the_newest_wins_and_nothing_stays() {
        let turns = Turns::default();
        let which = (TransferId([1; 16]), 1);
        let first = turns.take(which).await.unwrap();
        let other = turns.take((which.0, 2)).await.unwrap();
        let stop = async {
            first.lost().await;
            drop(first);
        };
        // The second waits for the first, and loses to the third.
        let (second, third, ()) = tokio::join!(turns.take(which), turns.take(which), stop);
        assert!(second.is_none() && third.is_some());
        drop((third, other));
        assert!(turns.0.lock().unwrap().is_empty());
    }
}

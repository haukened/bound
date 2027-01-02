//! Whether Bound can end and start again without the owner noticing. Windows keeps what a window needed until its
//! program ends, so Bound does that a while after its window was closed.
use crate::shown::{Shown, Stage};

/// Whether nothing is under way, and nothing is there that only this Bound knows.
pub fn is_idle(shown: &Shown) -> bool {
    // It names every part, so that a new one can't be forgotten.
    let Shown {
        stage,
        is_busy: false,
        problem: None,
        asks_owner: None,
        words: None,
        adding: None,
        to_send: None,
        adding_relay: None,
        recovery: None,
        deletion: None,
        home,
        choices: _,
        is_idle: _,
        push: _,
    } = shown
    else {
        return false;
    };
    match (stage, home) {
        (Stage::New | Stage::Removed, _) => true,
        // The buttons of a notification that asks belong to the Bound that it's from.
        (Stage::Ready, Some(home)) => {
            !home.people.asks_own_name && home.people.just_added.is_none() && !home.files.iter().any(|file| file.asks || file.moved.is_some())
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shown::{Adding, AddingStep, Entry, Problem, Purpose};

    #[test]
    fn only_while_nothing_waits_for_the_owner() {
        let shown = Shown { stage: Stage::New, ..Shown::default() };
        assert!(is_idle(&shown) && !is_idle(&Shown::default()));
        let adding = Adding { purpose: Purpose::ThisDevice, entry: Entry::ShowCode, step: AddingStep::Preparing };
        for busy in [
            Shown { is_busy: true, ..shown.clone() },
            Shown { problem: Some(Problem::new("Not saved")), ..shown.clone() },
            Shown { words: Some(vec![]), ..shown.clone() },
            Shown { adding: Some(adding), ..shown.clone() },
            Shown { stage: Stage::Failed, ..shown.clone() },
        ] {
            assert!(!is_idle(&busy), "{busy:?}");
        }
    }
}

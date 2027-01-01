//! What the system tells the owner about files while they don't look at Bound. `Notices.swift` and `SentState.swift` have
//! the same rules.
use std::collections::BTreeMap;

use bound_ffi::*;

use crate::{files, shown::*, work::Work};

/// The owner turned them off.
pub const IS_QUIET: &str = "is-quiet";

#[derive(Default)]
pub struct Notices {
    /// How each file was, by its ID and whether it was sent. `None` before the first list: what's old by then isn't
    /// news.
    known: Option<BTreeMap<(Vec<u8>, bool), State>>,
    pub sight: Sight,
    /// Goes along with each, and is another whenever Bound starts.
    pub proof: String,
}

#[derive(Clone, PartialEq, Eq)]
struct State {
    status: TransferStatus,
    /// The relay has all of it.
    is_sent: bool,
    asks: bool,
}

#[derive(Debug, PartialEq, Eq)]
enum News {
    Tell(Notice),
    /// The one about this file was answered, or is out of date.
    TakeBack(Vec<u8>),
}

impl Notices {
    pub fn new(proof: String) -> Self {
        Self { proof, ..Self::default() }
    }

    /// The list of files may have changed. `name` says who's on the other side.
    fn update(&mut self, files: &[TransferInfo], saves_automatically: bool, name: impl Fn(&TransferInfo) -> String) -> Vec<News> {
        let state = |file: &TransferInfo| State { status: file.status, is_sent: files::is_sent(file), asks: files::asks(file) };
        let now: BTreeMap<_, _> = files.iter().map(|file| ((file.id.clone(), file.is_sending), state(file))).collect();
        let Some(known) = self.known.replace(now) else { return vec![] };
        let news = files.iter().filter_map(|file| {
            let (before, now) = (known.get(&(file.id.clone(), file.is_sending)), state(file));
            if before == Some(&now) {
                return None;
            }
            if file.is_sending {
                // The open window shows it already.
                return before.filter(|_| self.sight == Sight::Closed).and_then(|before| sent(file, before, &now, &name(file)));
            }
            let is_new = before.is_none_or(|before| before.status != TransferStatus::Delivered);
            if now.asks {
                Some(tell(file, NoticeKind::Asks, format!("From {}", name(file)), files::details(file)))
            } else if now.status == TransferStatus::Delivered && is_new && saves_automatically && file.person.is_none() && !file.is_for_any {
                // If the owner chose Save, they know. They always do for a person's file.
                Some(tell(file, NoticeKind::Saved, format!("Received from {}", name(file)), file.name.clone()))
            } else {
                before.filter(|before| before.asks).map(|_| News::TakeBack(file.id.clone()))
            }
        });
        news.collect()
    }
}

/// How a file fared that this device sent.
fn sent(file: &TransferInfo, before: &State, now: &State, name: &str) -> Option<News> {
    let title = match now.status {
        TransferStatus::Waiting if now.is_sent && !before.is_sent => format!("Sent to {name}"),
        TransferStatus::Delivered => format!("Delivered to {name}"),
        TransferStatus::Declined => format!("Declined {} {name}", if file.person.is_some() { "by" } else { "on" }),
        TransferStatus::Expired | TransferStatus::Failed { .. } => format!("Not delivered to {name}"),
        TransferStatus::Waiting | TransferStatus::Accepted | TransferStatus::Cancelled => return None,
    };
    Some(tell(file, NoticeKind::Sent, title, file.name.clone()))
}

fn tell(file: &TransferInfo, kind: NoticeKind, title: String, text: String) -> News {
    // Of what was sent, only what went wrong is worth a sound.
    let has_sound = kind != NoticeKind::Sent || matches!(file.status, TransferStatus::Expired | TransferStatus::Failed { .. });
    News::Tell(Notice { file: file.id.clone(), is_sending: file.is_sending, kind, title, text, has_sound, proof: String::new() })
}

impl Work {
    pub fn notifies(&self) -> bool {
        !self.vault.settings.is_on(IS_QUIET)
    }

    pub fn tell_news(&mut self) {
        let mut notices = std::mem::take(&mut self.notices);
        match self.identity.as_ref().filter(|_| self.stage == Stage::Ready) {
            Some(identity) => {
                let news = notices.update(&self.files.all, self.saves_automatically(), |file| self.name_in_notice(file, identity));
                for news in news {
                    match news {
                        News::Tell(notice) if self.notifies() && notices.sight != Sight::InFront => {
                            self.screen.tell(Notice { proof: notices.proof.clone(), ..notice });
                        }
                        News::Tell(_) => {}
                        News::TakeBack(file) => self.screen.take_back(file),
                    }
                }
            }
            None => notices.known = None,
        }
        self.notices = notices;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::files::tests::file;

    /// What `after` says about a file that was like `before`, as a title and a text.
    fn news(sight: Sight, before: Option<&TransferInfo>, after: &TransferInfo) -> Vec<News> {
        let mut notices = Notices { sight, ..Default::default() };
        assert!(notices.update(before.map(std::slice::from_ref).unwrap_or_default(), true, |_| "Kim".into()).is_empty());
        let news = notices.update(std::slice::from_ref(after), true, |_| "Kim".into());
        // Nothing is said twice.
        assert!(notices.update(std::slice::from_ref(after), true, |_| "Kim".into()).is_empty());
        news
    }

    fn told(news: &[News]) -> (NoticeKind, &str, &str, bool) {
        let [News::Tell(notice)] = news else { panic!("{news:?}") };
        (notice.kind, &notice.title, &notice.text, notice.has_sound)
    }

    #[test]
    fn a_file_that_asks_is_news_until_it_is_answered() {
        let waiting = file(false, 2, Some(3), TransferStatus::Waiting);
        assert_eq!(told(&news(Sight::Open, None, &waiting)), (NoticeKind::Asks, "From Kim", "a.jpg, photo, 10 bytes", true));
        for status in [TransferStatus::Accepted, TransferStatus::Declined, TransferStatus::Expired, TransferStatus::Delivered] {
            let answered = file(false, 2, Some(3), status);
            assert_eq!(news(Sight::Closed, Some(&waiting), &answered), [News::TakeBack(vec![1; 16])]);
        }
    }

    #[test]
    fn only_what_was_saved_by_itself_is_told() {
        let (accepted, saved) = (file(false, 2, None, TransferStatus::Accepted), file(false, 2, None, TransferStatus::Delivered));
        assert_eq!(told(&news(Sight::Open, Some(&accepted), &saved)), (NoticeKind::Saved, "Received from Kim", "a.jpg", true));
        assert_eq!(news(Sight::Open, Some(&accepted), &file(false, 2, Some(3), TransferStatus::Delivered)), []);
        assert_eq!(news(Sight::Open, Some(&accepted), &TransferInfo { is_for_any: true, ..saved.clone() }), []);
        let mut asking = Notices::default();
        asking.update(&[accepted], false, |_| "Kim".into());
        assert_eq!(asking.update(&[saved], false, |_| "Kim".into()), []);
    }

    #[test]
    fn what_was_sent_is_news_while_the_window_is_closed() {
        let waiting = file(true, 2, None, TransferStatus::Waiting);
        let at_relay = TransferInfo { relay_copy: RelayCopy::Everything, ..waiting.clone() };
        let failed = TransferStatus::Failed { problem: TransferProblem::Damaged };
        for (after, title, has_sound) in [
            (at_relay, "Sent to Kim", false),
            (file(true, 2, None, TransferStatus::Delivered), "Delivered to Kim", false),
            (file(true, 2, None, TransferStatus::Declined), "Declined on Kim", false),
            (file(true, 2, Some(3), TransferStatus::Declined), "Declined by Kim", false),
            (file(true, 2, None, TransferStatus::Expired), "Not delivered to Kim", true),
            (file(true, 2, None, failed), "Not delivered to Kim", true),
        ] {
            assert_eq!(told(&news(Sight::Closed, Some(&waiting), &after)), (NoticeKind::Sent, title, "a.jpg", has_sound));
            assert_eq!(news(Sight::Open, Some(&waiting), &after), []);
        }
        assert_eq!(news(Sight::Closed, Some(&waiting), &file(true, 2, None, TransferStatus::Cancelled)), []);
        assert_eq!(news(Sight::Closed, None, &waiting), []);
    }
}

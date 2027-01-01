//! What the icon's menu is about: the file that waits for an answer, or else the latest ones. `MenuView` in the Mac app
//! has the same rules.
use bound_ffi::{TransferInfo, TransferStatus};

use crate::{
    files,
    shown::{Menu, ShownFile},
};

const MOST: usize = 3;

/// `shown` has the same files as `all`, in the same order, the newest first.
pub fn menu(all: &[TransferInfo], shown: &[ShownFile]) -> Menu {
    // The one that waits longest.
    if let Some(waiting) = shown.iter().rfind(|file| file.asks) {
        return Menu { waiting: Some(waiting.clone()), recent: vec![] };
    }
    let there = all.iter().zip(shown).filter(|(_, file)| !file.is_cleared);
    let (moving, others): (Vec<_>, Vec<_>) = there.partition(|(file, _)| is_moving(file));
    Menu { waiting: None, recent: moving.into_iter().chain(others).take(MOST).map(|(_, file)| file.clone()).collect() }
}

fn is_moving(file: &TransferInfo) -> bool {
    file.status == TransferStatus::Accepted || file.is_sending && file.status == TransferStatus::Waiting && !files::is_sent(file)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::files::tests::file;

    fn both(number: u8, is_sending: bool, status: TransferStatus) -> (TransferInfo, ShownFile) {
        let info = TransferInfo { id: vec![number], ..file(is_sending, 2, None, status) };
        let shown = ShownFile {
            id: info.id.clone(),
            is_sending,
            name: info.name.clone(),
            other: String::new(),
            way: String::new(),
            status: String::new(),
            detail: None,
            size: String::new(),
            moved: None,
            sent: 0,
            thumbnail: None,
            place: None,
            is_in_photos: false,
            is_folder: false,
            has_failed: false,
            asks: files::asks(&info),
            can_cancel: false,
            can_retry: false,
            can_go_now: false,
            send_again_to: None,
            needs_folder: false,
            is_over: false,
            is_cleared: false,
            person: None,
            has_preview: false,
            preview: None,
        };
        (info, shown)
    }

    fn ids(files: Vec<(TransferInfo, ShownFile)>) -> (Option<Vec<u8>>, Vec<u8>) {
        let (all, shown): (Vec<_>, Vec<_>) = files.into_iter().unzip();
        let menu = menu(&all, &shown);
        (menu.waiting.map(|file| file.id), menu.recent.into_iter().flat_map(|file| file.id).collect())
    }

    #[test]
    fn a_file_that_waits_comes_before_everything_else() {
        let files = vec![
            both(1, false, TransferStatus::Waiting),
            both(2, true, TransferStatus::Waiting),
            both(3, false, TransferStatus::Waiting),
            both(4, true, TransferStatus::Delivered),
        ];
        assert_eq!(ids(files), (Some(vec![3]), vec![]));
    }

    #[test]
    fn it_has_the_latest_three_and_those_on_their_way_first() {
        let mut files = vec![
            both(1, true, TransferStatus::Delivered),
            both(2, true, TransferStatus::Delivered),
            both(3, true, TransferStatus::Waiting),
            both(4, true, TransferStatus::Delivered),
        ];
        assert_eq!(ids(files.clone()), (None, vec![3, 1, 2]));
        if let Some((_, first)) = files.first_mut() {
            first.is_cleared = true;
        }
        assert_eq!(ids(files), (None, vec![3, 2, 4]));
        assert_eq!(ids(vec![]), (None, vec![]));
    }
}

//! Saves photos and videos in a phone's photo library. `PhoneInbox.swift` has the same rules.
//!
//! Bound can be stopped at any moment, and no photo may be there twice or only in part. So the library names the
//! place first, and that's noted before anything is written there.
use std::sync::Arc;

use bound_ffi::{PlaceResult, TransferInfo, TransferStatus};

use crate::{
    failure::Done,
    files::{MOST_SAVED, place_result},
    log::Detail,
    platform::{Kept, Photos},
    vault::{hex, unhex},
    work::Work,
};

/// Where in the library each one is, by its transfer.
const IN_PHOTOS: &str = "photo-";
/// The same while it's being saved.
const SAVING: &str = "saving-";

/// Whether it belongs in the library. A folder doesn't, also if it's full of photos.
pub fn is_photo(file: &TransferInfo) -> bool {
    !file.is_folder && ["image/", "video/"].iter().any(|kind| file.media_type.starts_with(kind))
}

/// A file that arrived.
pub struct Arrived {
    pub transfer: Vec<u8>,
    pub path: String,
    pub name: String,
}

enum Begun {
    /// It was saved before Bound stopped.
    There(String),
    New(String),
    /// The library doesn't take it.
    No,
}

fn begin(photos: &dyn Photos, before: Option<String>, name: &str, media_type: &str) -> Done<Begun> {
    if let Some(place) = before {
        match photos.state(&place)? {
            Kept::There => return Ok(Begun::There(place)),
            Kept::Unfinished => drop(photos.discard(&place)),
            Kept::Gone => {}
        }
    }
    Ok(photos.begin(name, media_type)?.map_or(Begun::No, Begun::New))
}

/// Returns whether the library has all of it now.
fn finish(photos: &dyn Photos, place: &str, path: &str) -> Done<bool> {
    let result = photos.finish(place, path);
    if matches!(result, Ok(true)) || result.is_err() && photos.state(place)? == Kept::There {
        return Ok(true);
    }
    // If that fails, nobody sees it, and the system deletes it some time.
    let _ = photos.discard(place);
    result
}

impl Work {
    /// Where a file is in the library.
    pub fn photo(&self, transfer: &[u8]) -> Option<&str> {
        self.vault.settings.get(&format!("{IN_PHOTOS}{}", hex(transfer)))
    }

    /// Saves a file in the library. `then` hears what came of it, or nothing if the library doesn't take it.
    pub fn save_in_photos(
        &mut self,
        photos: Arc<dyn Photos>,
        file: Arrived,
        media_type: String,
        then: impl FnOnce(&mut Work, Arrived, Option<PlaceResult>) -> Done + Send + 'static,
    ) {
        let note = format!("{SAVING}{}", hex(&file.transfer));
        let (before, name, library) = (self.vault.settings.get(&note).map(str::to_owned), file.name.clone(), photos.clone());
        self.job(
            move || begin(&*library, before, &name, &media_type),
            move |work, begun| {
                let noted = begun.and_then(|begun| {
                    if let Begun::New(place) = &begun {
                        // Nothing may come back once the owner's identity was deleted.
                        work.vault.identity()?;
                        work.vault.settings.set(&note, Some(place))?;
                    }
                    Ok(begun)
                });
                let place = match noted {
                    Ok(Begun::New(place)) => place,
                    Ok(Begun::There(place)) => return work.saved_in_photos(file, Ok(Some(place)), then),
                    Ok(Begun::No) => return work.saved_in_photos(file, Ok(None), then),
                    Err(error) => return work.saved_in_photos(file, Err(error), then),
                };
                let path = file.path.clone();
                work.job(
                    move || finish(&*photos, &place, &path).map(|is_there| is_there.then_some(place)),
                    move |work, saved| work.saved_in_photos(file, saved, then),
                );
                Ok(())
            },
        );
    }

    fn saved_in_photos(
        &mut self,
        file: Arrived,
        saved: Done<Option<String>>,
        then: impl FnOnce(&mut Work, Arrived, Option<PlaceResult>) -> Done,
    ) -> Done {
        let result = match saved {
            Ok(place) => {
                if let Some(place) = place.as_ref().filter(|_| self.vault.identity().is_ok()) {
                    self.remember_photo(&file.transfer, place)?;
                }
                self.vault.settings.set(&format!("{SAVING}{}", hex(&file.transfer)), None)?;
                place.map(|_| PlaceResult::Done)
            }
            // The note stays, and the next try begins with that.
            Err(error) => {
                self.log.add("storage", "Not saved in the photo library", &[Detail::Error(&error)]);
                Some(place_result(&error))
            }
        };
        then(self, file, result)
    }

    fn remember_photo(&mut self, transfer: &[u8], place: &str) -> Done {
        // Older ones are only of use for as long as they're listed.
        if self.vault.settings.all(IN_PHOTOS).count() >= MOST_SAVED {
            let is_listed = |name: &str| self.files.all.iter().any(|file| hex(&file.id) == name);
            let old: Vec<_> = self.vault.settings.all(IN_PHOTOS).filter(|(name, _)| !is_listed(name)).map(|(name, _)| name.to_owned()).collect();
            for name in old {
                self.vault.settings.set(&format!("{IN_PHOTOS}{name}"), None)?;
            }
        }
        self.vault.settings.set(&format!("{IN_PHOTOS}{}", hex(transfer)), Some(place))
    }

    /// Whether the owner still wants a file with this ID. If that isn't known, they may.
    pub fn is_awaited(&mut self, id: &str) -> bool {
        let Some(transfer) = unhex(id) else { return false };
        let known = self.vault.transfers().and_then(|transfers| Ok(transfers.received(transfer)?));
        known.is_err() || known.is_ok_and(|known| known.is_some_and(|file| file.status == TransferStatus::Accepted))
    }

    /// Cleans up after photos that were being saved when Bound was stopped, and that don't come any more.
    pub fn settle_photos(&mut self) {
        let Some(photos) = self.platform.phone.as_ref().map(|phone| phone.photos.clone()) else { return };
        let all: Vec<_> = self.vault.settings.all(SAVING).map(|(name, place)| (name.to_owned(), place.to_owned())).collect();
        for (name, place) in all {
            if self.is_awaited(&name) {
                continue;
            }
            // Only tried once. The system deletes what stays unfinished.
            if photos.state(&place).is_ok_and(|state| state == Kept::Unfinished) {
                let _ = photos.discard(&place);
            }
            self.note(|work| work.vault.settings.set(&format!("{SAVING}{name}"), None));
        }
    }

    pub fn forget_photos(&mut self) -> Done {
        let settings = &mut self.vault.settings;
        let all: Vec<_> = [IN_PHOTOS, SAVING].iter().flat_map(|kind| settings.all(kind).map(move |(name, _)| format!("{kind}{name}"))).collect();
        all.iter().try_for_each(|name| settings.set(name, None))
    }
}

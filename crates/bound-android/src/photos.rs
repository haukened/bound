//! Android's photo library, through the app.
use std::{io, sync::Arc};

use bound_engine::platform::{Done, Failure, Kept, Photos};

/// What became of an entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum PhotoState {
    /// It isn't there, or not any more. Also if it's in the trash.
    Gone,
    /// Nobody sees it yet.
    Unfinished,
    /// All of it is there.
    There,
}

/// Why the library can't be used now.
#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Error)]
pub enum NoPhotos {
    /// The disk is full.
    Full,
    /// Something else, such as storage that isn't there.
    Unavailable,
}

impl std::fmt::Display for NoPhotos {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{self:?}")
    }
}

impl std::error::Error for NoPhotos {}

impl From<uniffi::UnexpectedUniFFICallbackError> for NoPhotos {
    fn from(_: uniffi::UnexpectedUniFFICallbackError) -> Self {
        Self::Unavailable
    }
}

impl From<NoPhotos> for Failure {
    fn from(why: NoPhotos) -> Self {
        match why {
            NoPhotos::Full => io::Error::from(io::ErrorKind::StorageFull).into(),
            NoPhotos::Unavailable => Self::Other("photo library", None),
        }
    }
}

/// The photo library. Each call can take long.
#[uniffi::export(with_foreign)]
pub trait PhotoLibrary: Send + Sync {
    /// Makes an entry that nobody sees yet, and returns its address. Nothing if the library never takes this type.
    fn begin(&self, name: String, media_type: String) -> Result<Option<String>, NoPhotos>;
    /// Copies the file there, makes sure that it's on the disk, and then shows it. `false` if Android can't show it.
    fn finish(&self, place: String, file: String) -> Result<bool, NoPhotos>;
    /// What became of it.
    fn state(&self, place: String) -> Result<PhotoState, NoPhotos>;
    /// Deletes one that nobody sees yet.
    fn discard(&self, place: String) -> Result<(), NoPhotos>;
}

/// Hands the engine's photos to the app.
pub struct InLibrary(pub Arc<dyn PhotoLibrary>);

impl Photos for InLibrary {
    fn begin(&self, name: &str, media_type: &str) -> Done<Option<String>> {
        Ok(self.0.begin(name.into(), media_type.into())?)
    }

    fn finish(&self, place: &str, file: &str) -> Done<bool> {
        Ok(self.0.finish(place.into(), file.into())?)
    }

    fn state(&self, place: &str) -> Done<Kept> {
        Ok(match self.0.state(place.into())? {
            PhotoState::Gone => Kept::Gone,
            PhotoState::Unfinished => Kept::Unfinished,
            PhotoState::There => Kept::There,
        })
    }

    fn discard(&self, place: &str) -> Done {
        Ok(self.0.discard(place.into())?)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    /// A phone with a full disk, and one photo that's half there.
    struct Full;

    impl PhotoLibrary for Full {
        fn begin(&self, _: String, media_type: String) -> Result<Option<String>, NoPhotos> {
            Ok(media_type.starts_with("image/").then(|| "content://1".into()))
        }
        fn finish(&self, _: String, _: String) -> Result<bool, NoPhotos> {
            Err(NoPhotos::Full)
        }
        fn state(&self, place: String) -> Result<PhotoState, NoPhotos> {
            Ok(if place == "content://1" { PhotoState::Unfinished } else { PhotoState::Gone })
        }
        fn discard(&self, _: String) -> Result<(), NoPhotos> {
            Err(uniffi::UnexpectedUniFFICallbackError::new("no library").into())
        }
    }

    #[test]
    fn the_engine_hears_what_the_library_says() {
        let library = InLibrary(Arc::new(Full));
        assert_eq!(library.begin("a.jpg", "image/jpeg").unwrap().unwrap(), "content://1");
        assert!(library.begin("a.pdf", "application/pdf").unwrap().is_none());
        assert!(matches!(library.state("content://1").unwrap(), Kept::Unfinished));
        assert!(matches!(library.state("content://2").unwrap(), Kept::Gone));
        // The engine waits for space, and only says that something failed otherwise.
        let why = library.finish("content://1", "/a").unwrap_err();
        assert_eq!(why.to_string(), Failure::from(io::Error::from(io::ErrorKind::StorageFull)).to_string());
        assert_eq!(library.discard("content://1").unwrap_err().to_string(), "photo library");
    }
}

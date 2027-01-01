//! Encrypted parts as files on disk.
use std::{
    fs, io,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering::Relaxed},
};

use bound_domain::TransferId;
use bound_relay_core::{Part, PartStore, PartTicket, StoreError};
use sha2::{Digest, Sha256};
use tokio::io::AsyncWriteExt as _;

use crate::{hex, log};

/// A folder with one folder for each transfer. Copies are about the same folder.
#[derive(Clone)]
pub struct DiskParts {
    folder: PathBuf,
}

/// Why a part wasn't saved.
#[derive(Debug, PartialEq, Eq)]
pub enum NotSaved {
    /// It's longer or shorter than the sender said, or has another hash.
    Different,
    /// The disk is full.
    Full,
    /// The disk can't be used, or the transfer ended meanwhile.
    Broken,
}

impl From<io::Error> for NotSaved {
    fn from(error: io::Error) -> Self {
        match error.kind() {
            io::ErrorKind::StorageFull | io::ErrorKind::QuotaExceeded => Self::Full,
            _ => Self::Broken,
        }
    }
}

impl DiskParts {
    /// Uses this folder, or creates it. Deletes what was still being written before a crash.
    pub fn open(folder: &Path) -> io::Result<Self> {
        fs::create_dir_all(folder)?;
        for transfer in fs::read_dir(folder)? {
            for part in fs::read_dir(transfer?.path())? {
                let path = part?.path();
                if path.extension().is_some_and(|ending| ending == "new") {
                    fs::remove_file(path)?;
                }
            }
        }
        Ok(Self { folder: folder.into() })
    }

    /// Uses this folder while a relay may be writing to it.
    pub fn open_beside(folder: &Path) -> Self {
        Self { folder: folder.into() }
    }

    fn of(&self, transfer: TransferId) -> PathBuf {
        self.folder.join(hex(&transfer.0))
    }

    /// Where a part is. Its hash is in the name, so two parts can never be mixed up.
    pub fn path(&self, transfer: TransferId, part: &Part) -> PathBuf {
        self.of(transfer).join(format!("{}-{}", part.number, hex(&part.hash)))
    }

    /// Starts writing a part. Whoever asked can disappear at any time, but what was started on disk
    /// goes on. So the file belongs to a [`NewPart`] from the start, which then deletes it.
    pub async fn write(&self, ticket: &PartTicket) -> Result<NewPart, NotSaved> {
        static COUNT: AtomicU64 = AtomicU64::new(0);
        let (all, ticket) = (self.folder.clone(), *ticket);
        let (folder, place) = (self.of(ticket.transfer), self.path(ticket.transfer, &ticket.part));
        let path = place.with_added_extension(format!("{}.new", COUNT.fetch_add(1, Relaxed)));
        on_disk(move || {
            match fs::create_dir(&folder) {
                // Without this, a power loss could take the whole folder with it.
                Ok(()) => sync_folder(&all)?,
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
                Err(error) => return Err(error.into()),
            }
            let file = fs::File::create_new(&path)?.into();
            Ok(NewPart { file: Some(file), hasher: Sha256::new(), left: ticket.part.bytes, ticket, folder, place, path })
        })
        .await
    }

    /// Deletes a part that the relay didn't want after all.
    pub fn delete(&self, ticket: &PartTicket) {
        let _ = fs::remove_file(self.path(ticket.transfer, &ticket.part));
        // If the transfer ended meanwhile, its folder is empty. Otherwise this does nothing.
        let _ = fs::remove_dir(self.of(ticket.transfer));
    }
}

/// Works on the disk to the end, even if nobody waits for it anymore.
/// Makes sure that the names in a folder are on the disk. Windows doesn't do that for folders.
fn sync_folder(folder: &Path) -> io::Result<()> {
    if cfg!(unix) { fs::File::open(folder)?.sync_all() } else { Ok(()) }
}

async fn on_disk<T: Send + 'static>(work: impl FnOnce() -> Result<T, NotSaved> + Send + 'static) -> Result<T, NotSaved> {
    tokio::task::spawn_blocking(work).await.unwrap_or(Err(NotSaved::Broken))
}

/// A part that's being written. Deleted unless it's finished.
pub struct NewPart {
    /// Only missing while it's being finished.
    file: Option<tokio::fs::File>,
    hasher: Sha256,
    left: u64,
    ticket: PartTicket,
    folder: PathBuf,
    place: PathBuf,
    path: PathBuf,
}

impl NewPart {
    /// Adds bytes. Refuses more than the sender said.
    pub async fn add(&mut self, bytes: &[u8]) -> Result<(), NotSaved> {
        self.left = self.left.checked_sub(bytes.len() as u64).ok_or(NotSaved::Different)?;
        self.hasher.update(bytes);
        let file = self.file.as_mut().ok_or(NotSaved::Broken)?;
        Ok(file.write_all(bytes).await?)
    }

    /// Checks the whole part, and returns once a power loss can't touch it.
    pub async fn finish(mut self) -> Result<(), NotSaved> {
        let hash: [u8; 32] = std::mem::take(&mut self.hasher).finalize().into();
        if self.left > 0 || hash != self.ticket.part.hash {
            return Err(NotSaved::Different);
        }
        let mut file = self.file.take().ok_or(NotSaved::Broken)?;
        file.flush().await?;
        let file = file.into_std().await;
        on_disk(move || {
            file.sync_all()?;
            fs::rename(&self.path, &self.place)?;
            // Without this, the file could be there under neither name.
            Ok(sync_folder(&self.folder)?)
        })
        .await
    }
}

impl Drop for NewPart {
    fn drop(&mut self) {
        // Once it's finished, there's nothing under this name.
        let _ = fs::remove_file(&self.path);
    }
}

impl PartStore for DiskParts {
    fn free_bytes(&self) -> Result<u64, StoreError> {
        #[cfg(unix)]
        {
            let about = rustix::fs::statvfs(&self.folder).map_err(|error| failed(&error.into()))?;
            Ok(about.f_bavail.saturating_mul(about.f_frsize))
        }
        // The relay doesn't run on Windows. Only the client's tests use it there.
        #[cfg(not(unix))]
        Ok(u64::MAX)
    }

    fn has(&self, transfer: TransferId, part: &Part) -> Result<bool, StoreError> {
        match fs::metadata(self.path(transfer, part)) {
            Ok(file) => Ok(file.len() == part.bytes),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
            Err(error) => Err(failed(&error)),
        }
    }

    fn remove(&mut self, transfer: TransferId) -> Result<(), StoreError> {
        match fs::remove_dir_all(self.of(transfer)) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => Err(failed(&error)),
            _ => Ok(()),
        }
    }

    fn transfers(&self) -> Result<Vec<TransferId>, StoreError> {
        let mut found = Vec::new();
        for entry in fs::read_dir(&self.folder).map_err(|error| failed(&error))? {
            let name = entry.map_err(|error| failed(&error))?.file_name();
            found.extend(name.to_str().and_then(crate::unhex).map(TransferId));
        }
        Ok(found)
    }
}

fn failed(error: &io::Error) -> StoreError {
    log::error("storage_error", serde_json::json!({ "reason": error.kind().to_string() }));
    StoreError
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use std::{
        future::Future as _,
        pin::pin,
        task::{Context, Waker},
        time::Duration,
    };

    use bound_domain::{DeviceId, EntryHash};

    use super::*;

    #[tokio::test]
    async fn nothing_stays_of_a_part_nobody_waits_for() {
        let folder = std::env::temp_dir().join(format!("bound-parts-{}", std::process::id()));
        let _ = fs::remove_dir_all(&folder);
        let parts = DiskParts::open(&folder).unwrap();
        let transfer = TransferId([1; 16]);
        let ticket = PartTicket {
            identity: EntryHash([2; 32]),
            sender: DeviceId([4; 32]).into(),
            transfer,
            part: Part { number: 1, bytes: 5, hash: [3; 32] },
        };
        for steps in 0..40 {
            // The device goes away at some step of creating the file.
            let mut write = pin!(parts.write(&ticket));
            for _ in 0..=steps % 8 {
                if write.as_mut().poll(&mut Context::from_waker(Waker::noop())).is_ready() {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(2)).await;
            }
        }
        let is_empty = || fs::read_dir(parts.of(transfer)).is_ok_and(|mut files| files.next().is_none());
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert!(is_empty());
        fs::remove_dir_all(&folder).unwrap();
    }
}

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

    fn of(&self, transfer: TransferId) -> PathBuf {
        self.folder.join(hex(&transfer.0))
    }

    /// Where a part is. Its hash is in the name, so two parts can never be mixed up.
    pub fn path(&self, transfer: TransferId, part: &Part) -> PathBuf {
        self.of(transfer).join(format!("{}-{}", part.number, hex(&part.hash)))
    }

    /// Starts writing a part.
    pub async fn write(&self, ticket: &PartTicket) -> Result<NewPart, NotSaved> {
        static COUNT: AtomicU64 = AtomicU64::new(0);
        let folder = self.of(ticket.transfer);
        tokio::fs::create_dir_all(&folder).await?;
        let place = self.path(ticket.transfer, &ticket.part);
        let path = place.with_added_extension(format!("{}.new", COUNT.fetch_add(1, Relaxed)));
        let file = tokio::fs::File::create_new(&path).await?;
        Ok(NewPart { file, hasher: Sha256::new(), left: ticket.part.bytes, ticket: *ticket, folder, place, path })
    }

    /// Deletes a part that the relay didn't want after all.
    pub fn delete(&self, ticket: &PartTicket) {
        let _ = fs::remove_file(self.path(ticket.transfer, &ticket.part));
        // If the transfer ended meanwhile, its folder is empty. Otherwise this does nothing.
        let _ = fs::remove_dir(self.of(ticket.transfer));
    }
}

/// A part that's being written. Deleted unless it's finished.
pub struct NewPart {
    file: tokio::fs::File,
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
        Ok(self.file.write_all(bytes).await?)
    }

    /// Checks the whole part, and returns once a power loss can't touch it.
    pub async fn finish(mut self) -> Result<(), NotSaved> {
        let hash: [u8; 32] = std::mem::take(&mut self.hasher).finalize().into();
        if self.left > 0 || hash != self.ticket.part.hash {
            return Err(NotSaved::Different);
        }
        self.file.flush().await?;
        self.file.sync_all().await?;
        tokio::fs::rename(&self.path, &self.place).await?;
        // Without this, the file could be there under neither name.
        tokio::fs::File::open(&self.folder).await?.sync_all().await?;
        Ok(())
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
        let about = rustix::fs::statvfs(&self.folder).map_err(|error| failed(&error.into()))?;
        Ok(about.f_bavail.saturating_mul(about.f_frsize))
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

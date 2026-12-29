//! Keeps a client's data in one SQLite file. Nothing outside this crate knows it's SQLite.

use std::{path::Path, time::Duration};

use bound_client::{IdentityStore, SavedLog, StoreError};
use bound_domain::EntryHash;
use rusqlite::{Connection, ErrorCode, OptionalExtension, TransactionBehavior, params};

/// Tells Bound's files from other SQLite files: "Bnd1".
const APPLICATION_ID: i32 = 0x426e_6431;

/// Each step brings the file from the version before it. Never change one that has shipped.
const UPGRADES: &[&str] = &["CREATE TABLE identity (
    only_row INTEGER PRIMARY KEY CHECK (only_row = 1),
    head BLOB NOT NULL CHECK (length(head) = 32),
    log BLOB NOT NULL
) STRICT;"];

/// A client's data in a SQLite file.
pub struct SqliteStore(Connection);

impl SqliteStore {
    /// Opens the file, or creates it. Its folder must exist.
    pub fn open(path: &Path) -> Result<Self, StoreError> {
        let mut db = Connection::open(path).map_err(failed)?;
        // The app and its share extension take turns instead of failing.
        db.busy_timeout(Duration::from_secs(5)).map_err(failed)?;
        db.pragma_update_and_check(None, "journal_mode", "wal", |_| Ok(())).map_err(failed)?;
        // Saved means saved, even if the power goes out. On Apple systems that needs the second line.
        db.pragma_update(None, "synchronous", "full").map_err(failed)?;
        db.pragma_update(None, "fullfsync", true).map_err(failed)?;
        upgrade(&mut db)?;
        Ok(Self(db))
    }
}

fn upgrade(db: &mut Connection) -> Result<(), StoreError> {
    let change = db.transaction_with_behavior(TransactionBehavior::Immediate).map_err(failed)?;
    let version: u32 = change.pragma_query_value(None, "user_version", |row| row.get(0)).map_err(failed)?;
    let application: i32 = change.pragma_query_value(None, "application_id", |row| row.get(0)).map_err(failed)?;
    // A version above ours was made by a newer Bound, and must not be touched.
    let steps = usize::try_from(version).ok().and_then(|v| UPGRADES.get(v..)).ok_or(StoreError::Damaged)?;
    if version > 0 && application != APPLICATION_ID {
        return Err(StoreError::Damaged);
    }
    if !steps.is_empty() {
        for step in steps {
            change.execute_batch(step).map_err(failed)?;
        }
        change.pragma_update(None, "application_id", APPLICATION_ID).map_err(failed)?;
        change.pragma_update(None, "user_version", UPGRADES.len() as u32).map_err(failed)?;
    }
    change.commit().map_err(failed)
}

impl IdentityStore for SqliteStore {
    fn load(&self) -> Result<Option<SavedLog>, StoreError> {
        let read = |row: &rusqlite::Row| Ok(SavedLog { head: EntryHash(row.get(0)?), bytes: row.get(1)? });
        self.0.query_row("SELECT head, log FROM identity", [], read).optional().map_err(failed)
    }

    fn save(&mut self, expected: Option<EntryHash>, log: SavedLog) -> Result<(), StoreError> {
        // One statement each, so checking and saving can't be separated.
        let saved = match expected {
            None => self.0.execute(
                "INSERT INTO identity (only_row, head, log) VALUES (1, ?1, ?2) ON CONFLICT DO NOTHING",
                params![log.head.0, log.bytes],
            ),
            Some(before) => {
                self.0.execute("UPDATE identity SET head = ?1, log = ?2 WHERE head = ?3", params![log.head.0, log.bytes, before.0])
            }
        };
        if saved.map_err(failed)? == 1 { Ok(()) } else { Err(StoreError::Changed) }
    }
}

fn failed(error: rusqlite::Error) -> StoreError {
    match error.sqlite_error_code() {
        Some(ErrorCode::DiskFull) => StoreError::Full,
        Some(
            ErrorCode::DatabaseBusy
            | ErrorCode::DatabaseLocked
            | ErrorCode::CannotOpen
            | ErrorCode::PermissionDenied
            | ErrorCode::AuthorizationForStatementDenied
            | ErrorCode::ReadOnly
            | ErrorCode::OutOfMemory
            | ErrorCode::SystemIoFailure,
        ) => StoreError::Unavailable,
        _ => StoreError::Damaged,
    }
}

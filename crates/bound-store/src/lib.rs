//! Keeps a client's data in one SQLite file. Nothing outside this crate knows it's SQLite.

use std::{path::Path, time::Duration};

use bound_client::{ConflictStore, Contact, ContactStore, IdentityStore, Prekey, PrekeyBatch, PrekeyStore, PrekeysLeft, SavedLog, StoreError};
use bound_domain::{DeviceId, EntryHash, PublicKey};
use rusqlite::{Connection, ErrorCode, OptionalExtension, TransactionBehavior, params};

/// Tells Bound's files from other SQLite files: "Bnd1".
const APPLICATION_ID: i32 = 0x426e_6431;

/// Each step brings the file from the version before it. Never change one that has shipped.
const UPGRADES: &[&str] = &[
    "CREATE TABLE identity (
        only_row INTEGER PRIMARY KEY CHECK (only_row = 1),
        head BLOB NOT NULL CHECK (length(head) = 32),
        log BLOB NOT NULL
    ) STRICT;",
    "CREATE TABLE contact (
        device BLOB PRIMARY KEY CHECK (length(device) = 32),
        time INTEGER NOT NULL,
        head BLOB CHECK (length(head) = 32)
    ) STRICT;",
    "CREATE TABLE conflict (
        only_row INTEGER PRIMARY KEY CHECK (only_row = 1),
        log BLOB NOT NULL
    ) STRICT;",
    "CREATE TABLE prekey (
        device BLOB NOT NULL CHECK (length(device) = 32),
        key BLOB NOT NULL CHECK (length(key) = 33),
        time INTEGER NOT NULL,
        is_fallback INTEGER NOT NULL,
        UNIQUE (device, key)
    ) STRICT;",
];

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

impl ContactStore for SqliteStore {
    fn contacts(&self) -> Result<Vec<(DeviceId, Contact)>, StoreError> {
        let mut query = self.0.prepare("SELECT device, time, head FROM contact").map_err(failed)?;
        let read = |row: &rusqlite::Row| {
            let head: Option<[u8; 32]> = row.get(2)?;
            Ok((DeviceId(row.get(0)?), Contact { time: row.get::<_, i64>(1)?.unsigned_abs(), head: head.map(EntryHash) }))
        };
        query.query_map([], read).map_err(failed)?.collect::<Result<_, _>>().map_err(failed)
    }

    fn note_contact(&mut self, device: DeviceId, contact: Contact) -> Result<(), StoreError> {
        let sql = "INSERT INTO contact (device, time, head) VALUES (?1, ?2, ?3)
            ON CONFLICT DO UPDATE SET time = excluded.time, head = coalesce(excluded.head, head)";
        let time = i64::try_from(contact.time).unwrap_or(i64::MAX);
        self.0.execute(sql, params![device.0, time, contact.head.map(|head| head.0)]).map_err(failed)?;
        Ok(())
    }
}

impl ConflictStore for SqliteStore {
    fn conflicting(&self) -> Result<Option<Vec<u8>>, StoreError> {
        self.0.query_row("SELECT log FROM conflict", [], |row| row.get(0)).optional().map_err(failed)
    }

    fn note_conflicting(&mut self, log: Vec<u8>) -> Result<(), StoreError> {
        let sql = "INSERT INTO conflict (only_row, log) VALUES (1, ?1) ON CONFLICT DO UPDATE SET log = excluded.log";
        self.0.execute(sql, params![log]).map_err(failed)?;
        Ok(())
    }
}

impl PrekeyStore for SqliteStore {
    fn prekeys_left(&self, device: DeviceId) -> Result<PrekeysLeft, StoreError> {
        let sql = "SELECT count(*) FILTER (WHERE NOT is_fallback), max(time) FILTER (WHERE is_fallback) FROM prekey WHERE device = ?1";
        let read = |row: &rusqlite::Row| {
            let (one_time, fallback): (i64, Option<i64>) = (row.get(0)?, row.get(1)?);
            Ok(PrekeysLeft { one_time: one_time.unsigned_abs(), fallback: fallback.map(i64::unsigned_abs) })
        };
        self.0.query_row(sql, params![device.0], read).map_err(failed)
    }

    fn keep_prekeys(&mut self, device: DeviceId, batch: &PrekeyBatch) -> Result<(), StoreError> {
        let change = self.0.transaction_with_behavior(TransactionBehavior::Immediate).map_err(failed)?;
        if batch.is_fallback {
            change.execute("DELETE FROM prekey WHERE device = ?1 AND is_fallback", params![device.0]).map_err(failed)?;
        }
        let time = i64::try_from(batch.time).unwrap_or(i64::MAX);
        for prekey in &batch.prekeys {
            let sql = "INSERT INTO prekey (device, key, time, is_fallback) VALUES (?1, ?2, ?3, ?4) ON CONFLICT DO NOTHING";
            change.execute(sql, params![device.0, prekey.0.as_bytes(), time, batch.is_fallback]).map_err(failed)?;
        }
        change.commit().map_err(failed)
    }

    fn take_prekey(&mut self, device: DeviceId) -> Result<Option<Prekey>, StoreError> {
        let read = |row: &rusqlite::Row| row.get::<_, [u8; 33]>(0);
        // One statement, so that two processes can't take the same one.
        let one_time = "DELETE FROM prekey WHERE rowid = (SELECT min(rowid) FROM prekey WHERE device = ?1 AND NOT is_fallback) RETURNING key";
        let mut key = self.0.query_row(one_time, params![device.0], read).optional().map_err(failed)?;
        if key.is_none() {
            let fallback = "SELECT key FROM prekey WHERE device = ?1 AND is_fallback";
            key = self.0.query_row(fallback, params![device.0], read).optional().map_err(failed)?;
        }
        key.map(|key| PublicKey::from_compressed(key).map(Prekey).map_err(|_| StoreError::Damaged)).transpose()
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

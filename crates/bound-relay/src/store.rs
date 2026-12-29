//! The relay's records in one SQLite file. Nothing outside this file knows it's SQLite.
use std::{path::Path, time::Duration};

use bound_domain::{DeviceId, EntryHash, IdentityLog, TransferId};
use bound_relay_core::{Claim, End, How, Part, PrekeyKind, Prekeys, RelayStore, StoreError, Transfer};
use bound_wire::{decode_log, decode_preamble, encode_log, encode_preamble};
use rusqlite::{Connection, OptionalExtension, Row, TransactionBehavior, params};

use crate::log;

/// Tells a relay's file from other SQLite files: "BndR".
const APPLICATION_ID: i32 = 0x426e_6452;

/// Each step brings the file from the version before it. Never change one that has shipped.
const UPGRADES: &[&str] = &["
    CREATE TABLE identity (
        id BLOB PRIMARY KEY CHECK (length(id) = 32),
        recovery BLOB NOT NULL CHECK (length(recovery) = 32),
        log BLOB NOT NULL
    ) STRICT;
    CREATE INDEX identity_by_recovery ON identity (recovery);
    CREATE TABLE invite (
        code BLOB PRIMARY KEY CHECK (length(code) = 32),
        expires_at INTEGER NOT NULL
    ) STRICT;
    CREATE TABLE transfer (
        id BLOB PRIMARY KEY CHECK (length(id) = 16),
        preamble BLOB NOT NULL,
        their_expiry INTEGER NOT NULL,
        expires_at INTEGER NOT NULL,
        recipients BLOB NOT NULL,
        stored INTEGER UNIQUE,
        claimed_by BLOB,
        claimed_until INTEGER,
        ended_at INTEGER,
        ending INTEGER,
        receipt BLOB
    ) STRICT;
    CREATE INDEX open_transfer ON transfer (id) WHERE ended_at IS NULL;
    CREATE TABLE part (
        transfer BLOB NOT NULL REFERENCES transfer (id) ON DELETE CASCADE,
        number INTEGER NOT NULL,
        bytes INTEGER NOT NULL,
        hash BLOB NOT NULL CHECK (length(hash) = 32),
        PRIMARY KEY (transfer, number)
    ) STRICT;
    CREATE TABLE prekeys (
        device BLOB NOT NULL CHECK (length(device) = 32),
        sender BLOB NOT NULL CHECK (length(sender) = 32),
        is_fallback INTEGER NOT NULL,
        signed BLOB NOT NULL,
        time INTEGER NOT NULL,
        keys INTEGER NOT NULL,
        fetched INTEGER NOT NULL,
        PRIMARY KEY (device, sender, is_fallback)
    ) STRICT;
    CREATE TABLE counter (
        only_row INTEGER PRIMARY KEY CHECK (only_row = 1),
        last INTEGER NOT NULL
    ) STRICT;
    INSERT INTO counter VALUES (1, 0);
"];

/// The relay's records.
pub struct SqliteStore(Connection);

impl SqliteStore {
    /// Opens the file, or creates it. Says why in words that the operator can use.
    pub fn open(path: &Path) -> Result<Self, String> {
        let mut db = Connection::open(path).map_err(reason)?;
        // The `invite` command and the server take turns.
        db.busy_timeout(Duration::from_secs(5)).map_err(reason)?;
        db.pragma_update_and_check(None, "journal_mode", "wal", |_| Ok(())).map_err(reason)?;
        // Saved means saved, even if the power goes out.
        db.pragma_update(None, "synchronous", "full").map_err(reason)?;
        db.pragma_update(None, "fullfsync", true).map_err(reason)?;
        db.pragma_update(None, "foreign_keys", true).map_err(reason)?;
        upgrade(&mut db)?;
        Ok(Self(db))
    }

    /// How many identities there are, and how many active devices they have.
    pub fn count_identities(&self) -> Result<(u64, u64), StoreError> {
        let mut query = self.0.prepare("SELECT log FROM identity").map_err(failed)?;
        let logs = query.query_map([], |row| row.get::<_, Vec<u8>>(0)).map_err(failed)?;
        let mut counts = (0, 0);
        for log in logs {
            counts.0 += 1;
            counts.1 += read_log(&log.map_err(failed)?)?.devices().filter(|(_, record)| record.active).count() as u64;
        }
        Ok(counts)
    }

    fn read_transfers(&self, condition: &str, values: impl rusqlite::Params) -> Result<Vec<Transfer>, StoreError> {
        let sql = format!(
            "SELECT id, preamble, expires_at, recipients, stored, claimed_by, claimed_until, ended_at, ending, receipt FROM transfer WHERE {condition}"
        );
        let mut query = self.0.prepare(&sql).map_err(failed)?;
        let rows = query.query_map(values, |row| Ok(read_transfer(row))).map_err(failed)?;
        let mut transfers = rows.collect::<Result<Result<Vec<_>, _>, _>>().map_err(failed)??;
        let mut query = self.0.prepare("SELECT number, bytes, hash FROM part WHERE transfer = ?1 ORDER BY number").map_err(failed)?;
        for transfer in &mut transfers {
            let read = |row: &Row| Ok(Part { number: unsigned(row, 0)?, bytes: unsigned(row, 1)?, hash: row.get(2)? });
            let parts = query.query_map([transfer.preamble.transfer.0], read).map_err(failed)?;
            transfer.parts = parts.collect::<Result<_, _>>().map_err(failed)?;
        }
        Ok(transfers)
    }
}

fn upgrade(db: &mut Connection) -> Result<(), String> {
    let change = db.transaction_with_behavior(TransactionBehavior::Immediate).map_err(reason)?;
    let version: u32 = change.pragma_query_value(None, "user_version", |row| row.get(0)).map_err(reason)?;
    let application: i32 = change.pragma_query_value(None, "application_id", |row| row.get(0)).map_err(reason)?;
    if version > 0 && application != APPLICATION_ID {
        return Err("the database belongs to another program".into());
    }
    let newer = "the database was made by a newer version of the relay";
    let steps = usize::try_from(version).ok().and_then(|version| UPGRADES.get(version..)).ok_or(newer)?;
    if !steps.is_empty() {
        for step in steps {
            change.execute_batch(step).map_err(reason)?;
        }
        change.pragma_update(None, "application_id", APPLICATION_ID).map_err(reason)?;
        change.pragma_update(None, "user_version", UPGRADES.len() as u32).map_err(reason)?;
    }
    change.commit().map_err(reason)
}

impl RelayStore for SqliteStore {
    fn log(&self, identity: EntryHash) -> Result<Option<IdentityLog>, StoreError> {
        let mut query = self.0.prepare("SELECT log FROM identity WHERE id = ?1").map_err(failed)?;
        let log: Option<Vec<u8>> = query.query_row([identity.0], |row| row.get(0)).optional().map_err(failed)?;
        log.map(|log| read_log(&log)).transpose()
    }

    fn save_log(&mut self, log: &IdentityLog, recovery: [u8; 32]) -> Result<(), StoreError> {
        let values = params![log.id().0, recovery, encode_log(log.entries())];
        let changed = self.0.execute("UPDATE identity SET recovery = ?2, log = ?3 WHERE id = ?1", values).map_err(failed)?;
        if changed == 1 { Ok(()) } else { Err(StoreError) }
    }

    fn identity_with(&self, recovery: [u8; 32]) -> Result<Option<EntryHash>, StoreError> {
        let read = |row: &Row| row.get(0).map(EntryHash);
        self.0.query_row("SELECT id FROM identity WHERE recovery = ?1 LIMIT 1", [recovery], read).optional().map_err(failed)
    }

    fn add_invite(&mut self, code: [u8; 32], expires_at: u64) -> Result<(), StoreError> {
        self.0.execute("INSERT INTO invite (code, expires_at) VALUES (?1, ?2)", params![code, signed(expires_at)]).map_err(failed)?;
        Ok(())
    }

    fn has_invite(&self, code: [u8; 32], now: u64) -> Result<bool, StoreError> {
        let sql = "SELECT EXISTS (SELECT 1 FROM invite WHERE code = ?1 AND expires_at > ?2)";
        self.0.query_row(sql, params![code, signed(now)], |row| row.get(0)).map_err(failed)
    }

    fn register(&mut self, code: [u8; 32], now: u64, log: &IdentityLog, recovery: [u8; 32]) -> Result<bool, StoreError> {
        let change = self.0.transaction_with_behavior(TransactionBehavior::Immediate).map_err(failed)?;
        let used = change.execute("DELETE FROM invite WHERE code = ?1 AND expires_at > ?2", params![code, signed(now)]).map_err(failed)?;
        if used == 0 {
            return Ok(false);
        }
        let values = params![log.id().0, recovery, encode_log(log.entries())];
        change.execute("INSERT INTO identity (id, recovery, log) VALUES (?1, ?2, ?3)", values).map_err(failed)?;
        change.commit().map_err(failed)?;
        Ok(true)
    }

    fn transfer(&self, id: TransferId) -> Result<Option<Transfer>, StoreError> {
        Ok(self.read_transfers("id = ?1", [id.0])?.pop())
    }

    fn open_transfers(&self) -> Result<Vec<Transfer>, StoreError> {
        self.read_transfers("ended_at IS NULL", [])
    }

    fn save_transfer(&mut self, transfer: &Transfer) -> Result<(), StoreError> {
        let Transfer { preamble, expires_at, recipients, parts, stored, claim, end } = transfer;
        let (ending, receipt) = match end.as_ref().map(|end| &end.how) {
            None => (None, None),
            Some(How::Expired) => (Some(0), None),
            Some(How::Cancelled) => (Some(1), None),
            Some(How::Answered(receipt)) => (Some(2), Some(receipt)),
        };
        let change = self.0.transaction_with_behavior(TransactionBehavior::Immediate).map_err(failed)?;
        let sql = "INSERT INTO transfer
            (id, preamble, their_expiry, expires_at, recipients, stored, claimed_by, claimed_until, ended_at, ending, receipt)
            VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)
            ON CONFLICT (id) DO UPDATE SET recipients = excluded.recipients, stored = excluded.stored, claimed_by = excluded.claimed_by,
            claimed_until = excluded.claimed_until, ended_at = excluded.ended_at, ending = excluded.ending, receipt = excluded.receipt";
        let recipients: Vec<u8> = recipients.iter().flat_map(|device| device.0).collect();
        let values = params![
            preamble.transfer.0,
            encode_preamble(preamble),
            signed(preamble.expires_at),
            signed(*expires_at),
            recipients,
            stored.map(signed),
            claim.map(|claim| claim.device.0),
            claim.map(|claim| signed(claim.until)),
            end.as_ref().map(|end| signed(end.at)),
            ending,
            receipt,
        ];
        change.execute(sql, values).map_err(failed)?;
        for part in parts {
            let sql = "INSERT INTO part (transfer, number, bytes, hash) VALUES (?1, ?2, ?3, ?4) ON CONFLICT DO NOTHING";
            change.execute(sql, params![preamble.transfer.0, signed(part.number), signed(part.bytes), part.hash]).map_err(failed)?;
        }
        change.commit().map_err(failed)
    }

    fn next_number(&mut self) -> Result<u64, StoreError> {
        self.0.query_row("UPDATE counter SET last = last + 1 RETURNING last", [], |row| unsigned(row, 0)).map_err(failed)
    }

    fn forget(&mut self, ended: u64, now: u64) -> Result<(), StoreError> {
        let change = self.0.transaction_with_behavior(TransactionBehavior::Immediate).map_err(failed)?;
        let now = signed(now);
        change.execute("DELETE FROM transfer WHERE ended_at < ?1 AND their_expiry < ?2", [signed(ended), now]).map_err(failed)?;
        change.execute("DELETE FROM invite WHERE expires_at <= ?1", [now]).map_err(failed)?;
        change.commit().map_err(failed)
    }

    fn save_prekeys(&mut self, from: DeviceId, sender: DeviceId, kind: PrekeyKind, prekeys: &Prekeys) -> Result<(), StoreError> {
        let sql = "INSERT OR REPLACE INTO prekeys (device, sender, is_fallback, signed, time, keys, fetched) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)";
        let Prekeys { signed: batch, time, keys, fetched } = prekeys;
        let values = params![from.0, sender.0, kind == PrekeyKind::Fallback, batch, signed(*time), signed(*keys), fetched];
        self.0.execute(sql, values).map_err(failed)?;
        Ok(())
    }

    fn prekeys(&self, from: DeviceId, sender: DeviceId, kind: PrekeyKind) -> Result<Option<Prekeys>, StoreError> {
        let sql = "SELECT signed, time, keys, fetched FROM prekeys WHERE device = ?1 AND sender = ?2 AND is_fallback = ?3";
        let read = |row: &Row| Ok(Prekeys { signed: row.get(0)?, time: unsigned(row, 1)?, keys: unsigned(row, 2)?, fetched: row.get(3)? });
        self.0.query_row(sql, params![from.0, sender.0, kind == PrekeyKind::Fallback], read).optional().map_err(failed)
    }

    fn remove_prekeys(&mut self, device: DeviceId) -> Result<(), StoreError> {
        self.0.execute("DELETE FROM prekeys WHERE device = ?1 OR sender = ?1", [device.0]).map_err(failed)?;
        Ok(())
    }
}

fn read_log(bytes: &[u8]) -> Result<IdentityLog, StoreError> {
    let log = decode_log(bytes).ok().and_then(|entries| IdentityLog::from_entries(entries).ok());
    log.ok_or_else(|| damaged("an identity log"))
}

fn read_transfer(row: &Row) -> Result<Transfer, StoreError> {
    let preamble: Vec<u8> = row.get(1).map_err(failed)?;
    let preamble = decode_preamble(&preamble).map_err(|_| damaged("a transfer"))?;
    read_rest(row, preamble).map_err(failed)
}

fn read_rest(row: &Row, preamble: bound_domain::Preamble) -> rusqlite::Result<Transfer> {
    let recipients: Vec<u8> = row.get(3)?;
    let claim = match (row.get(5)?, row.get::<_, Option<i64>>(6)?) {
        (Some(device), Some(until)) => Some(Claim { device: DeviceId(device), until: until.unsigned_abs() }),
        _ => None,
    };
    let end = match row.get::<_, Option<i64>>(7)? {
        None => None,
        Some(at) => {
            let how = match row.get::<_, i64>(8)? {
                0 => How::Expired,
                1 => How::Cancelled,
                2 => How::Answered(row.get(9)?),
                other => return Err(rusqlite::Error::IntegralValueOutOfRange(8, other)),
            };
            Some(End { at: at.unsigned_abs(), how })
        }
    };
    Ok(Transfer {
        preamble,
        expires_at: unsigned(row, 2)?,
        recipients: recipients.as_chunks().0.iter().map(|device| DeviceId(*device)).collect(),
        parts: Vec::new(),
        stored: row.get::<_, Option<i64>>(4)?.map(i64::unsigned_abs),
        claim,
        end,
    })
}

/// SQLite's numbers are signed. Nothing real comes near the limit.
fn signed(number: u64) -> i64 {
    i64::try_from(number).unwrap_or(i64::MAX)
}

fn unsigned(row: &Row, column: usize) -> rusqlite::Result<u64> {
    row.get::<_, i64>(column).map(i64::unsigned_abs)
}

fn reason(error: rusqlite::Error) -> String {
    match error {
        // The message can contain the statement, but never its values.
        rusqlite::Error::SqliteFailure(code, _) => format!("the database can't be used: {code}"),
        _ => "the database can't be used".into(),
    }
}

fn failed(error: rusqlite::Error) -> StoreError {
    log::error("storage_error", serde_json::json!({ "reason": reason(error) }));
    StoreError
}

fn damaged(what: &str) -> StoreError {
    log::error("storage_error", serde_json::json!({ "reason": format!("{what} is damaged") }));
    StoreError
}

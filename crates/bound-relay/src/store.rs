//! The relay's records in one SQLite file. Nothing outside this file knows it's SQLite.
use std::{
    cell::{Cell, RefCell},
    collections::BTreeMap,
    fs,
    path::Path,
    sync::Arc,
    time::Duration,
};

use bound_domain::{DeviceId, DropId, Entry, EntryHash, IdentityLog, Sender, TransferId, VerifyingKey};
use bound_relay_core::{
    Claim, DropBox, End, How, Note, Part, PrekeyKind, Prekeys, PrekeysOf, Push, PushToken, RelayStore, Service, StoreError, Transfer,
};
use bound_wire::{NoteSlot, decode_log, decode_person_preamble, decode_preamble, decode_preamble_for_any, encode_log, encode_preamble};
use rusqlite::{Connection, OptionalExtension, Row, TransactionBehavior, params};

use crate::log;

/// Tells a relay's file from other SQLite files: "BndR".
const APPLICATION_ID: i32 = 0x426e_6452;

/// Each step brings the file from the version before it. Never change one that has shipped.
const UPGRADES: &[&str] = &[
    "
    CREATE TABLE identity (
        id BLOB PRIMARY KEY CHECK (length(id) = 32),
        recovery BLOB NOT NULL CHECK (length(recovery) = 32),
        log BLOB NOT NULL,
        devices INTEGER NOT NULL
    ) STRICT;
    CREATE INDEX identity_by_recovery ON identity (recovery);
    CREATE TABLE invite (
        code BLOB PRIMARY KEY CHECK (length(code) = 32),
        expires_at INTEGER NOT NULL
    ) STRICT;
    CREATE TABLE transfer (
        id BLOB PRIMARY KEY CHECK (length(id) = 16),
        sender BLOB NOT NULL CHECK (length(sender) = 32),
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
    CREATE INDEX ended_transfer ON transfer (sender) WHERE ended_at IS NOT NULL;
    CREATE TABLE part (
        transfer BLOB NOT NULL REFERENCES transfer (id) ON DELETE CASCADE,
        number INTEGER NOT NULL,
        bytes INTEGER NOT NULL,
        hash BLOB NOT NULL CHECK (length(hash) = 32),
        PRIMARY KEY (transfer, number)
    ) STRICT;
    CREATE TABLE prekeys (
        identity BLOB NOT NULL REFERENCES identity (id) ON DELETE CASCADE,
        device BLOB NOT NULL CHECK (length(device) = 32),
        sender BLOB NOT NULL CHECK (length(sender) = 32),
        is_fallback INTEGER NOT NULL,
        signed BLOB NOT NULL,
        time INTEGER NOT NULL,
        keys INTEGER NOT NULL,
        fetched INTEGER NOT NULL,
        PRIMARY KEY (identity, device, sender, is_fallback)
    ) STRICT;
    CREATE TABLE counter (
        only_row INTEGER PRIMARY KEY CHECK (only_row = 1),
        last INTEGER NOT NULL
    ) STRICT;
    INSERT INTO counter VALUES (1, 0);
",
    "
    CREATE TABLE push_token (
        identity BLOB NOT NULL REFERENCES identity (id) ON DELETE CASCADE,
        device BLOB NOT NULL CHECK (length(device) = 32),
        token BLOB NOT NULL,
        saved_at INTEGER NOT NULL,
        PRIMARY KEY (identity, device)
    ) STRICT;
    CREATE TABLE push (
        transfer BLOB NOT NULL REFERENCES transfer (id) ON DELETE CASCADE,
        identity BLOB NOT NULL CHECK (length(identity) = 32),
        device BLOB NOT NULL CHECK (length(device) = 32),
        due INTEGER NOT NULL,
        tries INTEGER NOT NULL,
        sent_at INTEGER,
        PRIMARY KEY (transfer, device)
    ) STRICT;
    CREATE INDEX waiting_push ON push (due) WHERE sent_at IS NULL;
    CREATE INDEX sent_push ON push (sent_at) WHERE sent_at IS NOT NULL;
",
    "
    CREATE TABLE drop_box (
        id BLOB PRIMARY KEY CHECK (length(id) = 32),
        identity BLOB NOT NULL REFERENCES identity (id) ON DELETE CASCADE,
        key BLOB NOT NULL CHECK (length(key) = 33),
        newest INTEGER NOT NULL,
        deleted_at INTEGER
    ) STRICT;
    CREATE INDEX drop_of_identity ON drop_box (identity);
    CREATE TABLE note (
        drop_id BLOB NOT NULL REFERENCES drop_box (id) ON DELETE CASCADE,
        is_owners INTEGER NOT NULL,
        slot BLOB NOT NULL CHECK (length(slot) = 16),
        number INTEGER NOT NULL,
        sealed BLOB NOT NULL,
        PRIMARY KEY (drop_id, is_owners, slot)
    ) STRICT;
    CREATE TABLE people (
        identity BLOB PRIMARY KEY REFERENCES identity (id) ON DELETE CASCADE,
        hash BLOB NOT NULL CHECK (length(hash) = 32),
        list BLOB NOT NULL
    ) STRICT;
    -- The identity that a file from a person is for. Files between own devices have none.
    ALTER TABLE transfer ADD COLUMN person_to BLOB;
    CREATE INDEX answered_from_person ON transfer (person_to, ended_at) WHERE person_to IS NOT NULL AND ending = 2;
",
    "
    -- Whether the app that saved the token knows files for any of its owner's devices. Those from before don't.
    ALTER TABLE push_token ADD COLUMN knows_any INTEGER NOT NULL DEFAULT 0 CHECK (knows_any IN (0, 1));
    -- The identity that a file for any of its devices is for. Other files have none.
    ALTER TABLE transfer ADD COLUMN any_to BLOB;
    CREATE INDEX answered_for_any ON transfer (any_to, ended_at) WHERE any_to IS NOT NULL AND ending = 2;
",
    "
    -- Version 2 of the protocol has keys of other kinds, and everyone starts anew. Nothing from before is of use.
    DELETE FROM transfer;
    DELETE FROM identity;
    DELETE FROM invite;
    ALTER TABLE push_token DROP COLUMN knows_any;
    DROP TABLE note;
    DROP TABLE drop_box;
    CREATE TABLE drop_box (
        id BLOB PRIMARY KEY CHECK (length(id) = 32),
        identity BLOB NOT NULL REFERENCES identity (id) ON DELETE CASCADE,
        key BLOB NOT NULL CHECK (length(key) = 1952),
        newest INTEGER NOT NULL,
        deleted_at INTEGER
    ) STRICT;
    CREATE INDEX drop_of_identity ON drop_box (identity);
    CREATE TABLE note (
        drop_id BLOB NOT NULL REFERENCES drop_box (id) ON DELETE CASCADE,
        is_owners INTEGER NOT NULL,
        slot BLOB NOT NULL CHECK (length(slot) = 16),
        number INTEGER NOT NULL,
        sealed BLOB NOT NULL,
        PRIMARY KEY (drop_id, is_owners, slot)
    ) STRICT;
",
    "
    -- 0 is Apple, 1 is Google.
    ALTER TABLE push_token ADD COLUMN service INTEGER NOT NULL DEFAULT 0 CHECK (service IN (0, 1));
    ALTER TABLE push ADD COLUMN service INTEGER NOT NULL DEFAULT 0 CHECK (service IN (0, 1));
    DROP INDEX waiting_push;
    CREATE INDEX waiting_push ON push (service, due) WHERE sent_at IS NULL;
",
];

/// How many steps lead to the first version that can read what the file has. Before that, the last step
/// deletes everybody.
const FIRST_OF_PROTOCOL_2: u32 = 5;

/// How many checked logs to keep in memory, and how many bytes of them.
const MAX_KNOWN_LOGS: usize = 100;
const MAX_KNOWN_BYTES: usize = 64 * 1024 * 1024;

/// Checked logs, with the bytes of each and when it was used last. They make room for each other.
#[derive(Default)]
struct KnownLogs {
    logs: BTreeMap<EntryHash, (Arc<IdentityLog>, usize, u64)>,
    uses: u64,
}

impl KnownLogs {
    fn get(&mut self, identity: EntryHash) -> Option<Arc<IdentityLog>> {
        self.uses += 1;
        let (log, _, used) = self.logs.get_mut(&identity)?;
        *used = self.uses;
        Some(log.clone())
    }

    /// Drops the ones that nobody used for longest until this one fits.
    fn add(&mut self, log: Arc<IdentityLog>) {
        // A log takes more room in memory than in the file, but less than twice as much.
        let bytes = 2 * log.entries().iter().map(Entry::size).sum::<usize>();
        self.logs.remove(&log.id());
        while self.logs.len() >= MAX_KNOWN_LOGS || self.logs.values().map(|(_, bytes, _)| bytes).sum::<usize>() + bytes > MAX_KNOWN_BYTES {
            let Some(oldest) = self.logs.iter().min_by_key(|(_, (.., used))| used).map(|(id, _)| *id) else { break };
            self.logs.remove(&oldest);
        }
        self.uses += 1;
        self.logs.insert(log.id(), (log, bytes, self.uses));
    }
}

/// The relay's records.
pub struct SqliteStore {
    db: Connection,
    /// Logs that were checked, as that takes long.
    known: RefCell<KnownLogs>,
    /// Changes whenever another process changed the file, such as the `remove` command.
    seen: Cell<i64>,
}

/// What the operator can know about an identity.
pub struct Resident {
    /// Its ID.
    pub id: EntryHash,
    /// How many active devices it has.
    pub devices: u64,
    /// The size of the files that wait for it.
    pub bytes: u64,
}

/// Where a copy of the records is kept before an upgrade. Each upgrade replaces the one before.
pub fn copy_before_upgrade(path: &Path) -> std::path::PathBuf {
    path.with_file_name("before-upgrade.sqlite")
}

impl SqliteStore {
    /// Opens the file, or creates it. Says why in words that the operator can use.
    pub fn open(path: &Path) -> Result<Self, String> {
        Self::open_with(path, UPGRADES)
    }

    fn open_with(path: &Path, upgrades: &[&str]) -> Result<Self, String> {
        let mut db = Connection::open(path).map_err(reason)?;
        // The `invite` command and the server take turns.
        db.busy_timeout(Duration::from_secs(5)).map_err(reason)?;
        db.pragma_update_and_check(None, "journal_mode", "wal", |_| Ok(())).map_err(reason)?;
        // Saved means saved, even if the power goes out.
        db.pragma_update(None, "synchronous", "full").map_err(reason)?;
        db.pragma_update(None, "fullfsync", true).map_err(reason)?;
        db.pragma_update(None, "foreign_keys", true).map_err(reason)?;
        copy_if_old(&db, path, upgrades)?;
        upgrade(&mut db, upgrades)?;
        Ok(Self { db, known: RefCell::default(), seen: Cell::default() })
    }

    /// Writes a copy to a new file, without anything that waits or that's of no use later: transfers,
    /// prekeys, push tokens, invites and notes. The relay can go on meanwhile.
    pub fn back_up(&self, to: &Path) -> Result<(), String> {
        self.db.execute("VACUUM INTO ?1", [to.to_string_lossy()]).map_err(reason)?;
        let copy = Connection::open(to).map_err(reason)?;
        copy.pragma_update(None, "foreign_keys", true).map_err(reason)?;
        let useless = "DELETE FROM transfer; DELETE FROM prekeys; DELETE FROM push_token; DELETE FROM invite; DELETE FROM note; VACUUM;";
        copy.execute_batch(useless).map_err(reason)?;
        copy.close().map_err(|(_, error)| reason(error))
    }

    /// Checks everything in a file from elsewhere, and returns how many identities it has.
    pub fn check(path: &Path) -> Result<usize, String> {
        let db = Connection::open(path).map_err(reason)?;
        let application: i32 = db.pragma_query_value(None, "application_id", |row| row.get(0)).map_err(|_| "that isn't a backup")?;
        if application != APPLICATION_ID {
            return Err("that isn't a backup of a relay".into());
        }
        let version: u32 = db.pragma_query_value(None, "user_version", |row| row.get(0)).map_err(reason)?;
        if version < FIRST_OF_PROTOCOL_2 {
            return Err("that's a backup of a relay before version 0.5, and nobody in it can use this one. Start with an empty relay instead".into());
        }
        let result: String = db.pragma_query_value(None, "integrity_check", |row| row.get(0)).map_err(reason)?;
        drop(db);
        let store = Self::open(path)?;
        let residents = store.residents().map_err(|_| "the backup is damaged")?;
        let is_whole = |one: &Resident| store.log(one.id).is_ok_and(|log| log.is_some_and(|log| log.id() == one.id));
        if result != "ok" || !residents.iter().all(is_whole) {
            return Err("the backup is damaged".into());
        }
        Ok(residents.len())
    }

    /// Everyone who may use the relay.
    pub fn residents(&self) -> Result<Vec<Resident>, StoreError> {
        let mut query = self.db.prepare("SELECT id, devices FROM identity ORDER BY id").map_err(failed)?;
        let read = |row: &Row| Ok(Resident { id: EntryHash(row.get(0)?), devices: unsigned(row, 1)?, bytes: 0 });
        let mut residents: Vec<_> = query.query_map([], read).map_err(failed)?.collect::<Result<_, _>>().map_err(failed)?;
        for transfer in self.open_transfers()? {
            if let Some(resident) = residents.iter_mut().find(|resident| resident.id == transfer.preamble.recipient) {
                resident.bytes += transfer.parts.iter().map(|part| part.bytes).sum::<u64>();
            }
        }
        Ok(residents)
    }

    /// How many identities there are, and how many active devices they have.
    pub fn count_identities(&self) -> Result<(u64, u64), StoreError> {
        let read = |row: &Row| Ok((unsigned(row, 0)?, unsigned(row, 1)?));
        self.db.query_row("SELECT count(*), coalesce(sum(devices), 0) FROM identity", [], read).map_err(failed)
    }

    /// How many drops there are that aren't deleted.
    pub fn count_drops(&self) -> Result<u64, StoreError> {
        self.db.query_row("SELECT count(*) FROM drop_box WHERE deleted_at IS NULL", [], |row| unsigned(row, 0)).map_err(failed)
    }

    fn know(&self, log: IdentityLog) -> Arc<IdentityLog> {
        let log = Arc::new(log);
        self.known.borrow_mut().add(log.clone());
        log
    }

    fn read_transfers(&self, condition: &str, values: impl rusqlite::Params) -> Result<Vec<Transfer>, StoreError> {
        let sql = format!(
            "SELECT id, preamble, expires_at, recipients, stored, claimed_by, claimed_until, ended_at, ending, receipt FROM transfer WHERE {condition}"
        );
        let mut query = self.db.prepare(&sql).map_err(failed)?;
        let rows = query.query_map(values, |row| Ok(read_transfer(row))).map_err(failed)?;
        let mut transfers = rows.collect::<Result<Result<Vec<_>, _>, _>>().map_err(failed)??;
        let mut query = self.db.prepare("SELECT number, bytes, hash FROM part WHERE transfer = ?1 ORDER BY number").map_err(failed)?;
        for transfer in &mut transfers {
            let read = |row: &Row| Ok(Part { number: unsigned(row, 0)?, bytes: unsigned(row, 1)?, hash: row.get(2)? });
            let parts = query.query_map([transfer.preamble.transfer.0], read).map_err(failed)?;
            transfer.parts = parts.collect::<Result<_, _>>().map_err(failed)?;
        }
        Ok(transfers)
    }

    fn read_drops(&self, condition: &str, id: [u8; 32]) -> Result<Vec<DropBox>, StoreError> {
        let sql = format!("SELECT id, identity, key, newest, deleted_at FROM drop_box WHERE {condition} ORDER BY id");
        let read = |row: &Row| {
            let (id, owner, newest) = (DropId(row.get(0)?), EntryHash(row.get(1)?), unsigned(row, 3)?);
            let deleted_at = row.get::<_, Option<i64>>(4)?.map(i64::unsigned_abs);
            Ok(VerifyingKey::new(&row.get::<_, Vec<u8>>(2)?).map(|key| DropBox { id, owner, key, newest, deleted_at }))
        };
        let mut query = self.db.prepare(&sql).map_err(failed)?;
        let found = query.query_map([id], read).map_err(failed)?.collect::<Result<Result<Vec<_>, _>, _>>().map_err(failed)?;
        found.map_err(|_| damaged("a drop"))
    }

    fn read_push(&self, condition: &str, values: impl rusqlite::Params) -> Result<Option<Push>, StoreError> {
        let sql = format!("SELECT transfer, identity, device, service, due, tries, sent_at FROM push WHERE {condition}");
        let read = |row: &Row| {
            Ok(Push {
                transfer: TransferId(row.get(0)?),
                identity: EntryHash(row.get(1)?),
                device: DeviceId(row.get(2)?),
                service: service(row, 3)?,
                due: unsigned(row, 4)?,
                tries: unsigned(row, 5)?,
                sent_at: row.get::<_, Option<i64>>(6)?.map(i64::unsigned_abs),
            })
        };
        self.db.query_row(&sql, values, read).optional().map_err(failed)
    }
}

/// How a service is written in the file.
fn number(service: Service) -> u8 {
    match service {
        Service::Apple => 0,
        Service::Google => 1,
    }
}

fn service(row: &Row, column: usize) -> rusqlite::Result<Service> {
    Ok(if row.get::<_, u8>(column)? == 0 { Service::Apple } else { Service::Google })
}

/// Keeps a copy of a file that's about to be upgraded.
fn copy_if_old(db: &Connection, path: &Path, upgrades: &[&str]) -> Result<(), String> {
    let version = |db: &Connection| db.pragma_query_value(None, "user_version", |row| row.get::<_, u32>(0)).map_err(reason);
    let old = version(db)?;
    if old == 0 || old as usize >= upgrades.len() {
        return Ok(());
    }
    let new = path.with_file_name(format!("before-upgrade.{}.new", std::process::id()));
    let broken = |error: std::io::Error| format!("no copy could be made before the upgrade: {}", error.kind());
    let _ = fs::remove_file(&new);
    db.execute("VACUUM INTO ?1", [new.to_string_lossy()]).map_err(reason)?;
    // Another process can have upgraded it just now, and then has a copy.
    if version(&Connection::open(&new).map_err(reason)?)? != old {
        return fs::remove_file(&new).map_err(broken);
    }
    fs::File::open(&new).and_then(|file| file.sync_all()).map_err(broken)?;
    fs::rename(&new, copy_before_upgrade(path)).map_err(broken)?;
    log::info("upgrading", serde_json::json!({ "from": old, "to": upgrades.len(), "copy": "before-upgrade.sqlite" }));
    Ok(())
}

fn upgrade(db: &mut Connection, upgrades: &[&str]) -> Result<(), String> {
    let change = db.transaction_with_behavior(TransactionBehavior::Immediate).map_err(reason)?;
    let version: u32 = change.pragma_query_value(None, "user_version", |row| row.get(0)).map_err(reason)?;
    let application: i32 = change.pragma_query_value(None, "application_id", |row| row.get(0)).map_err(reason)?;
    if version > 0 && application != APPLICATION_ID {
        return Err("the database belongs to another program".into());
    }
    let newer = "the database was made by a newer version of the relay";
    let steps = usize::try_from(version).ok().and_then(|version| upgrades.get(version..)).ok_or(newer)?;
    if !steps.is_empty() {
        for step in steps {
            change.execute_batch(step).map_err(reason)?;
        }
        change.pragma_update(None, "application_id", APPLICATION_ID).map_err(reason)?;
        change.pragma_update(None, "user_version", upgrades.len() as u32).map_err(reason)?;
    }
    change.commit().map_err(reason)
}

impl RelayStore for SqliteStore {
    fn log(&self, identity: EntryHash) -> Result<Option<Arc<IdentityLog>>, StoreError> {
        let version = self.db.pragma_query_value(None, "data_version", |row| row.get(0)).map_err(failed)?;
        if self.seen.replace(version) != version {
            self.known.take();
        }
        if let Some(log) = self.known.borrow_mut().get(identity) {
            return Ok(Some(log));
        }
        let mut query = self.db.prepare("SELECT log FROM identity WHERE id = ?1").map_err(failed)?;
        let log: Option<Vec<u8>> = query.query_row([identity.0], |row| row.get(0)).optional().map_err(failed)?;
        log.map(|log| Ok(self.know(read_log(&log)?))).transpose()
    }

    fn save_log(&mut self, log: &IdentityLog, recovery: [u8; 32]) -> Result<(), StoreError> {
        // If saving fails, what's on disk counts.
        self.known.borrow_mut().logs.remove(&log.id());
        let values = params![log.id().0, recovery, encode_log(log.entries()), signed(active(log))];
        let changed = self.db.execute("UPDATE identity SET recovery = ?2, log = ?3, devices = ?4 WHERE id = ?1", values).map_err(failed)?;
        if changed != 1 {
            return Err(StoreError);
        }
        self.know(log.clone());
        Ok(())
    }

    fn identity_with(&self, recovery: [u8; 32]) -> Result<Option<EntryHash>, StoreError> {
        let read = |row: &Row| row.get(0).map(EntryHash);
        self.db.query_row("SELECT id FROM identity WHERE recovery = ?1 LIMIT 1", [recovery], read).optional().map_err(failed)
    }

    fn add_invite(&mut self, code: [u8; 32], expires_at: u64) -> Result<(), StoreError> {
        self.db.execute("INSERT INTO invite (code, expires_at) VALUES (?1, ?2)", params![code, signed(expires_at)]).map_err(failed)?;
        Ok(())
    }

    fn has_invite(&self, code: [u8; 32], now: u64) -> Result<bool, StoreError> {
        let sql = "SELECT EXISTS (SELECT 1 FROM invite WHERE code = ?1 AND expires_at > ?2)";
        self.db.query_row(sql, params![code, signed(now)], |row| row.get(0)).map_err(failed)
    }

    fn register(&mut self, code: [u8; 32], now: u64, log: &IdentityLog, recovery: [u8; 32]) -> Result<bool, StoreError> {
        let change = self.db.transaction_with_behavior(TransactionBehavior::Immediate).map_err(failed)?;
        let used = change.execute("DELETE FROM invite WHERE code = ?1 AND expires_at > ?2", params![code, signed(now)]).map_err(failed)?;
        if used == 0 {
            return Ok(false);
        }
        let values = params![log.id().0, recovery, encode_log(log.entries()), signed(active(log))];
        change.execute("INSERT INTO identity (id, recovery, log, devices) VALUES (?1, ?2, ?3, ?4)", values).map_err(failed)?;
        change.commit().map_err(failed)?;
        Ok(true)
    }

    fn remove_identity(&mut self, identity: EntryHash) -> Result<Vec<TransferId>, StoreError> {
        let theirs = self.read_transfers("true", [])?.into_iter().filter(|t| t.preamble.recipient == identity);
        let theirs: Vec<_> = theirs.map(|transfer| transfer.preamble.transfer).collect();
        // It's in there too. First, as nobody would ask for it again after a crash.
        match self.db.path().map(|path| fs::remove_file(copy_before_upgrade(Path::new(path)))) {
            Some(Err(error)) if error.kind() != std::io::ErrorKind::NotFound => {
                let reason = format!("the copy from before the last upgrade can't be deleted: {}", error.kind());
                log::error("storage_error", serde_json::json!({ "reason": reason }));
                return Err(StoreError);
            }
            _ => {}
        }
        // For the same reason, what's deleted is overwritten at once.
        self.db.pragma_update_and_check(None, "secure_delete", true, |_| Ok(())).map_err(failed)?;
        let change = self.db.transaction_with_behavior(TransactionBehavior::Immediate).map_err(failed)?;
        for transfer in &theirs {
            change.execute("DELETE FROM transfer WHERE id = ?1", [transfer.0]).map_err(failed)?;
        }
        change.execute("DELETE FROM identity WHERE id = ?1", [identity.0]).map_err(failed)?;
        change.commit().map_err(failed)?;
        self.known.borrow_mut().logs.remove(&identity);
        Ok(theirs)
    }

    fn overwrite_removed(&mut self) -> Result<(), StoreError> {
        // Older versions of a log and the like could still be readable in the file.
        self.db.execute_batch("PRAGMA secure_delete = OFF; VACUUM; PRAGMA wal_checkpoint(TRUNCATE);").map_err(failed)
    }

    fn transfer(&self, id: TransferId) -> Result<Option<Transfer>, StoreError> {
        Ok(self.read_transfers("id = ?1", [id.0])?.pop())
    }

    fn open_transfers(&self) -> Result<Vec<Transfer>, StoreError> {
        self.read_transfers("ended_at IS NULL", [])
    }

    fn answered_from_people(&self, identity: EntryHash, after: u64, most: usize) -> Result<Vec<Transfer>, StoreError> {
        let condition = "person_to = ?1 AND ending = 2 AND ended_at > ?2 ORDER BY ended_at DESC, id LIMIT ?3";
        self.read_transfers(condition, params![identity.0, signed(after), signed(most as u64)])
    }

    fn answered_for_any(&self, identity: EntryHash, after: u64, most: usize) -> Result<Vec<Transfer>, StoreError> {
        let condition = "any_to = ?1 AND ending = 2 AND ended_at > ?2 ORDER BY ended_at DESC, id LIMIT ?3";
        self.read_transfers(condition, params![identity.0, signed(after), signed(most as u64)])
    }

    fn ended_of(&self, sender: Sender) -> Result<u64, StoreError> {
        let sql = "SELECT count(*) FROM transfer WHERE sender = ?1 AND ended_at IS NOT NULL";
        self.db.query_row(sql, [sender.bytes()], |row| unsigned(row, 0)).map_err(failed)
    }

    fn forget_transfer(&mut self, id: TransferId) -> Result<(), StoreError> {
        self.db.execute("DELETE FROM transfer WHERE id = ?1", [id.0]).map_err(failed)?;
        Ok(())
    }

    fn save_transfer(&mut self, transfer: &Transfer) -> Result<(), StoreError> {
        let Transfer { preamble, expires_at, recipients, parts, stored, claim, end } = transfer;
        let (ending, receipt) = match end.as_ref().map(|end| &end.how) {
            None => (None, None),
            Some(How::Expired) => (Some(0), None),
            Some(How::Cancelled) => (Some(1), None),
            Some(How::Answered(receipt)) => (Some(2), Some(receipt)),
        };
        let change = self.db.transaction_with_behavior(TransactionBehavior::Immediate).map_err(failed)?;
        let sql = "INSERT INTO transfer
            (id, preamble, their_expiry, expires_at, recipients, stored, claimed_by, claimed_until, ended_at, ending, receipt,
            sender, person_to, any_to) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)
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
            preamble.sender.bytes(),
            preamble.sender.device().is_none().then_some(preamble.recipient.0),
            preamble.sender.is_for_any().then_some(preamble.recipient.0),
        ];
        change.execute(sql, values).map_err(failed)?;
        for part in parts {
            let sql = "INSERT INTO part (transfer, number, bytes, hash) VALUES (?1, ?2, ?3, ?4) ON CONFLICT DO NOTHING";
            change.execute(sql, params![preamble.transfer.0, signed(part.number), signed(part.bytes), part.hash]).map_err(failed)?;
        }
        change.commit().map_err(failed)
    }

    fn next_number(&mut self) -> Result<u64, StoreError> {
        self.db.query_row("UPDATE counter SET last = last + 1 RETURNING last", [], |row| unsigned(row, 0)).map_err(failed)
    }

    fn forget(&mut self, ended: u64, now: u64) -> Result<(), StoreError> {
        let change = self.db.transaction_with_behavior(TransactionBehavior::Immediate).map_err(failed)?;
        let now = signed(now);
        change.execute("DELETE FROM transfer WHERE ended_at < ?1 AND their_expiry < ?2", [signed(ended), now]).map_err(failed)?;
        change.execute("DELETE FROM invite WHERE expires_at <= ?1", [now]).map_err(failed)?;
        change.execute("DELETE FROM drop_box WHERE deleted_at < ?1", [signed(ended)]).map_err(failed)?;
        change.commit().map_err(failed)
    }

    fn save_prekeys(&mut self, whose: &PrekeysOf, prekeys: &Prekeys) -> Result<(), StoreError> {
        let sql = "INSERT OR REPLACE INTO prekeys (identity, device, sender, is_fallback, signed, time, keys, fetched)
            VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)";
        let PrekeysOf { identity, from, sender, kind } = whose;
        let Prekeys { signed: batch, time, keys, fetched } = prekeys;
        let values = params![identity.0, from.0, sender.0, *kind == PrekeyKind::Fallback, batch, signed(*time), signed(*keys), fetched];
        self.db.execute(sql, values).map_err(failed)?;
        Ok(())
    }

    fn prekeys(&self, whose: &PrekeysOf) -> Result<Option<Prekeys>, StoreError> {
        let sql = "SELECT signed, time, keys, fetched FROM prekeys WHERE identity = ?1 AND device = ?2 AND sender = ?3 AND is_fallback = ?4";
        let read = |row: &Row| Ok(Prekeys { signed: row.get(0)?, time: unsigned(row, 1)?, keys: unsigned(row, 2)?, fetched: row.get(3)? });
        let PrekeysOf { identity, from, sender, kind } = whose;
        self.db.query_row(sql, params![identity.0, from.0, sender.0, *kind == PrekeyKind::Fallback], read).optional().map_err(failed)
    }

    fn remove_prekeys(&mut self, identity: EntryHash, device: DeviceId) -> Result<(), StoreError> {
        let sql = "DELETE FROM prekeys WHERE identity = ?1 AND (device = ?2 OR sender = ?2)";
        self.db.execute(sql, [identity.0, device.0]).map_err(failed)?;
        Ok(())
    }

    fn save_push_token(&mut self, identity: EntryHash, device: DeviceId, token: &PushToken) -> Result<(), StoreError> {
        let sql = "INSERT OR REPLACE INTO push_token (identity, device, service, token, saved_at) VALUES (?1, ?2, ?3, ?4, ?5)";
        let values = params![identity.0, device.0, number(token.service), token.token, signed(token.saved_at)];
        self.db.execute(sql, values).map_err(failed)?;
        Ok(())
    }

    fn push_token(&self, identity: EntryHash, device: DeviceId) -> Result<Option<PushToken>, StoreError> {
        let sql = "SELECT service, token, saved_at FROM push_token WHERE identity = ?1 AND device = ?2";
        let read = |row: &Row| Ok(PushToken { service: service(row, 0)?, token: row.get(1)?, saved_at: unsigned(row, 2)? });
        self.db.query_row(sql, [identity.0, device.0], read).optional().map_err(failed)
    }

    fn remove_push_token(&mut self, identity: EntryHash, device: DeviceId) -> Result<(), StoreError> {
        self.db.execute("DELETE FROM push_token WHERE identity = ?1 AND device = ?2", [identity.0, device.0]).map_err(failed)?;
        Ok(())
    }

    fn save_push(&mut self, push: &Push) -> Result<(), StoreError> {
        let sql = "INSERT OR REPLACE INTO push (transfer, identity, device, service, due, tries, sent_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)";
        let Push { transfer, identity, device, service, due, tries, sent_at } = push;
        let values = params![transfer.0, identity.0, device.0, number(*service), signed(*due), signed(*tries), sent_at.map(signed)];
        self.db.execute(sql, values).map_err(failed)?;
        Ok(())
    }

    fn push(&self, transfer: TransferId, device: DeviceId) -> Result<Option<Push>, StoreError> {
        self.read_push("transfer = ?1 AND device = ?2", params![transfer.0, device.0])
    }

    fn next_push(&self, service: Service) -> Result<Option<Push>, StoreError> {
        self.read_push("service = ?1 AND sent_at IS NULL ORDER BY due LIMIT 1", [number(service)])
    }

    fn pushes_sent(&self, identity: EntryHash, device: DeviceId, after: u64) -> Result<u64, StoreError> {
        let sql = "SELECT count(*) FROM push WHERE sent_at > ?1 AND identity = ?2 AND device = ?3";
        self.db.query_row(sql, params![signed(after), identity.0, device.0], |row| unsigned(row, 0)).map_err(failed)
    }

    fn transfers_pushed(&self, sender: Sender, except: TransferId, after: u64) -> Result<u64, StoreError> {
        let sql = "SELECT count(DISTINCT transfer) FROM push JOIN transfer ON id = transfer
            WHERE sent_at > ?1 AND sender = ?2 AND transfer != ?3";
        self.db.query_row(sql, params![signed(after), sender.bytes(), except.0], |row| unsigned(row, 0)).map_err(failed)
    }

    fn remove_push(&mut self, transfer: TransferId, device: DeviceId) -> Result<(), StoreError> {
        self.db.execute("DELETE FROM push WHERE transfer = ?1 AND device = ?2", params![transfer.0, device.0]).map_err(failed)?;
        Ok(())
    }

    fn forget_pushes(&mut self, saved: u64, sent: u64) -> Result<(), StoreError> {
        self.db.execute("DELETE FROM push_token WHERE saved_at < ?1", [signed(saved)]).map_err(failed)?;
        self.db.execute("DELETE FROM push WHERE sent_at < ?1", [signed(sent)]).map_err(failed)?;
        Ok(())
    }

    fn people_hash(&self, identity: EntryHash) -> Result<Option<[u8; 32]>, StoreError> {
        self.db.query_row("SELECT hash FROM people WHERE identity = ?1", [identity.0], |row| row.get(0)).optional().map_err(failed)
    }

    fn people(&self, identity: EntryHash) -> Result<Option<Vec<u8>>, StoreError> {
        self.db.query_row("SELECT list FROM people WHERE identity = ?1", [identity.0], |row| row.get(0)).optional().map_err(failed)
    }

    fn save_people(&mut self, identity: EntryHash, hash: [u8; 32], list: &[u8]) -> Result<(), StoreError> {
        let sql = "INSERT OR REPLACE INTO people (identity, hash, list) VALUES (?1, ?2, ?3)";
        self.db.execute(sql, params![identity.0, hash, list]).map_err(failed)?;
        Ok(())
    }

    fn drop_box(&self, id: DropId) -> Result<Option<DropBox>, StoreError> {
        Ok(self.read_drops("id = ?1", id.0)?.pop())
    }

    fn drops_of(&self, identity: EntryHash) -> Result<Vec<DropBox>, StoreError> {
        self.read_drops("identity = ?1 AND deleted_at IS NULL", identity.0)
    }

    fn save_drop(&mut self, drop: &DropBox) -> Result<(), StoreError> {
        let DropBox { id, owner, key, newest, deleted_at } = drop;
        let change = self.db.transaction_with_behavior(TransactionBehavior::Immediate).map_err(failed)?;
        let sql = "INSERT INTO drop_box (id, identity, key, newest, deleted_at) VALUES (?1, ?2, ?3, ?4, ?5)
            ON CONFLICT (id) DO UPDATE SET newest = excluded.newest, deleted_at = excluded.deleted_at";
        change.execute(sql, params![id.0, owner.0, key.as_bytes(), signed(*newest), deleted_at.map(signed)]).map_err(failed)?;
        if deleted_at.is_some() {
            change.execute("DELETE FROM note WHERE drop_id = ?1", [id.0]).map_err(failed)?;
        }
        change.commit().map_err(failed)
    }

    fn notes(&self, drop: DropId) -> Result<Vec<Note>, StoreError> {
        let sql = "SELECT is_owners, slot, number, length(sealed) FROM note WHERE drop_id = ?1 ORDER BY slot";
        let read = |row: &Row| Ok(Note { is_owners: row.get(0)?, slot: NoteSlot(row.get(1)?), number: unsigned(row, 2)?, bytes: unsigned(row, 3)? });
        let mut query = self.db.prepare(sql).map_err(failed)?;
        query.query_map([drop.0], read).map_err(failed)?.collect::<Result<_, _>>().map_err(failed)
    }

    fn note_bytes(&self) -> Result<Vec<(EntryHash, DropId, u64)>, StoreError> {
        let sql = "SELECT identity, id, sum(length(sealed)) FROM note JOIN drop_box ON id = drop_id GROUP BY id";
        let read = |row: &Row| Ok((EntryHash(row.get(0)?), DropId(row.get(1)?), unsigned(row, 2)?));
        let mut query = self.db.prepare(sql).map_err(failed)?;
        query.query_map([], read).map_err(failed)?.collect::<Result<_, _>>().map_err(failed)
    }

    fn note(&self, drop: DropId, is_owners: bool, slot: NoteSlot) -> Result<Option<Vec<u8>>, StoreError> {
        let sql = "SELECT sealed FROM note WHERE drop_id = ?1 AND is_owners = ?2 AND slot = ?3";
        self.db.query_row(sql, params![drop.0, is_owners, slot.0], |row| row.get(0)).optional().map_err(failed)
    }

    fn save_note(&mut self, drop: DropId, note: &Note, sealed: &[u8]) -> Result<(), StoreError> {
        let Note { is_owners, slot, number, .. } = note;
        let change = self.db.transaction_with_behavior(TransactionBehavior::Immediate).map_err(failed)?;
        let sql = "INSERT OR REPLACE INTO note (drop_id, is_owners, slot, number, sealed) VALUES (?1, ?2, ?3, ?4, ?5)";
        change.execute(sql, params![drop.0, is_owners, slot.0, signed(*number), sealed]).map_err(failed)?;
        change.execute("UPDATE drop_box SET newest = ?2 WHERE id = ?1", params![drop.0, signed(*number)]).map_err(failed)?;
        change.commit().map_err(failed)
    }
}

fn active(log: &IdentityLog) -> u64 {
    log.devices().filter(|(_, record)| record.active).count() as u64
}

fn read_log(bytes: &[u8]) -> Result<IdentityLog, StoreError> {
    let log = decode_log(bytes).ok().and_then(|entries| IdentityLog::from_entries(entries).ok());
    log.ok_or_else(|| damaged("an identity log"))
}

fn read_transfer(row: &Row) -> Result<Transfer, StoreError> {
    let preamble: Vec<u8> = row.get(1).map_err(failed)?;
    let preamble = decode_preamble(&preamble).or_else(|_| decode_person_preamble(&preamble)).or_else(|_| decode_preamble_for_any(&preamble));
    let preamble = preamble.map_err(|_| damaged("a transfer"))?;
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

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing)]
mod tests {
    use super::*;

    /// Databases out there were made with these. Add a step instead of changing one. The sixth can
    /// still change until a relay has it.
    #[test]
    fn shipped_steps_never_change() {
        use sha2::Digest as _;
        let shipped = [
            "13a8d973b9ba360891c0e75763e23f844a19d9fc8047d260657ff77500e48ea9",
            "3a1a1dabdf32afa207d8f0da86d7fb27032c70e0fa68e8ca84f904e64305cf33",
            "1026e575072821bd935ecbc32d6315ec29ea987c084709fda3eec4de5dd3a597",
            "78ac2847640f2f0e3d399cdbeeac72d588e4bf75a73476b7c24dbe0b6981d081",
            "b908740504962fd77822e2c2e436ace89f8c1772a63497c163e140b165d0ad78",
        ];
        for (step, expected) in UPGRADES.iter().zip(shipped) {
            assert_eq!(crate::hex(&<[u8; 32]>::from(sha2::Sha256::digest(step))), expected);
        }
    }

    #[test]
    fn nothing_stays_of_protocol_1_but_the_count() {
        let folder = std::env::temp_dir().join(format!("bound-relay-protocol-1-{}", std::process::id()));
        let _ = fs::remove_dir_all(&folder);
        fs::create_dir_all(&folder).unwrap();
        let path = folder.join("relay.sqlite");
        let old = SqliteStore::open_with(&path, &UPGRADES[..4]).unwrap().db;
        let one_of_each = "
            INSERT INTO identity VALUES (zeroblob(32), zeroblob(32), x'01', 1);
            INSERT INTO invite VALUES (zeroblob(32), 1);
            INSERT INTO transfer (id, sender, preamble, their_expiry, expires_at, recipients) VALUES (zeroblob(16), zeroblob(32), x'01', 1, 1, x'');
            INSERT INTO part VALUES (zeroblob(16), 0, 1, zeroblob(32));
            INSERT INTO prekeys VALUES (zeroblob(32), zeroblob(32), zeroblob(32), 0, x'01', 1, 1, 0);
            INSERT INTO push_token VALUES (zeroblob(32), zeroblob(32), x'01', 1, 1);
            INSERT INTO push VALUES (zeroblob(16), zeroblob(32), zeroblob(32), 1, 0, NULL);
            INSERT INTO drop_box VALUES (zeroblob(32), zeroblob(32), zeroblob(33), 1, NULL);
            INSERT INTO note VALUES (zeroblob(32), 0, zeroblob(16), 1, x'01');
            INSERT INTO people VALUES (zeroblob(32), zeroblob(32), x'01');
            UPDATE counter SET last = 7;";
        old.execute_batch(one_of_each).unwrap();
        let count = |db: &Connection| {
            let mut tables = db.prepare("SELECT name FROM sqlite_schema WHERE type = 'table' ORDER BY name").unwrap();
            let tables: Vec<String> = tables.query_map([], |row| row.get(0)).unwrap().collect::<Result<_, _>>().unwrap();
            let rows = tables.iter().map(|table| db.query_row(&format!("SELECT count(*) FROM {table}"), [], |row| row.get::<_, u32>(0)).unwrap());
            (rows.collect::<Vec<_>>(), tables)
        };
        assert_eq!(count(&old).0, [1; 11]);
        drop(old);

        let mut store = SqliteStore::open(&path).unwrap();
        let (rows, tables) = count(&store.db);
        assert!(rows.iter().zip(&tables).all(|(rows, table)| (*rows == 1) == (table == "counter")), "{rows:?} in {tables:?}");
        assert_eq!(store.next_number(), Ok(8), "numbers still only go up");
        assert_eq!(
            SqliteStore::check(&copy_before_upgrade(&path)).unwrap_err().split(',').next(),
            Some("that's a backup of a relay before version 0.5")
        );
        fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn tokens_from_before_are_apples() {
        let folder = std::env::temp_dir().join(format!("bound-relay-apples-{}", std::process::id()));
        let _ = fs::remove_dir_all(&folder);
        fs::create_dir_all(&folder).unwrap();
        let path = folder.join("relay.sqlite");
        let old = SqliteStore::open_with(&path, &UPGRADES[..5]).unwrap().db;
        let of_each = "
            INSERT INTO identity VALUES (zeroblob(32), zeroblob(32), x'01', 1);
            INSERT INTO transfer (id, sender, preamble, their_expiry, expires_at, recipients) VALUES (zeroblob(16), zeroblob(32), x'01', 1, 1, x'');
            INSERT INTO push_token VALUES (zeroblob(32), zeroblob(32), x'0102', 5);
            INSERT INTO push VALUES (zeroblob(16), zeroblob(32), zeroblob(32), 6, 7, NULL);";
        old.execute_batch(of_each).unwrap();
        drop(old);
        let mut store = SqliteStore::open(&path).unwrap();
        let (identity, device) = (EntryHash([0; 32]), DeviceId([0; 32]));
        let token = store.push_token(identity, device).unwrap().unwrap();
        assert!((token.service, token.token.as_slice(), token.saved_at) == (Service::Apple, &[1, 2], 5));
        let push = Push { transfer: TransferId([0; 16]), identity, device, service: Service::Apple, due: 6, tries: 7, sent_at: None };
        assert_eq!((store.next_push(Service::Apple), store.next_push(Service::Google)), (Ok(Some(push)), Ok(None)));
        let other = Push { service: Service::Google, ..push };
        store.save_push(&other).unwrap();
        assert_eq!((store.next_push(Service::Apple), store.next_push(Service::Google)), (Ok(None), Ok(Some(other))));
        fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn an_upgrade_keeps_a_copy_and_can_fail() {
        let folder = std::env::temp_dir().join(format!("bound-relay-upgrade-{}", std::process::id()));
        let _ = fs::remove_dir_all(&folder);
        fs::create_dir_all(&folder).unwrap();
        let path = folder.join("relay.sqlite");
        let mut store = SqliteStore::open(&path).unwrap();
        store.add_invite([1; 32], 100).unwrap();
        drop(store);
        assert!(!copy_before_upgrade(&path).exists(), "nothing to upgrade");
        let has_invite = |path: &Path| SqliteStore::open(path).unwrap().has_invite([1; 32], 50).unwrap();

        let bad = [UPGRADES, &["DELETE FROM invite; CREATE TABLE invite (x);"]].concat();
        assert!(SqliteStore::open_with(&path, &bad).is_err());
        assert!(has_invite(&path) && has_invite(&copy_before_upgrade(&path)), "both are as before");

        let good = [UPGRADES, &["DELETE FROM invite;"]].concat();
        drop(SqliteStore::open_with(&path, &good).unwrap());
        assert!(has_invite(&copy_before_upgrade(&path)));
        assert_eq!(SqliteStore::open(&path).err().unwrap(), "the database was made by a newer version of the relay");
        assert_eq!(fs::read_dir(&folder).unwrap().filter(|file| file.as_ref().unwrap().path().extension().unwrap() == "new").count(), 0);
        fs::remove_dir_all(&folder).unwrap();
    }
}

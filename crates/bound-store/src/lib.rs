//! Keeps a client's data in one SQLite file, and the files it sends and receives next to it.
//! Nothing outside this crate knows it's SQLite.

mod files;
mod folders;

use std::{path::Path, time::Duration};

use bound_client::{
    AtRelay, ConflictStore, Contact, ContactStore, Direction, DropAtRelay, Fate, IdentityStore, LastNote, ListAtRelay, LogHead, NoteSlot, Other,
    PeopleCheck, PeopleStore, PersonChange, Prekey, PrekeyBatch, PrekeyStore, PrekeysLeft, RemovalStore, Removals, SavedLog, SavedPeople,
    SealedPrekey, SentTo, Settled, StoreError, Transfer, TransferStore,
};
use bound_domain::{DeviceId, DeviceName, DropId, EntryHash, Number, PrekeyId, Problem, PublicKey, TransferId, TransferState};
use rusqlite::{Connection, ErrorCode, OptionalExtension, Transaction, TransactionBehavior, params};

pub use files::{FileError, PartialFile, has_part, is_here, measure_part, part_of, parts_folder, parts_in, place_file, read_sealed_chunk, seal_file};
pub use folders::{CannotPack, FoundFolder, SavedAs, leave_private, seal_folder, settle_private, unpack_folder};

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
    "CREATE TABLE transfer (
        id BLOB NOT NULL CHECK (length(id) = 16),
        is_sending INTEGER NOT NULL,
        other BLOB NOT NULL CHECK (length(other) = 32),
        name TEXT NOT NULL,
        media_type TEXT NOT NULL,
        size INTEGER NOT NULL,
        created_at INTEGER NOT NULL,
        expires_at INTEGER NOT NULL,
        state INTEGER NOT NULL,
        offer BLOB,
        receipt BLOB,
        PRIMARY KEY (id, is_sending)
    ) STRICT;",
    "ALTER TABLE transfer ADD COLUMN at_relay INTEGER NOT NULL DEFAULT 0;
    CREATE TABLE prekey_batch (
        device BLOB NOT NULL CHECK (length(device) = 32),
        first_key BLOB NOT NULL CHECK (length(first_key) = 33),
        PRIMARY KEY (device, first_key)
    ) STRICT;",
    "ALTER TABLE transfer ADD COLUMN with_person INTEGER NOT NULL DEFAULT 0 CHECK (with_person IN (0, 1));
    CREATE TABLE people_list (
        only_row INTEGER PRIMARY KEY CHECK (only_row = 1),
        version INTEGER NOT NULL,
        secret INTEGER NOT NULL,
        sealed BLOB NOT NULL
    ) STRICT;
    CREATE TABLE person (
        id BLOB PRIMARY KEY CHECK (length(id) = 32),
        notes_sent INTEGER NOT NULL
    ) STRICT;
    CREATE TABLE person_note (
        person BLOB NOT NULL CHECK (length(person) = 32),
        device BLOB NOT NULL CHECK (length(device) = 32),
        number INTEGER NOT NULL,
        time INTEGER NOT NULL,
        read_at INTEGER NOT NULL,
        name TEXT NOT NULL,
        seen_sequence INTEGER NOT NULL,
        seen_head BLOB NOT NULL CHECK (length(seen_head) = 32),
        seen_nearby INTEGER,
        PRIMARY KEY (person, device)
    ) STRICT;
    CREATE TABLE person_prekey (
        person BLOB NOT NULL CHECK (length(person) = 32),
        id BLOB NOT NULL CHECK (length(id) = 16),
        sender BLOB CHECK (length(sender) = 32),
        time INTEGER NOT NULL,
        secret INTEGER NOT NULL,
        sealed BLOB NOT NULL,
        PRIMARY KEY (person, id)
    ) STRICT;
    CREATE TABLE known_removal (
        device BLOB NOT NULL CHECK (length(device) = 32),
        person BLOB NOT NULL CHECK (length(person) = 32),
        number INTEGER NOT NULL,
        PRIMARY KEY (device, person)
    ) STRICT;
    CREATE TABLE knows_people (device BLOB PRIMARY KEY CHECK (length(device) = 32)) STRICT;",
    // `other` is a person's identity if `with_person` is set.
    "ALTER TABLE transfer ADD COLUMN person_device BLOB CHECK (length(person_device) = 32);
    ALTER TABLE transfer ADD COLUMN is_taken INTEGER NOT NULL DEFAULT 0 CHECK (is_taken IN (0, 1));",
    "CREATE TABLE drop_at_relay (
        id BLOB PRIMARY KEY CHECK (length(id) = 32),
        person BLOB NOT NULL CHECK (length(person) = 32),
        is_own INTEGER NOT NULL CHECK (is_own IN (0, 1)),
        relay BLOB NOT NULL CHECK (length(relay) = 32),
        slot BLOB NOT NULL CHECK (length(slot) = 16),
        said BLOB CHECK (length(said) = 32),
        read INTEGER NOT NULL,
        time INTEGER NOT NULL,
        is_gone INTEGER NOT NULL CHECK (is_gone IN (0, 1))
    ) STRICT;
    CREATE TABLE list_at_relay (
        only_row INTEGER PRIMARY KEY CHECK (only_row = 1),
        hash BLOB NOT NULL CHECK (length(hash) = 32),
        digest BLOB NOT NULL CHECK (length(digest) = 32)
    ) STRICT;
    CREATE TABLE people_read (
        only_row INTEGER PRIMARY KEY CHECK (only_row = 1),
        time INTEGER NOT NULL
    ) STRICT;
    CREATE TABLE sent_to (
        transfer BLOB PRIMARY KEY CHECK (length(transfer) = 16),
        secret INTEGER NOT NULL,
        sealed BLOB NOT NULL
    ) STRICT;
    CREATE TABLE settled (
        transfer BLOB PRIMARY KEY CHECK (length(transfer) = 16),
        device BLOB NOT NULL CHECK (length(device) = 32),
        fate INTEGER NOT NULL
    ) STRICT;",
    "CREATE TABLE removal_learned (
        entry BLOB PRIMARY KEY CHECK (length(entry) = 32),
        time INTEGER NOT NULL
    ) STRICT;",
    // Whether the owner has to look through the list after a recovery. Those from before were never asked.
    "ALTER TABLE people_list ADD COLUMN to_check INTEGER NOT NULL DEFAULT 0 CHECK (to_check IN (0, 1, 2));",
    // Whether the file is for any of the owner's devices. `other` is all zeros if this device sends it.
    "ALTER TABLE transfer ADD COLUMN for_any INTEGER NOT NULL DEFAULT 0 CHECK (for_any IN (0, 1));",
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
        // A destroyed key must be gone from the file too.
        db.pragma_update_and_check(None, "secure_delete", true, |_| Ok(())).map_err(failed)?;
        upgrade(&mut db, UPGRADES)?;
        Ok(Self(db))
    }
}

fn upgrade(db: &mut Connection, upgrades: &[&str]) -> Result<(), StoreError> {
    let change = db.transaction_with_behavior(TransactionBehavior::Immediate).map_err(failed)?;
    let version: u32 = change.pragma_query_value(None, "user_version", |row| row.get(0)).map_err(failed)?;
    let application: i32 = change.pragma_query_value(None, "application_id", |row| row.get(0)).map_err(failed)?;
    // A version above ours was made by a newer Bound, and must not be touched.
    let steps = usize::try_from(version).ok().and_then(|v| upgrades.get(v..)).ok_or(StoreError::Damaged)?;
    if version > 0 && application != APPLICATION_ID {
        return Err(StoreError::Damaged);
    }
    if !steps.is_empty() {
        for step in steps {
            change.execute_batch(step).map_err(failed)?;
        }
        change.pragma_update(None, "application_id", APPLICATION_ID).map_err(failed)?;
        change.pragma_update(None, "user_version", upgrades.len() as u32).map_err(failed)?;
    }
    change.commit().map_err(failed)
}

impl IdentityStore for SqliteStore {
    fn load(&self) -> Result<Option<SavedLog>, StoreError> {
        let read = |row: &rusqlite::Row| Ok(SavedLog { head: EntryHash(row.get(0)?), bytes: row.get(1)? });
        self.0.query_row("SELECT head, log FROM identity", [], read).optional().map_err(failed)
    }

    fn head(&self) -> Result<Option<EntryHash>, StoreError> {
        self.0.query_row("SELECT head FROM identity", [], |row| Ok(EntryHash(row.get(0)?))).optional().map_err(failed)
    }

    fn save(&mut self, expected: Option<EntryHash>, log: SavedLog) -> Result<(), StoreError> {
        // One statement each, so checking and saving can't be separated.
        let saved = match expected {
            None => {
                self.0.execute("INSERT INTO identity (only_row, head, log) VALUES (1, ?1, ?2) ON CONFLICT DO NOTHING", params![log.head.0, log.bytes])
            }
            Some(before) => self.0.execute("UPDATE identity SET head = ?1, log = ?2 WHERE head = ?3", params![log.head.0, log.bytes, before.0]),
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

impl RemovalStore for SqliteStore {
    fn removals_learned(&self) -> Result<Vec<(EntryHash, u64)>, StoreError> {
        let mut query = self.0.prepare("SELECT entry, time FROM removal_learned").map_err(failed)?;
        let read = |row: &rusqlite::Row| Ok((EntryHash(row.get(0)?), unsigned(row, 1)?));
        query.query_map([], read).map_err(failed)?.collect::<Result<_, _>>().map_err(failed)
    }

    fn note_removals_learned(&mut self, removals: &[(EntryHash, u64)]) -> Result<(), StoreError> {
        let change = self.0.transaction_with_behavior(TransactionBehavior::Immediate).map_err(failed)?;
        let sql = "INSERT INTO removal_learned (entry, time) VALUES (?1, ?2) ON CONFLICT DO UPDATE SET time = min(time, excluded.time)";
        for (removal, time) in removals {
            change.execute(sql, params![removal.0, i64::try_from(*time).unwrap_or(i64::MAX)]).map_err(failed)?;
        }
        change.commit().map_err(failed)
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
        keep_batch(&change, device, batch).map_err(failed)?;
        change.commit().map_err(failed)
    }

    fn take_prekey(&mut self, device: DeviceId, oldest: u64) -> Result<Option<Prekey>, StoreError> {
        let oldest = i64::try_from(oldest).unwrap_or(i64::MAX);
        self.0.execute("DELETE FROM prekey WHERE device = ?1 AND NOT is_fallback AND time < ?2", params![device.0, oldest]).map_err(failed)?;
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

fn keep_batch(change: &Transaction, device: DeviceId, batch: &PrekeyBatch) -> rusqlite::Result<()> {
    let time = i64::try_from(batch.time).unwrap_or(i64::MAX);
    // Not by its time, since the other device's clock can be set back.
    let Some(first) = batch.prekeys.first() else { return Ok(()) };
    let note = "INSERT INTO prekey_batch (device, first_key) VALUES (?1, ?2) ON CONFLICT DO NOTHING";
    if change.execute(note, params![device.0, first.0.as_bytes()])? == 0 {
        return Ok(());
    }
    if batch.is_fallback {
        change.execute("DELETE FROM prekey WHERE device = ?1 AND is_fallback", params![device.0])?;
    }
    for prekey in &batch.prekeys {
        let sql = "INSERT INTO prekey (device, key, time, is_fallback) VALUES (?1, ?2, ?3, ?4) ON CONFLICT DO NOTHING";
        change.execute(sql, params![device.0, prekey.0.as_bytes(), time, batch.is_fallback])?;
    }
    Ok(())
}

impl PeopleStore for SqliteStore {
    fn people(&self) -> Result<Option<(u64, SavedPeople)>, StoreError> {
        let read = |row: &rusqlite::Row| {
            let check = match row.get(3)? {
                0 => PeopleCheck::Done,
                1 => PeopleCheck::Due,
                2 => PeopleCheck::Open,
                other => return Err(rusqlite::Error::IntegralValueOutOfRange(3, other)),
            };
            Ok((unsigned(row, 0)?, SavedPeople { secret: position(row, 1)?, sealed: row.get(2)?, check }))
        };
        self.0.query_row("SELECT version, secret, sealed, to_check FROM people_list", [], read).optional().map_err(failed)
    }

    fn people_version(&self) -> Result<Option<u64>, StoreError> {
        self.0.query_row("SELECT version FROM people_list", [], |row| unsigned(row, 0)).optional().map_err(failed)
    }

    fn save_people(
        &mut self,
        expected: Option<u64>,
        people: &SavedPeople,
        removed: &[EntryHash],
        changes: Option<&PersonChange>,
    ) -> Result<u64, StoreError> {
        let change = self.0.transaction_with_behavior(TransactionBehavior::Immediate).map_err(failed)?;
        let version = expected.unwrap_or_default() + 1;
        let check = match people.check {
            PeopleCheck::Done => 0,
            PeopleCheck::Due => 1,
            PeopleCheck::Open => 2,
        };
        let values = params![version as i64, people.secret as i64, people.sealed, version as i64 - 1, check];
        let sql = if expected.is_some() {
            "UPDATE people_list SET version = ?1, secret = ?2, sealed = ?3, to_check = ?5 WHERE version = ?4"
        } else {
            "INSERT INTO people_list (only_row, version, secret, sealed, to_check) VALUES (?4 + 1, ?1, ?2, ?3, ?5) ON CONFLICT DO NOTHING"
        };
        if change.execute(sql, values).map_err(failed)? == 0 {
            return Err(StoreError::Changed);
        }
        if let Some(new) = changes {
            keep_person(&change, new).map_err(failed)?;
        }
        for person in removed {
            forget_person(&change, person).map_err(failed)?;
        }
        change.commit().map_err(failed)?;
        Ok(version)
    }

    fn last_notes(&self, person: EntryHash) -> Result<Vec<LastNote>, StoreError> {
        let sql = "SELECT device, number, time, read_at, name, seen_sequence, seen_head, seen_nearby FROM person_note
            WHERE person = ?1 ORDER BY device";
        let mut query = self.0.prepare(sql).map_err(failed)?;
        let read = |row: &rusqlite::Row| {
            let name: String = row.get(4)?;
            Ok(LastNote {
                device: DeviceId(row.get(0)?),
                number: unsigned(row, 1)?,
                time: unsigned(row, 2)?,
                read_at: unsigned(row, 3)?,
                name: DeviceName::new(&name).ok_or(rusqlite::Error::InvalidQuery)?,
                seen_log: LogHead { sequence: unsigned(row, 5)?, hash: EntryHash(row.get(6)?) },
                seen_nearby: row.get::<_, Option<i64>>(7)?.and_then(|number| Number::new(number as u64)),
            })
        };
        query.query_map(params![person.0], read).map_err(failed)?.collect::<Result<_, _>>().map_err(failed)
    }

    fn notes_sent(&self) -> Result<Vec<(EntryHash, u64)>, StoreError> {
        let mut query = self.0.prepare("SELECT id, notes_sent FROM person ORDER BY id").map_err(failed)?;
        let read = |row: &rusqlite::Row| Ok((EntryHash(row.get(0)?), unsigned(row, 1)?));
        query.query_map([], read).map_err(failed)?.collect::<Result<_, _>>().map_err(failed)
    }

    fn person_prekey(&self, person: EntryHash, id: PrekeyId) -> Result<Option<SealedPrekey>, StoreError> {
        let sql = "SELECT sender, time, secret, sealed FROM person_prekey WHERE person = ?1 AND id = ?2";
        let read = |row: &rusqlite::Row| {
            let sender: Option<[u8; 32]> = row.get(0)?;
            Ok(SealedPrekey { id, sender: sender.map(DeviceId), time: unsigned(row, 1)?, secret: position(row, 2)?, sealed: row.get(3)? })
        };
        self.0.query_row(sql, params![person.0, id.0], read).optional().map_err(failed)
    }

    fn person_prekeys(&self, person: EntryHash) -> Result<Vec<SealedPrekey>, StoreError> {
        let mut query = self.0.prepare("SELECT id, sender, time, secret, sealed FROM person_prekey WHERE person = ?1").map_err(failed)?;
        let read = |row: &rusqlite::Row| {
            let sender: Option<[u8; 32]> = row.get(1)?;
            let (time, secret) = (unsigned(row, 2)?, position(row, 3)?);
            Ok(SealedPrekey { id: PrekeyId(row.get(0)?), sender: sender.map(DeviceId), time, secret, sealed: row.get(4)? })
        };
        query.query_map(params![person.0], read).map_err(failed)?.collect::<Result<_, _>>().map_err(failed)
    }

    fn destroy_person_prekey(&mut self, person: EntryHash, id: PrekeyId) -> Result<(), StoreError> {
        let sql = "DELETE FROM person_prekey WHERE person = ?1 AND id = ?2 AND sender IS NOT NULL";
        self.0.execute(sql, params![person.0, id.0]).map(drop).map_err(failed)
    }

    fn destroy_old_person_prekeys(&mut self, one_time: u64, replaced: u64) -> Result<(), StoreError> {
        let [one_time, replaced] = [one_time, replaced].map(|time| i64::try_from(time).unwrap_or(i64::MAX));
        let sql = "DELETE FROM person_prekey AS old WHERE CASE WHEN sender IS NOT NULL THEN time < ?1 ELSE EXISTS (
            SELECT 1 FROM person_prekey AS new WHERE new.person = old.person AND new.sender IS NULL AND new.time > old.time AND new.time < ?2) END";
        self.0.execute(sql, params![one_time, replaced]).map(drop).map_err(failed)
    }

    fn drops_at_relays(&self) -> Result<Vec<DropAtRelay>, StoreError> {
        let sql = "SELECT id, person, is_own, relay, slot, said, read, time, is_gone FROM drop_at_relay ORDER BY id";
        let mut query = self.0.prepare(sql).map_err(failed)?;
        let read = |row: &rusqlite::Row| {
            Ok(DropAtRelay {
                drop: DropId(row.get(0)?),
                person: EntryHash(row.get(1)?),
                is_own: row.get(2)?,
                relay: row.get(3)?,
                slot: NoteSlot(row.get(4)?),
                said: row.get(5)?,
                read: unsigned(row, 6)?,
                time: unsigned(row, 7)?,
                is_gone: row.get(8)?,
            })
        };
        query.query_map([], read).map_err(failed)?.collect::<Result<_, _>>().map_err(failed)
    }

    fn note_drop(&mut self, known: &DropAtRelay) -> Result<(), StoreError> {
        let DropAtRelay { drop: id, person, is_own, relay, slot, said, read, time, is_gone } = known;
        let sql = "INSERT OR REPLACE INTO drop_at_relay (id, person, is_own, relay, slot, said, read, time, is_gone)
            VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)";
        let values = params![id.0, person.0, is_own, relay, slot.0, said, *read as i64, *time as i64, is_gone];
        self.0.execute(sql, values).map(drop).map_err(failed)
    }

    fn forget_drop(&mut self, id: DropId) -> Result<(), StoreError> {
        self.0.execute("DELETE FROM drop_at_relay WHERE id = ?1", params![id.0]).map(drop).map_err(failed)
    }

    fn list_at_relay(&self) -> Result<Option<ListAtRelay>, StoreError> {
        let read = |row: &rusqlite::Row| Ok(ListAtRelay { hash: row.get(0)?, digest: row.get(1)? });
        self.0.query_row("SELECT hash, digest FROM list_at_relay", [], read).optional().map_err(failed)
    }

    fn note_list_at_relay(&mut self, list: &ListAtRelay) -> Result<(), StoreError> {
        let sql = "INSERT OR REPLACE INTO list_at_relay (only_row, hash, digest) VALUES (1, ?1, ?2)";
        self.0.execute(sql, params![list.hash, list.digest]).map(drop).map_err(failed)
    }

    fn people_read_at(&self) -> Result<Option<u64>, StoreError> {
        self.0.query_row("SELECT time FROM people_read", [], |row| unsigned(row, 0)).optional().map_err(failed)
    }

    fn note_people_read(&mut self, time: u64) -> Result<(), StoreError> {
        self.0.execute("INSERT OR REPLACE INTO people_read (only_row, time) VALUES (1, ?1)", params![time as i64]).map(drop).map_err(failed)
    }

    fn known_removals(&self) -> Result<Vec<(DeviceId, Removals)>, StoreError> {
        let mut query = self.0.prepare("SELECT device FROM knows_people ORDER BY device").map_err(failed)?;
        let devices: Vec<_> = query.query_map([], |row| row.get(0).map(DeviceId)).map_err(failed)?.collect::<Result<_, _>>().map_err(failed)?;
        let mut query = self.0.prepare("SELECT person, number FROM known_removal WHERE device = ?1 ORDER BY person").map_err(failed)?;
        let read = |row: &rusqlite::Row| Ok((EntryHash(row.get(0)?), Number::new(unsigned(row, 1)?).ok_or(rusqlite::Error::InvalidQuery)?));
        let mut removals = |device: DeviceId| Ok((device, query.query_map(params![device.0], read)?.collect::<Result<_, _>>()?));
        devices.into_iter().map(&mut removals).collect::<rusqlite::Result<_>>().map_err(failed)
    }

    fn note_known_removals(&mut self, device: DeviceId, removals: &Removals) -> Result<(), StoreError> {
        let change = self.0.transaction_with_behavior(TransactionBehavior::Immediate).map_err(failed)?;
        change.execute("INSERT INTO knows_people (device) VALUES (?1) ON CONFLICT DO NOTHING", params![device.0]).map_err(failed)?;
        change.execute("DELETE FROM known_removal WHERE device = ?1", params![device.0]).map_err(failed)?;
        for (person, number) in removals {
            let sql = "INSERT INTO known_removal (device, person, number) VALUES (?1, ?2, ?3)";
            change.execute(sql, params![device.0, person.0, number.get() as i64]).map_err(failed)?;
        }
        change.commit().map_err(failed)
    }
}

fn keep_person(change: &Transaction, new: &PersonChange) -> rusqlite::Result<()> {
    let PersonChange { person, heard, sent, own_prekeys } = new;
    let sql = "INSERT INTO person (id, notes_sent) VALUES (?1, ?2) ON CONFLICT DO UPDATE SET notes_sent = max(notes_sent, excluded.notes_sent)";
    change.execute(sql, params![person.0, *sent as i64])?;
    if let Some((note, prekeys)) = heard {
        let sql = "INSERT OR REPLACE INTO person_note (person, device, number, time, read_at, name, seen_sequence, seen_head, seen_nearby)
            VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)";
        let [number, time, read_at, sequence] = [note.number, note.time, note.read_at, note.seen_log.sequence].map(|number| number as i64);
        let seen_nearby = note.seen_nearby.map(|number| number.get() as i64);
        change
            .execute(sql, params![person.0, note.device.0, number, time, read_at, note.name.as_str(), sequence, note.seen_log.hash.0, seen_nearby])?;
        if let Some(batch) = prekeys {
            keep_batch(change, note.device, batch)?;
        }
    }
    for SealedPrekey { id, sender, time, secret, sealed } in own_prekeys {
        let sql = "INSERT INTO person_prekey (person, id, sender, time, secret, sealed) VALUES (?1, ?2, ?3, ?4, ?5, ?6)";
        change.execute(sql, params![person.0, id.0, sender.map(|sender| sender.0), *time as i64, *secret as i64, sealed])?;
    }
    Ok(())
}

fn forget_person(change: &Transaction, person: &EntryHash) -> rusqlite::Result<()> {
    for sql in [
        "DELETE FROM prekey WHERE device IN (SELECT device FROM person_note WHERE person = ?1)",
        "DELETE FROM prekey_batch WHERE device IN (SELECT device FROM person_note WHERE person = ?1)",
        "DELETE FROM person_note WHERE person = ?1",
        "DELETE FROM person_prekey WHERE person = ?1",
        // The owner's own are still to be deleted at the relay.
        "DELETE FROM drop_at_relay WHERE person = ?1 AND NOT is_own",
    ] {
        change.execute(sql, params![person.0])?;
    }
    Ok(())
}

/// SQLite's numbers have a sign. Every bit is kept, because some of these come from other people.
fn unsigned(row: &rusqlite::Row, column: usize) -> rusqlite::Result<u64> {
    row.get::<_, i64>(column).map(|number| number as u64)
}

fn position(row: &rusqlite::Row, column: usize) -> rusqlite::Result<usize> {
    let number: i64 = row.get(column)?;
    usize::try_from(number).map_err(|_| rusqlite::Error::IntegralValueOutOfRange(column, number))
}

impl TransferStore for SqliteStore {
    fn transfers(&self) -> Result<Vec<Transfer>, StoreError> {
        let sql = format!("SELECT {TRANSFER} FROM transfer ORDER BY created_at DESC, rowid DESC");
        let mut query = self.0.prepare(&sql).map_err(failed)?;
        query.query_map([], read_transfer).map_err(failed)?.collect::<Result<_, _>>().map_err(failed)
    }

    fn transfer(&self, direction: Direction, id: TransferId) -> Result<Option<Transfer>, StoreError> {
        let sql = format!("SELECT {TRANSFER} FROM transfer WHERE id = ?1 AND is_sending = ?2");
        self.0.query_row(&sql, params![id.0, is_sending(direction)], read_transfer).optional().map_err(failed)
    }

    fn add_transfer(&mut self, transfer: &Transfer, offer: &[u8]) -> Result<(), StoreError> {
        let Transfer { id, direction, other: other_side, name, media_type, size, created_at, expires_at, state, at_relay, is_taken } = transfer;
        let sql = "INSERT INTO transfer (id, is_sending, other, name, media_type, size, created_at, expires_at, state, offer, at_relay,
            with_person, person_device, is_taken, for_any) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15) ON CONFLICT DO NOTHING";
        let [size, created_at, expires_at] = [size, created_at, expires_at].map(|number| i64::try_from(*number).unwrap_or(i64::MAX));
        let state = number(*state);
        let kept = kept(*at_relay);
        let (other, with_person, device) = match other_side {
            Other::Device(device) => (device.0, false, None),
            Other::Any { device } => (device.map_or(NOBODY, |device| device.0), false, None),
            Other::Person { person, device } => (person.0, true, device.map(|device| device.0)),
        };
        let direction = is_sending(*direction);
        let values = params![
            id.0,
            direction,
            other,
            name,
            media_type,
            size,
            created_at,
            expires_at,
            state,
            offer,
            kept,
            with_person,
            device,
            is_taken,
            other_side.is_any()
        ];
        if self.0.execute(sql, values).map_err(failed)? == 1 { Ok(()) } else { Err(StoreError::Changed) }
    }

    fn offer(&self, direction: Direction, id: TransferId) -> Result<Option<Vec<u8>>, StoreError> {
        let sql = "SELECT offer FROM transfer WHERE id = ?1 AND is_sending = ?2";
        Ok(self.0.query_row(sql, params![id.0, is_sending(direction)], |row| row.get(0)).optional().map_err(failed)?.flatten())
    }

    fn receipt(&self, direction: Direction, id: TransferId) -> Result<Option<Vec<u8>>, StoreError> {
        let sql = "SELECT receipt FROM transfer WHERE id = ?1 AND is_sending = ?2";
        Ok(self.0.query_row(sql, params![id.0, is_sending(direction)], |row| row.get(0)).optional().map_err(failed)?.flatten())
    }

    fn move_transfer(
        &mut self,
        direction: Direction,
        id: TransferId,
        from: TransferState,
        to: TransferState,
        receipt: Option<&[u8]>,
    ) -> Result<(), StoreError> {
        if !from.can_become(to) {
            return Err(StoreError::Changed);
        }
        let sql = "UPDATE transfer SET state = ?1, receipt = coalesce(?2, receipt)
            WHERE id = ?3 AND is_sending = ?4 AND state = ?5";
        let values = params![number(to), receipt, id.0, is_sending(direction), number(from)];
        if self.0.execute(sql, values).map_err(failed)? == 1 { Ok(()) } else { Err(StoreError::Changed) }
    }

    fn note_at_relay(&mut self, direction: Direction, id: TransferId, at_relay: AtRelay) -> Result<(), StoreError> {
        let sql = "UPDATE transfer SET at_relay = ?1 WHERE id = ?2 AND is_sending = ?3";
        self.0.execute(sql, params![kept(at_relay), id.0, is_sending(direction)]).map_err(failed)?;
        Ok(())
    }

    fn note_taken(&mut self, id: TransferId, is_taken: bool) -> Result<(), StoreError> {
        self.0.execute("UPDATE transfer SET is_taken = ?1 WHERE id = ?2 AND NOT is_sending", params![is_taken, id.0]).map(drop).map_err(failed)
    }

    fn note_sent_to(&mut self, id: TransferId, to: &SentTo) -> Result<(), StoreError> {
        let sql = "INSERT OR REPLACE INTO sent_to (transfer, secret, sealed) VALUES (?1, ?2, ?3)";
        self.0.execute(sql, params![id.0, to.secret as i64, to.sealed]).map(drop).map_err(failed)
    }

    fn sent_to(&self, id: TransferId) -> Result<Option<SentTo>, StoreError> {
        let read = |row: &rusqlite::Row| Ok(SentTo { secret: position(row, 0)?, sealed: row.get(1)? });
        self.0.query_row("SELECT secret, sealed FROM sent_to WHERE transfer = ?1", params![id.0], read).optional().map_err(failed)
    }

    fn note_settled(&mut self, settled: &Settled) -> Result<(), StoreError> {
        let sql = "INSERT OR REPLACE INTO settled (transfer, device, fate) VALUES (?1, ?2, ?3)";
        let fate = FATES.iter().position(|fate| *fate == settled.fate).map(|fate| fate as i64);
        self.0.execute(sql, params![settled.transfer.0, settled.device.0, fate]).map(drop).map_err(failed)
    }

    fn settled(&self) -> Result<Vec<Settled>, StoreError> {
        let mut query = self.0.prepare("SELECT transfer, device, fate FROM settled ORDER BY transfer").map_err(failed)?;
        let read = |row: &rusqlite::Row| {
            let fate = position(row, 2)?;
            let fate = *FATES.get(fate).ok_or(rusqlite::Error::IntegralValueOutOfRange(2, fate as i64))?;
            Ok(Settled { transfer: TransferId(row.get(0)?), device: DeviceId(row.get(1)?), fate })
        };
        query.query_map([], read).map_err(failed)?.collect::<Result<_, _>>().map_err(failed)
    }

    fn drop_offer(&mut self, direction: Direction, id: TransferId) -> Result<(), StoreError> {
        let Some(transfer) = self.transfer(direction, id)?.filter(|transfer| transfer.state.is_over()) else { return Ok(()) };
        let sql = "UPDATE transfer SET offer = NULL WHERE id = ?1 AND is_sending = ?2 AND state = ?3";
        self.0.execute(sql, params![id.0, is_sending(direction), number(transfer.state)]).map_err(failed)?;
        Ok(())
    }

    fn forget_transfer(&mut self, direction: Direction, id: TransferId) -> Result<(), StoreError> {
        let Some(transfer) = self.transfer(direction, id)?.filter(|transfer| transfer.state.is_over()) else { return Ok(()) };
        let change = self.0.transaction_with_behavior(TransactionBehavior::Immediate).map_err(failed)?;
        let sql = "DELETE FROM transfer WHERE id = ?1 AND is_sending = ?2 AND state = ?3";
        if change.execute(sql, params![id.0, is_sending(direction), number(transfer.state)]).map_err(failed)? == 1 {
            let sql = match direction {
                Direction::Sending => "DELETE FROM sent_to WHERE transfer = ?1",
                Direction::Receiving => "DELETE FROM settled WHERE transfer = ?1",
            };
            change.execute(sql, params![id.0]).map_err(failed)?;
        }
        change.commit().map_err(failed)
    }
}

const TRANSFER: &str = "id, is_sending, other, name, media_type, size, created_at, expires_at, state, at_relay,
    with_person, person_device, is_taken, for_any";

/// Stands where a device's ID would be when a file goes to any of the owner's devices.
const NOBODY: [u8; 32] = [0; 32];

/// Every fate, in the order of its number in the file. Never change one that has shipped.
const FATES: &[Fate] = &[Fate::Claimed, Fate::Delivered, Fate::Declined];

/// Every state and its number in the file. Never change one that has shipped.
const STATES: &[(i64, TransferState)] = &[
    (0, TransferState::Waiting),
    (1, TransferState::Accepted),
    (2, TransferState::Delivered),
    (3, TransferState::Declined),
    (4, TransferState::Expired),
    (5, TransferState::Cancelled),
    (6, TransferState::Failed(Problem::CannotOpen)),
    (7, TransferState::Failed(Problem::Damaged)),
    (8, TransferState::Failed(Problem::NoSpace)),
];

fn number(state: TransferState) -> Option<i64> {
    // A state without a number is refused by the file, which allows no empty ones.
    STATES.iter().find(|(_, known)| *known == state).map(|(number, _)| *number)
}

fn kept(at_relay: AtRelay) -> i64 {
    match at_relay {
        AtRelay::Nothing => 0,
        AtRelay::Something => 1,
        AtRelay::Everything => 2,
        AtRelay::Over => 3,
    }
}

fn is_sending(direction: Direction) -> bool {
    direction == Direction::Sending
}

fn read_transfer(row: &rusqlite::Row) -> rusqlite::Result<Transfer> {
    let state: i64 = row.get(8)?;
    let state = STATES.iter().find(|(number, _)| *number == state).ok_or(rusqlite::Error::IntegralValueOutOfRange(8, state))?.1;
    let unsigned = |column| row.get::<_, i64>(column).map(i64::unsigned_abs);
    Ok(Transfer {
        id: TransferId(row.get(0)?),
        direction: if row.get(1)? { Direction::Sending } else { Direction::Receiving },
        other: if row.get(10)? {
            let device: Option<[u8; 32]> = row.get(11)?;
            Other::Person { person: EntryHash(row.get(2)?), device: device.map(DeviceId) }
        } else if row.get(13)? {
            let device: [u8; 32] = row.get(2)?;
            Other::Any { device: (device != NOBODY).then_some(DeviceId(device)) }
        } else {
            Other::Device(DeviceId(row.get(2)?))
        },
        name: row.get(3)?,
        media_type: row.get(4)?,
        size: unsigned(5)?,
        created_at: unsigned(6)?,
        expires_at: unsigned(7)?,
        state,
        at_relay: match row.get(9)? {
            0 => AtRelay::Nothing,
            1 => AtRelay::Something,
            2 => AtRelay::Everything,
            3 => AtRelay::Over,
            other => return Err(rusqlite::Error::IntegralValueOutOfRange(9, other)),
        },
        is_taken: row.get(12)?,
    })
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

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing)]
mod tests {
    use bound_client::store_tests::sample;

    use super::*;

    /// How many steps v0.2 has.
    const V0_2: usize = 6;

    #[test]
    fn data_from_v0_2_stays_and_v0_2_refuses_the_new_file() {
        let path = std::env::temp_dir().join(format!("bound-store-upgrade-{}.sqlite", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let mut db = Connection::open(&path).unwrap();
        upgrade(&mut db, &UPGRADES[..V0_2]).unwrap();
        let mut old = SqliteStore(db);
        let (device, contact) = (DeviceId([1; 32]), Contact { time: 7, head: Some(EntryHash([2; 32])) });
        old.save(None, sample(1)).unwrap();
        old.note_contact(device, contact).unwrap();
        old.note_conflicting(vec![3; 9]).unwrap();
        old.0
            .execute_batch(
                "INSERT INTO prekey VALUES (zeroblob(32), zeroblob(33), 5, 0);
                INSERT INTO prekey_batch VALUES (zeroblob(32), zeroblob(33));
                INSERT INTO transfer VALUES (zeroblob(16), 1, zeroblob(32), 'Photo.heic', 'image/heic', 9, 10, 11, 1, x'01', NULL, 0);",
            )
            .unwrap();
        let rows = |store: &SqliteStore| {
            let read = |table: &str| {
                let sql = format!("SELECT * FROM {table}");
                let mut query = store.0.prepare(&sql).unwrap();
                let columns = query.column_count();
                let read = |row: &rusqlite::Row| (0..columns).map(|n| row.get::<_, rusqlite::types::Value>(n)).collect::<Result<Vec<_>, _>>();
                query.query_map([], read).unwrap().collect::<Result<Vec<_>, _>>().unwrap()
            };
            ["identity", "contact", "conflict", "prekey", "prekey_batch", "transfer"].map(read)
        };
        let mut before = rows(&old);
        assert!(before.iter().all(|rows| rows.len() == 1));
        drop(old);

        let new = SqliteStore::open(&path).unwrap();
        // No transfer was with a person, or for any device.
        use rusqlite::types::Value::{Integer, Null};
        before[5][0].extend([Integer(0), Null, Integer(0), Integer(0)]);
        assert_eq!(rows(&new), before);
        assert_eq!((new.load(), new.contacts()), (Ok(Some(sample(1))), Ok(vec![(device, contact)])));
        assert_eq!((new.people(), new.notes_sent(), new.known_removals()), (Ok(None), Ok(vec![]), Ok(vec![])));
        assert_eq!((new.drops_at_relays(), new.list_at_relay(), new.settled()), (Ok(vec![]), Ok(None), Ok(vec![])));
        drop(new);

        assert_eq!(upgrade(&mut Connection::open(&path).unwrap(), &UPGRADES[..V0_2]), Err(StoreError::Damaged));
        assert!(SqliteStore::open(&path).unwrap().load().unwrap().is_some(), "and leaves it alone");
        for ending in ["", "-wal", "-shm"] {
            let _ = std::fs::remove_file(format!("{}{ending}", path.display()));
        }
    }

    /// How many steps the first builds of v0.3 have.
    const V0_3: usize = 9;

    #[test]
    fn data_from_v0_3_stays() {
        let mut db = Connection::open_in_memory().unwrap();
        upgrade(&mut db, &UPGRADES[..V0_3]).unwrap();
        let mut old = SqliteStore(db);
        old.save(None, sample(1)).unwrap();
        old.note_people_read(7).unwrap();
        old.0.execute_batch("INSERT INTO people_list VALUES (1, 3, 0, x'05')").unwrap();
        let mut new = old;
        upgrade(&mut new.0, UPGRADES).unwrap();
        assert_eq!((new.load(), new.people_read_at(), new.removals_learned()), (Ok(Some(sample(1))), Ok(Some(7)), Ok(vec![])));
        let people = SavedPeople { secret: 0, sealed: vec![5], check: PeopleCheck::Done };
        assert_eq!(new.people(), Ok(Some((3, people))), "nobody is asked about a list from before");
        new.note_removals_learned(&[(EntryHash([1; 32]), 5)]).unwrap();
        assert_eq!(new.removals_learned(), Ok(vec![(EntryHash([1; 32]), 5)]));
    }
}

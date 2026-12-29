use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, HashMap},
    fs, io,
    path::{Path, PathBuf},
    sync::{Mutex, MutexGuard},
    time::{SystemTime, UNIX_EPOCH},
};

pub const MAX_PARTS: u32 = 10_000;

pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

#[derive(Clone, Debug)]
pub struct Limits {
    pub part: u64,
    pub file: u64,
    pub storage: u64,
    pub min_free: u64,
    pub unfinished: usize,
    pub lifetime_ms: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Meta {
    parts: u32,
    size: u64,
    created_ms: u64,
    expires_ms: u64,
}

#[derive(Clone, Debug, Serialize)]
pub struct Part {
    pub size: u64,
    pub sha256: String,
    pub received_ms: u64,
}

struct Transfer {
    meta: Meta,
    parts: BTreeMap<u32, Part>,
}

impl Transfer {
    fn complete(&self) -> bool {
        self.parts.len() as u32 == self.meta.parts
    }
    fn received(&self) -> u64 {
        self.parts.values().map(|p| p.size).sum()
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct Status {
    pub state: &'static str,
    pub parts: u32,
    pub received_parts: u32,
    pub size: u64,
    pub created_ms: u64,
    pub expires_ms: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<BTreeMap<u32, Part>>,
}

#[derive(Debug, PartialEq)]
pub enum Reject {
    Invalid(&'static str),
    Conflict,
    TooLarge,
    TooManyUnfinished,
    Full,
    Gone,
    Io,
}

#[derive(Debug)]
pub enum Begin {
    /// Write the body here, then call `finish`.
    Write(PathBuf),
    AlreadyHave(Status),
}

#[derive(Clone, Debug)]
pub struct PartRequest {
    pub id: String,
    pub number: u32,
    pub parts: u32,
    pub size: u64,
    pub length: u64,
    pub sha256: String,
}

#[derive(Default, Debug, Clone)]
pub struct Totals {
    pub uploading: u64,
    pub stored: u64,
    pub uploading_bytes: u64,
    pub stored_bytes: u64,
    pub reserved_bytes: u64,
    pub oldest_age_s: u64,
    pub next_expiry_s: u64,
}

pub struct Store {
    root: PathBuf,
    limits: Limits,
    transfers: Mutex<HashMap<String, Transfer>>,
}

pub fn valid_id(id: &str) -> bool {
    id.len() == 32 && id.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}
pub fn valid_sha(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

fn sync_dir(p: &Path) -> io::Result<()> {
    fs::File::open(p)?.sync_all()
}

impl Store {
    pub fn open(data_dir: &Path, limits: Limits) -> io::Result<Self> {
        let root = data_dir.join("transfers");
        fs::create_dir_all(&root)?;
        let mut transfers = HashMap::new();
        for entry in fs::read_dir(&root)? {
            let entry = entry?;
            let Some(id) = entry.file_name().to_str().map(String::from) else {
                continue;
            };
            if !valid_id(&id) {
                continue;
            }
            if !entry.path().join("meta.json").exists() {
                // We stopped before the transfer was recorded, so it holds no parts.
                fs::remove_dir_all(entry.path())?;
                continue;
            }
            transfers.insert(id, Self::load(&entry.path())?);
        }
        Ok(Store {
            root,
            limits,
            transfers: Mutex::new(transfers),
        })
    }

    fn load(dir: &Path) -> io::Result<Transfer> {
        let meta: Meta = serde_json::from_slice(&fs::read(dir.join("meta.json"))?)?;
        let mut parts = BTreeMap::new();
        for entry in fs::read_dir(dir)? {
            let entry = entry?;
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.ends_with(".tmp") {
                fs::remove_file(entry.path())?;
                continue;
            }
            let Some((number, sha)) = name.strip_suffix(".part").and_then(|n| n.split_once('-'))
            else {
                continue;
            };
            let (Ok(number), true) = (number.parse(), valid_sha(sha)) else {
                continue;
            };
            let info = entry.metadata()?;
            let received_ms = info
                .modified()?
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis() as u64;
            parts.insert(
                number,
                Part {
                    size: info.len(),
                    sha256: sha.into(),
                    received_ms,
                },
            );
        }
        Ok(Transfer { meta, parts })
    }

    fn lock(&self) -> MutexGuard<'_, HashMap<String, Transfer>> {
        self.transfers.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn free_disk(&self) -> io::Result<u64> {
        let s = rustix::fs::statvfs(&self.root)?;
        Ok(s.f_bavail * s.f_frsize)
    }

    fn status_of(t: &Transfer, detail: bool) -> Status {
        Status {
            state: if t.complete() { "stored" } else { "uploading" },
            parts: t.meta.parts,
            received_parts: t.parts.len() as u32,
            size: t.meta.size,
            created_ms: t.meta.created_ms,
            expires_ms: t.meta.expires_ms,
            detail: detail.then(|| t.parts.clone()),
        }
    }

    /// Checks everything that can be checked before the body is read, and reserves space.
    pub fn begin(&self, r: &PartRequest) -> Result<Begin, Reject> {
        if !valid_id(&r.id) || !valid_sha(&r.sha256) {
            return Err(Reject::Invalid("bad id or hash"));
        }
        if r.parts == 0 || r.parts > MAX_PARTS || r.number == 0 || r.number > r.parts {
            return Err(Reject::Invalid("bad part number"));
        }
        if r.length == 0 || r.length > r.size {
            return Err(Reject::Invalid("bad length"));
        }
        if r.length > self.limits.part || r.size > self.limits.file {
            return Err(Reject::TooLarge);
        }
        let now = now_ms();
        let mut all = self.lock();

        if let Some(t) = all.get(&r.id) {
            if t.meta.expires_ms <= now {
                return Err(Reject::Gone);
            }
            if t.meta.parts != r.parts || t.meta.size != r.size {
                return Err(Reject::Conflict);
            }
            if let Some(have) = t.parts.get(&r.number) {
                return if have.sha256 == r.sha256 && have.size == r.length {
                    Ok(Begin::AlreadyHave(Self::status_of(t, false)))
                } else {
                    Err(Reject::Conflict)
                };
            }
            Self::check_sum(t, r.length)?;
        } else {
            if r.parts == 1 && r.length != r.size {
                return Err(Reject::Invalid("sizes don't add up"));
            }
            if all.values().filter(|t| !t.complete()).count() >= self.limits.unfinished {
                return Err(Reject::TooManyUnfinished);
            }
            let reserved: u64 = all.values().map(|t| t.meta.size).sum();
            let outstanding: u64 = all
                .values()
                .map(|t| t.meta.size.saturating_sub(t.received()))
                .sum();
            let free = self.free_disk().map_err(|_| Reject::Io)?;
            if reserved.saturating_add(r.size) > self.limits.storage
                || free
                    < outstanding
                        .saturating_add(r.size)
                        .saturating_add(self.limits.min_free)
            {
                return Err(Reject::Full);
            }
            let meta = Meta {
                parts: r.parts,
                size: r.size,
                created_ms: now,
                expires_ms: now + self.limits.lifetime_ms,
            };
            let dir = self.root.join(&r.id);
            let write = || -> io::Result<()> {
                fs::create_dir_all(&dir)?;
                let f = dir.join("meta.json");
                fs::write(&f, serde_json::to_vec(&meta)?)?;
                fs::File::open(&f)?.sync_all()?;
                sync_dir(&dir)?;
                sync_dir(&self.root)
            };
            if write().is_err() {
                let _ = fs::remove_dir_all(&dir);
                return Err(Reject::Io);
            }
            all.insert(
                r.id.clone(),
                Transfer {
                    meta,
                    parts: BTreeMap::new(),
                },
            );
        }
        let mut rand = [0u8; 8];
        getrandom::fill(&mut rand).map_err(|_| Reject::Io)?;
        Ok(Begin::Write(self.root.join(&r.id).join(format!(
            "{}-{}.tmp",
            r.number,
            hex::encode(rand)
        ))))
    }

    /// The last missing part must make the total exact; earlier ones must leave room for the rest.
    fn check_sum(t: &Transfer, length: u64) -> Result<(), Reject> {
        let missing_after = t.meta.parts as u64 - t.parts.len() as u64 - 1;
        let total = t.received() + length;
        let fits = if missing_after == 0 {
            total == t.meta.size
        } else {
            total + missing_after <= t.meta.size
        };
        fits.then_some(())
            .ok_or(Reject::Invalid("sizes don't add up"))
    }

    /// Publishes a fully written, verified and synced temporary file.
    pub fn finish(&self, r: &PartRequest, tmp: &Path) -> Result<Status, Reject> {
        let mut all = self.lock();
        let result = (|| {
            let t = all.get_mut(&r.id).ok_or(Reject::Gone)?;
            if let Some(have) = t.parts.get(&r.number) {
                // A retry overlapped with the original request. Keep the first copy.
                let same = have.sha256 == r.sha256;
                let _ = fs::remove_file(tmp);
                return if same {
                    Ok(Self::status_of(t, false))
                } else {
                    Err(Reject::Conflict)
                };
            }
            Self::check_sum(t, r.length)?;
            let dir = self.root.join(&r.id);
            fs::rename(tmp, dir.join(format!("{}-{}.part", r.number, r.sha256)))
                .and_then(|_| sync_dir(&dir))
                .map_err(|_| Reject::Io)?;
            t.parts.insert(
                r.number,
                Part {
                    size: r.length,
                    sha256: r.sha256.clone(),
                    received_ms: now_ms(),
                },
            );
            Ok(Self::status_of(t, false))
        })();
        if result.is_err() {
            let _ = fs::remove_file(tmp);
        }
        result
    }

    pub fn status(&self, id: &str) -> Option<Status> {
        let all = self.lock();
        all.get(id)
            .filter(|t| t.meta.expires_ms > now_ms())
            .map(|t| Self::status_of(t, true))
    }

    pub fn delete(&self, id: &str) -> io::Result<bool> {
        let mut all = self.lock();
        if !all.contains_key(id) {
            return Ok(false);
        }
        fs::remove_dir_all(self.root.join(id))?;
        all.remove(id);
        Ok(true)
    }

    pub fn expire(&self) -> io::Result<usize> {
        let now = now_ms();
        let ids: Vec<String> = {
            let all = self.lock();
            all.iter()
                .filter(|(_, t)| t.meta.expires_ms <= now)
                .map(|(k, _)| k.clone())
                .collect()
        };
        for id in &ids {
            self.delete(id)?;
        }
        Ok(ids.len())
    }

    pub fn totals(&self) -> Totals {
        let now = now_ms();
        let all = self.lock();
        let mut out = Totals::default();
        for t in all.values() {
            if t.complete() {
                out.stored += 1;
                out.stored_bytes += t.received();
            } else {
                out.uploading += 1;
                out.uploading_bytes += t.received();
            }
            out.reserved_bytes += t.meta.size;
            out.oldest_age_s = out
                .oldest_age_s
                .max(now.saturating_sub(t.meta.created_ms) / 1000);
            let left = t.meta.expires_ms.saturating_sub(now) / 1000;
            out.next_expiry_s = if out.next_expiry_s == 0 {
                left
            } else {
                out.next_expiry_s.min(left)
            };
        }
        out
    }

    pub fn limits(&self) -> &Limits {
        &self.limits
    }
}

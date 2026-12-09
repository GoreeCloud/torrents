// SPDX-License-Identifier: AGPL-3.0-or-later
#![forbid(unsafe_code)]
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::Serialize;
#[cfg(unix)]
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::{fmt, fs, path::Path, time::Duration};

#[derive(Debug)]
pub enum Error {
    Invalid(&'static str),
    Conflict,
    NotFound,
    Unsupported,
    Database(rusqlite::Error),
    Io(std::io::Error),
}
impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Invalid(s) => write!(f, "{s}"),
            Self::Conflict => write!(f, "transfer identity already exists or revision changed"),
            Self::NotFound => write!(f, "transfer not found"),
            Self::Unsupported => write!(f, "unsupported platform or state database version"),
            Self::Database(_) => write!(f, "state database operation failed"),
            Self::Io(_) => write!(f, "state directory operation failed"),
        }
    }
}
impl std::error::Error for Error {}
impl From<rusqlite::Error> for Error {
    fn from(e: rusqlite::Error) -> Self {
        Self::Database(e)
    }
}
impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        Self::Io(e)
    }
}
pub type Result<T> = std::result::Result<T, Error>;

/// Identity only: no tracker URL, passkey, display name or raw magnet retained.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct Identity {
    v1: Option<String>,
    v2: Option<String>,
}
impl Identity {
    pub fn parse_magnet(input: &str) -> Result<Self> {
        if input.len() > 16384
            || !input.starts_with("magnet:?")
            || input.bytes().any(|c| c.is_ascii_control() || c == b' ')
        {
            return Err(Error::Invalid("expected bounded magnet URI"));
        }
        let u = url::Url::parse(input).map_err(|_| Error::Invalid("invalid magnet URI"))?;
        if u.scheme() != "magnet" || !u.path().is_empty() || u.fragment().is_some() {
            return Err(Error::Invalid("unexpected magnet URI components"));
        }
        let mut out = Self { v1: None, v2: None };
        for (key, val) in u.query_pairs() {
            if key != "xt" {
                continue;
            }
            let lower = val.to_ascii_lowercase();
            let (slot, value) = if let Some(h) = lower.strip_prefix("urn:btih:") {
                (
                    &mut out.v1,
                    if h.len() == 40 && h.bytes().all(|c| c.is_ascii_hexdigit()) {
                        h.to_owned()
                    } else if h.len() == 32 {
                        decode_base32(h)?
                    } else {
                        return Err(Error::Invalid("invalid v1 infohash"));
                    },
                )
            } else if let Some(h) = lower.strip_prefix("urn:btmh:") {
                if h.len() != 68
                    || !h.starts_with("1220")
                    || !h.bytes().all(|c| c.is_ascii_hexdigit())
                {
                    return Err(Error::Invalid("expected SHA-256 multihash for v2"));
                }
                (&mut out.v2, h[4..].to_owned())
            } else {
                continue;
            };
            if slot.as_ref().is_some_and(|previous| previous != &value) {
                return Err(Error::Invalid("conflicting exact topics"));
            }
            *slot = Some(value);
        }
        if out.v1.is_none() && out.v2.is_none() {
            return Err(Error::Invalid("no supported BitTorrent exact topic"));
        }
        Ok(out)
    }
}
// RFC 4648 unpadded 32-character representation of exactly 20 bytes.
fn decode_base32(input: &str) -> Result<String> {
    let mut value = 0u32;
    let mut bits = 0;
    let mut result = String::with_capacity(40);
    for c in input.bytes() {
        let digit = match c {
            b'a'..=b'z' => c - b'a',
            b'2'..=b'7' => c - b'2' + 26,
            _ => return Err(Error::Invalid("invalid base32 infohash")),
        };
        value = (value << 5) | u32::from(digit);
        bits += 5;
        if bits >= 8 {
            bits -= 8;
            use std::fmt::Write;
            write!(result, "{:02x}", (value >> bits) & 255).expect("String formatting");
        }
    }
    Ok(result)
}

#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct Transfer {
    pub id: i64,
    pub identity: Identity,
    pub revision: i64,
    pub desired: String,
    pub effective: &'static str,
    pub diagnostic: &'static str,
}
fn from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<Transfer> {
    let desired: String = row.get(4)?;
    let (effective, diagnostic) = if desired == "paused" {
        ("paused", "USER_PAUSED")
    } else {
        ("blocked", "ENGINE_NOT_ATTACHED")
    };
    Ok(Transfer {
        id: row.get(0)?,
        identity: Identity {
            v1: row.get(1)?,
            v2: row.get(2)?,
        },
        revision: row.get(3)?,
        desired,
        effective,
        diagnostic,
    })
}

pub struct Store {
    conn: Connection,
}
impl Store {
    /// Owner-private existing directory; never accepts a network endpoint.
    /// Trusted local user only: not a sandbox against another process of the same UID.
    #[cfg(unix)]
    pub fn open(dir: &Path) -> Result<Self> {
        let m = fs::symlink_metadata(dir)?;
        if !m.is_dir() || m.permissions().mode() & 0o777 != 0o700 {
            return Err(Error::Invalid(
                "state directory must be a real mode-0700 directory",
            ));
        }
        let path = dir.join("state.sqlite3");
        match fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)
        {
            Ok(_) => (),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => (),
            Err(e) => return Err(e.into()),
        }
        for name in [
            "state.sqlite3",
            "state.sqlite3-wal",
            "state.sqlite3-shm",
            "state.sqlite3-journal",
        ] {
            match fs::symlink_metadata(dir.join(name)) {
                Ok(f)
                    if !f.is_file()
                        || f.uid() != m.uid()
                        || f.nlink() != 1
                        || f.permissions().mode() & 0o077 != 0 =>
                {
                    return Err(Error::Invalid("unsafe state database or sidecar"));
                }
                Ok(_) => (),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound && name != "state.sqlite3" => (),
                Err(e) => return Err(e.into()),
            }
        }
        let conn = Connection::open_with_flags(
            path,
            rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE | rusqlite::OpenFlags::SQLITE_OPEN_NOFOLLOW,
        )?;
        let mut s = Self { conn };
        s.initialize()?;
        Ok(s)
    }
    #[cfg(not(unix))]
    pub fn open(_: &Path) -> Result<Self> {
        Err(Error::Unsupported)
    }

    fn initialize(&mut self) -> Result<()> {
        self.conn.busy_timeout(Duration::from_secs(3))?;
        self.conn.pragma_update(None, "foreign_keys", true)?;
        // Inspect identity before making persistent journal/schema changes.
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let app: i64 = tx.pragma_query_value(None, "application_id", |r| r.get(0))?;
        let version: i64 = tx.pragma_query_value(None, "user_version", |r| r.get(0))?;
        let count: i64 = tx.query_row(
            "SELECT count(*) FROM sqlite_schema WHERE name NOT LIKE 'sqlite_%'",
            [],
            |r| r.get(0),
        )?;
        if app == 0 && version == 0 && count == 0 {
            tx.execute_batch("CREATE TABLE transfers (
                id INTEGER PRIMARY KEY, v1 TEXT UNIQUE, v2 TEXT UNIQUE,
                revision INTEGER NOT NULL DEFAULT 1 CHECK(revision >= 1),
                desired TEXT NOT NULL DEFAULT 'queued' CHECK(desired IN ('queued','paused')),
                CHECK(v1 IS NOT NULL OR v2 IS NOT NULL),
                CHECK(v1 IS NULL OR (length(v1)=40 AND v1 NOT GLOB '*[^0-9a-f]*')),
                CHECK(v2 IS NULL OR (length(v2)=64 AND v2 NOT GLOB '*[^0-9a-f]*'))
            ) STRICT;
            CREATE TABLE events (id INTEGER PRIMARY KEY, transfer_id INTEGER NOT NULL REFERENCES transfers(id),
                revision INTEGER NOT NULL, kind TEXT NOT NULL CHECK(kind IN ('imported','paused','queued')),
                UNIQUE(transfer_id,revision)) STRICT;
            PRAGMA application_id=1195594836; PRAGMA user_version=1;")?;
        } else if app != 1195594836 || version != 1 {
            return Err(Error::Unsupported);
        }
        tx.commit()?;
        let journal: String = self
            .conn
            .query_row("PRAGMA journal_mode=WAL", [], |r| r.get(0))?;
        if journal != "wal" {
            return Err(Error::Invalid("WAL not available"));
        }
        self.conn.pragma_update(None, "synchronous", "FULL")?;
        Ok(())
    }
    pub fn add(&mut self, identity: Identity) -> Result<Transfer> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let found: i64 = tx.query_row(
            "SELECT count(*) FROM transfers WHERE v1=?1 OR v2=?2",
            params![identity.v1, identity.v2],
            |r| r.get(0),
        )?;
        if found != 0 {
            return Err(Error::Conflict);
        }
        tx.execute(
            "INSERT INTO transfers(v1,v2) VALUES (?1,?2)",
            params![identity.v1, identity.v2],
        )?;
        let id = tx.last_insert_rowid();
        tx.execute(
            "INSERT INTO events(transfer_id,revision,kind) VALUES (?1,1,'imported')",
            [id],
        )?;
        let out = tx.query_row(
            "SELECT id,v1,v2,revision,desired FROM transfers WHERE id=?1",
            [id],
            from_row,
        )?;
        tx.commit()?;
        Ok(out)
    }
    pub fn get(&self, id: i64) -> Result<Transfer> {
        self.conn
            .query_row(
                "SELECT id,v1,v2,revision,desired FROM transfers WHERE id=?1",
                [id],
                from_row,
            )
            .optional()?
            .ok_or(Error::NotFound)
    }
    pub fn list(&self, after: i64, limit: u32) -> Result<Vec<Transfer>> {
        if after < 0 || !(1..=1000).contains(&limit) {
            return Err(Error::Invalid("invalid page bounds"));
        }
        let mut q = self.conn.prepare(
            "SELECT id,v1,v2,revision,desired FROM transfers WHERE id>?1 ORDER BY id LIMIT ?2",
        )?;
        Ok(q.query_map(params![after, limit], from_row)?
            .collect::<rusqlite::Result<Vec<_>>>()?)
    }
    pub fn set_paused(&mut self, id: i64, revision: i64, paused: bool) -> Result<Transfer> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let current = tx
            .query_row(
                "SELECT id,v1,v2,revision,desired FROM transfers WHERE id=?1",
                [id],
                from_row,
            )
            .optional()?
            .ok_or(Error::NotFound)?;
        if current.revision != revision {
            return Err(Error::Conflict);
        }
        let desired = if paused { "paused" } else { "queued" };
        if current.desired == desired {
            tx.commit()?;
            return Ok(current);
        }
        let next = revision.checked_add(1).ok_or(Error::Conflict)?;
        let changed = tx.execute(
            "UPDATE transfers SET desired=?1, revision=?2 WHERE id=?3 AND revision=?4",
            params![desired, next, id, revision],
        )?;
        if changed != 1 {
            return Err(Error::Conflict);
        }
        tx.execute(
            "INSERT INTO events(transfer_id,revision,kind) VALUES (?1,?2,?3)",
            params![id, next, desired],
        )?;
        let out = tx.query_row(
            "SELECT id,v1,v2,revision,desired FROM transfers WHERE id=?1",
            [id],
            from_row,
        )?;
        tx.commit()?;
        Ok(out)
    }
}

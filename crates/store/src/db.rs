use crate::{Error, Result};
use hl_crypto::{Hash, Secret, admin::SignedAdmin, entry::Entry};
use hl_schema::Id;
use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior, params, types::Value};
use std::{
    fs,
    path::{Path, PathBuf},
    time::Duration,
};
use zeroize::Zeroizing;

const VERSION: i64 = 1;
const SCHEMA: &str = "
CREATE TABLE meta (name TEXT PRIMARY KEY, value BLOB NOT NULL) WITHOUT ROWID;
CREATE TABLE account_log (account BLOB, seq INTEGER, entry BLOB NOT NULL, signer BLOB NOT NULL, signature BLOB NOT NULL,
  PRIMARY KEY (account, seq)) WITHOUT ROWID;
CREATE TABLE vault_log (vault BLOB, seq INTEGER, entry BLOB NOT NULL, signer BLOB NOT NULL, signature BLOB NOT NULL,
  PRIMARY KEY (vault, seq)) WITHOUT ROWID;
CREATE TABLE entries (vault BLOB, log BLOB, seq INTEGER, header BLOB NOT NULL, signature BLOB NOT NULL, body BLOB,
  sent INTEGER NOT NULL, PRIMARY KEY (vault, log, seq)) WITHOUT ROWID;
CREATE INDEX entries_unsent ON entries (vault, log, seq) WHERE sent = 0;
CREATE TABLE cursors (vault BLOB PRIMARY KEY, cursor INTEGER NOT NULL) WITHOUT ROWID;
CREATE TABLE blobs (vault BLOB, id BLOB, data BLOB NOT NULL, sent INTEGER NOT NULL, PRIMARY KEY (vault, id)) WITHOUT ROWID;
";

pub fn database_path(directory: &Path) -> PathBuf {
    directory.join("health.db")
}

#[derive(Clone)]
pub struct StoredEntry {
    pub log: Id,
    pub seq: u64,
    pub entry: Entry,
    pub sent: bool,
}

/// An encrypted attachment. The key is only in its `AttachmentAdded` event.
pub struct Blob {
    pub id: Id,
    pub data: Vec<u8>,
    pub sent: bool,
}

pub struct Database {
    connection: Connection,
}

fn unlock(connection: &Connection, key: &Secret) -> Result<()> {
    let pragma = Zeroizing::new(format!("PRAGMA key = \"x'{}'\";", *Zeroizing::new(hex::encode(key.expose()))));
    connection.execute_batch(&pragma)?;
    connection.execute_batch("PRAGMA temp_store = MEMORY; PRAGMA secure_delete = ON; PRAGMA foreign_keys = ON;")?;
    connection.busy_timeout(Duration::from_secs(20))?;
    // The first read shows whether the key fits.
    connection.query_row("SELECT count(*) FROM sqlite_master", [], |_| Ok(()))?;
    Ok(())
}

impl Database {
    /// Writes a new database in one step: a crash leaves no half-made one behind.
    pub fn create(directory: &Path, key: &Secret, fill: impl FnOnce(&Tx) -> Result<()>) -> Result<Self> {
        let path = database_path(directory);
        create_directory(directory)?;
        if path.exists() {
            return Err(Error::Exists);
        }
        let draft = directory.join(format!("health.db.new-{}", std::process::id()));
        let _ = fs::remove_file(&draft);
        crate::secrets::write_new(&draft, &[])?;
        let made = (|| {
            let mut connection = Connection::open(&draft)?;
            unlock(&connection, key)?;
            let tx = connection.transaction()?;
            tx.execute_batch(SCHEMA)?;
            tx.pragma_update(None, "user_version", VERSION)?;
            fill(&Tx(&tx))?;
            tx.commit()?;
            connection.close().map_err(|(_, e)| e)?;
            // Unlike a rename, a link fails if another process was faster.
            match fs::hard_link(&draft, &path) {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => return Err(Error::Exists),
                // Some file systems, such as exFAT, have no links.
                Err(_) if !path.exists() => fs::rename(&draft, &path)?,
                Err(_) => return Err(Error::Exists),
            }
            crate::secrets::sync_directory(&path)
        })();
        let _ = fs::remove_file(&draft);
        made?;
        Self::open(directory, key)
    }

    pub fn open(directory: &Path, key: &Secret) -> Result<Self> {
        let path = database_path(directory);
        if !path.exists() {
            return Err(Error::NotFound);
        }
        let connection = Connection::open(&path)?;
        unlock(&connection, key)?;
        // Wait for the disk at every commit: a dose that was confirmed must not be lost with the power.
        connection.execute_batch("PRAGMA journal_mode = WAL; PRAGMA synchronous = FULL;")?;
        let version: i64 = connection.pragma_query_value(None, "user_version", |r| r.get(0))?;
        match version {
            VERSION => Ok(Self { connection }),
            v if v > VERSION => Err(Error::NewerVersion),
            _ => Err(Error::Invalid("not a health record")),
        }
    }

    /// Lets go of the files. Whoever still has this database finds nothing in it and can write nothing. Windows deletes
    /// no file that is open.
    pub fn close(&mut self) -> Result<()> {
        let old = std::mem::replace(&mut self.connection, Connection::open_in_memory()?);
        Ok(old.close().map_err(|(_, e)| e)?)
    }

    /// For simulations: the same database without a file.
    pub fn in_memory(fill: impl FnOnce(&Tx) -> Result<()>) -> Result<Self> {
        let mut connection = Connection::open_in_memory()?;
        connection.execute_batch(SCHEMA)?;
        let tx = connection.transaction()?;
        fill(&Tx(&tx))?;
        tx.commit()?;
        Ok(Self { connection })
    }

    /// For simulations: another database in memory with the same content, as after restoring an old copy of a disk.
    pub fn duplicate(&mut self) -> Result<Self> {
        let from = self.connection.transaction()?;
        Self::in_memory(|to| {
            for table in ["meta", "account_log", "vault_log", "entries", "cursors", "blobs"] {
                let mut q = from.prepare(&format!("SELECT * FROM {table}"))?;
                let columns = q.column_count();
                let marks = vec!["?"; columns].join(", ");
                let mut rows = q.query([])?;
                while let Some(row) = rows.next()? {
                    let values = (0..columns).map(|i| row.get(i)).collect::<rusqlite::Result<Vec<Value>>>()?;
                    let sql = format!("INSERT INTO {table} VALUES ({marks})");
                    to.0.execute(&sql, rusqlite::params_from_iter(values))?;
                }
            }
            Ok(())
        })
    }

    /// Runs in one transaction. Other processes cannot write from before `f` reads until it is done.
    pub fn write<T, E: From<Error>>(&mut self, f: impl FnOnce(&Tx) -> Result<T, E>) -> Result<T, E> {
        let start = self.connection.transaction_with_behavior(TransactionBehavior::Immediate);
        let tx = start.map_err(|e| E::from(e.into()))?;
        let out = f(&Tx(&tx))?;
        tx.commit().map_err(|e| E::from(e.into()))?;
        Ok(out)
    }
    /// Reads a consistent state.
    pub fn read<T, E: From<Error>>(&mut self, f: impl FnOnce(&Tx) -> Result<T, E>) -> Result<T, E> {
        let tx = self.connection.transaction().map_err(|e| E::from(e.into()))?;
        f(&Tx(&tx))
    }
    /// Changes whenever another process wrote.
    pub fn version(&self) -> Result<i64> {
        Ok(self.connection.pragma_query_value(None, "data_version", |r| r.get(0))?)
    }
}

/// Everything happens inside a transaction.
pub struct Tx<'a>(&'a Transaction<'a>);

fn fixed<const N: usize>(row: &rusqlite::Row, i: usize) -> rusqlite::Result<[u8; N]> {
    row.get::<_, [u8; N]>(i)
}
fn admin(row: &rusqlite::Row) -> rusqlite::Result<SignedAdmin> {
    Ok(SignedAdmin { entry: row.get(0)?, signer: fixed(row, 1)?, signature: fixed(row, 2)? })
}
fn stored(row: &rusqlite::Row) -> rusqlite::Result<StoredEntry> {
    Ok(StoredEntry {
        log: fixed(row, 0)?,
        seq: row.get::<_, i64>(1)? as u64,
        entry: Entry { header: row.get(2)?, signature: fixed(row, 3)?, body: row.get(4)? },
        sent: row.get(5)?,
    })
}

impl Tx<'_> {
    /// As [`Database::version`], but inside the transaction, where no one else can write any more.
    pub fn version(&self) -> Result<i64> {
        Ok(self.0.pragma_query_value(None, "data_version", |r| r.get(0))?)
    }
    pub fn meta(&self, name: &str) -> Result<Option<Vec<u8>>> {
        Ok(self.0.query_row("SELECT value FROM meta WHERE name = ?", [name], |r| r.get(0)).optional()?)
    }
    pub fn set_meta(&self, name: &str, value: &[u8]) -> Result<()> {
        self.0.execute("INSERT OR REPLACE INTO meta VALUES (?, ?)", params![name, value])?;
        Ok(())
    }
    pub fn delete_meta(&self, name: &str) -> Result<()> {
        self.0.execute("DELETE FROM meta WHERE name = ?", [name])?;
        Ok(())
    }
    pub fn metas(&self, prefix: &str) -> Result<Vec<(String, Vec<u8>)>> {
        let mut q =
            self.0.prepare("SELECT name, value FROM meta WHERE substr(name, 1, length(?1)) = ?1 ORDER BY name")?;
        Ok(q.query_map([prefix], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<rusqlite::Result<_>>()?)
    }

    pub fn accounts(&self) -> Result<Vec<Hash>> {
        let mut q = self.0.prepare("SELECT DISTINCT account FROM account_log")?;
        Ok(q.query_map([], |r| fixed(r, 0))?.collect::<rusqlite::Result<_>>()?)
    }
    pub fn account_log(&self, account: &Hash) -> Result<Vec<SignedAdmin>> {
        let mut q =
            self.0.prepare("SELECT entry, signer, signature FROM account_log WHERE account = ? ORDER BY seq")?;
        Ok(q.query_map([account], admin)?.collect::<rusqlite::Result<_>>()?)
    }
    /// Fails if the position is taken: admin entries are never replaced.
    pub fn add_account_entry(&self, account: &Hash, seq: u64, e: &SignedAdmin) -> Result<()> {
        let done = self.0.execute(
            "INSERT OR IGNORE INTO account_log VALUES (?, ?, ?, ?, ?)",
            params![account, seq as i64, e.entry, e.signer, e.signature],
        )?;
        if done == 1 { Ok(()) } else { Err(Error::Position) }
    }
    /// Takes back admin entries that only exist here, to write them again after those of the server.
    pub fn cut_account_log(&self, account: &Hash, from: u64) -> Result<()> {
        self.0.execute("DELETE FROM account_log WHERE account = ? AND seq >= ?", params![account, from as i64])?;
        Ok(())
    }
    pub fn cut_vault_log(&self, vault: &Id, from: u64) -> Result<()> {
        self.0.execute("DELETE FROM vault_log WHERE vault = ? AND seq >= ?", params![vault, from as i64])?;
        Ok(())
    }
    pub fn vaults(&self) -> Result<Vec<Id>> {
        let mut q = self.0.prepare("SELECT DISTINCT vault FROM vault_log")?;
        Ok(q.query_map([], |r| fixed(r, 0))?.collect::<rusqlite::Result<_>>()?)
    }
    pub fn vault_log(&self, vault: &Id) -> Result<Vec<SignedAdmin>> {
        let mut q = self.0.prepare("SELECT entry, signer, signature FROM vault_log WHERE vault = ? ORDER BY seq")?;
        Ok(q.query_map([vault], admin)?.collect::<rusqlite::Result<_>>()?)
    }
    pub fn add_vault_entry(&self, vault: &Id, seq: u64, e: &SignedAdmin) -> Result<()> {
        let done = self.0.execute(
            "INSERT OR IGNORE INTO vault_log VALUES (?, ?, ?, ?, ?)",
            params![vault, seq as i64, e.entry, e.signer, e.signature],
        )?;
        if done == 1 { Ok(()) } else { Err(Error::Position) }
    }
    pub fn forget_vault(&self, vault: &Id) -> Result<()> {
        for table in ["vault_log", "entries", "cursors", "blobs"] {
            self.0.execute(&format!("DELETE FROM {table} WHERE vault = ?"), [vault])?;
        }
        Ok(())
    }

    /// Entries of a vault by log and position.
    pub fn entries(&self, vault: &Id) -> Result<Vec<StoredEntry>> {
        let mut q = self
            .0
            .prepare("SELECT log, seq, header, signature, body, sent FROM entries WHERE vault = ? ORDER BY log, seq")?;
        Ok(q.query_map([vault], stored)?.collect::<rusqlite::Result<_>>()?)
    }
    pub fn entry(&self, vault: &Id, log: &Id, seq: u64) -> Result<Option<StoredEntry>> {
        let sql = "SELECT log, seq, header, signature, body, sent FROM entries WHERE vault = ? AND log = ? AND seq = ?";
        Ok(self.0.query_row(sql, params![vault, log, seq as i64], stored).optional()?)
    }
    pub fn last_entry(&self, vault: &Id, log: &Id) -> Result<Option<StoredEntry>> {
        let sql = "SELECT log, seq, header, signature, body, sent FROM entries WHERE vault = ? AND log = ?
                   ORDER BY seq DESC LIMIT 1";
        Ok(self.0.query_row(sql, params![vault, log], stored).optional()?)
    }
    /// Fails if the position is taken or leaves a gap.
    pub fn add_entry(&self, vault: &Id, e: &StoredEntry) -> Result<()> {
        let next = self.last_entry(vault, &e.log)?.map_or(0, |l| l.seq + 1);
        if e.seq != next {
            return Err(Error::Position);
        }
        self.0.execute(
            "INSERT INTO entries VALUES (?, ?, ?, ?, ?, ?, ?)",
            params![vault, e.log, e.seq as i64, e.entry.header, e.entry.signature, e.entry.body, e.sent],
        )?;
        Ok(())
    }
    pub fn unsent(&self, vault: &Id) -> Result<Vec<StoredEntry>> {
        let mut q = self.0.prepare(
            "SELECT log, seq, header, signature, body, sent FROM entries WHERE vault = ? AND sent = 0 ORDER BY log, seq",
        )?;
        Ok(q.query_map([vault], stored)?.collect::<rusqlite::Result<_>>()?)
    }
    pub fn mark_sent(&self, vault: &Id, log: &Id, up_to: u64) -> Result<()> {
        self.0.execute(
            "UPDATE entries SET sent = 1 WHERE vault = ? AND log = ? AND seq <= ? AND sent = 0",
            params![vault, log, up_to as i64],
        )?;
        Ok(())
    }
    /// Takes back entries that no one else has seen, to write them again under another key or in another log.
    pub fn remove_unsent(&self, vault: &Id, log: &Id, from: u64) -> Result<()> {
        self.0.execute(
            "DELETE FROM entries WHERE vault = ? AND log = ? AND seq >= ? AND sent = 0",
            params![vault, log, from as i64],
        )?;
        Ok(())
    }
    /// The server lost them, so they have to be sent again.
    pub fn mark_unsent(&self, vault: &Id, log: &Id, from: u64) -> Result<()> {
        self.0.execute(
            "UPDATE entries SET sent = 0 WHERE vault = ? AND log = ? AND seq >= ?",
            params![vault, log, from as i64],
        )?;
        Ok(())
    }
    /// Puts a checked copy in the place of an entry that is damaged here.
    pub fn repair_entry(&self, vault: &Id, e: &StoredEntry) -> Result<()> {
        self.0.execute(
            "UPDATE entries SET header = ?, signature = ?, body = ?, sent = 1 WHERE vault = ? AND log = ? AND seq = ?",
            params![e.entry.header, e.entry.signature, e.entry.body, vault, e.log, e.seq as i64],
        )?;
        Ok(())
    }
    pub fn delete_body(&self, vault: &Id, log: &Id, seq: u64) -> Result<()> {
        self.0.execute(
            "UPDATE entries SET body = NULL WHERE vault = ? AND log = ? AND seq = ?",
            params![vault, log, seq as i64],
        )?;
        Ok(())
    }

    pub fn cursor(&self, vault: &Id) -> Result<u64> {
        let c = self.0.query_row("SELECT cursor FROM cursors WHERE vault = ?", [vault], |r| r.get::<_, i64>(0));
        Ok(c.optional()?.unwrap_or(0) as u64)
    }
    pub fn set_cursor(&self, vault: &Id, cursor: u64) -> Result<()> {
        self.0.execute("INSERT OR REPLACE INTO cursors VALUES (?, ?)", params![vault, cursor as i64])?;
        Ok(())
    }

    pub fn blob(&self, vault: &Id, id: &Id) -> Result<Option<Vec<u8>>> {
        let sql = "SELECT data FROM blobs WHERE vault = ? AND id = ?";
        Ok(self.0.query_row(sql, params![vault, id], |r| r.get(0)).optional()?)
    }
    pub fn add_blob(&self, vault: &Id, blob: &Blob) -> Result<()> {
        self.0.execute(
            "INSERT OR REPLACE INTO blobs VALUES (?, ?, ?, ?)",
            params![vault, blob.id, blob.data, blob.sent],
        )?;
        Ok(())
    }
    pub fn unsent_blobs(&self, vault: &Id) -> Result<Vec<Id>> {
        let mut q = self.0.prepare("SELECT id FROM blobs WHERE vault = ? AND sent = 0")?;
        Ok(q.query_map([vault], |r| fixed(r, 0))?.collect::<rusqlite::Result<_>>()?)
    }
    pub fn mark_blob_sent(&self, vault: &Id, id: &Id) -> Result<()> {
        self.0.execute("UPDATE blobs SET sent = 1 WHERE vault = ? AND id = ?", params![vault, id])?;
        Ok(())
    }
    /// Everything of one vault, and every setting that has its ID in the name.
    pub fn delete_vault(&self, vault: &Id) -> Result<()> {
        for table in ["entries", "blobs", "cursors", "vault_log"] {
            self.0.execute(&format!("DELETE FROM {table} WHERE vault = ?"), [vault])?;
        }
        self.0.execute("DELETE FROM meta WHERE instr(name, ?) > 0", [hex::encode(vault)])?;
        Ok(())
    }
    pub fn delete_blob(&self, vault: &Id, id: &Id) -> Result<()> {
        self.0.execute("DELETE FROM blobs WHERE vault = ? AND id = ?", params![vault, id])?;
        Ok(())
    }
}

fn create_directory(directory: &Path) -> Result<()> {
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.create(directory)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(directory, fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

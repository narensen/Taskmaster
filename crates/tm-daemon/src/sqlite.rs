//! The daemon's records in a SQLite database.
//!
//! One table, one row per record: the key the file store would use as a path, and the
//! bytes. That is all [`Store`] asks for, so a run behaves the same on either. A server
//! database is a third implementation with the same table.

use std::collections::HashMap;
use std::path::Path;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

use anyhow::Context;
use rusqlite::{Connection, OptionalExtension, params};

use crate::store::Store;

pub struct SqliteStore {
    db: Mutex<Connection>,
    rev: AtomicU64,
    mtimes: Mutex<HashMap<String, u128>>,
}

impl SqliteStore {
    pub fn open(path: &Path) -> anyhow::Result<Self> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let db = Connection::open(path).with_context(|| format!("cannot open {}", path.display()))?;
        // Readers do not block the writer, and a crash leaves the last commit intact.
        db.pragma_update(None, "journal_mode", "WAL")?;
        db.busy_timeout(std::time::Duration::from_secs(5))?;
        db.execute("CREATE TABLE IF NOT EXISTS records (key TEXT PRIMARY KEY, body BLOB NOT NULL) WITHOUT ROWID", [])?;
        Ok(SqliteStore {
            db: Mutex::new(db),
            rev: AtomicU64::new(1),
            mtimes: Mutex::new(HashMap::new()),
        })
    }

    fn bump_key(&self, key: &str) {
        let rev = self.rev.fetch_add(1, Ordering::Relaxed) as u128;
        self.mtimes.lock().unwrap().insert(key.to_string(), rev);
    }

    fn clear_key(&self, key: &str) {
        self.mtimes.lock().unwrap().remove(key);
    }
}

/// Exclusive upper bound for an index-backed prefix range `key >= "{prefix}/" AND key < "{prefix}0"`.
/// `'/'` is ASCII 47 and `'0'` is ASCII 48, so no key starting with `"{prefix}/"` can be `>= "{prefix}0"`.
fn prefix_bounds(prefix: &str) -> (String, String) {
    (format!("{prefix}/"), format!("{prefix}0"))
}

impl Store for SqliteStore {
    fn read(&self, key: &str) -> anyhow::Result<Option<Vec<u8>>> {
        let db = self.db.lock().unwrap();
        Ok(db.query_row("SELECT body FROM records WHERE key = ?1", [key], |row| row.get(0)).optional()?)
    }

    fn write(&self, key: &str, bytes: &[u8]) -> anyhow::Result<()> {
        let db = self.db.lock().unwrap();
        db.execute(
            "INSERT INTO records (key, body) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET body = excluded.body",
            params![key, bytes],
        )?;
        drop(db);
        self.bump_key(key);
        Ok(())
    }

    fn append(&self, key: &str, line: &str) -> anyhow::Result<()> {
        let line = format!("{}\n", line.trim_end_matches('\n'));
        let db = self.db.lock().unwrap();
        db.execute(
            "INSERT INTO records (key, body) VALUES (?1, ?2) \
             ON CONFLICT(key) DO UPDATE SET body = CAST(body || excluded.body AS BLOB)",
            params![key, line.as_bytes()],
        )?;
        drop(db);
        self.bump_key(key);
        Ok(())
    }

    fn append_batch(&self, key: &str, lines: &[String]) -> anyhow::Result<()> {
        if lines.is_empty() {
            return Ok(());
        }
        let total: usize = lines.iter().map(|l| l.len() + 1).sum();
        let mut buf = String::with_capacity(total);
        for line in lines {
            buf.push_str(line.trim_end_matches('\n'));
            buf.push('\n');
        }
        let db = self.db.lock().unwrap();
        db.execute(
            "INSERT INTO records (key, body) VALUES (?1, ?2) \
             ON CONFLICT(key) DO UPDATE SET body = CAST(body || excluded.body AS BLOB)",
            params![key, buf.as_bytes()],
        )?;
        drop(db);
        self.bump_key(key);
        Ok(())
    }

    fn remove(&self, key: &str) -> anyhow::Result<()> {
        self.db.lock().unwrap().execute("DELETE FROM records WHERE key = ?1", [key])?;
        self.clear_key(key);
        Ok(())
    }

    fn remove_prefix(&self, prefix: &str) -> anyhow::Result<()> {
        let (start, end) = prefix_bounds(prefix);
        self.db.lock().unwrap().execute(
            "DELETE FROM records WHERE key = ?1 OR (key >= ?2 AND key < ?3)",
            params![prefix, start, end],
        )?;
        let mut mtimes = self.mtimes.lock().unwrap();
        mtimes.retain(|k, _| k != prefix && !k.starts_with(&start));
        Ok(())
    }

    fn list(&self, prefix: &str) -> anyhow::Result<Vec<String>> {
        let (start, end) = prefix_bounds(prefix);
        let db = self.db.lock().unwrap();
        let mut query = db.prepare("SELECT key FROM records WHERE key >= ?1 AND key < ?2 ORDER BY key")?;
        let keys = query.query_map(params![start, end], |row| row.get::<_, String>(0))?;
        let mut names: Vec<String> = Vec::new();
        for key in keys {
            let key = key?;
            let name = key[start.len()..].split('/').next().unwrap_or_default().to_string();
            if names.last() != Some(&name) {
                names.push(name);
            }
        }
        names.sort();
        names.dedup();
        Ok(names)
    }

    fn stat(&self, key: &str) -> Option<(u64, u128)> {
        let len: Option<i64> = {
            let db = self.db.lock().unwrap();
            db.query_row("SELECT length(body) FROM records WHERE key = ?1", [key], |row| row.get(0))
                .optional()
                .ok()?
        };
        match len {
            Some(n) => {
                let mtime = self.mtimes.lock().unwrap().get(key).copied().unwrap_or(0);
                Some((n.max(0) as u64, mtime))
            }
            None => Some((0, 0)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::Records;
    use std::sync::Arc;

    #[test]
    fn a_database_holds_the_same_records_as_files() {
        let path = std::env::temp_dir().join(format!("tm-sqlite-{}.db", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let records = Records::new(Arc::new(SqliteStore::open(&path).unwrap()));
        crate::store::tests::exercise(&records);
        // A second connection sees what the first one wrote.
        drop(records);
        let again = SqliteStore::open(&path).unwrap();
        assert!(again.read("runs/r1/events.jsonl").unwrap().is_some());
        again.append("runs/r2/ledger.jsonl", "{\"a\":1}").unwrap();
        again.append("runs/r2/ledger.jsonl", "{\"a\":2}").unwrap();
        assert_eq!(again.read("runs/r2/ledger.jsonl").unwrap().unwrap(), b"{\"a\":1}\n{\"a\":2}\n");
        assert_eq!(again.list("runs").unwrap(), vec!["r1".to_string(), "r2".to_string()]);
        for suffix in ["", "-wal", "-shm"] {
            let _ = std::fs::remove_file(format!("{}{suffix}", path.display()));
        }
    }
}

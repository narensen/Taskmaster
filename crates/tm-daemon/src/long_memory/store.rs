//! The records and the search over them, in one SQLite file.
//!
//! A record is one chat, one finished job, or one document. It is cut into passages of about a paragraph,
//! because a passage is what a bot gets to read. Every passage can be found by its words (FTS5) and, once
//! a local model has read it, by its meaning (a 512 number vector). What the person said in a long chat is
//! kept a second time on its own: "my commute takes 45 minutes" is lost between a bot's long answers. The numbers' signs alone, 64 bytes a
//! passage, stay in memory: a scan of those picks the few hundred whose full vectors are compared.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::{Mutex, RwLock};
use std::time::Duration;

use anyhow::{Context, Result};
use rusqlite::{Connection, OptionalExtension, params, params_from_iter};
use serde::Serialize;

pub const DIMS: usize = 512;
const WORDS: usize = DIMS / 64;
/// Characters in a passage: enough to understand it alone, few enough to hand over several.
const PASSAGE: usize = 900;
/// How many each way of searching puts forward.
const PUT_FORWARD: usize = 60;
/// Measured on 470 questions: what is meant counts more than which words were used.
const BY_WORDS: f32 = 0.4;

#[derive(Debug, Clone, Default)]
pub struct Entry {
    /// chat | job | file
    pub kind: String,
    /// The session's id, or the path of the file. One record per source.
    pub source: String,
    pub bot_id: String,
    pub bot_name: String,
    pub title: String,
    pub at: u64,
    pub text: String,
    /// What the person said in it, turn by turn.
    pub said: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct Hit {
    pub passage: i64,
    pub item: i64,
    pub kind: String,
    pub source: String,
    pub bot_id: String,
    pub bot_name: String,
    pub title: String,
    pub at: u64,
    pub text: String,
    /// The part of the question's words, weighed by how rare they are, that stand in it. 0 to 1.
    pub words: f32,
    /// How near its meaning is to the question's. 0 when nothing compared them.
    pub meaning: f32,
    /// It very likely belongs to the question, and is not only the nearest there was.
    pub sure: bool,
    #[serde(skip)]
    pub score: f32,
}

/// Measured with questions that have an answer and questions that have none. See `bench/memory`.
fn sure(words: f32, meaning: f32) -> bool {
    words >= 0.6 || meaning >= 0.5 || (words >= 0.35 && meaning >= 0.42)
}

#[derive(Debug, Clone, Default)]
pub struct Ask {
    pub query: String,
    pub vector: Option<Vec<f32>>,
    pub kind: Option<String>,
    pub bot: Option<String>,
    pub after: Option<u64>,
    pub before: Option<u64>,
    /// Records not to look in, such as the turns the bot already has in front of it.
    pub leave_out: HashSet<String>,
    pub limit: usize,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct Counts {
    pub chats: u64,
    pub jobs: u64,
    pub files: u64,
    pub passages: u64,
    /// Passages a local model has read.
    pub read: u64,
    pub bytes: u64,
    pub oldest: Option<u64>,
}

type Signs = [u64; WORDS];
/// A person's own turns are numbered from here. They have their own index: beside long answers, short
/// lines would win every place in a common one.
const OWN: i64 = 1 << 40;

pub struct Store {
    write: Mutex<Connection>,
    read: Mutex<Connection>,
    /// Loaded when the first question by meaning comes.
    signs: RwLock<Option<HashMap<i64, Signs>>>,
}

fn open(path: &Path) -> Result<Connection> {
    let db = Connection::open(path).with_context(|| format!("cannot open {}", path.display()))?;
    db.busy_timeout(Duration::from_secs(10))?;
    Ok(db)
}

impl Store {
    pub fn open(path: &Path) -> Result<Self> {
        let write = open(path)?;
        // Set before the first table: what is forgotten also leaves the file.
        write.pragma_update(None, "auto_vacuum", "INCREMENTAL")?;
        write.pragma_update(None, "secure_delete", "ON")?;
        // Some sticks cannot do WAL. The old way works there too, only slower.
        let _ = write.pragma_update(None, "journal_mode", "WAL");
        write.pragma_update(None, "synchronous", "NORMAL")?;
        write.execute_batch(
            "CREATE TABLE IF NOT EXISTS items (
                 id INTEGER PRIMARY KEY, kind TEXT NOT NULL, source TEXT NOT NULL, bot_id TEXT NOT NULL, bot_name TEXT NOT NULL,
                 title TEXT NOT NULL, at INTEGER NOT NULL, print TEXT NOT NULL, UNIQUE (kind, source));
             CREATE INDEX IF NOT EXISTS items_at ON items (at);
             CREATE TABLE IF NOT EXISTS passages (id INTEGER PRIMARY KEY, item INTEGER NOT NULL, n INTEGER NOT NULL, text TEXT NOT NULL);
             CREATE INDEX IF NOT EXISTS passages_item ON passages (item, n);
             CREATE VIRTUAL TABLE IF NOT EXISTS words USING fts5(title, text, content='', contentless_delete=1, tokenize='porter unicode61 remove_diacritics 2');
             CREATE VIRTUAL TABLE IF NOT EXISTS own_words USING fts5(title, text, content='', contentless_delete=1, tokenize='porter unicode61 remove_diacritics 2');
             CREATE VIRTUAL TABLE IF NOT EXISTS vocab USING fts5vocab(words, 'row');
             CREATE TABLE IF NOT EXISTS vectors (id INTEGER PRIMARY KEY, signs BLOB NOT NULL, full BLOB NOT NULL);
             CREATE TABLE IF NOT EXISTS unread (id INTEGER PRIMARY KEY);
             CREATE TABLE IF NOT EXISTS forgotten (kind TEXT NOT NULL, source TEXT NOT NULL, PRIMARY KEY (kind, source)) WITHOUT ROWID;
             CREATE TABLE IF NOT EXISTS meta (key TEXT PRIMARY KEY, value TEXT NOT NULL) WITHOUT ROWID;",
        )?;
        Ok(Self { write: Mutex::new(write), read: Mutex::new(open(path)?), signs: RwLock::new(None) })
    }

    pub fn meta(&self, key: &str) -> Option<String> {
        self.read.lock().unwrap().query_row("SELECT value FROM meta WHERE key = ?1", [key], |r| r.get(0)).optional().ok().flatten()
    }

    pub fn set_meta(&self, key: &str, value: &str) -> Result<()> {
        self.write.lock().unwrap().execute("INSERT INTO meta VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value = excluded.value", params![key, value])?;
        Ok(())
    }

    /// Put a record in, or its newer version in the old one's place. False when nothing changed, or when
    /// the person had it forgotten.
    pub fn keep(&self, e: &Entry) -> Result<bool> {
        let print = fingerprint(e);
        let mut db = self.write.lock().unwrap();
        let old: Option<(i64, String)> = db.query_row("SELECT id, print FROM items WHERE kind = ?1 AND source = ?2", [&e.kind, &e.source], |r| Ok((r.get(0)?, r.get(1)?))).optional()?;
        if let Some((id, was)) = &old
            && *was == print
        {
            // Saved again without a change.
            db.execute("UPDATE items SET at = ?2 WHERE id = ?1 AND at <> ?2", params![id, e.at])?;
            return Ok(false);
        }
        let gone: bool = db.query_row("SELECT EXISTS (SELECT 1 FROM forgotten WHERE kind = ?1 AND source = ?2)", [&e.kind, &e.source], |r| r.get(0))?;
        let since: u64 = db.query_row("SELECT value FROM meta WHERE key = 'since'", [], |r| r.get::<_, String>(0)).optional()?.and_then(|v| v.parse().ok()).unwrap_or(0);
        let passages = passages(&e.text);
        if gone || (e.kind != "file" && e.at < since) || passages.is_empty() {
            return Ok(false);
        }
        let tx = db.transaction()?;
        let mut dropped = Vec::new();
        if let Some((id, _)) = old {
            dropped = drop_passages(&tx, id)?;
            tx.execute("DELETE FROM items WHERE id = ?1", [id])?;
        }
        tx.execute(
            "INSERT INTO items (kind, source, bot_id, bot_name, title, at, print) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![e.kind, e.source, e.bot_id, e.bot_name, e.title, e.at, print],
        )?;
        let item = tx.last_insert_rowid();
        {
            let mut text = tx.prepare_cached("INSERT INTO passages (id, item, n, text) VALUES (?1, ?2, ?3, ?4)")?;
            let mut last = tx.prepare_cached("SELECT max(id) FROM passages WHERE id >= ?1 AND id < ?2")?;
            let mut next = |from: i64, to: i64| last.query_row([from, to], |r| r.get::<_, Option<i64>>(0)).map(|n| n.map_or(from + 1, |n| n + 1));
            let (mut record, mut turn) = (next(0, OWN)?, next(OWN, i64::MAX)?);
            let mut words = tx.prepare_cached("INSERT INTO words (rowid, title, text) VALUES (?1, ?2, ?3)")?;
            let mut own_words = tx.prepare_cached("INSERT INTO own_words (rowid, title, text) VALUES (?1, ?2, ?3)")?;
            let mut unread = tx.prepare_cached("INSERT INTO unread VALUES (?1)")?;
            let title = spaced(&e.title);
            // Below zero stand the person's own turns, so that the record itself reads on from 0.
            let own = e.said.iter().filter(|_| passages.len() > 1).flat_map(|t| self::passages(t)).enumerate().map(|(n, p)| (-1 - n as i64, p));
            for (n, p) in passages.iter().cloned().enumerate().map(|(n, p)| (n as i64, p)).chain(own.take(400)) {
                let p = &p;
                let (id, words) = if n < 0 { (&mut turn, &mut own_words) } else { (&mut record, &mut words) };
                text.execute(params![*id, item, n, p])?;
                words.execute(params![*id, title, spaced(p)])?;
                unread.execute([&*id])?;
                *id += 1;
            }
        }
        tx.commit()?;
        drop(db);
        self.drop_signs(&dropped);
        Ok(true)
    }

    fn drop_signs(&self, ids: &[i64]) {
        if let Some(signs) = self.signs.write().unwrap().as_mut() {
            ids.iter().for_each(|id| {
                signs.remove(id);
            });
        }
    }

    /// Take records out for good. They do not come back when the chat they came from is read again.
    pub fn forget(&self, which: &[(String, String)], for_good: bool) -> Result<usize> {
        let mut dropped = Vec::new();
        let mut count = 0;
        let mut db = self.write.lock().unwrap();
        let tx = db.transaction()?;
        for (kind, source) in which {
            if for_good {
                tx.execute("INSERT OR IGNORE INTO forgotten VALUES (?1, ?2)", [kind, source])?;
            }
            let Some(id) = tx.query_row("SELECT id FROM items WHERE kind = ?1 AND source = ?2", [kind, source], |r| r.get::<_, i64>(0)).optional()? else { continue };
            dropped.extend(drop_passages(&tx, id)?);
            count += tx.execute("DELETE FROM items WHERE id = ?1", [id])?;
        }
        tx.commit()?;
        if for_good && count > 0 {
            // The index only marks a word as gone. Rewriting it takes the word out.
            db.execute_batch("INSERT INTO words(words) VALUES ('optimize'); INSERT INTO own_words(own_words) VALUES ('optimize');")?;
        }
        let _ = db.execute_batch("PRAGMA incremental_vacuum; PRAGMA wal_checkpoint(TRUNCATE);");
        drop(db);
        self.drop_signs(&dropped);
        Ok(count)
    }

    pub fn forget_all(&self, now: u64) -> Result<()> {
        let db = self.write.lock().unwrap();
        db.execute_batch(
            "BEGIN; DELETE FROM passages; DELETE FROM items; DELETE FROM vectors; DELETE FROM unread; INSERT INTO words(words) VALUES ('delete-all'); INSERT INTO own_words(own_words) VALUES ('delete-all'); COMMIT;",
        )?;
        db.execute("INSERT INTO meta VALUES ('since', ?1) ON CONFLICT(key) DO UPDATE SET value = excluded.value", [now.to_string()])?;
        db.execute_batch("VACUUM; PRAGMA wal_checkpoint(TRUNCATE);")?;
        *self.signs.write().unwrap() = None;
        Ok(())
    }

    /// A folder is read again after all: what was forgotten in it may come back.
    pub fn allow_again(&self, folder: &str) -> Result<()> {
        let db = self.write.lock().unwrap();
        db.execute("DELETE FROM forgotten WHERE kind = 'file' AND substr(source, 1, length(?1)) = ?1", [folder])?;
        Ok(())
    }

    pub fn sources(&self, kind: &str) -> Result<Vec<String>> {
        let db = self.read.lock().unwrap();
        let mut all = db.prepare("SELECT source FROM items WHERE kind = ?1")?;
        let rows = all.query_map([kind], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
        Ok(rows)
    }

    pub fn dates(&self, kind: &str) -> Result<HashMap<String, u64>> {
        let db = self.read.lock().unwrap();
        let mut all = db.prepare("SELECT source, at FROM items WHERE kind = ?1")?;
        let rows = all.query_map([kind], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<rusqlite::Result<_>>()?;
        Ok(rows)
    }

    pub fn counts(&self) -> Result<Counts> {
        let db = self.read.lock().unwrap();
        let mut c = Counts::default();
        for (kind, n) in db.prepare_cached("SELECT kind, count(*) FROM items GROUP BY kind")?.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, u64>(1)?)))?.flatten() {
            match kind.as_str() {
                "chat" => c.chats = n,
                "job" => c.jobs = n,
                _ => c.files += n,
            }
        }
        c.passages = db.query_row("SELECT count(*) FROM passages", [], |r| r.get(0))?;
        c.read = db.query_row("SELECT count(*) FROM vectors", [], |r| r.get(0))?;
        c.oldest = db.query_row("SELECT min(at) FROM items", [], |r| r.get(0))?;
        c.bytes = size(&db)?;
        Ok(c)
    }

    pub fn bytes(&self) -> u64 {
        size(&self.read.lock().unwrap()).unwrap_or(0)
    }

    // ------------------------------------------------------------ meaning

    /// Passages no model has read yet, with the title they stand under.
    pub fn unread(&self, count: usize) -> Result<Vec<(i64, String, String)>> {
        let db = self.read.lock().unwrap();
        let mut q = db.prepare_cached("SELECT p.id, CASE WHEN p.n < 0 THEN '' ELSE i.title END, p.text FROM unread u JOIN passages p ON p.id = u.id JOIN items i ON i.id = p.item ORDER BY u.id DESC LIMIT ?1")?;
        let rows = q.query_map([count as i64], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?.collect::<rusqlite::Result<_>>()?;
        Ok(rows)
    }

    pub fn add_vectors(&self, model: &str, read: &[(i64, Vec<f32>)]) -> Result<()> {
        if self.meta("model").as_deref() != Some(model) {
            // Numbers of two models cannot be compared.
            self.write.lock().unwrap().execute_batch("BEGIN; DELETE FROM vectors; DELETE FROM unread; INSERT INTO unread SELECT id FROM passages; COMMIT;")?;
            self.set_meta("model", model)?;
            *self.signs.write().unwrap() = None;
        }
        let mut db = self.write.lock().unwrap();
        let tx = db.transaction()?;
        let mut kept = Vec::with_capacity(read.len());
        for (id, vector) in read {
            tx.execute("DELETE FROM unread WHERE id = ?1", [id])?;
            let Some(v) = shorten(vector) else { continue };
            let signs = signs_of(&v);
            // The passage may have been replaced while the model read it.
            let put = tx.execute(
                "INSERT OR REPLACE INTO vectors SELECT ?1, ?2, ?3 WHERE EXISTS (SELECT 1 FROM passages WHERE id = ?1)",
                params![id, signs.iter().flat_map(|w| w.to_le_bytes()).collect::<Vec<u8>>(), v.iter().map(|x| small(*x) as u8).collect::<Vec<u8>>()],
            )?;
            if put > 0 {
                kept.push((*id, signs));
            }
        }
        tx.commit()?;
        drop(db);
        if let Some(all) = self.signs.write().unwrap().as_mut() {
            all.extend(kept);
        }
        Ok(())
    }

    fn load_signs(&self) -> Result<()> {
        if self.signs.read().unwrap().is_some() {
            return Ok(());
        }
        // Held while reading, so a passage read by the model meanwhile is not lost.
        let mut slot = self.signs.write().unwrap();
        if slot.is_none() {
            let db = self.read.lock().unwrap();
            let mut all = HashMap::new();
            let mut q = db.prepare("SELECT id, signs FROM vectors")?;
            let mut rows = q.query([])?;
            while let Some(r) = rows.next()? {
                let blob = r.get_ref(1)?.as_blob()?;
                if blob.len() == WORDS * 8 {
                    all.insert(r.get(0)?, std::array::from_fn(|i| u64::from_le_bytes(blob[i * 8..i * 8 + 8].try_into().unwrap())));
                }
            }
            *slot = Some(all);
        }
        Ok(())
    }

    /// Question × passages, but only 64 bytes of each. Full vectors are read for the best few hundred.
    fn nearest(&self, query: &[f32], filtered: bool) -> Result<Vec<(i64, f32)>> {
        let Some(q) = shorten(query) else { return Ok(Vec::new()) };
        self.load_signs()?;
        let want = signs_of(&q);
        let mut near: [Vec<(u32, i64)>; 2] = Default::default();
        for (id, s) in self.signs.read().unwrap().iter().flatten() {
            near[usize::from(*id >= OWN)].push(((0..WORDS).map(|i| (s[i] ^ want[i]).count_ones()).sum(), *id));
        }
        for list in &mut near {
            let take = if filtered { 3000 } else { 400 };
            if list.len() > take {
                list.select_nth_unstable(take);
                list.truncate(take);
            }
        }
        let near = near.concat();
        let db = self.read.lock().unwrap();
        let mut full = db.prepare_cached("SELECT full FROM vectors WHERE id = ?1")?;
        let mut found = Vec::with_capacity(near.len());
        for (_, id) in near {
            let Some(v) = full.query_row([id], |r| r.get::<_, Vec<u8>>(0)).optional()? else { continue };
            let (mut dot, mut len) = (0f32, 0f32);
            for (a, b) in q.iter().zip(&v) {
                let b = f32::from(*b as i8);
                dot += a * b;
                len += b * b;
            }
            found.push((id, dot / len.sqrt().max(1e-6)));
        }
        found.sort_by(|a, b| b.1.total_cmp(&a.1));
        Ok(found)
    }

    // ------------------------------------------------------------ search

    pub fn search(&self, ask: &Ask) -> Result<Vec<Hit>> {
        let terms = terms(&ask.query);
        let filtered = ask.leave_out.len() > 50 || ask.kind.is_some() || ask.bot.is_some() || ask.after.is_some() || ask.before.is_some();
        let near = match &ask.vector {
            Some(v) => self.nearest(v, filtered)?,
            None => Vec::new(),
        };
        let db = self.read.lock().unwrap();
        let weights = weigh(&db, &terms)?;
        let mut by_words: Vec<i64> = Vec::new();

        if !terms.is_empty() {
            let mut only = String::new();
            let mut args: Vec<rusqlite::types::Value> = vec![terms.iter().map(|t| t.fts()).collect::<Vec<_>>().join(" OR ").into()];
            let wanted = [("i.kind =", ask.kind.clone().map(Into::into)), ("i.bot_id =", ask.bot.clone().map(Into::into)), ("i.at >=", ask.after.map(|t| (t as i64).into())), ("i.at <", ask.before.map(|t| (t as i64).into()))];
            for (clause, value) in wanted {
                if let Some(value) = value {
                    args.push(value);
                    only.push_str(&format!(" AND {clause} ?{}", args.len()));
                }
            }
            let join = |index: &str| if only.is_empty() { String::new() } else { format!(" JOIN passages p ON p.id = {index}.rowid JOIN items i ON i.id = p.item") };
            let most = if ask.leave_out.len() > 50 { 2000 } else { PUT_FORWARD * 3 };
            for index in ["words", "own_words"] {
                let mut q = db.prepare_cached(&format!("SELECT {index}.rowid FROM {index}{} WHERE {index} MATCH ?1{only} ORDER BY bm25({index}, 0.6, 1.0) LIMIT {most}", join(index)))?;
                for id in q.query_map(params_from_iter(&args), |r| r.get(0))? {
                    by_words.push(id?);
                }
            }
        }
        let meaning: HashMap<i64, f32> = near.iter().copied().collect();
        let mut row = db.prepare_cached(
            "SELECT p.id, p.item, i.kind, i.source, i.bot_id, i.bot_name, i.title, i.at, p.text FROM passages p JOIN items i ON i.id = p.item WHERE p.id = ?1",
        )?;
        let mut load = |id: i64| -> Result<Option<Hit>> {
            let hit = row
                .query_row([id], |r| {
                    let hit = Hit {
                        passage: r.get(0)?, item: r.get(1)?, kind: r.get(2)?, source: r.get(3)?, bot_id: r.get(4)?, bot_name: r.get(5)?, title: r.get(6)?, at: r.get(7)?, text: r.get(8)?,
                        ..Default::default()
                    };
                    Ok(hit)
                })
                .optional()?;
            Ok(hit.filter(|h| {
                ask.kind.as_ref().is_none_or(|k| *k == h.kind)
                    && ask.bot.as_ref().is_none_or(|b| *b == h.bot_id)
                    && ask.after.is_none_or(|t| h.at >= t)
                    && ask.before.is_none_or(|t| h.at < t)
                    && !ask.leave_out.contains(&h.source)
            }))
        };
        // Four lists: whole records and the person's own turns, each by words and by meaning. In a list a
        // record counts once, at its best place, and the places add up: lists that agree beat one.
        let mut hits: HashMap<i64, Hit> = HashMap::new();
        let mut items: HashMap<i64, f32> = HashMap::new();
        for (list, weight) in [(by_words, BY_WORDS), (near.iter().map(|n| n.0).collect(), 1.0)] {
            let mut seen: [HashSet<i64>; 2] = Default::default();
            for id in list {
                let seen = &mut seen[usize::from(id >= OWN)];
                if seen.len() >= PUT_FORWARD {
                    continue;
                }
                let Some(hit) = load(id)?.filter(|h| !seen.contains(&h.item)) else { continue };
                let worth = weight / (20.0 + seen.len() as f32);
                seen.insert(hit.item);
                *items.entry(hit.item).or_default() += worth;
                hits.entry(id).or_insert(hit).score += worth;
            }
        }
        drop(row);
        drop(db);
        let total: f32 = weights.iter().sum();
        // Of each record the passage that did most for it, and of the person's turns in it the same.
        let mut best: HashMap<(i64, bool), Hit> = HashMap::new();
        for hit in hits.into_values() {
            let place = best.entry((hit.item, hit.passage >= OWN)).or_insert_with(|| hit.clone());
            if (hit.score, hit.passage) > (place.score, place.passage) {
                *place = hit;
            }
        }
        let turns: Vec<i64> = best.keys().filter(|(item, own)| *own && best.contains_key(&(*item, false))).map(|k| k.0).collect();
        for item in turns {
            let turn = best.remove(&(item, true)).unwrap();
            let whole = best.get_mut(&(item, false)).unwrap();
            if !whole.text.contains(turn.text.as_str()) {
                whole.text = format!("Person: {}\n…\n{}", turn.text, whole.text);
            }
            let near = |h: &Hit| meaning.get(&h.passage).copied().unwrap_or(0.0);
            if near(&turn) > near(whole) {
                whole.passage = turn.passage;
            }
        }
        let mut found: Vec<Hit> = best
            .into_values()
            .map(|mut h| {
                let text = Stems::of(&format!("{}\n{}", h.title, h.text));
                h.words = if total > 0.0 { terms.iter().zip(&weights).filter(|(t, _)| text.has(t)).map(|(_, w)| w).sum::<f32>() / total } else { 0.0 };
                h.meaning = meaning.get(&h.passage).copied().unwrap_or(0.0);
                h.sure = sure(h.words, h.meaning);
                // How much of the question it answers settles what is close.
                h.score = items[&h.item] + 0.01 * h.words;
                h
            })
            .collect();
        found.sort_by(|a, b| b.score.total_cmp(&a.score).then(b.at.cmp(&a.at)));
        // A routine writes the same thing every day. One of them is enough.
        let mut said: HashSet<String> = HashSet::new();
        found.retain(|h| said.insert(h.text.chars().filter(|c| c.is_alphabetic()).take(240).collect()));
        found.truncate(ask.limit.max(1));
        Ok(found)
    }

    /// The newest records, for a person who looks without a question.
    pub fn newest(&self, kind: Option<&str>, before: Option<u64>, limit: usize) -> Result<Vec<Hit>> {
        let db = self.read.lock().unwrap();
        let mut q = db.prepare_cached(
            "SELECT p.id, i.id, i.kind, i.source, i.bot_id, i.bot_name, i.title, i.at, p.text FROM items i JOIN passages p ON p.item = i.id AND p.n = 0
             WHERE (?1 IS NULL OR i.kind = ?1) AND i.at < ?2 ORDER BY i.at DESC LIMIT ?3",
        )?;
        let rows = q
            .query_map(params![kind, before.unwrap_or(i64::MAX as u64) as i64, limit as i64], |r| {
                Ok(Hit { passage: r.get(0)?, item: r.get(1)?, kind: r.get(2)?, source: r.get(3)?, bot_id: r.get(4)?, bot_name: r.get(5)?, title: r.get(6)?, at: r.get(7)?, text: r.get(8)?, ..Default::default() })
            })?
            .collect::<rusqlite::Result<_>>()?;
        Ok(rows)
    }

    /// A record with all its passages, or the few around one of them.
    pub fn item(&self, id: i64, around: Option<i64>) -> Result<Option<(Hit, Vec<String>)>> {
        let db = self.read.lock().unwrap();
        let Some(head) = db
            .query_row("SELECT id, kind, source, bot_id, bot_name, title, at FROM items WHERE id = ?1", [id], |r| {
                Ok(Hit { item: r.get(0)?, kind: r.get(1)?, source: r.get(2)?, bot_id: r.get(3)?, bot_name: r.get(4)?, title: r.get(5)?, at: r.get(6)?, ..Default::default() })
            })
            .optional()?
        else {
            return Ok(None);
        };
        let middle: Option<i64> = match around {
            // One of the person's turns is found again in the record by how it begins.
            Some(p) => db
                .query_row(
                    "SELECT (SELECT w.n FROM passages w WHERE w.item = p.item AND w.n >= 0 AND (w.id = p.id OR (p.n < 0 AND instr(w.text, substr(p.text, 1, 60)) > 0)) ORDER BY w.n LIMIT 1)
                     FROM passages p WHERE p.id = ?1 AND p.item = ?2",
                    [p, id],
                    |r| r.get(0),
                )
                .optional()?
                .flatten(),
            None => None,
        };
        let (from, to) = middle.map_or((0, i64::MAX), |n| ((n - 2).max(0), n + 2));
        let mut q = db.prepare_cached("SELECT text FROM passages WHERE item = ?1 AND n BETWEEN ?2 AND ?3 ORDER BY n LIMIT 200")?;
        let texts = q.query_map([id, from, to], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
        Ok(Some((head, texts)))
    }

    pub fn source_of(&self, id: i64) -> Option<(String, String)> {
        self.read.lock().unwrap().query_row("SELECT kind, source FROM items WHERE id = ?1", [id], |r| Ok((r.get(0)?, r.get(1)?))).optional().ok().flatten()
    }

    /// A whole copy, for a new place.
    pub fn copy_to(&self, path: &Path) -> Result<()> {
        self.write.lock().unwrap().execute("VACUUM INTO ?1", [path.to_string_lossy()])?;
        Ok(())
    }
}

fn size(db: &Connection) -> Result<u64> {
    let pages: u64 = db.query_row("PRAGMA page_count", [], |r| r.get(0))?;
    let page: u64 = db.query_row("PRAGMA page_size", [], |r| r.get(0))?;
    Ok(pages * page)
}

fn drop_passages(db: &Connection, item: i64) -> Result<Vec<i64>> {
    let ids: Vec<i64> = db.prepare_cached("SELECT id FROM passages WHERE item = ?1")?.query_map([item], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
    for id in &ids {
        db.prepare_cached(if *id < OWN { "DELETE FROM words WHERE rowid = ?1" } else { "DELETE FROM own_words WHERE rowid = ?1" })?.execute([id])?;
        db.prepare_cached("DELETE FROM vectors WHERE id = ?1")?.execute([id])?;
        db.prepare_cached("DELETE FROM unread WHERE id = ?1")?.execute([id])?;
    }
    db.execute("DELETE FROM passages WHERE item = ?1", [item])?;
    Ok(ids)
}

fn fingerprint(e: &Entry) -> String {
    use sha2::{Digest, Sha256};
    let mut h = Sha256::new();
    for part in [&e.title, &e.bot_name, &e.text] {
        h.update(part.as_bytes());
        h.update([0]);
    }
    h.finalize()[..12].iter().map(|b| format!("{b:02x}")).collect()
}

// ---------------------------------------------------------------- numbers

fn shorten(v: &[f32]) -> Option<Vec<f32>> {
    if v.len() < DIMS {
        return None;
    }
    let len = v[..DIMS].iter().map(|x| x * x).sum::<f32>().sqrt();
    (len > 1e-6).then(|| v[..DIMS].iter().map(|x| x / len).collect())
}

fn signs_of(v: &[f32]) -> Signs {
    let mut out = [0; WORDS];
    for (i, x) in v.iter().enumerate() {
        out[i / 64] |= u64::from(*x > 0.0) << (i % 64);
    }
    out
}

/// A unit vector of 512 numbers rarely has one above a quarter.
fn small(x: f32) -> i8 {
    (x * 508.0).round().clamp(-127.0, 127.0) as i8
}

// ---------------------------------------------------------------- words

/// Written without spaces between the words, so a word cannot be cut out. Every character counts as one.
fn unspaced(c: char) -> bool {
    matches!(c as u32, 0x0E00..=0x0EFF | 0x1000..=0x109F | 0x1780..=0x17FF | 0x3040..=0x30FF | 0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xF900..=0xFAFF | 0x20000..=0x2FA1F)
}

fn spaced(text: &str) -> std::borrow::Cow<'_, str> {
    if !text.chars().any(unspaced) {
        return text.into();
    }
    let mut out = String::with_capacity(text.len() * 2);
    for c in text.chars() {
        if unspaced(c) {
            out.push(' ');
            out.push(c);
            out.push(' ');
        } else {
            out.push(c);
        }
    }
    out.into()
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct Term(Vec<String>);

impl Term {
    fn fts(&self) -> String {
        format!("\"{}\"", self.0.join(" "))
    }
}

const COMMON: &[&str] = &[
    "a", "about", "after", "again", "all", "also", "am", "an", "and", "any", "are", "as", "at", "be", "been", "before", "but", "by", "can", "could", "did", "do", "does", "for", "from", "get", "give", "had", "has",
    "have", "he", "her", "him", "his", "how", "i", "if", "in", "is", "it", "its", "just", "know", "let", "like", "me", "my", "of", "on", "or", "our", "please", "remember", "remind", "said", "say", "she", "should",
    "so", "some", "tell", "that", "the", "their", "them", "then", "there", "these", "they", "this", "those", "to", "told", "up", "us", "was", "we", "were", "what", "when", "where", "which", "who", "whose", "why", "will",
    "with", "would", "you", "your",
];

/// The words worth looking for. All of them when there is nothing but common ones.
fn terms(query: &str) -> Vec<Term> {
    let mut words: Vec<Term> = Vec::new();
    let mut common: Vec<Term> = Vec::new();
    for word in query.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).take(64) {
        let chars: Vec<char> = word.chars().collect();
        if chars.iter().any(|c| unspaced(*c)) {
            // Two characters side by side say more than either.
            let two: Vec<Term> = chars.windows(2).map(|w| Term(w.iter().map(char::to_string).collect())).collect();
            words.extend(if two.is_empty() { vec![Term(vec![word.into()])] } else { two });
            continue;
        }
        let low = word.to_lowercase();
        // The rest of "what's" and "didn't".
        if low.len() == 1 && !low.as_bytes()[0].is_ascii_digit() {
            continue;
        }
        if COMMON.contains(&low.as_str()) { common.push(Term(vec![low])) } else { words.push(Term(vec![low])) }
    }
    if words.is_empty() {
        words = common;
    }
    let mut seen = HashSet::new();
    words.retain(|t| seen.insert(t.clone()));
    words.truncate(24);
    words
}

pub fn has_question(query: &str) -> bool {
    query.split(|c: char| !c.is_alphanumeric()).filter(|w| w.chars().count() > 1 && !COMMON.contains(&w.to_lowercase().as_str())).count() >= 2 || query.chars().filter(|c| unspaced(*c)).count() >= 4
}

/// How rare each word is. A name says more than "meeting".
fn weigh(db: &Connection, terms: &[Term]) -> Result<Vec<f32>> {
    let all: f32 = db.query_row("SELECT max(id) FROM passages", [], |r| r.get::<_, Option<f64>>(0))?.unwrap_or(1.0) as f32;
    let mut count = db.prepare_cached("SELECT doc FROM vocab WHERE term = ?1")?;
    terms
        .iter()
        .map(|t| {
            let mut fewest = all;
            for word in &t.0 {
                let n: Option<f64> = count.query_row([stem(word)], |r| r.get(0)).optional()?;
                fewest = fewest.min(n.unwrap_or(0.0) as f32);
            }
            Ok((1.0 + (all + 1.0) / (fewest + 1.0)).ln())
        })
        .collect()
}

/// Which words a passage has, cut the same way on both sides. Not the index's own cut, only near it.
struct Stems {
    words: HashSet<String>,
    text: String,
}

impl Stems {
    fn of(text: &str) -> Self {
        let words = text.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).map(|w| stem(&w.to_lowercase())).collect();
        Self { words, text: if text.chars().any(unspaced) { text.to_string() } else { String::new() } }
    }

    fn has(&self, t: &Term) -> bool {
        match t.0.as_slice() {
            [one] if !one.chars().any(unspaced) => self.words.contains(&stem(one)),
            several => self.text.contains(&several.concat()),
        }
    }
}

fn plain(c: char) -> char {
    match c {
        'à'..='å' | 'ā' | 'ă' | 'ą' => 'a',
        'ç' | 'ć' | 'č' => 'c',
        'è'..='ë' | 'ē' | 'ę' | 'ě' => 'e',
        'ì'..='ï' | 'ī' => 'i',
        'ñ' | 'ń' | 'ň' => 'n',
        'ò'..='ö' | 'ō' | 'ő' => 'o',
        'ù'..='ü' | 'ū' | 'ů' | 'ű' => 'u',
        'ý' | 'ÿ' => 'y',
        'ś' | 'š' => 's',
        'ź' | 'ż' | 'ž' => 'z',
        c => c,
    }
}

fn stem(word: &str) -> String {
    let mut w: String = word.chars().map(plain).collect();
    if !w.is_ascii() || w.len() < 4 || w.bytes().any(|b| b.is_ascii_digit()) {
        return w;
    }
    for (end, put) in [("sses", "ss"), ("ies", "i"), ("ing", ""), ("ed", ""), ("s", "")] {
        if let Some(rest) = w.strip_suffix(end)
            && rest.len() >= 3
            && !(end == "s" && (rest.ends_with('s') || rest.ends_with('u')))
        {
            w = format!("{rest}{put}");
            break;
        }
    }
    let b = w.as_bytes();
    if b.len() > 3 && b[b.len() - 1] == b[b.len() - 2] && !matches!(b[b.len() - 1], b'l' | b's' | b'z') {
        w.pop();
    }
    if w.len() > 3 && w.ends_with('e') {
        w.pop();
    }
    if w.len() > 2 && w.ends_with('y') {
        w.pop();
        w.push('i');
    }
    w
}

/// Cut at an empty line, else at a line, else after a sentence, else between words. Each passage starts
/// with the end of the one before it, so nothing is lost in the cut.
fn passages(text: &str) -> Vec<String> {
    let chars: Vec<char> = text.trim().chars().collect();
    let mut out = Vec::new();
    let mut from = 0;
    while from < chars.len() {
        let mut to = (from + PASSAGE).min(chars.len());
        // A short rest goes along.
        if chars.len() - from <= PASSAGE + PASSAGE / 4 {
            to = chars.len();
        } else {
            let half = from + PASSAGE / 2;
            let last = |ok: &dyn Fn(usize) -> bool| (half..to).rev().find(|i| ok(*i)).map(|i| i + 1);
            to = last(&|i| chars[i] == '\n' && chars[i - 1] == '\n')
                .or_else(|| last(&|i| chars[i] == '\n'))
                .or_else(|| last(&|i| matches!(chars[i], '。' | '！' | '？') || (chars[i].is_whitespace() && matches!(chars[i - 1], '.' | '!' | '?'))))
                .or_else(|| last(&|i| chars[i].is_whitespace()))
                .unwrap_or(to);
        }
        let piece: String = chars[from..to].iter().collect();
        if piece.chars().any(char::is_alphanumeric) {
            out.push(piece.trim().to_string());
        }
        if to == chars.len() {
            break;
        }
        let back = to.saturating_sub(PASSAGE / 8).max(from + 1);
        from = (back..to).find(|i| chars[*i].is_whitespace()).map_or(to, |i| i + 1);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store() -> (Store, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!("tm-long-{}", crate::secret::random_hex(6).unwrap()));
        std::fs::create_dir_all(&dir).unwrap();
        (Store::open(&dir.join("memory.db")).unwrap(), dir)
    }

    fn chat(source: &str, at: u64, text: &str) -> Entry {
        Entry { kind: "chat".into(), source: source.into(), bot_id: "nova".into(), bot_name: "Nova".into(), title: text.chars().take(40).collect(), at, text: text.into(), said: Vec::new() }
    }

    fn find(s: &Store, query: &str) -> Vec<Hit> {
        s.search(&Ask { query: query.into(), limit: 5, ..Default::default() }).unwrap()
    }

    #[test]
    fn a_fact_is_found_by_its_words_and_says_where_it_is_from() {
        let (s, dir) = store();
        for n in 0..300 {
            s.keep(&chat(&format!("c{n}"), n, &format!("Reminder {n}: book the meeting room and order lunch"))).unwrap();
        }
        s.keep(&chat("dentist", 5000, "User: the dentist is Dr. Okafor on Hill Street\nNova: Noted.")).unwrap();
        let hits = find(&s, "who's my dentist?");
        assert_eq!((hits[0].source.as_str(), hits[0].at, hits[0].words), ("dentist", 5000, 1.0));
        assert!(find(&s, "submarine").is_empty());
        // Said again every day, shown once.
        assert_eq!(find(&s, "order lunch").len(), 1);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_changed_record_replaces_the_old_and_a_forgotten_one_stays_away() {
        let (s, dir) = store();
        assert!(s.keep(&chat("a", 1, "The gate code word is walnut")).unwrap());
        assert!(!s.keep(&chat("a", 1, "The gate code word is walnut")).unwrap());
        assert!(s.keep(&chat("a", 1, "The gate code word is chestnut")).unwrap());
        assert!(find(&s, "walnut").is_empty());
        assert_eq!(find(&s, "chestnut").len(), 1);
        assert_eq!(s.forget(&[("chat".into(), "a".into())], true).unwrap(), 1);
        assert!(!s.keep(&chat("a", 1, "The gate code word is chestnut")).unwrap());
        assert!(find(&s, "chestnut").is_empty());
        let file = std::fs::read(dir.join("memory.db")).unwrap();
        assert!(!file.windows(8).any(|w| w == b"chestnut"), "what is forgotten must leave the file");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn after_forgetting_all_only_newer_things_are_kept() {
        let (s, dir) = store();
        s.keep(&chat("old", 10, "An old story about lighthouses")).unwrap();
        s.forget_all(100).unwrap();
        assert!(!s.keep(&chat("old", 10, "An old story about lighthouses")).unwrap());
        assert!(s.keep(&chat("new", 101, "A new story about lighthouses")).unwrap());
        assert_eq!(find(&s, "lighthouse").len(), 1);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn time_bot_and_kind_narrow_a_search() {
        let (s, dir) = store();
        s.keep(&chat("a", 100, "We chose the blue tiles")).unwrap();
        s.keep(&chat("b", 200, "We chose the green tiles")).unwrap();
        let ask = |f: fn(&mut Ask)| {
            let mut a = Ask { query: "tiles".into(), limit: 5, ..Default::default() };
            f(&mut a);
            s.search(&a).unwrap().into_iter().map(|h| h.source).collect::<Vec<_>>()
        };
        assert_eq!(ask(|a| a.after = Some(150)), ["b"]);
        assert_eq!(ask(|a| a.before = Some(150)), ["a"]);
        assert_eq!(ask(|a| a.leave_out = ["b".to_string()].into()), ["a"]);
        assert!(ask(|a| a.kind = Some("file".into())).is_empty());
        assert!(ask(|a| a.bot = Some("other".into())).is_empty());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn meaning_finds_what_shares_no_word() {
        let (s, dir) = store();
        s.keep(&chat("car", 1, "The vehicle needs new brakes")).unwrap();
        s.keep(&chat("cake", 2, "Grandmother bakes with almonds")).unwrap();
        let toward = |axis: usize| (0..768).map(|i| if i % 7 == axis { 1.0 } else { 0.05 }).collect::<Vec<f32>>();
        let read: Vec<_> = s.unread(10).unwrap().into_iter().map(|(id, _, text)| (id, toward(usize::from(text.contains("almonds"))))).collect();
        s.add_vectors("m", &read).unwrap();
        let hits = s.search(&Ask { query: "automobile repair".into(), vector: Some(toward(0)), limit: 1, ..Default::default() }).unwrap();
        assert_eq!(hits[0].source, "car");
        assert!(hits[0].meaning > 0.95 && hits[0].words == 0.0);
        assert!(s.unread(10).unwrap().is_empty());
        // Another model reads everything again.
        s.add_vectors("other", &read[..1]).unwrap();
        assert_eq!(s.unread(10).unwrap().len(), 1);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn languages_without_spaces_are_found_too() {
        let (s, dir) = store();
        s.keep(&chat("jp", 1, "会議は東京駅の近くで行います")).unwrap();
        s.keep(&chat("jp2", 2, "明日は雨が降るでしょう")).unwrap();
        assert_eq!(find(&s, "東京駅")[0].source, "jp");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn what_a_person_mentions_in_a_long_chat_is_found_on_its_own() {
        let (s, dir) = store();
        let answer = "Here are many books to listen to, each with a long description of what it is about. ".repeat(40);
        let mine = "I listen to audiobooks on my commute, which takes 45 minutes each way.";
        s.keep(&Entry { said: vec![mine.into()], ..chat("books", 1, &format!("Person: Which books?\n\nNova: {answer}\n\nPerson: {mine}\n\nNova: {answer}")) }).unwrap();
        let hits = find(&s, "how long is my commute");
        assert!(hits.len() == 1 && hits[0].text.contains(mine), "{hits:?}");
        // The record itself does not say it twice, and opens at the right place.
        let (_, all) = s.item(hits[0].item, None).unwrap().unwrap();
        assert!(!all.contains(&mine.to_string()));
        let (_, around) = s.item(hits[0].item, Some(hits[0].passage)).unwrap().unwrap();
        assert!(around.len() < all.len() && around.iter().any(|t| t.contains("45 minutes")));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn long_text_is_cut_without_losing_a_word() {
        let text = (0..900).map(|n| format!("word{n}{}", if n % 11 == 0 { "." } else { "" })).collect::<Vec<_>>().join(" ");
        let cut = passages(&text);
        assert!(cut.len() > 5 && cut.iter().all(|p| p.chars().count() <= PASSAGE + PASSAGE / 4));
        for n in 0..900 {
            assert!(cut.iter().any(|p| p.split([' ', '.']).any(|w| w == format!("word{n}"))), "word{n} is lost");
        }
        assert!(passages(" \n — \n").is_empty());
        // No space to cut at.
        assert_eq!(passages(&"x".repeat(5000)).concat().len(), 5000);
    }
}

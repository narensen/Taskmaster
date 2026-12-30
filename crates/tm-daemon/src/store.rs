//! Where the daemon keeps what it must not lose.
//!
//! [`Store`] is five operations on named records. [`FileStore`] keeps them as files under
//! `.taskmaster/` in the project, which is the only implementation today. A database is a
//! second implementation of the same trait: nothing above this file opens a path.
//!
//! [`Records`] is the typed view the rest of the daemon uses. The key layout is:
//!
//! ```text
//! runs/<id>/events.jsonl    the run. Replaying it rebuilds the state
//! runs/<id>/changes.jsonl   what was committed, and by which model
//! runs/<id>/ledger.jsonl    what every agent call cost
//! runs/<id>/inflight.json   commands started but not finished
//! runs/<id>/meta.json       settings a resumed run keeps: parallelism, branch, template
//! runs/<id>/request.json    how the run was asked for, so it can be approved later
//! runs/<id>/status.json     the outcome and the totals
//! runs/<id>/state.json      per-run & per-unit resume checkpoint (status, worktree, branch, session, last tool result)
//! runs/<id>/merged/<page>   a page merged but not yet recorded in the event log
//! errorography.json         recurring mistakes, per model
//! citations.json            the Dictionary hashes each page was built against
//! evals/<id>.json           Taskmaster against one model
//! reviews/jobs/<id>.json    reviews started through the API
//! devices.json              hashes of the tokens issued to paired devices
//! ```

use std::collections::HashMap;
use std::fs;
use std::io::{Read as _, Seek as _, SeekFrom, Write as _};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use anyhow::{Context, bail};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tm_core::{Book, ChangeEntry, Citations, Command, Event, LedgerEntry, Plan};

use crate::RunRequest;

pub trait Store: Send + Sync {
    /// `None` when nothing is stored under `key`.
    fn read(&self, key: &str) -> anyhow::Result<Option<Vec<u8>>>;
    /// Read only bytes added after `offset`, returning `(total_len, tail_bytes)`.
    /// When the record shrank (`total_len < offset`), reads the whole record from 0.
    fn read_from(&self, key: &str, offset: u64) -> anyhow::Result<Option<(u64, Vec<u8>)>> {
        let Some(bytes) = self.read(key)? else {
            return Ok(None);
        };
        let len = bytes.len() as u64;
        if len < offset {
            return Ok(Some((len, bytes)));
        }
        let start = offset as usize;
        if start >= bytes.len() {
            return Ok(Some((len, Vec::new())));
        }
        Ok(Some((len, bytes[start..].to_vec())))
    }
    /// `len` bytes from `offset`, or fewer at the end of the record.
    fn read_range(&self, key: &str, offset: u64, len: usize) -> anyhow::Result<Option<Vec<u8>>> {
        Ok(self.read_from(key, offset)?.map(|(total, mut bytes)| {
            if total < offset {
                return Vec::new();
            }
            bytes.truncate(len);
            bytes
        }))
    }
    /// Replace the record. A reader sees the old bytes or the new ones, never a mix.
    fn write(&self, key: &str, bytes: &[u8]) -> anyhow::Result<()>;
    /// Add one line to a record that is a list of lines.
    fn append(&self, key: &str, line: &str) -> anyhow::Result<()>;
    /// Add several lines to a record in one write when supported.
    fn append_batch(&self, key: &str, lines: &[String]) -> anyhow::Result<()> {
        for line in lines {
            self.append(key, line)?;
        }
        Ok(())
    }
    /// Open a persistent append handle for a buffered per-run writer, when supported.
    fn open_append(&self, _key: &str) -> anyhow::Result<Option<Box<dyn std::io::Write + Send>>> {
        Ok(None)
    }
    /// Removing a record that does not exist is not an error.
    fn remove(&self, key: &str) -> anyhow::Result<()>;
    /// Remove a prefix (all records under `prefix/...` and `prefix` itself).
    fn remove_prefix(&self, prefix: &str) -> anyhow::Result<()> {
        for name in self.list(prefix)? {
            let child = format!("{prefix}/{name}");
            let _ = self.remove(&child);
        }
        let _ = self.remove(prefix);
        Ok(())
    }
    /// The names directly under `prefix`, sorted.
    fn list(&self, prefix: &str) -> anyhow::Result<Vec<String>>;
    /// Lightweight `(byte_len, mtime_nanos)` fingerprint for cache validation without reading bytes.
    /// Returns `None` when the store does not support metadata stats.
    fn stat(&self, _key: &str) -> Option<(u64, u128)> {
        None
    }
}

/// Records as files under one directory.
pub struct FileStore {
    root: PathBuf,
}

impl FileStore {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        FileStore { root: root.into() }
    }

    /// The store every project has: `.taskmaster/` inside it.
    pub fn in_project(project: &Path) -> Self {
        FileStore::new(project.join(".taskmaster"))
    }

    fn path(&self, key: &str) -> anyhow::Result<PathBuf> {
        let rel = Path::new(key);
        let safe = !key.is_empty() && rel.components().all(|c| matches!(c, Component::Normal(_)));
        if !safe {
            bail!("`{key}` is not a record name");
        }
        Ok(self.root.join(rel))
    }
}

impl Store for FileStore {
    fn read(&self, key: &str) -> anyhow::Result<Option<Vec<u8>>> {
        let path = self.path(key)?;
        match fs::read(&path) {
            Ok(bytes) => Ok(Some(bytes)),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(err) => Err(err).with_context(|| format!("cannot read {}", path.display())),
        }
    }

    fn read_from(&self, key: &str, offset: u64) -> anyhow::Result<Option<(u64, Vec<u8>)>> {
        let path = self.path(key)?;
        let mut file = match fs::File::open(&path) {
            Ok(file) => file,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(err) => return Err(err).with_context(|| format!("cannot open {}", path.display())),
        };
        let len = file.metadata().with_context(|| format!("cannot stat {}", path.display()))?.len();
        if len == offset {
            return Ok(Some((len, Vec::new())));
        }
        let start = if len < offset { 0 } else { offset };
        if start > 0 {
            file.seek(SeekFrom::Start(start))
                .with_context(|| format!("cannot seek {}", path.display()))?;
        }
        let mut buf = Vec::with_capacity((len.saturating_sub(start)) as usize);
        file.read_to_end(&mut buf)
            .with_context(|| format!("cannot read {}", path.display()))?;
        let end_len = start + buf.len() as u64;
        Ok(Some((end_len, buf)))
    }

    fn read_range(&self, key: &str, offset: u64, len: usize) -> anyhow::Result<Option<Vec<u8>>> {
        let path = self.path(key)?;
        let mut file = match fs::File::open(&path) {
            Ok(file) => file,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(err) => return Err(err).with_context(|| format!("cannot open {}", path.display())),
        };
        file.seek(SeekFrom::Start(offset)).with_context(|| format!("cannot seek {}", path.display()))?;
        let mut buf = Vec::with_capacity(len);
        file.take(len as u64).read_to_end(&mut buf).with_context(|| format!("cannot read {}", path.display()))?;
        Ok(Some(buf))
    }

    fn write(&self, key: &str, bytes: &[u8]) -> anyhow::Result<()> {
        let path = self.path(key)?;
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let tmp = path.with_extension("tmp");
        fs::write(&tmp, bytes).with_context(|| format!("cannot write {}", tmp.display()))?;
        fs::rename(&tmp, &path).with_context(|| format!("cannot write {}", path.display()))?;
        Ok(())
    }

    fn append(&self, key: &str, line: &str) -> anyhow::Result<()> {
        let path = self.path(key)?;
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let mut file = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
            .with_context(|| format!("cannot open {}", path.display()))?;
        // One write call, so a line is not interleaved with another writer's line.
        file.write_all(format!("{}\n", line.trim_end_matches('\n')).as_bytes())?;
        Ok(())
    }

    fn append_batch(&self, key: &str, lines: &[String]) -> anyhow::Result<()> {
        if lines.is_empty() {
            return Ok(());
        }
        let path = self.path(key)?;
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let mut file = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
            .with_context(|| format!("cannot open {}", path.display()))?;
        let total: usize = lines.iter().map(|l| l.len() + 1).sum();
        let mut buf = String::with_capacity(total);
        for line in lines {
            buf.push_str(line.trim_end_matches('\n'));
            buf.push('\n');
        }
        file.write_all(buf.as_bytes())?;
        Ok(())
    }

    fn open_append(&self, key: &str) -> anyhow::Result<Option<Box<dyn std::io::Write + Send>>> {
        let path = self.path(key)?;
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let file = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
            .with_context(|| format!("cannot open {}", path.display()))?;
        Ok(Some(Box::new(file)))
    }

    fn remove(&self, key: &str) -> anyhow::Result<()> {
        let path = self.path(key)?;
        match fs::remove_file(&path) {
            Ok(()) => Ok(()),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(err) => Err(err).with_context(|| format!("cannot remove {}", path.display())),
        }
    }

    fn remove_prefix(&self, prefix: &str) -> anyhow::Result<()> {
        let dir = self.path(prefix)?;
        match fs::remove_dir_all(&dir) {
            Ok(()) => Ok(()),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(err) => Err(err).with_context(|| format!("cannot remove {}", dir.display())),
        }
    }

    fn list(&self, prefix: &str) -> anyhow::Result<Vec<String>> {
        let dir = self.path(prefix)?;
        let Ok(read) = fs::read_dir(&dir) else { return Ok(Vec::new()) };
        let mut names: Vec<String> =
            read.flatten().map(|entry| entry.file_name().to_string_lossy().into_owned()).collect();
        names.sort();
        Ok(names)
    }

    fn stat(&self, key: &str) -> Option<(u64, u128)> {
        let path = self.path(key).ok()?;
        match fs::metadata(&path) {
            Ok(meta) => {
                let mtime = meta
                    .modified()
                    .ok()
                    .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                    .map(|d| d.as_nanos())
                    .unwrap_or(0);
                Some((meta.len(), mtime))
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Some((0, 0)),
            Err(_) => None,
        }
    }
}

/// Settings fixed when a run starts.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Meta {
    pub parallel: usize,
    /// The branch the run builds on. `None` builds in the project's own working tree,
    /// which is what a repository with no commit yet has to do.
    #[serde(default)]
    pub branch: Option<String>,
    /// The commit the branch started from.
    #[serde(default)]
    pub base: Option<String>,
    /// The template whose files are written when the contracts are locked.
    #[serde(default)]
    pub template: Option<String>,
    /// Every tier was the same harness and model when the run started: no escalation
    /// ladder (see `Run::focused`).
    #[serde(default)]
    pub focused: bool,
    /// Explicit per-run Computer Access toggle when overriding project settings.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub computer_use: Option<bool>,
}

/// One go at building or repairing a page, kept so the next attempt knows what was tried.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Attempt {
    pub at: String,
    pub tier: tm_core::Tier,
    /// The harness and model, such as `agy gemini-flash`.
    pub model: String,
    /// `merged`, `discarded`, `flagged` or `blocked`.
    pub outcome: String,
    /// The agent that made it (`unit:a/part` for a part of a split unit). Older records have none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
    /// Seconds the attempt ran, and its fresh tokens.
    #[serde(default)]
    pub seconds: f64,
    #[serde(default)]
    pub tokens: u64,
    /// What it was asked to fix, if this was a repair.
    #[serde(default)]
    pub fixing: Option<String>,
    /// Why it was discarded.
    #[serde(default)]
    pub failure: Option<String>,
    pub files: Vec<String>,
    /// The agent's own last words, shortened.
    pub said: String,
    /// The change itself, when it was discarded and so is not in the tree.
    #[serde(default)]
    pub diff: Option<String>,
}

/// Runs the model scorecard is worked out from: the most recent ones.
pub const SCORECARD_RUNS: usize = 50;

fn append_event_lines(
    key: &str,
    fresh: &[u8],
    entry: &mut (u64, Vec<Event>),
    final_chunk: bool,
) -> anyhow::Result<()> {
    let whole = fresh.iter().rposition(|b| *b == b'\n').map(|i| i + 1).unwrap_or(0);
    let mut parsed = Vec::new();
    let mut at = 0usize;
    for (line_no, line) in fresh[..whole].split_inclusive(|b| *b == b'\n').enumerate() {
        let body = line.strip_suffix(b"\n").unwrap_or(line);
        if body.is_empty() {
            at += line.len();
            continue;
        }
        let raw = std::str::from_utf8(body).with_context(|| format!("{key} is not UTF-8"))?;
        let Some(unwrapped) = tm_core::unwrap_event_line(raw) else {
            at += line.len();
            continue;
        };
        let ev: Event = serde_json::from_str(&unwrapped)
            .with_context(|| format!("cannot read {key} line {}", entry.1.len() + line_no + 1))?;
        parsed.push(ev);
        at += line.len();
    }
    let tail = &fresh[whole..];
    if !tail.is_empty() && final_chunk {
        let raw = std::str::from_utf8(tail).with_context(|| format!("{key} is not UTF-8"))?;
        if let Some(unwrapped) = tm_core::unwrap_event_line(raw) {
            let ev: Event = serde_json::from_str(&unwrapped)
                .with_context(|| format!("cannot read {key} line {}", entry.1.len() + 1))?;
            parsed.push(ev);
        }
        at = fresh.len();
    }
    entry.1.extend(parsed);
    entry.0 += at as u64;
    Ok(())
}

fn append_ledger_lines(fresh: &[u8], entry: &mut (u64, Vec<LedgerEntry>), final_chunk: bool) {
    let whole = fresh.iter().rposition(|b| *b == b'\n').map(|i| i + 1).unwrap_or(0);
    let mut consumed = whole;
    for line in fresh[..whole].split(|b| *b == b'\n') {
        if !line.is_empty()
            && let Ok(item) = serde_json::from_slice::<LedgerEntry>(line)
        {
            entry.1.push(item);
        }
    }
    let tail = &fresh[whole..];
    if !tail.is_empty() && final_chunk {
        if let Ok(item) = serde_json::from_slice::<LedgerEntry>(tail) {
            entry.1.push(item);
        }
        consumed = fresh.len();
    }
    entry.0 += consumed as u64;
}

/// Maximum number of runs kept in `events_cache` / `ledger_cache` before LRU eviction.
const MAX_TAIL_CACHE_RUNS: usize = 64;

struct TailEntry<T> {
    offset: u64,
    items: Arc<Vec<T>>,
    use_seq: u64,
}

impl<T> Default for TailEntry<T> {
    fn default() -> Self {
        Self {
            offset: 0,
            items: Arc::new(Vec::new()),
            use_seq: 0,
        }
    }
}

fn evict_tail_cache<T>(cache: &mut HashMap<String, TailEntry<T>>, keep: &str) {
    while cache.len() > MAX_TAIL_CACHE_RUNS {
        let victim = cache
            .iter()
            .filter(|(k, _)| k.as_str() != keep)
            .min_by_key(|(_, entry)| entry.use_seq)
            .map(|(k, _)| k.clone());
        match victim {
            Some(k) => {
                cache.remove(&k);
            }
            None => break,
        }
    }
}

type TailCache<T> = HashMap<String, TailEntry<T>>;

/// The daemon's records, by name and type.
#[derive(Clone)]
pub struct Records {
    store: Arc<dyn Store>,
    /// Incremental per-run JSONL caches keyed by run name: (bytes parsed, items).
    events_cache: Arc<Mutex<TailCache<Event>>>,
    ledger_cache: Arc<Mutex<TailCache<LedgerEntry>>>,
    cache_seq: Arc<AtomicU64>,
}

impl Records {
    pub fn new(store: Arc<dyn Store>) -> Self {
        Records {
            store,
            events_cache: Arc::new(Mutex::new(HashMap::new())),
            ledger_cache: Arc::new(Mutex::new(HashMap::new())),
            cache_seq: Arc::new(AtomicU64::new(0)),
        }
    }

    pub fn files(project: &Path) -> Self {
        Records::new(Arc::new(FileStore::in_project(project)))
    }

    // One run.

    /// The store underneath, for a reader that keeps its own offsets (the run search index).
    pub fn store(&self) -> &Arc<dyn Store> {
        &self.store
    }

    pub fn run_ids(&self) -> anyhow::Result<Vec<String>> {
        self.store.list("runs")
    }

    pub fn delete_run(&self, run: &str) -> anyhow::Result<()> {
        self.events_cache.lock().unwrap().remove(run);
        self.ledger_cache.lock().unwrap().remove(run);
        self.store.remove_prefix(&format!("runs/{run}"))
    }

    pub fn stat(&self, key: &str) -> Option<(u64, u128)> {
        self.store.stat(key)
    }

    /// Cheap metadata fingerprint of the files that determine a run's summary view.
    /// Returns `None` if the underlying store does not provide stats.
    pub fn run_fingerprint(&self, run: &str) -> Option<[(u64, u128); 4]> {
        Some([
            self.store.stat(&format!("runs/{run}/events.jsonl"))?,
            self.store.stat(&format!("runs/{run}/ledger.jsonl"))?,
            self.store.stat(&format!("runs/{run}/status.json"))?,
            self.store.stat(&format!("runs/{run}/meta.json"))?,
        ])
    }

    /// The agents' transcript of a run, one JSON value per line.
    pub fn transcript(&self, run: &str) -> anyhow::Result<Vec<Value>> {
        self.lines(&format!("runs/{run}/agents.jsonl"))
    }

    pub fn events_arc(&self, run: &str) -> anyhow::Result<Arc<Vec<Event>>> {
        let key = format!("runs/{run}/events.jsonl");
        let seq = self.cache_seq.fetch_add(1, Ordering::Relaxed) + 1;
        for attempt in 0..4 {
            let offset = {
                let cache = self.events_cache.lock().unwrap();
                cache.get(run).map(|e| e.offset).unwrap_or(0)
            };
            // Read file tail outside the mutex so concurrent runs never serialize on disk I/O.
            let tail = self.store.read_from(&key, offset)?;
            let Some((len, fresh)) = tail else {
                self.events_cache.lock().unwrap().remove(run);
                return Ok(Arc::new(Vec::new()));
            };
            if len < offset {
                // File shrank (truncated/rewritten); re-read from 0 outside the mutex.
                let full = self.store.read_from(&key, 0)?;
                let mut parsed = (0u64, Vec::new());
                if let Some((_, bytes)) = full {
                    append_event_lines(&key, &bytes, &mut parsed, true)?;
                }
                let items = Arc::new(parsed.1);
                let mut cache = self.events_cache.lock().unwrap();
                cache.insert(
                    run.to_string(),
                    TailEntry { offset: parsed.0, items: Arc::clone(&items), use_seq: seq },
                );
                evict_tail_cache(&mut cache, run);
                return Ok(items);
            }
            if fresh.is_empty() {
                let mut cache = self.events_cache.lock().unwrap();
                if let Some(entry) = cache.get_mut(run)
                    && entry.offset == offset
                {
                    entry.use_seq = seq;
                    return Ok(Arc::clone(&entry.items));
                }
                if offset == 0 {
                    let items = Arc::new(Vec::new());
                    cache.insert(
                        run.to_string(),
                        TailEntry { offset: 0, items: Arc::clone(&items), use_seq: seq },
                    );
                    evict_tail_cache(&mut cache, run);
                    return Ok(items);
                }
                continue;
            }
            let mut parsed = (offset, Vec::new());
            append_event_lines(&key, &fresh, &mut parsed, len == offset + fresh.len() as u64)?;
            let mut cache = self.events_cache.lock().unwrap();
            let entry = cache.entry(run.to_string()).or_default();
            if entry.offset != offset && attempt < 3 {
                continue;
            }
            if entry.offset == offset {
                if !parsed.1.is_empty() {
                    Arc::make_mut(&mut entry.items).extend(parsed.1);
                }
                entry.offset = parsed.0;
            }
            entry.use_seq = seq;
            let result = Arc::clone(&entry.items);
            evict_tail_cache(&mut cache, run);
            return Ok(result);
        }
        // Fallback after retries: return current cached snapshot.
        let cache = self.events_cache.lock().unwrap();
        Ok(cache.get(run).map(|e| Arc::clone(&e.items)).unwrap_or_else(|| Arc::new(Vec::new())))
    }

    pub fn events(&self, run: &str) -> anyhow::Result<Vec<Event>> {
        Ok((*self.events_arc(run)?).clone())
    }

    pub fn append_event(&self, run: &str, event: &Event) -> anyhow::Result<()> {
        let line = serde_json::to_string(event)?;
        let key = format!("runs/{run}/events.jsonl");
        self.store.append(&key, &line)?;
        let seq = self.cache_seq.fetch_add(1, Ordering::Relaxed) + 1;
        let mut cache = self.events_cache.lock().unwrap();
        if let Some(entry) = cache.get_mut(run) {
            Arc::make_mut(&mut entry.items).push(event.clone());
            entry.offset = entry.offset.saturating_add((line.len() + 1) as u64);
            entry.use_seq = seq;
        }
        Ok(())
    }

    pub fn save_events(&self, run: &str, events: &[Event]) -> anyhow::Result<()> {
        let mut out = String::new();
        for item in events {
            out.push_str(&serde_json::to_string(item)?);
            out.push('\n');
        }
        self.store.write(&format!("runs/{run}/events.jsonl"), out.as_bytes())?;
        let seq = self.cache_seq.fetch_add(1, Ordering::Relaxed) + 1;
        let mut cache = self.events_cache.lock().unwrap();
        cache.insert(
            run.to_string(),
            TailEntry {
                offset: out.len() as u64,
                items: Arc::new(events.to_vec()),
                use_seq: seq,
            },
        );
        evict_tail_cache(&mut cache, run);
        Ok(())
    }

    pub fn changes(&self, run: &str) -> anyhow::Result<Vec<ChangeEntry>> {
        self.lines(&format!("runs/{run}/changes.jsonl"))
    }

    /// The user-facing change log. Keep fileless events such as waived checks,
    /// but omit entries that only touched machine state. Replay keeps the originals.
    pub fn project_changes(&self, run: &str) -> anyhow::Result<Vec<ChangeEntry>> {
        let mut changes = self.changes(run)?;
        changes.retain_mut(|change| {
            let fileless = change.files.is_empty();
            change.files.retain(|file| !tm_core::is_internal_path(file));
            fileless || !change.files.is_empty()
        });
        Ok(changes)
    }

    pub fn page_files(&self, run: &str, page: &str) -> anyhow::Result<Vec<String>> {
        let mut files: Vec<_> = self.project_changes(run)?.into_iter()
            .filter(|change| change.page.as_deref() == Some(page))
            .flat_map(|change| change.files)
            .collect();
        files.sort();
        files.dedup();
        Ok(files)
    }

    pub fn save_changes(&self, run: &str, changes: &[ChangeEntry]) -> anyhow::Result<()> {
        self.save_lines(&format!("runs/{run}/changes.jsonl"), changes)
    }

    /// `None` when the run stopped cleanly or never started a command.
    pub fn inflight(&self, run: &str) -> anyhow::Result<Option<Vec<Command>>> {
        let key = format!("runs/{run}/inflight.json");
        let Some(bytes) = self.store.read(&key)? else { return Ok(None) };
        if bytes.iter().all(u8::is_ascii_whitespace) {
            return Ok(Some(Vec::new()));
        }
        Ok(Some(serde_json::from_slice(&bytes).with_context(|| format!("cannot read {key}"))?))
    }

    pub fn save_inflight(&self, run: &str, commands: &[Command]) -> anyhow::Result<()> {
        let key = format!("runs/{run}/inflight.json");
        if commands.is_empty() {
            return self.store.remove(&key);
        }
        self.save(&key, &commands)
    }

    pub fn meta(&self, run: &str) -> anyhow::Result<Option<Meta>> {
        self.load(&format!("runs/{run}/meta.json"))
    }

    pub fn save_meta(&self, run: &str, meta: &Meta) -> anyhow::Result<()> {
        self.save(&format!("runs/{run}/meta.json"), meta)
    }

    pub fn request(&self, run: &str) -> anyhow::Result<Option<RunRequest>> {
        self.load(&format!("runs/{run}/request.json"))
    }

    pub fn save_request(&self, run: &str, request: &RunRequest) -> anyhow::Result<()> {
        self.save(&format!("runs/{run}/request.json"), request)
    }

    pub fn status(&self, run: &str) -> anyhow::Result<Option<Value>> {
        let raw: Option<Value> = self.load(&format!("runs/{run}/status.json"))?;
        Ok(raw.map(|v| tm_core::migrate_status(v).0))
    }

    pub fn save_status(&self, run: &str, status: &Value) -> anyhow::Result<()> {
        let (versioned, _) = tm_core::migrate_status(status.clone());
        self.save(&format!("runs/{run}/status.json"), &versioned)
    }

    pub fn plan(&self, run: &str) -> anyhow::Result<Option<Plan>> {
        self.load(&format!("runs/{run}/plan.json"))
    }

    pub fn save_plan(&self, run: &str, plan: &Plan) -> anyhow::Result<()> {
        self.save(&format!("runs/{run}/plan.json"), plan)
    }

    pub fn race(&self, id: &str) -> anyhow::Result<Option<crate::race::Race>> {
        self.load(&format!("races/{id}.json"))
    }

    pub fn save_race(&self, race: &crate::race::Race) -> anyhow::Result<()> {
        self.save(&format!("races/{}.json", race.id), race)
    }

    pub fn handoff(&self, run: &str) -> anyhow::Result<Option<crate::handoff::Handoff>> {
        self.load(&format!("runs/{run}/handoff.json"))
    }

    pub fn save_handoff(&self, run: &str, handoff: &crate::handoff::Handoff) -> anyhow::Result<()> {
        self.save(&format!("runs/{run}/handoff.json"), handoff)
    }

    pub fn suggestion(&self, run: &str) -> anyhow::Result<Option<crate::suggest::Suggestion>> {
        self.load(&format!("runs/{run}/suggest.json"))
    }

    pub fn save_suggestion(&self, run: &str, suggestion: Option<&crate::suggest::Suggestion>) -> anyhow::Result<()> {
        let key = format!("runs/{run}/suggest.json");
        match suggestion {
            Some(s) => self.save(&key, s),
            None => self.store.remove(&key),
        }
    }

    pub fn flags(&self, run: &str) -> anyhow::Result<Option<crate::settling::RunFlags>> {
        self.load(&format!("runs/{run}/flags.json"))
    }

    pub fn save_flags(&self, run: &str, flags: &crate::settling::RunFlags) -> anyhow::Result<()> {
        self.save(&format!("runs/{run}/flags.json"), flags)
    }

    pub fn goal(&self, run: &str) -> anyhow::Result<Option<crate::goals::GoalProgress>> {
        self.load(&format!("runs/{run}/goal.json"))
    }

    pub fn save_goal(&self, run: &str, progress: &crate::goals::GoalProgress) -> anyhow::Result<()> {
        self.save(&format!("runs/{run}/goal.json"), progress)
    }

    pub fn mutation_cache(&self, run: &str) -> anyhow::Result<std::collections::BTreeMap<String, crate::gates::MutationVerdict>> {
        Ok(self.load(&format!("runs/{run}/mutation-cache.json"))?.unwrap_or_default())
    }

    pub fn save_mutation_cache(
        &self,
        run: &str,
        cache: &std::collections::BTreeMap<String, crate::gates::MutationVerdict>,
    ) -> anyhow::Result<()> {
        self.save(&format!("runs/{run}/mutation-cache.json"), cache)
    }

    pub fn run_report(&self, run: &str) -> anyhow::Result<Option<crate::report::RunSummaryReport>> {
        self.load(&format!("runs/{run}/report.json"))
    }

    pub fn save_run_report(&self, run: &str, report: &crate::report::RunSummaryReport) -> anyhow::Result<()> {
        self.save(&format!("runs/{run}/report.json"), report)
    }

    /// Persistent per-unit resume checkpoint saved at `.taskmaster/runs/<id>/state.json`.
    pub fn run_state(&self, run: &str) -> anyhow::Result<Option<RunCheckpointState>> {
        self.load(&format!("runs/{run}/state.json"))
    }

    pub fn save_run_state(&self, run: &str, state: &RunCheckpointState) -> anyhow::Result<()> {
        self.save(&format!("runs/{run}/state.json"), state)
    }

    /// A damaged line is skipped: losing one price must not stop a run from resuming.
    pub fn ledger_arc(&self, run: &str) -> anyhow::Result<Arc<Vec<LedgerEntry>>> {
        let key = format!("runs/{run}/ledger.jsonl");
        let seq = self.cache_seq.fetch_add(1, Ordering::Relaxed) + 1;
        for attempt in 0..4 {
            let offset = {
                let cache = self.ledger_cache.lock().unwrap();
                cache.get(run).map(|e| e.offset).unwrap_or(0)
            };
            let tail = self.store.read_from(&key, offset)?;
            let Some((len, fresh)) = tail else {
                self.ledger_cache.lock().unwrap().remove(run);
                return Ok(Arc::new(Vec::new()));
            };
            if len < offset {
                let full = self.store.read_from(&key, 0)?;
                let mut parsed = (0u64, Vec::new());
                if let Some((_, bytes)) = full {
                    append_ledger_lines(&bytes, &mut parsed, true);
                }
                let items = Arc::new(parsed.1);
                let mut cache = self.ledger_cache.lock().unwrap();
                cache.insert(
                    run.to_string(),
                    TailEntry { offset: parsed.0, items: Arc::clone(&items), use_seq: seq },
                );
                evict_tail_cache(&mut cache, run);
                return Ok(items);
            }
            if fresh.is_empty() {
                let mut cache = self.ledger_cache.lock().unwrap();
                if let Some(entry) = cache.get_mut(run)
                    && entry.offset == offset
                {
                    entry.use_seq = seq;
                    return Ok(Arc::clone(&entry.items));
                }
                if offset == 0 {
                    let items = Arc::new(Vec::new());
                    cache.insert(
                        run.to_string(),
                        TailEntry { offset: 0, items: Arc::clone(&items), use_seq: seq },
                    );
                    evict_tail_cache(&mut cache, run);
                    return Ok(items);
                }
                continue;
            }
            let mut parsed = (offset, Vec::new());
            append_ledger_lines(&fresh, &mut parsed, len == offset + fresh.len() as u64);
            let mut cache = self.ledger_cache.lock().unwrap();
            let entry = cache.entry(run.to_string()).or_default();
            if entry.offset != offset && attempt < 3 {
                continue;
            }
            if entry.offset == offset {
                if !parsed.1.is_empty() {
                    Arc::make_mut(&mut entry.items).extend(parsed.1);
                }
                entry.offset = parsed.0;
            }
            entry.use_seq = seq;
            let result = Arc::clone(&entry.items);
            evict_tail_cache(&mut cache, run);
            return Ok(result);
        }
        let cache = self.ledger_cache.lock().unwrap();
        Ok(cache.get(run).map(|e| Arc::clone(&e.items)).unwrap_or_else(|| Arc::new(Vec::new())))
    }

    pub fn ledger(&self, run: &str) -> anyhow::Result<Vec<LedgerEntry>> {
        Ok((*self.ledger_arc(run)?).clone())
    }

    /// Ledgers of the last `recent` runs that spent anything.
    pub fn recent_ledgers(&self, recent: usize) -> anyhow::Result<Vec<Vec<LedgerEntry>>> {
        let ids = self.run_ids()?;
        let mut ledgers = Vec::new();
        for id in &ids[ids.len().saturating_sub(recent)..] {
            if let Ok(entries) = self.ledger(id)
                && !entries.is_empty()
            {
                ledgers.push(entries);
            }
        }
        Ok(ledgers)
    }

    /// The model scorecard over the ledgers of the last `recent` runs that spent anything.
    pub fn scorecard(&self, recent: usize) -> anyhow::Result<tm_core::ModelScorecard> {
        Ok(tm_core::scorecard(&self.recent_ledgers(recent)?))
    }

    /// Learned auto-router recommendation for `(difficulty, language)` (Item 5.3).
    pub fn auto_route(
        &self,
        recent: usize,
        difficulty: Option<&str>,
        language: Option<&str>,
    ) -> anyhow::Result<Option<tm_core::ModelScore>> {
        Ok(tm_core::auto_route(&self.recent_ledgers(recent)?, difficulty, language))
    }

    /// [`Records::auto_route`] excluding providers near their usage limit (O4).
    pub fn auto_route_excluding(
        &self,
        recent: usize,
        difficulty: Option<&str>,
        language: Option<&str>,
        exclude: &std::collections::BTreeSet<String>,
    ) -> anyhow::Result<Option<tm_core::ModelScore>> {
        let ledgers = self.recent_ledgers(recent)?;
        if exclude.is_empty() {
            return Ok(tm_core::auto_route(&ledgers, difficulty, language));
        }
        let filtered: Vec<Vec<tm_core::LedgerEntry>> = ledgers
            .into_iter()
            .map(|entries| {
                entries
                    .into_iter()
                    .filter(|e| !exclude.contains(&crate::usage::canonical_provider(&e.harness)))
                    .collect()
            })
            .collect();
        Ok(tm_core::auto_route(&filtered, difficulty, language))
    }

    /// Stratified per-(model, difficulty, language) scores for the UI/API.
    pub fn stratified_scores(&self, recent: usize) -> anyhow::Result<Vec<tm_core::StratifiedScore>> {
        Ok(tm_core::stratified_scores(&self.recent_ledgers(recent)?))
    }

    pub fn charge(&self, run: &str, entry: &LedgerEntry) -> anyhow::Result<()> {
        self.store.append(&format!("runs/{run}/ledger.jsonl"), &serde_json::to_string(entry)?)
    }

    pub fn save_ledger(&self, run: &str, entries: &[LedgerEntry]) -> anyhow::Result<()> {
        let mut out = String::new();
        for entry in entries {
            out.push_str(&serde_json::to_string(entry)?);
            out.push('\n');
        }
        self.store.write(&format!("runs/{run}/ledger.jsonl"), out.as_bytes())?;
        let seq = self.cache_seq.fetch_add(1, Ordering::Relaxed) + 1;
        let mut cache = self.ledger_cache.lock().unwrap();
        cache.insert(
            run.to_string(),
            TailEntry {
                offset: out.len() as u64,
                items: Arc::new(entries.to_vec()),
                use_seq: seq,
            },
        );
        evict_tail_cache(&mut cache, run);
        Ok(())
    }

    pub fn merged(&self, run: &str, page: &str) -> bool {
        matches!(self.store.read(&format!("runs/{run}/merged/{page}")), Ok(Some(_)))
    }

    pub fn mark_merged(&self, run: &str, page: &str, commit: &str) -> anyhow::Result<()> {
        self.store.write(&format!("runs/{run}/merged/{page}"), commit.as_bytes())
    }

    pub fn clear_merged(&self, run: &str, page: &str) {
        let _ = self.store.remove(&format!("runs/{run}/merged/{page}"));
    }

    /// Every attempt at a page so far, oldest first.
    pub fn attempts(&self, run: &str, page: &str) -> anyhow::Result<Vec<Attempt>> {
        let Some(bytes) = self.store.read(&format!("runs/{run}/attempts/{page}.jsonl"))? else { return Ok(Vec::new()) };
        Ok(String::from_utf8_lossy(&bytes).lines().filter_map(|line| serde_json::from_str(line).ok()).collect())
    }

    pub fn note_attempt(&self, run: &str, page: &str, attempt: &Attempt) -> anyhow::Result<()> {
        self.store.append(&format!("runs/{run}/attempts/{page}.jsonl"), &serde_json::to_string(attempt)?)
    }

    /// What a page looked like in the browser, as PNG.
    pub fn screenshot(&self, run: &str, page: &str) -> anyhow::Result<Option<Vec<u8>>> {
        self.store.read(&format!("runs/{run}/screens/{page}.png"))
    }

    pub fn save_screenshot(&self, run: &str, page: &str, png: &[u8]) -> anyhow::Result<()> {
        self.store.write(&format!("runs/{run}/screens/{page}.png"), png)
    }

    /// The pages that have a screenshot.
    pub fn screenshots(&self, run: &str) -> anyhow::Result<Vec<String>> {
        Ok(self
            .store
            .list(&format!("runs/{run}/screens"))?
            .into_iter()
            .filter_map(|name| name.strip_suffix(".png").map(str::to_string))
            .collect())
    }

    // The project.

    pub fn book(&self) -> anyhow::Result<Book> {
        Ok(self.load("errorography.json")?.unwrap_or_default())
    }

    pub fn save_book(&self, book: &Book) -> anyhow::Result<()> {
        self.save("errorography.json", book)
    }

    pub fn citations(&self) -> anyhow::Result<Citations> {
        Ok(self.load("citations.json")?.unwrap_or_default())
    }

    pub fn save_citations(&self, citations: &Citations) -> anyhow::Result<()> {
        self.save("citations.json", citations)
    }

    pub fn eval(&self, id: &str) -> anyhow::Result<Option<Value>> {
        self.load(&format!("evals/{}.json", flat(id)))
    }

    pub fn save_eval(&self, id: &str, report: &impl Serialize) -> anyhow::Result<()> {
        self.save(&format!("evals/{}.json", flat(id)), report)
    }

    pub fn review_ids(&self) -> anyhow::Result<Vec<String>> {
        let names = self.store.list("reviews/jobs")?;
        Ok(names.into_iter().filter_map(|name| name.strip_suffix(".json").map(str::to_string)).collect())
    }

    pub fn review(&self, id: &str) -> anyhow::Result<Option<Value>> {
        self.load(&format!("reviews/jobs/{}.json", flat(id)))
    }

    pub fn save_review(&self, id: &str, job: &Value) -> anyhow::Result<()> {
        self.save(&format!("reviews/jobs/{}.json", flat(id)), job)
    }

    /// Paired devices. A list written before devices had names (bare hashes) reads as
    /// unnamed browsers, so nobody paired earlier is signed out.
    pub fn devices(&self) -> anyhow::Result<Vec<crate::auth::DeviceRecord>> {
        let Some(raw) = self.load::<Value>("devices.json")? else { return Ok(Vec::new()) };
        let mut out = Vec::new();
        for item in raw.as_array().cloned().unwrap_or_default() {
            match item {
                Value::String(hash) => out.push(crate::auth::DeviceRecord {
                    hash,
                    label: "Paired earlier".into(),
                    kind: "browser".into(),
                    created: String::new(),
                    last_seen: None,
                    scopes: crate::auth::default_scopes(),
                }),
                other => {
                    if let Ok(record) = serde_json::from_value::<crate::auth::DeviceRecord>(other) {
                        out.push(record);
                    }
                }
            }
        }
        Ok(out)
    }

    pub fn save_devices(&self, devices: &[crate::auth::DeviceRecord]) -> anyhow::Result<()> {
        self.save("devices.json", &devices)
    }

    fn load<T: DeserializeOwned>(&self, key: &str) -> anyhow::Result<Option<T>> {
        let Some(bytes) = self.store.read(key)? else { return Ok(None) };
        if bytes.iter().all(u8::is_ascii_whitespace) {
            return Ok(None);
        }
        Ok(Some(serde_json::from_slice(&bytes).with_context(|| format!("cannot read {key}"))?))
    }

    fn save(&self, key: &str, value: &impl Serialize) -> anyhow::Result<()> {
        self.store.write(key, &serde_json::to_vec_pretty(value)?)
    }

    fn lines<T: DeserializeOwned>(&self, key: &str) -> anyhow::Result<Vec<T>> {
        let Some(bytes) = self.store.read(key)? else { return Ok(Vec::new()) };
        let text = String::from_utf8_lossy(&bytes);
        let mut out = Vec::new();
        for (index, line) in text.lines().enumerate() {
            if line.trim().is_empty() {
                continue;
            }
            out.push(serde_json::from_str(line).with_context(|| format!("{key}:{}", index + 1))?);
        }
        Ok(out)
    }

    fn save_lines<T: Serialize>(&self, key: &str, items: &[T]) -> anyhow::Result<()> {
        let mut body = String::new();
        for item in items {
            body.push_str(&serde_json::to_string(item)?);
            body.push('\n');
        }
        self.store.write(key, body.as_bytes())
    }
}

fn flat(id: &str) -> String {
    id.replace(['/', '\\'], "_")
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::collections::BTreeMap;
    use std::sync::Mutex;

    /// A second implementation, to show nothing above the trait depends on files.
    #[derive(Default)]
    pub(crate) struct Memory(pub(crate) Mutex<BTreeMap<String, Vec<u8>>>);

    impl Store for Memory {
        fn read(&self, key: &str) -> anyhow::Result<Option<Vec<u8>>> {
            Ok(self.0.lock().unwrap().get(key).cloned())
        }
        fn write(&self, key: &str, bytes: &[u8]) -> anyhow::Result<()> {
            self.0.lock().unwrap().insert(key.into(), bytes.to_vec());
            Ok(())
        }
        fn append(&self, key: &str, line: &str) -> anyhow::Result<()> {
            let mut map = self.0.lock().unwrap();
            let body = map.entry(key.into()).or_default();
            body.extend_from_slice(line.as_bytes());
            body.push(b'\n');
            Ok(())
        }
        fn remove(&self, key: &str) -> anyhow::Result<()> {
            self.0.lock().unwrap().remove(key);
            Ok(())
        }
        fn list(&self, prefix: &str) -> anyhow::Result<Vec<String>> {
            let start = format!("{prefix}/");
            let mut names: Vec<String> = self
                .0
                .lock()
                .unwrap()
                .keys()
                .filter_map(|key| key.strip_prefix(&start))
                .map(|rest| rest.split('/').next().unwrap_or(rest).to_string())
                .collect();
            names.dedup();
            Ok(names)
        }
    }

    pub(crate) fn exercise(records: &Records) {
        assert!(records.events("r1").unwrap().is_empty());
        assert!(records.inflight("r1").unwrap().is_none());
        records.save_events("r1", &[Event::PlanApproved, Event::Cancelled]).unwrap();
        records.save_inflight("r1", &[Command::RunVerify]).unwrap();
        records.save_meta("r1", &Meta { parallel: 3, branch: None, base: None, template: None, focused: false, computer_use: None }).unwrap();
        records.mark_merged("r1", "home", "abc").unwrap();
        assert_eq!(records.events("r1").unwrap(), vec![Event::PlanApproved, Event::Cancelled]);
        assert_eq!(records.inflight("r1").unwrap(), Some(vec![Command::RunVerify]));
        assert_eq!(records.meta("r1").unwrap().unwrap().parallel, 3);
        assert!(records.merged("r1", "home"));
        records.clear_merged("r1", "home");
        assert!(!records.merged("r1", "home"));
        records.save_inflight("r1", &[]).unwrap();
        assert!(records.inflight("r1").unwrap().is_none());
        assert_eq!(records.run_ids().unwrap(), vec!["r1".to_string()]);
        let st = RunCheckpointState {
            run_id: "r1".into(),
            phase: "building".into(),
            status: "paused_quota".into(),
            paused_reason: Some("rate limited".into()),
            retry_at_unix: Some(1_900_000_000),
            units: std::collections::BTreeMap::from([(
                "home".into(),
                UnitCheckpointState {
                    status: "paused_quota".into(),
                    worktree: Some("/tmp/wt-home".into()),
                    branch: Some("tm/r1/home".into()),
                    session_id: Some("sess-1".into()),
                    harness: Some("codex".into()),
                    model: Some("gpt-5".into()),
                    last_tool_result: Some("wrote page.ts".into()),
                    error: Some("429".into()),
                    retry_at_unix: Some(1_900_000_000),
                    updated_at_unix: 1_899_999_900,
                },
            )]),
            updated_at_unix: 1_899_999_900,
        };
        records.save_run_state("r1", &st).unwrap();
        assert_eq!(records.run_state("r1").unwrap().as_ref(), Some(&st));
        let mut book = Book::default();
        book.record("agy", "forgets the route param");
        records.save_book(&book).unwrap();
        assert_eq!(records.book().unwrap(), book);
    }

    #[test]
    fn files_and_memory_hold_the_same_records() {
        let dir = std::env::temp_dir().join(format!("tm-store-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        exercise(&Records::new(Arc::new(FileStore::new(&dir))));
        assert!(dir.join("runs/r1/events.jsonl").is_file());
        exercise(&Records::new(Arc::new(Memory::default())));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_record_name_cannot_leave_the_store() {
        let store = FileStore::new("/tmp/tm-store-names");
        assert!(store.read("../etc/passwd").is_err());
        assert!(store.write("/etc/passwd", b"x").is_err());
        assert!(store.read("").is_err());
    }
}

/// Persisted checkpoint state for a single unit in `.taskmaster/runs/<id>/state.json`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct UnitCheckpointState {
    /// `"queued"` | `"building"` | `"paused_quota"` | `"passed"` | `"failed"`
    pub status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worktree: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub harness: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_tool_result: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retry_at_unix: Option<u64>,
    #[serde(default)]
    pub updated_at_unix: u64,
}

/// Persisted run checkpoint saved to `.taskmaster/runs/<id>/state.json` so `resume` skips
/// passed units and restores stalled worktrees/branches/sessions cleanly.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunCheckpointState {
    pub run_id: String,
    pub phase: String,
    /// `"running"` | `"paused_quota"` | `"needs_auth"` | `"needs_approval"` | `"done"` | `"failed"`
    pub status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub paused_reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retry_at_unix: Option<u64>,
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub units: std::collections::BTreeMap<String, UnitCheckpointState>,
    #[serde(default)]
    pub updated_at_unix: u64,
}

//! What a bot did to the person's files, and the way back.
//!
//! Before a file tool runs, whatever it would write over is kept aside; after it, one line says what
//! changed. An undo never deletes: what a bot made is put aside, not removed. A file that was touched
//! since is left alone, and that is said. Cost: one line and at most one copy per changed file.

use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// A bigger file is not copied before it is changed, so that change has no way back.
const MAX_KEPT: u64 = 200 << 20;
const MAX_STORE: u64 = 2 << 30;
const KEEP_FOR: Duration = Duration::from_secs(30 * 86_400);
const TOO_BIG: &str = "The file was too large to keep a copy of.";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum What {
    Made,
    Changed,
    Moved,
    Folder,
    Unpacked,
}

/// Enough to see that nobody touched it since.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Stamp {
    size: u64,
    changed: u64,
}

fn stamp(path: &Path) -> Option<Stamp> {
    let meta = std::fs::symlink_metadata(path).ok()?;
    // A folder's own time moves when anything in it does.
    if meta.is_dir() {
        return None;
    }
    let changed = meta.modified().ok()?.duration_since(UNIX_EPOCH).ok()?.as_nanos() as u64;
    Some(Stamp { size: meta.len(), changed })
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Change {
    pub id: String,
    pub at: u64,
    pub what: What,
    pub path: PathBuf,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<PathBuf>,
    /// The copy of what was there before, in this record's own folder.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    kept: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    stamp: Option<Stamp>,
    /// Why there is no way back. Empty when there is one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stuck: Option<String>,
    #[serde(default)]
    pub undone: bool,
}

#[derive(Serialize, Deserialize)]
#[serde(untagged)]
enum Line {
    Undone { undone_id: String },
    Change(Change),
}

/// Work that no bot did, such as sorting a folder from the first page.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Own {
    pub id: String,
    pub title: String,
    pub at: u64,
}

#[derive(Debug, Default, Clone, Serialize)]
pub struct Count {
    pub total: usize,
    pub undoable: usize,
    pub undone: usize,
}

#[derive(Debug, Default, Serialize)]
pub struct Undone {
    pub back: usize,
    /// What was left as it is, one sentence each.
    pub left: Vec<String>,
}

#[derive(Clone)]
pub struct Records {
    root: PathBuf,
}

/// What a tool is about to do. Made before the call and written down after it.
#[derive(Debug, Default)]
pub struct Pending {
    changes: Vec<Change>,
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

fn new_id() -> String {
    crate::secret::random_hex(6).unwrap_or_else(|_| format!("{:x}", now()))
}

fn name(path: &Path) -> String {
    path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| path.display().to_string())
}

/// With its own time, so an older change to the same file still knows it.
fn copy_as_it_was(from: &Path, to: &Path) -> std::io::Result<()> {
    std::fs::copy(from, to)?;
    let at = std::fs::metadata(from)?.modified()?;
    std::fs::File::options().write(true).open(to)?.set_modified(at)
}

/// Across disks a rename is not possible, so it is copied and then taken away.
pub fn move_path(from: &Path, to: &Path) -> std::io::Result<()> {
    if let Some(parent) = to.parent() {
        std::fs::create_dir_all(parent)?;
    }
    match std::fs::rename(from, to) {
        Ok(()) => Ok(()),
        Err(err) if from.is_file() && err.kind() != std::io::ErrorKind::NotFound => {
            std::fs::copy(from, to)?;
            std::fs::remove_file(from)
        }
        Err(err) => Err(err),
    }
}

impl Records {
    pub fn at(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    pub fn global() -> Option<Self> {
        if cfg!(test) {
            return None;
        }
        let records = Self::at(crate::settings::home_dir()?.join(".taskmaster").join("undo"));
        static TIDIED: std::sync::Once = std::sync::Once::new();
        TIDIED.call_once(|| {
            let old = records.clone();
            std::thread::spawn(move || old.forget_old(KEEP_FOR, MAX_STORE));
        });
        Some(records)
    }

    fn dir(&self, job: &str) -> Option<PathBuf> {
        let plain = !job.is_empty() && job.len() <= 80 && job.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
        plain.then(|| self.root.join(job))
    }

    fn change(&self, what: What, path: PathBuf) -> Change {
        Change { id: new_id(), at: now(), what, path, from: None, kept: None, stamp: None, stuck: None, undone: false }
    }

    fn keep(&self, job: &str, change: &mut Change, file: &Path) {
        let Some(dir) = self.dir(job) else { return };
        let small = std::fs::metadata(file).is_ok_and(|m| m.is_file() && m.len() <= MAX_KEPT);
        if small && std::fs::create_dir_all(&dir).is_ok() && copy_as_it_was(file, &dir.join(&change.id)).is_ok() {
            change.kept = Some(change.id.clone());
        } else {
            change.stuck = Some(TOO_BIG.into());
        }
    }

    /// The folders that will come into being on the way to `path`, the outermost first.
    fn folders(&self, path: Option<&Path>, out: &mut Vec<Change>) {
        let mut missing: Vec<PathBuf> = path.into_iter().flat_map(Path::ancestors).take_while(|p| !p.exists()).map(Path::to_path_buf).collect();
        missing.reverse();
        out.extend(missing.into_iter().filter(|p| !p.as_os_str().is_empty()).map(|p| self.change(What::Folder, p)));
    }

    fn writes(&self, job: &str, path: PathBuf, out: &mut Vec<Change>) {
        self.folders(path.parent(), out);
        let there = path.exists();
        let mut change = self.change(if there { What::Changed } else { What::Made }, path.clone());
        if there {
            self.keep(job, &mut change, &path);
        }
        out.push(change);
    }

    pub fn moves(&self, job: &str, from: PathBuf, to: PathBuf) -> Pending {
        let mut changes = Vec::new();
        self.folders(to.parent(), &mut changes);
        let mut change = self.change(What::Moved, to.clone());
        change.from = Some(from);
        if to.is_file() {
            self.keep(job, &mut change, &to);
        }
        changes.push(change);
        Pending { changes }
    }

    /// Look at a `computer_files` call before it runs. Nothing it only reads is noted.
    pub fn before(&self, job: &str, args: &Value) -> Pending {
        let at = |keys: &[&str], there: bool| {
            keys.iter().find_map(|k| args.get(*k).and_then(Value::as_str)).and_then(|raw| crate::computer_access::resolve_safe_user_path(raw, there).ok())
        };
        let mut changes = Vec::new();
        match args.get("action").and_then(Value::as_str).unwrap_or("").trim().to_ascii_lowercase().as_str() {
            "write" => at(&["path"], false).into_iter().for_each(|p| self.writes(job, p, &mut changes)),
            "edit" => at(&["path"], true).into_iter().for_each(|p| self.writes(job, p, &mut changes)),
            "mkdir" => {
                let dir = at(&["path"], false);
                self.folders(dir.as_deref(), &mut changes);
            }
            action @ ("move" | "copy") => {
                if let (Some(from), Some(mut to)) = (at(&["path", "from"], true), at(&["dest", "to"], false)) {
                    if to.is_dir() && let Some(file) = from.file_name() {
                        to = to.join(file);
                    }
                    if action == "move" {
                        return self.moves(job, from, to);
                    }
                    self.writes(job, to, &mut changes);
                }
            }
            "zip" => {
                if let Some(p) = at(&["dest"], false) {
                    let named = p.extension().is_some_and(|e| e.eq_ignore_ascii_case("zip"));
                    self.writes(job, if named { p } else { PathBuf::from(format!("{}.zip", p.display())) }, &mut changes);
                }
            }
            "unzip" => {
                if let Some(p) = at(&["dest"], false) {
                    let fresh = !p.exists();
                    let mut change = self.change(What::Unpacked, p);
                    if !fresh {
                        change.stuck = Some("It was unpacked into a folder that already had things in it.".into());
                    }
                    changes.push(change);
                }
            }
            _ => {}
        }
        Pending { changes }
    }

    /// The call is over. What did not come to be is not written down.
    pub fn after(&self, job: &str, pending: Pending) {
        let mut done: Vec<Change> = Vec::new();
        for mut change in pending.changes {
            let real = match (&change.what, &change.from) {
                (What::Moved, Some(from)) => change.path.exists() && !from.exists(),
                _ => change.path.exists(),
            };
            if !real {
                if let (Some(kept), Some(dir)) = (&change.kept, self.dir(job)) {
                    let _ = std::fs::remove_file(dir.join(kept));
                }
                continue;
            }
            change.stamp = stamp(&change.path);
            done.push(change);
        }
        self.write(job, done.into_iter().map(Line::Change));
    }

    /// A tool that names the file it made only afterwards. A file from before the call is left out.
    pub fn made(&self, job: &str, path: &Path, since: SystemTime) {
        let fresh = std::fs::metadata(path).and_then(|m| m.created()).is_ok_and(|t| t >= since);
        if path.is_file() && fresh {
            let mut change = self.change(What::Made, path.to_path_buf());
            change.stamp = stamp(path);
            self.write(job, [Line::Change(change)]);
        }
    }

    fn write(&self, job: &str, lines: impl IntoIterator<Item = Line>) {
        let text: String = lines.into_iter().filter_map(|l| serde_json::to_string(&l).ok()).map(|l| l + "\n").collect();
        let Some(dir) = self.dir(job).filter(|_| !text.is_empty()) else { return };
        let wrote = std::fs::create_dir_all(&dir)
            .and_then(|()| std::fs::OpenOptions::new().create(true).append(true).open(dir.join("changes.jsonl")))
            .and_then(|mut f| f.write_all(text.as_bytes()));
        if let Err(err) = wrote {
            crate::log::note(&format!("could not write down what changed for {job}: {err}"));
        }
    }

    pub fn list(&self, job: &str) -> Vec<Change> {
        let Some(text) = self.dir(job).and_then(|d| std::fs::read_to_string(d.join("changes.jsonl")).ok()) else { return Vec::new() };
        let mut changes: Vec<Change> = Vec::new();
        let mut undone = std::collections::HashSet::new();
        for line in text.lines().filter_map(|l| serde_json::from_str::<Line>(l).ok()) {
            match line {
                Line::Change(c) => changes.push(c),
                Line::Undone { undone_id } => {
                    undone.insert(undone_id);
                }
            }
        }
        changes.iter_mut().for_each(|c| c.undone = undone.contains(&c.id));
        changes
    }

    pub fn count(&self, job: &str) -> Count {
        let mut count = Count::default();
        // Folders come and go with the files in them.
        for c in self.list(job).iter().filter(|c| c.what != What::Folder) {
            count.total += 1;
            count.undone += usize::from(c.undone);
            count.undoable += usize::from(!c.undone && c.stuck.is_none());
        }
        count
    }

    pub fn begin_own(&self, title: &str) -> std::io::Result<Own> {
        let own = Own { id: format!("own-{}", new_id()), title: title.into(), at: now() };
        let dir = self.root.join(&own.id);
        std::fs::create_dir_all(&dir)?;
        std::fs::write(dir.join("job.json"), serde_json::to_vec(&own)?)?;
        Ok(own)
    }

    pub fn own(&self) -> Vec<Own> {
        let dirs = std::fs::read_dir(&self.root).into_iter().flatten().flatten();
        dirs.filter(|d| d.file_name().to_string_lossy().starts_with("own-"))
            .filter_map(|d| serde_json::from_slice(&std::fs::read(d.path().join("job.json")).ok()?).ok())
            .collect()
    }

    /// Put it back, the last change first. `only` takes back a single one.
    pub fn undo(&self, job: &str, only: Option<&str>) -> Undone {
        static ONE_AT_A_TIME: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
        let mut told = Undone::default();
        let Some(dir) = self.dir(job) else { return told };
        let changes = self.list(job);
        for c in changes.iter().rev().filter(|c| !c.undone && only.is_none_or(|id| c.id == id)) {
            match self.back(&dir, c) {
                Ok(()) => {
                    told.back += usize::from(c.what != What::Folder);
                    self.write(job, [Line::Undone { undone_id: c.id.clone() }]);
                }
                // A folder with something in it stays, and that is no failure.
                Err(_) if c.what == What::Folder => {}
                Err(why) => told.left.push(format!("{}: {why}", name(&c.path))),
            }
        }
        // One file put back: the folder made for it goes too, once it is empty.
        if only.is_some() && told.back > 0 {
            for c in changes.iter().rev().filter(|c| !c.undone && c.what == What::Folder) {
                if self.back(&dir, c).is_ok() {
                    self.write(job, [Line::Undone { undone_id: c.id.clone() }]);
                }
            }
        }
        told
    }

    fn back(&self, dir: &Path, c: &Change) -> Result<(), String> {
        if let Some(why) = &c.stuck {
            return Err(why.clone());
        }
        let failed = |err: std::io::Error| format!("it could not be put back ({err}).");
        if c.what == What::Folder {
            return std::fs::remove_dir(&c.path).map_err(failed);
        }
        if !c.path.exists() {
            return Err("it is not there any more.".into());
        }
        if c.stamp.is_some() && stamp(&c.path) != c.stamp {
            return Err("it was changed since, so it stays.".into());
        }
        let kept = c.kept.as_ref().map(|k| dir.join(k));
        match (c.what, &c.from) {
            (What::Moved, Some(from)) => {
                if from.exists() {
                    return Err("something else has its old place now.".into());
                }
                move_path(&c.path, from).map_err(failed)?;
                if let Some(kept) = kept {
                    copy_as_it_was(&kept, &c.path).map_err(failed)?;
                }
                Ok(())
            }
            (What::Changed, _) => {
                let kept = kept.filter(|k| k.is_file()).ok_or("the copy from before is gone.")?;
                copy_as_it_was(&kept, &c.path).map_err(failed)
            }
            _ => move_path(&c.path, &dir.join(format!("taken-{}", c.id)).join(name(&c.path))).map_err(failed),
        }
    }

    fn forget_old(&self, keep_for: Duration, max: u64) {
        fn size(dir: &Path) -> u64 {
            std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.metadata().map_or(0, |m| if m.is_dir() { size(&e.path()) } else { m.len() })).sum()
        }
        let mut jobs: Vec<(SystemTime, PathBuf, u64)> = std::fs::read_dir(&self.root)
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.path(), size(&e.path()))))
            .collect();
        jobs.sort_by_key(|j| std::cmp::Reverse(j.0));
        let mut total = 0;
        for (at, dir, bytes) in jobs {
            total += bytes;
            if total > max || at.elapsed().is_ok_and(|age| age > keep_for) {
                let _ = std::fs::remove_dir_all(dir);
            }
        }
    }
}

/// A folder of its own for one test, gone when the test is.
#[cfg(test)]
pub(crate) struct Scratch(pub PathBuf);

#[cfg(test)]
impl Scratch {
    // /tmp is one of the places a bot may work in.
    pub fn new() -> Self {
        let dir = PathBuf::from("/tmp").canonicalize().unwrap_or_else(|_| std::env::temp_dir()).join(format!("tm-test-{}", new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    pub fn path(&self) -> &Path {
        &self.0
    }
}

#[cfg(test)]
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn world() -> (Scratch, Records) {
        let dir = Scratch::new();
        let records = Records::at(dir.path().join("undo"));
        (dir, records)
    }

    fn act(r: &Records, args: Value) {
        let pending = r.before("job", &args);
        crate::computer_access::handle_files_sync(&args).unwrap();
        r.after("job", pending);
    }

    #[test]
    fn everything_a_job_did_is_put_back_in_one_go() {
        let (dir, r) = world();
        let p = |n: &str| dir.path().join(n);
        std::fs::write(p("a.txt"), "first").unwrap();
        std::fs::write(p("b.txt"), "b").unwrap();
        std::fs::write(p("taken.txt"), "was here").unwrap();
        act(&r, json!({ "action": "write", "path": p("a.txt"), "content": "second" }));
        act(&r, json!({ "action": "edit", "path": p("a.txt"), "old_text": "second", "new_text": "third" }));
        act(&r, json!({ "action": "move", "path": p("b.txt"), "dest": p("New/Deep/b.txt") }));
        act(&r, json!({ "action": "move", "path": p("a.txt"), "dest": p("taken.txt") }));
        act(&r, json!({ "action": "write", "path": p("made.txt"), "content": "new" }));
        let count = r.count("job");
        assert_eq!((count.total, count.undoable, count.undone), (5, 5, 0));

        let told = r.undo("job", None);
        assert_eq!((told.back, told.left.len()), (5, 0), "{told:?}");
        assert_eq!(std::fs::read_to_string(p("a.txt")).unwrap(), "first");
        assert_eq!(std::fs::read_to_string(p("taken.txt")).unwrap(), "was here");
        assert_eq!(std::fs::read_to_string(p("b.txt")).unwrap(), "b");
        assert!(!p("made.txt").exists() && !p("New").exists());
        assert_eq!(r.undo("job", None).back, 0, "a second undo does nothing");
    }

    #[test]
    fn what_the_person_touched_since_is_left_alone() {
        let (dir, r) = world();
        let file = dir.path().join("report.txt");
        act(&r, json!({ "action": "write", "path": file, "content": "by the bot" }));
        std::fs::write(&file, "the person went on writing").unwrap();
        let told = r.undo("job", None);
        assert_eq!(told.back, 0);
        assert!(told.left[0].contains("changed since"), "{told:?}");
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "the person went on writing");
    }

    #[test]
    fn one_change_is_taken_back_without_the_others_and_a_failed_call_is_not_written_down() {
        let (dir, r) = world();
        let p = |n: &str| dir.path().join(n);
        for n in ["x", "y"] {
            std::fs::write(p(n), n).unwrap();
            act(&r, json!({ "action": "move", "path": p(n), "dest": p(&format!("In/{n}")) }));
        }
        let pending = r.before("job", &json!({ "action": "write", "path": p("never"), "content": "" }));
        r.after("job", pending);
        let list: Vec<Change> = r.list("job").into_iter().filter(|c| c.what == What::Moved).collect();
        assert_eq!(r.count("job").total, 2);
        assert_eq!(r.undo("job", Some(&list[0].id)).back, 1);
        assert!(p("x").exists() && p("In/y").exists());
        assert_eq!(r.undo("job", Some(&list[1].id)).back, 1);
        assert!(!p("In").exists(), "the empty folder goes with its last file");
        assert!(r.list("../job").is_empty());
    }

    #[test]
    fn old_records_make_room() {
        let (_dir, r) = world();
        let own = r.begin_own("Sorted Downloads").unwrap();
        assert_eq!(r.own()[0].title, "Sorted Downloads");
        r.forget_old(KEEP_FOR, MAX_STORE);
        assert_eq!(r.own().len(), 1);
        r.forget_old(KEEP_FOR, 0);
        assert!(r.own().is_empty(), "{}", own.id);
    }
}

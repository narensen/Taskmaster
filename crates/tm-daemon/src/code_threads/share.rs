//! Several threads and a person in one folder: whose turn it is, and who changed what.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use serde_json::Value;

/// Disks and clocks are not exact to the millisecond.
const SLACK: Duration = Duration::from_secs(2);

/// Agents that change the same checkout go one after the other. Otherwise neither the change of a message nor the
/// way back from it would belong to that message.
#[derive(Default)]
pub struct Folders(Mutex<HashMap<PathBuf, Arc<Folder>>>);

#[derive(Default)]
pub struct Folder {
    turn: Arc<tokio::sync::Mutex<()>>,
    by: Mutex<String>,
}

pub struct Hold {
    _turn: tokio::sync::OwnedMutexGuard<()>,
}

impl Folders {
    pub fn of(&self, cwd: &Path) -> Arc<Folder> {
        // Two folders of one repository are one checkout.
        let top = cwd.ancestors().find(|p| p.join(".git").exists()).unwrap_or(cwd).to_path_buf();
        let mut all = self.0.lock().unwrap();
        all.retain(|path, folder| *path == top || Arc::strong_count(folder) > 1);
        Arc::clone(all.entry(top).or_default())
    }
}

impl Folder {
    /// The folder, or the name of the thread that works in it.
    pub fn try_take(&self, title: &str) -> Result<Hold, String> {
        match Arc::clone(&self.turn).try_lock_owned() {
            Ok(turn) => {
                *self.by.lock().unwrap() = title.to_string();
                Ok(Hold { _turn: turn })
            }
            Err(_) => Err(self.by.lock().unwrap().clone()),
        }
    }

    pub async fn take(&self, title: &str) -> Hold {
        let turn = Arc::clone(&self.turn).lock_owned().await;
        *self.by.lock().unwrap() = title.to_string();
        Hold { _turn: turn }
    }
}

/// What the agent's own steps say about the files of one turn.
#[derive(Default)]
pub struct Marks {
    /// Paths its editing steps named.
    named: Vec<String>,
    /// When something ran that may change any file: a command, a tool nobody knows, a helper agent.
    ran: Vec<(String, SystemTime, Option<SystemTime>)>,
}

impl Marks {
    pub fn call(&mut self, id: &str, name: &str, input: &Value) {
        let name = name.to_lowercase();
        let is = |words: &[&str]| words.iter().any(|w| name.contains(w));
        if is(&["edit", "write", "patch", "replace", "create_file", "notebook", "file_change"]) {
            paths_in(input, &mut self.named);
        } else if !is(&["read", "grep", "glob", "search", "list", "fetch", "todo", "view", "plan", "delegate", "helper_result", "helper_say", "engines", "ask_for_secret"]) && !self.ran.iter().any(|r| r.0 == id) {
            self.ran.push((id.to_string(), SystemTime::now(), None));
        }
    }

    pub fn result(&mut self, id: &str, diff: Option<&str>) {
        if let Some(ran) = self.ran.iter_mut().find(|r| r.0 == id) {
            ran.2 = Some(SystemTime::now());
        }
        if let Some(diff) = diff {
            paths_in(&Value::String(diff.to_string()), &mut self.named);
        }
    }

    /// After a crash there are no times, only that something ran until then.
    pub fn until(&mut self, end: SystemTime) {
        for ran in &mut self.ran {
            ran.1 = SystemTime::UNIX_EPOCH;
            ran.2 = Some(end);
        }
    }

    /// Whether the agent changed this file. If not, somebody else did while it worked.
    pub fn made(&self, cwd: &Path, path: &str) -> bool {
        if self.named.iter().any(|n| names(n, path)) {
            return true;
        }
        let Ok(at) = cwd.join(path).symlink_metadata().and_then(|m| m.modified()) else {
            // It is gone, and a file that is gone has no time.
            return !self.ran.is_empty();
        };
        self.ran.iter().any(|(_, from, to)| at + SLACK >= *from && to.is_none_or(|to| at <= to + SLACK))
    }
}

/// `named` is what a step said, absolute or not; `path` belongs to the folder of the thread.
fn names(named: &str, path: &str) -> bool {
    let named = named.replace('\\', "/");
    let named = named.trim_start_matches("./");
    named == path || named.strip_suffix(path).is_some_and(|before| before.ends_with('/')) || path.strip_suffix(named).is_some_and(|before| before.ends_with('/'))
}

fn paths_in(value: &Value, out: &mut Vec<String>) {
    match value {
        Value::String(text) if text.contains('\n') => {
            for line in text.lines() {
                let path = ["+++ b/", "--- a/", "*** Add File: ", "*** Update File: ", "*** Delete File: ", "*** Move to: "].iter().find_map(|p| line.strip_prefix(p));
                out.extend(path.map(|p| p.trim().to_string()));
            }
        }
        Value::String(text) if !text.is_empty() && text.len() < 1000 => out.push(text.clone()),
        Value::Array(all) => all.iter().for_each(|v| paths_in(v, out)),
        Value::Object(all) => all.iter().for_each(|(key, v)| {
            // Codex names a file by its key.
            out.push(key.clone());
            paths_in(v, out);
        }),
        _ => {}
    }
}

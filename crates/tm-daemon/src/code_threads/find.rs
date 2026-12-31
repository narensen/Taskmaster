//! Where in a project is it? The search of `.flow` (published on its own as Cleave), kept in memory:
//! nothing is written into the person's repository. Only files that changed are read again, so a
//! question costs one `git ls-files`, a stat per file and the ranking.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

use serde::Serialize;
use tm_flow::{Node, SearchConfig};

/// Projects kept in memory, the last ones asked about.
const KEPT: usize = 6;
/// What an issue is searched by. More words blur the ranking; Cleave's own test used the same number.
const TERMS: usize = 20;

/// Answers while somebody types may be this old.
const TYPING: Duration = Duration::from_secs(4);

type Stamp = (SystemTime, u64);

#[derive(Default)]
struct Index {
    files: HashMap<String, (Stamp, Vec<Node>)>,
    nodes: Arc<Vec<Node>>,
    /// When every file was last looked at.
    looked: Option<Instant>,
    all: Option<(Instant, Arc<Vec<String>>)>,
}

#[derive(Default)]
pub struct Finder {
    open: Mutex<Vec<(PathBuf, Arc<Mutex<Index>>)>>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Place {
    pub path: String,
    /// Names in that file that match, with their line.
    pub names: Vec<(String, u32)>,
}

impl Finder {
    fn index(&self, root: &Path) -> Arc<Mutex<Index>> {
        let mut open = self.open.lock().unwrap();
        let index = match open.iter().position(|(p, _)| p == root) {
            Some(at) => open.remove(at).1,
            None => Arc::default(),
        };
        open.push((root.to_path_buf(), Arc::clone(&index)));
        if open.len() > KEPT {
            open.remove(0);
        }
        index
    }

    /// Files changed here: look again at the next question.
    pub fn look_again(&self, root: &Path) {
        let index = self.index(root);
        let mut index = index.lock().unwrap();
        (index.looked, index.all) = (None, None);
    }

    /// `old` is how old the answer may be: looking at every file for every key somebody types is `keys/s × files`.
    fn nodes(&self, root: &Path, old: Duration) -> Arc<Vec<Node>> {
        let index = self.index(root);
        let mut index = index.lock().unwrap();
        if index.looked.is_some_and(|at| at.elapsed() < old) {
            return Arc::clone(&index.nodes);
        }
        let mut changed = index.nodes.is_empty();
        let mut seen = HashSet::new();
        // One thread with room for deep syntax trees, for all files that changed.
        let index_ref = &mut *index;
        tm_flow::parse::with_deep_stack(|| {
            for rel in tm_flow::discover_source_files(root) {
                let Ok(meta) = std::fs::metadata(root.join(&rel)) else { continue };
                let stamp = (meta.modified().unwrap_or(SystemTime::UNIX_EPOCH), meta.len());
                if index_ref.files.get(&rel).is_none_or(|(old, _)| *old != stamp) {
                    let nodes = std::fs::read_to_string(root.join(&rel)).ok().and_then(|text| tm_flow::parse::parse_file(&rel, &text)).map(|f| f.nodes).unwrap_or_default();
                    index_ref.files.insert(rel.clone(), (stamp, nodes));
                    changed = true;
                }
                seen.insert(rel);
            }
        });
        if index.files.len() != seen.len() {
            index.files.retain(|path, _| seen.contains(path));
            changed = true;
        }
        if changed {
            let mut paths: Vec<&String> = index.files.keys().collect();
            paths.sort();
            index.nodes = Arc::new(paths.into_iter().flat_map(|p| index.files[p].1.iter().cloned()).collect());
        }
        index.looked = Some(Instant::now());
        Arc::clone(&index.nodes)
    }

    /// Every file git knows or could know, also those without code in them.
    fn files(&self, root: &Path) -> Arc<Vec<String>> {
        let index = self.index(root);
        let mut index = index.lock().unwrap();
        if let Some((at, files)) = &index.all
            && at.elapsed() < TYPING
        {
            return Arc::clone(files);
        }
        let files = Arc::new(all_files(root));
        index.all = Some((Instant::now(), Arc::clone(&files)));
        files
    }

    /// The files a request is most likely about, best first.
    pub fn locate(&self, root: &Path, text: &str, limit: usize) -> Vec<Place> {
        let query = terms(text);
        if query.is_empty() {
            return Vec::new();
        }
        let nodes = self.nodes(root, TYPING);
        let hits = tm_flow::hybrid_locate_files_in_tree_with_config(root, &nodes, &[], &query, limit, SearchConfig::from_ablation("bm25_ast"));
        let lines: HashMap<&str, &Node> = nodes.iter().map(|n| (n.id.as_str(), n)).collect();
        hits.into_iter()
            .map(|hit| Place {
                names: hit.top_symbols.iter().filter_map(|id| lines.get(id.as_str())).filter(|n| !n.name.is_empty() && n.name != hit.path).map(|n| (n.name.clone(), n.span[0])).take(3).collect(),
                path: hit.path,
            })
            .collect()
    }

    /// For `@`: files and names that contain what is typed. A name that starts with it comes first.
    pub fn mention(&self, root: &Path, typed: &str, limit: usize) -> Vec<Place> {
        let typed = typed.to_lowercase();
        let mut found: Vec<(u32, usize, Place)> = Vec::new();
        for path in self.files(root).iter().cloned() {
            let low = path.to_lowercase();
            let file = low.rsplit('/').next().unwrap_or(&low);
            let rank = if file.starts_with(&typed) {
                0
            } else if file.contains(&typed) {
                1
            } else if low.contains(&typed) {
                3
            } else if in_order(&low, &typed) {
                4
            } else {
                continue;
            };
            found.push((rank, path.len(), Place { path, names: Vec::new() }));
        }
        if typed.len() >= 3 {
            for node in self.nodes(root, TYPING).iter() {
                let low = node.name.to_lowercase();
                if low.contains(&typed) && !node.path.is_empty() && !node.path.ends_with(&node.name) {
                    let rank = if low == typed { 0 } else if low.starts_with(&typed) { 1 } else { 2 };
                    found.push((rank, node.name.len() + 200 * usize::from(tm_core::is_test_path(&node.path)), Place { path: node.path.clone(), names: vec![(node.name.clone(), node.span[0])] }));
                }
            }
        }
        found.sort_by(|a, b| (a.0, a.1, &a.2.path).cmp(&(b.0, b.1, &b.2.path)));
        // A file stands there once, for the best of its reasons.
        let mut seen = std::collections::HashSet::new();
        found.into_iter().map(|f| f.2).filter(|p| seen.insert(p.path.clone())).take(limit).collect()
    }
}

fn all_files(root: &Path) -> Vec<String> {
    let listed = crate::git::git_bytes_readonly(root, &["ls-files", "--cached", "--others", "--exclude-standard", "-z"]);
    let Ok(listed) = listed else { return tm_flow::discover_source_files(root) };
    listed.split(|b| *b == 0).filter(|p| !p.is_empty()).map(|p| String::from_utf8_lossy(p).into_owned()).collect()
}

fn in_order(text: &str, typed: &str) -> bool {
    let mut rest = text.chars();
    typed.chars().all(|c| rest.any(|t| t == c))
}

/// The words worth searching for: names out of code first, then the longer words.
pub fn terms(text: &str) -> String {
    let mut seen = HashSet::new();
    let mut words: Vec<(u8, &str)> = text
        .split(|c: char| !(c.is_alphanumeric() || matches!(c, '_' | '.' | '/' | ':' | '-')))
        .map(|w| w.trim_matches(|c: char| !c.is_alphanumeric() && c != '_'))
        .filter(|w| w.len() >= 3 && w.len() <= 80 && w.chars().any(char::is_alphabetic) && !w.contains("://"))
        .filter(|w| seen.insert(w.to_lowercase()))
        .map(|w| {
            let inside = w.chars().skip(1).any(char::is_uppercase) && w.chars().any(char::is_lowercase);
            let code = inside || w.contains(['_', '/']) || w.contains("::") || w.contains('.');
            (if code { 0 } else { 1 }, w)
        })
        .collect();
    words.sort_by_key(|(class, _)| *class);
    words.into_iter().take(TERMS).map(|(_, w)| w).collect::<Vec<_>>().join(" ")
}

/// Told to the agent with a first message, so it starts in the right place and does not search the whole tree.
pub fn hint(places: &[Place]) -> String {
    if places.is_empty() {
        return String::new();
    }
    let mut out = String::from("Files whose words match this request best, found without a model. It is a place to start looking, not an answer, and it can be wrong:\n");
    for place in places {
        out.push_str("- ");
        out.push_str(&place.path);
        let names: Vec<String> = place.names.iter().map(|(name, line)| format!("{name}:{line}")).collect();
        if !names.is_empty() {
            out.push_str(&format!(" ({})", names.join(", ")));
        }
        out.push('\n');
    }
    out.push('\n');
    out
}

//! A first job that needs no model: sort a full folder by kind. The plan is shown, a yes does it,
//! and `file_changes` takes it back.

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use anyhow::{Context, Result, bail};
use serde::Serialize;

use crate::file_changes::{Own, Records, move_path};

const KINDS: [(&str, &[&str]); 9] = [
    ("Pictures", &["jpg", "jpeg", "png", "gif", "webp", "heic", "heif", "avif", "svg", "bmp", "tif", "tiff", "raw", "psd"]),
    ("Documents", &["pdf", "doc", "docx", "odt", "rtf", "txt", "md", "epub", "tex", "pages"]),
    ("Spreadsheets", &["xls", "xlsx", "ods", "csv", "tsv", "numbers"]),
    ("Slides", &["ppt", "pptx", "odp", "key"]),
    ("Videos", &["mp4", "mkv", "mov", "webm", "avi", "m4v"]),
    ("Music", &["mp3", "wav", "flac", "ogg", "m4a", "opus", "aac"]),
    ("Archives", &["zip", "tar", "gz", "tgz", "xz", "bz2", "7z", "rar", "zst"]),
    ("Installers", &["deb", "rpm", "appimage", "exe", "msi", "dmg", "apk", "aab", "iso", "flatpakref"]),
    ("Code", &["py", "js", "ts", "tsx", "rs", "html", "css", "json", "ipynb", "java", "c", "cpp", "h", "sh", "xml", "yml", "yaml", "toml", "sql"]),
];
/// A download still on its way, or just finished, is not moved from under its program.
const SETTLED: Duration = Duration::from_secs(120);
const MAX_FILES: usize = 5000;

#[derive(Debug, Clone, Serialize)]
pub struct Group {
    pub name: &'static str,
    pub count: usize,
    pub bytes: u64,
    pub samples: Vec<String>,
    #[serde(skip)]
    files: Vec<PathBuf>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Plan {
    pub dir: PathBuf,
    pub count: usize,
    pub groups: Vec<Group>,
}

fn kind(path: &Path) -> Option<usize> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    KINDS.iter().position(|(_, all)| all.contains(&ext.as_str()))
}

pub fn plan(dir: &Path) -> Result<Plan> {
    let mut groups: Vec<Group> = KINDS.iter().map(|(name, _)| Group { name, count: 0, bytes: 0, samples: Vec::new(), files: Vec::new() }).collect();
    let mut found: Vec<(SystemTime, PathBuf, u64)> = std::fs::read_dir(dir)
        .with_context(|| format!("{} could not be opened", dir.display()))?
        .flatten()
        .filter_map(|e| {
            let hidden = e.file_name().to_string_lossy().starts_with('.');
            // The entry's own kind: a link is not followed.
            let meta = e.metadata().ok().filter(|m| m.is_file() && !hidden)?;
            let at = meta.modified().ok()?;
            at.elapsed().is_ok_and(|age| age > SETTLED).then(|| (at, e.path(), meta.len()))
        })
        .take(MAX_FILES)
        .collect();
    found.sort_by_key(|f| std::cmp::Reverse(f.0));
    for (_, path, bytes) in found {
        let Some(group) = kind(&path).map(|k| &mut groups[k]) else { continue };
        group.count += 1;
        group.bytes += bytes;
        if group.samples.len() < 3 {
            group.samples.extend(path.file_name().map(|n| n.to_string_lossy().into_owned()));
        }
        group.files.push(path);
    }
    groups.retain(|g| g.count > 0);
    Ok(Plan { dir: dir.to_path_buf(), count: groups.iter().map(|g| g.count).sum(), groups })
}

/// `name.pdf`, else `name (2).pdf`: nothing is ever written over.
fn free(dir: &Path, file: &Path) -> Option<PathBuf> {
    let stem = file.file_stem()?.to_string_lossy().into_owned();
    let ext = file.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default();
    std::iter::once(dir.join(file.file_name()?)).chain((2..1000).map(|n| dir.join(format!("{stem} ({n}){ext}")))).find(|p| !p.exists())
}

pub fn sort(records: &Records, dir: &Path, chosen: &[String]) -> Result<(Own, usize)> {
    let plan = plan(dir)?;
    let groups: Vec<&Group> = plan.groups.iter().filter(|g| chosen.iter().any(|c| c == g.name)).collect();
    if groups.is_empty() {
        bail!("There is nothing left to sort.");
    }
    let folder = dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let own = records.begin_own(&format!("Sorted {folder}"))?;
    let mut moved = 0;
    for group in groups {
        let into = dir.join(group.name);
        for file in &group.files {
            let Some(to) = free(&into, file) else { continue };
            // Written down one by one, so what was done before a failure can still be taken back.
            let pending = records.moves(&own.id, file.clone(), to.clone());
            moved += usize::from(move_path(file, &to).is_ok());
            records.after(&own.id, pending);
        }
    }
    Ok((own, moved))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_full_folder_is_sorted_by_kind_and_put_back() {
        let tmp = crate::file_changes::Scratch::new();
        let dir = tmp.path().join("Downloads");
        std::fs::create_dir_all(dir.join("Pictures")).unwrap();
        let old = SystemTime::now() - Duration::from_secs(3600);
        for name in ["a.PNG", "b.jpg", "tax.pdf", "odd.xyz", ".hidden.pdf", "half.pdf.crdownload"] {
            std::fs::File::create(dir.join(name)).unwrap().set_modified(old).unwrap();
        }
        std::fs::write(dir.join("Pictures/b.jpg"), "another one").unwrap();
        std::fs::write(dir.join("fresh.pdf"), "still coming").unwrap();

        let shown = plan(&dir).unwrap();
        assert_eq!(shown.groups.iter().map(|g| (g.name, g.count)).collect::<Vec<_>>(), [("Pictures", 2), ("Documents", 1)]);
        let records = Records::at(tmp.path().join("undo"));
        let (own, moved) = sort(&records, &dir, &["Pictures".into(), "Documents".into()]).unwrap();
        assert_eq!((moved, own.title.as_str()), (3, "Sorted Downloads"));
        assert!(dir.join("Pictures/b (2).jpg").exists() && dir.join("Documents/tax.pdf").exists());
        assert_eq!(std::fs::read_to_string(dir.join("Pictures/b.jpg")).unwrap(), "another one");
        assert!(dir.join("odd.xyz").exists() && dir.join("fresh.pdf").exists() && dir.join("half.pdf.crdownload").exists());

        assert_eq!(records.undo(&own.id, None).back, 3);
        assert!(dir.join("a.PNG").exists() && dir.join("b.jpg").exists() && dir.join("tax.pdf").exists());
        assert!(!dir.join("Documents").exists() && dir.join("Pictures/b.jpg").exists());
        assert!(sort(&records, &dir, &["Slides".into()]).is_err());
    }
}

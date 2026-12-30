//! The app's own "choose files" window: one folder at a time, the usual places, and small pictures.
//! Nothing is read until the person opens a folder, and only what they pick is copied.

use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant, UNIX_EPOCH};

use anyhow::{Context, Result, bail};
use serde::Serialize;

/// 1 folder per click × its entries. A folder longer than this is cut, newest first, and says so.
const MAX_ENTRIES: usize = 1500;
const MAX_SCAN: usize = MAX_ENTRIES * 2;
const PLACES_CACHE_TTL: Duration = Duration::from_secs(30);
type PlacesCacheEntry = (Instant, PathBuf, Vec<Place>);
static PLACES_CACHE: OnceLock<Mutex<Option<PlacesCacheEntry>>> = OnceLock::new();
const MAX_RECENT: usize = 48;
/// The width of a small picture. The window shows them at about half of this.
const THUMB_W: u32 = 320;
const MAX_THUMB_SOURCE: u64 = 24 * 1024 * 1024;

#[derive(Debug, Serialize)]
pub struct Entry {
    pub name: String,
    pub path: String,
    pub dir: bool,
    pub size: u64,
    pub modified: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct Place {
    pub id: String,
    pub name: String,
    pub path: String,
}

#[derive(Debug, Serialize)]
pub struct Folder {
    /// Empty for the list of recent files.
    pub path: String,
    pub parent: Option<String>,
    pub home: String,
    pub places: Vec<Place>,
    pub entries: Vec<Entry>,
    pub cut: bool,
}

fn home() -> Result<PathBuf> {
    std::env::var_os("HOME").map(PathBuf::from).context("HOME is not set")
}

fn entry(path: &Path) -> Option<Entry> {
    // Follows links, so a linked folder opens like any other. A broken link is left out.
    let meta = std::fs::metadata(path).ok()?;
    if !meta.is_dir() && !meta.is_file() {
        return None;
    }
    Some(Entry {
        name: path.file_name()?.to_string_lossy().into_owned(),
        path: path.to_str()?.to_string(),
        dir: meta.is_dir(),
        size: if meta.is_dir() { 0 } else { meta.len() },
        modified: meta.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs()),
    })
}

/// The person's own folders, by the names their desktop gives them.
fn places(home: &Path) -> Vec<Place> {
    let cache = PLACES_CACHE.get_or_init(|| Mutex::new(None));
    if let Some((at, cached_home, cached_places)) = cache.lock().unwrap().as_ref()
        && cached_home == home
        && at.elapsed() < PLACES_CACHE_TTL
    {
        return cached_places.clone();
    }
    let config = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from).unwrap_or_else(|| home.join(".config"));
    let dirs = std::fs::read_to_string(config.join("user-dirs.dirs")).unwrap_or_default();
    let named = |key: &str, usual: &str| {
        dirs.lines()
            .find_map(|l| l.trim().strip_prefix(&format!("XDG_{key}_DIR=")).map(|v| v.trim_matches('"').to_string()))
            .map(|v| match v.strip_prefix("$HOME") {
                Some(rest) => home.join(rest.trim_start_matches('/')),
                None => PathBuf::from(v),
            })
            .unwrap_or_else(|| home.join(usual))
    };
    let mut out = vec![Place { id: "home".into(), name: "Home".into(), path: home.to_string_lossy().into_owned() }];
    for (id, key, usual) in [
        ("desktop", "DESKTOP", "Desktop"),
        ("downloads", "DOWNLOAD", "Downloads"),
        ("documents", "DOCUMENTS", "Documents"),
        ("pictures", "PICTURES", "Pictures"),
        ("videos", "VIDEOS", if cfg!(target_os = "macos") { "Movies" } else { "Videos" }),
        ("music", "MUSIC", "Music"),
    ] {
        let path = named(key, usual);
        if path != home && path.is_dir() {
            let name = path.file_name().map_or_else(|| usual.to_string(), |n| n.to_string_lossy().into_owned());
            out.push(Place { id: id.into(), name, path: path.to_string_lossy().into_owned() });
        }
    }
    let user = home.file_name().unwrap_or_default();
    for root in [Path::new("/media").join(user), Path::new("/run/media").join(user), PathBuf::from("/Volumes")] {
        for drive in std::fs::read_dir(root).into_iter().flatten().flatten().take(12) {
            if drive.path().is_dir() {
                let name = drive.file_name().to_string_lossy().into_owned();
                out.push(Place { id: "drive".into(), name, path: drive.path().to_string_lossy().into_owned() });
            }
        }
    }
    *cache.lock().unwrap() = Some((Instant::now(), home.to_path_buf(), out.clone()));
    out
}

fn unescape(raw: &str) -> String {
    let xml = raw.replace("&apos;", "'").replace("&quot;", "\"").replace("&lt;", "<").replace("&gt;", ">").replace("&amp;", "&");
    let bytes = xml.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let code = (bytes[i] == b'%').then(|| xml.get(i + 1..i + 3)).flatten().and_then(|h| u8::from_str_radix(h, 16).ok());
        out.push(code.unwrap_or(bytes[i]));
        i += if code.is_some() { 3 } else { 1 };
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Files that other programs opened or saved lately, newest first, from the desktop's own list.
fn recent(home: &Path) -> Vec<Entry> {
    let data = std::env::var_os("XDG_DATA_HOME").map(PathBuf::from).unwrap_or_else(|| home.join(".local/share"));
    let xml = std::fs::read_to_string(data.join("recently-used.xbel")).unwrap_or_default();
    let mut found: Vec<(&str, &str)> = xml
        .split("<bookmark ")
        .skip(1)
        .filter_map(|b| {
            let of = |key: &str| b.split_once(key)?.1.split('"').next();
            Some((of("modified=\"")?, of("href=\"file://")?))
        })
        .collect();
    // ISO times sort as text.
    found.sort_unstable_by(|a, b| b.0.cmp(a.0));
    found.into_iter().filter_map(|(_, href)| entry(Path::new(&unescape(href)))).filter(|e| !e.dir).take(MAX_RECENT).collect()
}

/// One folder. No path opens the home folder, and `recent:` the files used lately.
pub fn open(path: Option<&str>, hidden: bool) -> Result<Folder> {
    let home = home()?;
    let asked = path.map(str::trim).filter(|p| !p.is_empty());
    let mut folder = Folder {
        path: String::new(),
        parent: None,
        home: home.to_string_lossy().into_owned(),
        places: places(&home),
        entries: Vec::new(),
        cut: false,
    };
    if asked == Some("recent:") {
        folder.entries = recent(&home);
        return Ok(folder);
    }
    let dir = match asked {
        None | Some("~") => home,
        Some(p) => p.strip_prefix("~/").map_or_else(|| PathBuf::from(p), |rest| home.join(rest)),
    };
    if !dir.is_absolute() {
        bail!("a folder needs its full path");
    }
    let list = std::fs::read_dir(&dir).map_err(|err| match err.kind() {
        std::io::ErrorKind::PermissionDenied => anyhow::anyhow!("You don’t have permission to open this folder."),
        std::io::ErrorKind::NotFound => anyhow::anyhow!("This folder isn’t there any more."),
        _ => anyhow::anyhow!("This folder could not be opened."),
    })?;
    let mut scanned = 0usize;
    let mut hit_scan_cap = false;
    for item in list.flatten() {
        if !hidden && item.file_name().to_string_lossy().starts_with('.') {
            continue;
        }
        scanned += 1;
        if scanned > MAX_SCAN {
            hit_scan_cap = true;
            break;
        }
        if let Some(ent) = entry(&item.path()) {
            folder.entries.push(ent);
        }
    }
    if hit_scan_cap || folder.entries.len() > MAX_ENTRIES {
        folder.entries.sort_unstable_by_key(|e| (!e.dir, std::cmp::Reverse(e.modified)));
        folder.entries.truncate(MAX_ENTRIES);
        folder.cut = true;
    }
    folder.parent = dir.parent().map(|p| p.to_string_lossy().into_owned());
    folder.path = dir.to_string_lossy().into_owned();
    Ok(folder)
}

/// The desktop's own small picture of a file, if it made one and the file has not changed since.
fn desktop_thumb(path: &Path) -> Option<Vec<u8>> {
    use md5::{Digest, Md5};
    let mut uri = String::from("file://");
    for b in path.to_str()?.bytes() {
        if b.is_ascii_alphanumeric() || b"/-_.~!$&'()*+,;=:@".contains(&b) { uri.push(b as char) } else { uri.push_str(&format!("%{b:02X}")) }
    }
    let name = Md5::digest(uri.as_bytes()).iter().map(|b| format!("{b:02x}")).collect::<String>() + ".png";
    let cache = std::env::var_os("XDG_CACHE_HOME").map(PathBuf::from).or_else(|| home().ok().map(|h| h.join(".cache")))?.join("thumbnails");
    let changed = std::fs::metadata(path).ok()?.modified().ok()?;
    ["large", "x-large", "normal"].iter().find_map(|size| {
        let file = cache.join(size).join(&name);
        (std::fs::metadata(&file).ok()?.modified().ok()? >= changed).then(|| std::fs::read(file).ok())?
    })
}

/// A small picture of an image or a video. Nothing for a file that has none.
pub fn thumb(path: &str) -> Option<(&'static str, Vec<u8>)> {
    let path = Path::new(path);
    if !path.is_absolute() || !path.is_file() {
        return None;
    }
    if let Some(png) = desktop_thumb(path) {
        return Some(("image/png", png));
    }
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    let mime = match ext.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "gif" => "image/gif",
        _ => return None,
    };
    let size = std::fs::metadata(path).ok()?.len();
    if size > MAX_THUMB_SOURCE {
        return None;
    }
    let bytes = std::fs::read(path).ok()?;
    if ext == "png"
        && size > 60_000
        && let Some((w, h, rgb)) = crate::preview_codec::decode_png(&bytes)
        && w > THUMB_W
    {
        let (w, h, small) = crate::preview_codec::resize_rgb(&rgb, w, h, THUMB_W, (h * THUMB_W / w).max(1));
        return Some(("image/jpeg", crate::preview_codec::encode_jpeg_rgb(&small, w, h, 80)));
    }
    // The browser scales these itself. A very large one shows its icon instead.
    (size < 1_500_000).then_some((mime, bytes))
}

/// What a small `.json` file says. Any other kind of file is refused.
pub fn json(path: &str) -> Result<serde_json::Value> {
    let path = Path::new(path);
    if !path.is_absolute() || !path.extension().is_some_and(|e| e.eq_ignore_ascii_case("json")) {
        bail!("choose a .json file");
    }
    let meta = std::fs::metadata(path).context("this file could not be opened")?;
    if !meta.is_file() || meta.len() > 2 * 1024 * 1024 {
        bail!("this file is too large to be saved settings");
    }
    serde_json::from_slice(&std::fs::read(path)?).context("this file is not valid JSON")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_lists_what_is_in_it_and_hides_dot_files() {
        let dir = std::env::temp_dir().join(format!("tm-browse-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("inner")).unwrap();
        std::fs::write(dir.join("note.txt"), "hello").unwrap();
        std::fs::write(dir.join(".secret"), "x").unwrap();
        let at = dir.to_str().unwrap();
        let mut names: Vec<_> = open(Some(at), false).unwrap().entries.into_iter().map(|e| (e.name, e.dir, e.size)).collect();
        names.sort();
        assert_eq!(names, [("inner".into(), true, 0), ("note.txt".into(), false, 5)]);
        assert_eq!(open(Some(at), true).unwrap().entries.len(), 3);
        assert_eq!(open(Some(at), false).unwrap().parent.as_deref(), dir.parent().and_then(Path::to_str));
        assert!(open(Some("relative/path"), false).is_err());
        assert!(open(Some(&format!("{at}/gone")), false).unwrap_err().to_string().contains("isn’t there"));
        std::fs::write(dir.join("kept.json"), r#"{"a":1}"#).unwrap();
        assert_eq!(json(dir.join("kept.json").to_str().unwrap()).unwrap()["a"], 1);
        assert!(json(dir.join("note.txt").to_str().unwrap()).is_err());
        assert!(thumb(dir.join("note.txt").to_str().unwrap()).is_none());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn names_in_the_recent_list_are_read_back() {
        assert_eq!(unescape("/a%20b/c&amp;d%C3%A9.txt"), "/a b/c&dé.txt");
        assert_eq!(unescape("/100%/x"), "/100%/x");
    }
}

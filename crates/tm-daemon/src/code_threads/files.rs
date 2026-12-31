//! The files of a thread, to look at and to change by hand. Nothing outside its folder, and never a key or a login.

use std::io::Write;
use std::path::{Path, PathBuf};

use anyhow::{Context, bail};
use serde::Serialize;

/// A longer text is not for reading here.
const TEXT: u64 = 2 * 1024 * 1024;
const PICTURE: u64 = 24 * 1024 * 1024;
/// A folder with more in it is cut, as `node_modules` would be.
const MANY: usize = 2000;

#[derive(Debug, Serialize, PartialEq)]
pub struct Item {
    pub name: String,
    pub dir: bool,
    /// Git leaves it out, as it does what is built.
    pub ignored: bool,
}

#[derive(Debug, Serialize)]
pub struct Listed {
    pub items: Vec<Item>,
    pub cut: bool,
}

#[derive(Debug, Serialize)]
pub struct Text {
    /// None when there is nothing to read in it: `why` says it.
    pub text: Option<String>,
    pub why: Option<String>,
    /// What it was when it was read. A change is only written over the same.
    pub mark: String,
    pub size: u64,
}

/// The real place of `path`, which has to be in the folder also after every link was followed.
fn inside(cwd: &Path, path: &str) -> anyhow::Result<PathBuf> {
    let root = cwd.canonicalize().context("the folder is gone")?;
    let real = root.join(path).canonicalize().with_context(|| format!("there is no {path}"))?;
    if !real.starts_with(&root) {
        bail!("that is outside the folder of this thread");
    }
    let near = real.strip_prefix(&root).unwrap();
    // The folder itself may lie anywhere. What counts is what is asked for in it.
    if crate::api::desk::sensitive(near) || crate::api::desk::sensitive(Path::new(path)) {
        bail!("keys, logins and .git are not shown here");
    }
    Ok(real)
}

/// What is in one folder: folders first, then files, each by name.
pub fn list(cwd: &Path, dir: &str) -> anyhow::Result<Listed> {
    let real = inside(cwd, dir)?;
    let mut items = Vec::new();
    for entry in std::fs::read_dir(&real)?.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name == ".git" {
            continue;
        }
        // A link to a folder opens like one.
        items.push(Item { dir: entry.path().is_dir(), name, ignored: false });
    }
    items.sort_by(|a, b| b.dir.cmp(&a.dir).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())));
    let cut = items.len() > MANY;
    items.truncate(MANY);
    let asked = items.iter().map(|i| i.name.as_str()).collect::<Vec<_>>().join("\0");
    let left_out = left_out(&real, &asked);
    for item in &mut items {
        item.ignored = left_out.iter().any(|n| *n == item.name);
    }
    Ok(Listed { items, cut })
}

fn left_out(dir: &Path, names: &str) -> std::collections::HashSet<String> {
    let run = || -> std::io::Result<Vec<u8>> {
        let mut child = std::process::Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(["check-ignore", "-z", "--stdin"])
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .spawn()?;
        let mut input = child.stdin.take().unwrap();
        let names = names.to_string();
        // Written from beside, so that neither side waits for the other with a full pipe.
        let writer = std::thread::spawn(move || input.write_all(names.as_bytes()));
        let out = child.wait_with_output()?;
        let _ = writer.join();
        Ok(out.stdout)
    };
    let out = run().unwrap_or_default();
    out.split(|b| *b == 0).filter(|n| !n.is_empty()).map(|n| String::from_utf8_lossy(n).into_owned()).collect()
}

fn mark(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(bytes).iter().take(12).map(|b| format!("{b:02x}")).collect()
}

pub fn read(cwd: &Path, path: &str) -> anyhow::Result<Text> {
    let real = inside(cwd, path)?;
    let meta = std::fs::metadata(&real)?;
    let no = |why: &str| Text { text: None, why: Some(why.into()), mark: String::new(), size: meta.len() };
    if !meta.is_file() {
        return Ok(no("That is not a file."));
    }
    if meta.len() > TEXT {
        return Ok(no("This file is too long to read here."));
    }
    let bytes = std::fs::read(&real)?;
    if bytes.iter().take(8000).any(|b| *b == 0) {
        return Ok(no("There is no text in this file."));
    }
    let mark = mark(&bytes);
    Ok(match String::from_utf8(bytes) {
        Ok(text) => Text { text: Some(text), why: None, mark, size: meta.len() },
        Err(_) => no("This file is not written in UTF-8, so it is not opened here."),
    })
}

/// Write a file the person changed. Refused when it is no longer what they had before them.
pub fn save(cwd: &Path, path: &str, text: &str, was: &str) -> anyhow::Result<String> {
    let real = inside(cwd, path)?;
    if text.len() as u64 > TEXT {
        bail!("that is too long to save here");
    }
    if mark(&std::fs::read(&real)?) != was {
        bail!("it was changed since you opened it");
    }
    // Written beside it and put in its place, so that nobody ever reads half of it.
    let dir = real.parent().context("it has no folder")?;
    let beside = dir.join(format!(".{}.{}", real.file_name().unwrap_or_default().to_string_lossy(), crate::secret::random_hex(4)?));
    let put = || -> std::io::Result<()> {
        let mut file = std::fs::OpenOptions::new().write(true).create_new(true).open(&beside)?;
        file.write_all(text.as_bytes())?;
        file.set_permissions(std::fs::metadata(&real)?.permissions())?;
        file.sync_all()?;
        std::fs::rename(&beside, &real)
    };
    if let Err(err) = put() {
        let _ = std::fs::remove_file(&beside);
        return Err(err.into());
    }
    Ok(mark(text.as_bytes()))
}

/// A picture of the project.
pub fn picture(cwd: &Path, path: &str) -> anyhow::Result<(&'static str, Vec<u8>)> {
    shown(&inside(cwd, path)?)
}

/// The bytes of a picture and what kind it is. Anything else is refused: a page that is served from here could act as the app.
pub fn shown(real: &Path) -> anyhow::Result<(&'static str, Vec<u8>)> {
    let kind = match real.extension().and_then(|e| e.to_str()).unwrap_or("").to_lowercase().as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "avif" => "image/avif",
        "bmp" => "image/bmp",
        "ico" => "image/x-icon",
        _ => bail!("that is not a picture"),
    };
    if std::fs::metadata(real)?.len() > PICTURE {
        bail!("that picture is too large to show");
    }
    Ok((kind, std::fs::read(real)?))
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Dir(PathBuf);
    impl Dir {
        fn new() -> Dir {
            let dir = std::env::temp_dir().join(format!("tm-files-{}", crate::secret::random_hex(6).unwrap()));
            std::fs::create_dir_all(&dir).unwrap();
            Dir(dir)
        }
        fn path(&self) -> &Path {
            &self.0
        }
    }
    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn only_what_is_in_the_folder_and_no_keys() {
        let dir = Dir::new();
        let root = dir.path().join("project");
        std::fs::create_dir_all(root.join("src")).unwrap();
        assert!(std::process::Command::new("git").arg("-C").arg(&root).args(["init", "-q"]).status().unwrap().success());
        std::fs::write(root.join("src/a.rs"), "fn a() {}\n").unwrap();
        std::fs::write(root.join(".gitignore"), "built\n").unwrap();
        std::fs::create_dir(root.join("built")).unwrap();
        std::fs::write(root.join(".env"), "KEY=1").unwrap();
        std::fs::write(dir.path().join("other.txt"), "not yours").unwrap();

        let all = list(&root, "").unwrap();
        assert_eq!(all.items.iter().map(|i| (i.name.as_str(), i.dir, i.ignored)).collect::<Vec<_>>(), [("built", true, true), ("src", true, false), (".env", false, false), (".gitignore", false, false)]);
        assert_eq!(read(&root, "src/a.rs").unwrap().text.unwrap(), "fn a() {}\n");
        for no in ["../other.txt", "/etc/hostname", ".env", ".git/config"] {
            assert!(read(&root, no).is_err(), "{no}");
        }
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(dir.path().join("other.txt"), root.join("link.txt")).unwrap();
            assert!(read(&root, "link.txt").is_err());
            assert!(save(&root, "link.txt", "x", "").is_err());
        }
        std::fs::write(root.join("x.bin"), [1u8, 0, 2]).unwrap();
        assert!(read(&root, "x.bin").unwrap().text.is_none());
        assert!(picture(&root, "src/a.rs").is_err());
    }

    #[test]
    fn a_change_is_written_only_over_what_was_read() {
        let dir = Dir::new();
        let file = dir.path().join("run.sh");
        std::fs::write(&file, "echo 1\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let was = read(dir.path(), "run.sh").unwrap().mark;
        let now = save(dir.path(), "run.sh", "echo 2\n", &was).unwrap();
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "echo 2\n");
        assert_eq!(save(dir.path(), "run.sh", "echo 3\n", &was).unwrap_err().to_string(), "it was changed since you opened it");
        assert_eq!(read(dir.path(), "run.sh").unwrap().mark, now);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&file).unwrap().permissions().mode() & 0o777, 0o755);
        }
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    }
}

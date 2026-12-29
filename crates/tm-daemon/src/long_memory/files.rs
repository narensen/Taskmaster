//! Documents: which ones are read, and the words in them.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant, UNIX_EPOCH};

const BIGGEST: u64 = 40 * 1024 * 1024;
const LONGEST: usize = 3_000_000;
const MOST: usize = 100_000;

const TEXT: &[&str] = &["txt", "md", "markdown", "rst", "org", "tex", "csv", "tsv", "json", "yaml", "yml", "xml", "srt", "vtt", "log", "eml", "ics", "vcf"];
const PAGES: &[&str] = &["html", "htm"];
const OFFICE: &[&str] = &["pdf", "docx", "pptx", "xlsx"];
/// Made by programs for programs.
const NOT_THESE: &[&str] = &["node_modules", "target", "dist", "build", "venv", "__pycache__", "vendor", "$RECYCLE.BIN", "System Volume Information"];

fn ending(path: &Path) -> String {
    path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default()
}

/// A name that says the file holds keys or passwords. Such a file is never opened.
fn holds_secrets(path: &Path) -> bool {
    let name = path.file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default();
    ["password", "passwd", "passwort", "secret", "credential", "recovery code", "recovery-code", "backup code", "backup-code", "seed phrase", "private key", "private-key", "id_rsa", "id_ed25519", "keystore", "wallet", "token"]
        .iter()
        .any(|w| name.contains(w))
}

pub fn readable(path: &Path) -> bool {
    let end = ending(path);
    let known = [TEXT, PAGES, OFFICE].iter().any(|l| l.contains(&end.as_str()));
    let hidden = path.file_name().is_none_or(|n| n.to_string_lossy().starts_with(['.', '~']));
    known && !hidden && !holds_secrets(path)
}

pub fn changed_at(path: &Path) -> Option<u64> {
    let meta = path.metadata().ok().filter(|m| m.is_file() && m.len() > 0 && m.len() <= BIGGEST)?;
    Some(meta.modified().ok()?.duration_since(UNIX_EPOCH).ok()?.as_secs())
}

/// Every document under `folder` with the time it last changed. Links are not followed.
pub fn walk(folder: &Path) -> HashMap<PathBuf, u64> {
    let mut found = HashMap::new();
    let mut left = vec![folder.to_path_buf()];
    while let Some(dir) = left.pop() {
        for entry in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
            let Ok(kind) = entry.file_type() else { continue };
            let name = entry.file_name().to_string_lossy().into_owned();
            let path = entry.path();
            if kind.is_dir() && !name.starts_with('.') && !NOT_THESE.contains(&name.as_str()) && !path.join("memory.db").exists() {
                left.push(path);
            } else if kind.is_file() && readable(&path) && let Some(at) = changed_at(&path) {
                found.insert(path, at);
                if found.len() == MOST {
                    return found;
                }
            }
        }
    }
    found
}

const READER: &str = r#"
import sys, warnings, logging
warnings.filterwarnings("ignore"); logging.disable(logging.CRITICAL)
sys.stdout.reconfigure(encoding="utf-8", errors="replace")
path, kind = sys.argv[1:3]
if kind == "pdf":
    import pypdf
    for page in pypdf.PdfReader(path).pages:
        print(page.extract_text() or "", end="\n\n")
elif kind == "docx":
    import docx
    from docx.table import Table
    for part in docx.Document(path).iter_inner_content():
        if isinstance(part, Table):
            for row in part.rows:
                print(" | ".join(dict.fromkeys(c.text.strip() for c in row.cells)))
        else:
            print(part.text)
elif kind == "pptx":
    import pptx
    def tell(shapes):
        for s in shapes:
            if s.has_text_frame: print(s.text_frame.text)
            if getattr(s, "has_table", False) and s.has_table:
                for row in s.table.rows: print(" | ".join(c.text for c in row.cells))
            if hasattr(s, "shapes"): tell(s.shapes)
    for n, slide in enumerate(pptx.Presentation(path).slides, 1):
        print(f"Slide {n}"); tell(slide.shapes)
        if slide.has_notes_slide: print(slide.notes_slide.notes_text_frame.text)
        print()
elif kind == "xlsx":
    import openpyxl
    for sheet in openpyxl.load_workbook(path, read_only=True, data_only=True).worksheets:
        print(sheet.title)
        for row in sheet.iter_rows(values_only=True, max_row=20000):
            cells = [str(c) for c in row if c is not None]
            if cells: print(" | ".join(cells))
        print()
"#;

/// Runs a helper with a limit on its time. A broken PDF can keep one busy for ever.
fn said_by(cmd: &mut Command) -> Option<String> {
    use std::io::Read as _;
    let mut child = cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().ok()?;
    let out = child.stdout.take()?;
    let reader = std::thread::spawn(move || {
        let mut text = Vec::new();
        let _ = out.take(LONGEST as u64 * 4).read_to_end(&mut text);
        text
    });
    let until = Instant::now() + Duration::from_secs(90);
    let fine = loop {
        match child.try_wait() {
            Ok(Some(end)) => break end.success(),
            Ok(None) if Instant::now() < until => std::thread::sleep(Duration::from_millis(25)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                break false;
            }
        }
    };
    let text = reader.join().ok()?;
    fine.then(|| String::from_utf8_lossy(&text).into_owned())
}

/// The words in a document. None when it has none, or none that can be read, such as a scan.
pub fn text_of(path: &Path) -> Option<String> {
    let end = ending(path);
    if !readable(path) {
        return None;
    }
    let text = if OFFICE.contains(&end.as_str()) {
        let quick = (end == "pdf").then(|| tm_harness::sandbox::resolve_binary("pdftotext").ok()).flatten();
        let first = quick.and_then(|tool| said_by(Command::new(tool).args(["-enc", "UTF-8", "-nopgbrk"]).arg(path).arg("-")));
        first.or_else(|| said_by(Command::new(crate::doc_tools::doc_venv_python().ok()?).args(["-I", "-c", READER]).arg(path).arg(&end)))?
    } else {
        let bytes = std::fs::read(path).ok()?;
        if bytes.iter().take(4096).any(|b| *b == 0) {
            return None;
        }
        let text = String::from_utf8_lossy(&bytes).into_owned();
        if PAGES.contains(&end.as_str()) { crate::web_access::html_to_markdown(&text) } else { text }
    };
    let mut clean = String::with_capacity(text.len().min(LONGEST));
    let mut empty = 0;
    for line in text.lines().map(str::trim_end) {
        empty = if line.trim().is_empty() { empty + 1 } else { 0 };
        if empty < 2 {
            clean.push_str(line);
            clean.push('\n');
        }
        if clean.len() > LONGEST {
            break;
        }
    }
    let clean = crate::redact::redact_with_runtime(clean.trim()).into_owned();
    (!clean.is_empty()).then_some(clean)
}

/// The folders a person may give: a real one, and not everything they have.
pub fn may_read(folder: &Path) -> Result<PathBuf, String> {
    let real = folder.canonicalize().map_err(|_| format!("There is no folder {}.", folder.display()))?;
    if !real.is_dir() {
        return Err(format!("{} is not a folder.", real.display()));
    }
    let home = crate::settings::home_dir().and_then(|h| h.canonicalize().ok());
    let hidden = |p: &Path| p.components().any(|c| c.as_os_str().to_string_lossy().starts_with('.'));
    if real.parent().is_none() || home.as_ref().is_some_and(|h| h.starts_with(&real)) {
        return Err("That is everything on this computer. Choose a folder inside it, such as Documents.".into());
    }
    let own = home.and_then(|h| real.strip_prefix(h).ok().map(Path::to_path_buf));
    let system = ["/etc", "/usr", "/var", "/proc", "/sys", "/dev", "/boot", "/root"].iter().any(|s| real.starts_with(s));
    if own.as_deref().is_some_and(hidden) || system {
        return Err("Programs keep their own things in that folder. Choose one with your documents.".into());
    }
    Ok(real)
}

/// What stands in the memory for `folder` and is not in it any more.
pub fn gone(kept: Vec<String>, folder: &Path, there: &HashMap<PathBuf, u64>) -> Vec<String> {
    let there: HashSet<&Path> = there.keys().map(PathBuf::as_path).collect();
    kept.into_iter().filter(|p| Path::new(p).starts_with(folder) && !there.contains(Path::new(p))).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_documents_are_read_and_never_a_file_of_passwords() {
        let dir = std::env::temp_dir().join(format!("tm-files-{}", crate::secret::random_hex(6).unwrap()));
        for (name, text) in [
            ("lease.md", "The lease ends in May. My password is hunter22secret"),
            ("page.html", "<p>The <b>ferry</b> leaves at nine</p><script>x()</script>"),
            ("my passwords.txt", "bank: 1234"),
            (".hidden.md", "no"),
            ("node_modules/a/readme.md", "no"),
            ("photo.jpg", "no"),
        ] {
            let path = dir.join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
        let mut found: Vec<_> = walk(&dir).into_keys().map(|p| p.file_name().unwrap().to_string_lossy().into_owned()).collect();
        found.sort();
        assert_eq!(found, ["lease.md", "page.html"]);
        let lease = text_of(&dir.join("lease.md")).unwrap();
        assert!(lease.contains("ends in May") && !lease.contains("hunter22"), "{lease}");
        let page = text_of(&dir.join("page.html")).unwrap();
        assert!(page.contains("ferry") && !page.contains("x()"), "{page}");
        assert!(text_of(&dir.join("my passwords.txt")).is_none());
        assert_eq!(gone(vec![dir.join("old.md").display().to_string(), "/elsewhere/a.md".into()], &dir, &walk(&dir)), [dir.join("old.md").display().to_string()]);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn the_whole_computer_is_not_a_folder_to_read() {
        assert!(may_read(Path::new("/")).is_err());
        assert!(may_read(Path::new("/etc")).is_err());
        assert!(may_read(Path::new("/no/such/place")).is_err());
    }
}

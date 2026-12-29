//! Native Document & Presentation Studio (`.pptx` & `.docx`) for Taskmaster Computer Use.
//!
//! Provides built-in MCP tools (`doc_create_pptx`, `doc_create_docx`, `doc_inspect`,
//! `doc_edit_pptx`, `doc_edit_docx`), persistent artifact storage under
//! `~/.taskmaster/computer-docs/<id>/`, optional copies into `~/Documents/Taskmaster/`,
//! and automatic LibreOffice headless -> `pdftoppm` slide/page PNG rendering for
//! inline preview inside `/computer`.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, bail};
use base64::Engine as _;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tm_dictionary::{Extension, Grant};

const ENGINE_PY: &str = include_str!("doc_engine.py");
const MAX_UPLOAD_BYTES: usize = 25 * 1024 * 1024;
static VENV_INIT_LOCK: OnceLock<Mutex<()>> = OnceLock::new();

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn docs_root() -> Result<PathBuf> {
    let home = std::env::var_os("HOME").context("HOME is not set")?;
    let dir = PathBuf::from(home).join(".taskmaster").join("computer-docs");
    std::fs::create_dir_all(&dir)?;
    Ok(dir)
}

fn user_documents_dir() -> Option<PathBuf> {
    let home = std::env::var_os("HOME")?;
    let dir = PathBuf::from(home).join("Documents").join("Taskmaster");
    let _ = std::fs::create_dir_all(&dir);
    Some(dir)
}

pub(crate) fn doc_venv_python() -> Result<PathBuf> {
    let home = std::env::var_os("HOME").context("HOME is not set")?;
    let venv = PathBuf::from(home).join(".taskmaster").join("doc-venv");
    let py = venv.join("bin").join("python");
    if py.is_file() {
        return Ok(py);
    }
    let lock = VENV_INIT_LOCK.get_or_init(|| Mutex::new(()));
    let _guard = lock.lock().unwrap();
    if py.is_file() {
        return Ok(py);
    }
    std::fs::create_dir_all(venv.parent().unwrap())?;
    let packages = [
        "python-pptx",
        "python-docx",
        "matplotlib",
        "openpyxl",
        "pypdf",
        "lxml",
        "pillow",
    ];
    if let Ok(uv) = tm_harness::sandbox::resolve_binary("uv") {
        let st = Command::new(&uv)
            .args(["venv", &venv.display().to_string()])
            .stdin(Stdio::null())
            .status()
            .context("failed to run uv venv")?;
        if !st.success() {
            bail!("uv venv exited with {st}");
        }
        let mut cmd = Command::new(&uv);
        cmd.args(["pip", "install", "--python", &py.display().to_string()]);
        cmd.args(packages);
        let st2 = cmd
            .stdin(Stdio::null())
            .status()
            .context("failed to install doc libraries via uv")?;
        if !st2.success() {
            bail!("uv pip install exited with {st2}");
        }
    } else {
        let st = Command::new("python3")
            .args(["-m", "venv", &venv.display().to_string()])
            .stdin(Stdio::null())
            .status()
            .context("failed to create python3 doc-venv")?;
        if !st.success() {
            bail!("python3 -m venv exited with {st}");
        }
        let pip = venv.join("bin").join("pip");
        let mut cmd = Command::new(pip);
        cmd.arg("install").args(packages);
        let st2 = cmd
            .stdin(Stdio::null())
            .status()
            .context("failed to install doc libraries via pip")?;
        if !st2.success() {
            bail!("pip install exited with {st2}");
        }
    }
    if !py.is_file() {
        bail!("doc-venv python missing after setup at {}", py.display());
    }
    Ok(py)
}

const TM_THEME_PY: &str = r#"from doc_engine import (
    PPTX_THEMES as THEMES,
    resolve_pptx_theme as resolve_theme,
    _blend_hex as blend_hex,
    hex_to_rgb_tuple,
)

def rgb(hex_str):
    from pptx.dml.color import RGBColor
    return RGBColor(*hex_to_rgb_tuple(hex_str))
"#;

fn ensure_engine_script() -> Result<PathBuf> {
    let root = docs_root()?;
    let script = root.join("doc_engine.py");
    let needs_write = match std::fs::read_to_string(&script) {
        Ok(existing) => existing != ENGINE_PY,
        Err(_) => true,
    };
    if needs_write {
        std::fs::write(&script, ENGINE_PY)?;
    }
    let theme_helper = root.join("tm_theme.py");
    let needs_theme = match std::fs::read_to_string(&theme_helper) {
        Ok(existing) => existing != TM_THEME_PY,
        Err(_) => true,
    };
    if needs_theme {
        std::fs::write(&theme_helper, TM_THEME_PY)?;
    }
    Ok(script)
}

pub fn sanitize_filename(raw: &str, default_ext: &str) -> String {
    let base = Path::new(raw)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("document");
    let mut clean: String = base
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') {
                c
            } else if c.is_whitespace() {
                '_'
            } else {
                '-'
            }
        })
        .collect();
    while clean.contains("..") {
        clean = clean.replace("..", ".");
    }
    clean = clean.trim_matches(|c| matches!(c, '.' | '-' | '_')).to_string();
    if clean.is_empty() {
        clean = "document".to_string();
    }
    if !default_ext.is_empty() {
        let dot_ext = if default_ext.starts_with('.') {
            default_ext.to_ascii_lowercase()
        } else {
            format!(".{}", default_ext.to_ascii_lowercase())
        };
        if !clean.to_ascii_lowercase().ends_with(&dot_ext) {
            clean.push_str(&dot_ext);
        }
    }
    clean
}

fn infer_kind(filename: &str) -> String {
    match Path::new(filename)
        .extension()
        .and_then(|s| s.to_str())
        .map(|s| s.to_ascii_lowercase())
        .as_deref()
    {
        Some("pptx" | "ppt" | "odp") => "pptx".into(),
        Some("docx" | "doc" | "odt" | "rtf") => "docx".into(),
        Some("pdf") => "pdf".into(),
        Some("xlsx" | "xls" | "csv") => "xlsx".into(),
        Some("md" | "txt") => "text".into(),
        _ => "file".into(),
    }
}

pub fn content_type_for(filename: &str) -> &'static str {
    match Path::new(filename)
        .extension()
        .and_then(|s| s.to_str())
        .map(|s| s.to_ascii_lowercase())
        .as_deref()
    {
        Some("pptx") => "application/vnd.openxmlformats-officedocument.presentationml.presentation",
        Some("docx") => "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        Some("xlsx") => "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        Some("pdf") => "application/pdf",
        Some("png") => "image/png",
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("md") => "text/markdown; charset=utf-8",
        Some("txt" | "csv") => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DocArtifact {
    pub id: String,
    pub filename: String,
    /// "pptx" | "docx" | "pdf" | "xlsx" | "text" | "file"
    pub kind: String,
    pub title: String,
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub desktop_path: Option<String>,
    pub size_bytes: u64,
    pub page_count: usize,
    /// "generated" | "edited" | "uploaded"
    pub source: String,
    pub created_at: u64,
    pub preview_urls: Vec<String>,
    pub download_url: String,
}

fn is_valid_doc_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 48
        && id.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
}

fn new_doc_id(prefix: &str) -> String {
    format!("{prefix}-{}", crate::secret::random_hex(4).unwrap_or_else(|_| "0000".into()))
}

fn doc_dir(id: &str) -> Result<PathBuf> {
    if !is_valid_doc_id(id) {
        bail!("invalid document id `{id}`");
    }
    Ok(docs_root()?.join(id))
}

fn save_meta(artifact: &DocArtifact) -> Result<()> {
    let dir = doc_dir(&artifact.id)?;
    std::fs::create_dir_all(&dir)?;
    let bytes = serde_json::to_vec_pretty(artifact)?;
    std::fs::write(dir.join("meta.json"), bytes)?;
    Ok(())
}

pub fn get_artifact(id: &str) -> Option<DocArtifact> {
    let dir = doc_dir(id).ok()?;
    let raw = std::fs::read_to_string(dir.join("meta.json")).ok()?;
    serde_json::from_str(&raw).ok()
}

pub fn list_artifacts(limit: usize) -> Vec<DocArtifact> {
    let Ok(root) = docs_root() else {
        return Vec::new();
    };
    let Ok(entries) = std::fs::read_dir(root) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for entry in entries.flatten() {
        let meta_path = entry.path().join("meta.json");
        if let Ok(raw) = std::fs::read_to_string(&meta_path)
            && let Ok(art) = serde_json::from_str::<DocArtifact>(&raw)
        {
            out.push(art);
        }
    }
    out.sort_by(|a, b| b.created_at.cmp(&a.created_at).then_with(|| b.id.cmp(&a.id)));
    out.truncate(limit);
    out
}

pub fn read_artifact_page_png(id: &str, page: usize) -> Result<Vec<u8>> {
    if page == 0 || page > 200 {
        bail!("invalid page number {page}");
    }
    let dir = doc_dir(id)?;
    let path = dir.join("pages").join(format!("page-{page}.png"));
    if !path.is_file() {
        bail!("preview page {page} not found for `{id}`");
    }
    Ok(std::fs::read(path)?)
}

pub fn read_artifact_file(id: &str) -> Result<(DocArtifact, Vec<u8>)> {
    let art = get_artifact(id).with_context(|| format!("unknown document `{id}`"))?;
    let bytes = std::fs::read(&art.path).with_context(|| format!("could not read {}", art.path))?;
    Ok((art, bytes))
}

/// Render `.pptx` / `.docx` / `.pdf` / `.xlsx` to numbered PNG pages (`pages/page-1.png`...)
/// using an isolated LibreOffice profile so it never collides with an open GUI instance.
pub fn render_preview_pages(file_path: &Path, pages_dir: &Path) -> usize {
    let ext = file_path
        .extension()
        .and_then(|s| s.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();
    if !matches!(ext.as_str(), "pptx" | "ppt" | "odp" | "docx" | "doc" | "odt" | "pdf" | "xlsx") {
        return 0;
    }
    let _ = std::fs::create_dir_all(pages_dir);
    let tmp_dir = std::env::temp_dir().join(format!(
        "tm-doc-render-{}-{}",
        std::process::id(),
        crate::secret::random_hex(3).unwrap_or_else(|_| "000".into())
    ));
    let _ = std::fs::create_dir_all(&tmp_dir);

    let pdf_path = if ext == "pdf" {
        file_path.to_path_buf()
    } else {
        let Some(soffice) = tm_harness::sandbox::resolve_binary("soffice")
            .ok()
            .or_else(|| tm_harness::sandbox::resolve_binary("libreoffice").ok())
        else {
            let _ = std::fs::remove_dir_all(&tmp_dir);
            return 0;
        };
        let lo_profile = tmp_dir.join("lo-profile");
        let _ = std::fs::create_dir_all(&lo_profile);
        let status = Command::new(soffice)
            .arg(format!("-env:UserInstallation=file://{}", lo_profile.display()))
            .args(["--headless", "--norestore", "--nolockcheck", "--convert-to", "pdf", "--outdir"])
            .arg(&tmp_dir)
            .arg(file_path)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
        if !status.is_ok_and(|s| s.success()) {
            let _ = std::fs::remove_dir_all(&tmp_dir);
            return 0;
        }
        let stem = file_path.file_stem().and_then(|s| s.to_str()).unwrap_or("doc");
        let candidate = tmp_dir.join(format!("{stem}.pdf"));
        if candidate.is_file() {
            candidate
        } else {
            let found = std::fs::read_dir(&tmp_dir)
                .ok()
                .and_then(|rd| {
                    rd.flatten()
                        .map(|e| e.path())
                        .find(|p| p.extension().and_then(|e| e.to_str()) == Some("pdf"))
                });
            match found {
                Some(p) => p,
                None => {
                    let _ = std::fs::remove_dir_all(&tmp_dir);
                    return 0;
                }
            }
        }
    };

    let Ok(pdftoppm) = tm_harness::sandbox::resolve_binary("pdftoppm") else {
        let _ = std::fs::remove_dir_all(&tmp_dir);
        return 0;
    };
    let prefix = tmp_dir.join("pg");
    let st = Command::new(pdftoppm)
        .args(["-png", "-r", "140", "-l", "40"])
        .arg(&pdf_path)
        .arg(&prefix)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    if !st.is_ok_and(|s| s.success()) {
        let _ = std::fs::remove_dir_all(&tmp_dir);
        return 0;
    }

    let mut rendered: Vec<(usize, PathBuf)> = std::fs::read_dir(&tmp_dir)
        .ok()
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let p = e.path();
            let name = p.file_name()?.to_str()?;
            if !name.starts_with("pg-") || !name.ends_with(".png") {
                return None;
            }
            let num: usize = name.trim_start_matches("pg-").trim_end_matches(".png").parse().ok()?;
            Some((num, p))
        })
        .collect();
    rendered.sort_by_key(|(n, _)| *n);

    let mut count = 0usize;
    for (idx, (_, src)) in rendered.into_iter().enumerate() {
        let page_num = idx + 1;
        let dest = pages_dir.join(format!("page-{page_num}.png"));
        if std::fs::copy(&src, &dest).is_ok() {
            count = page_num;
        }
    }
    let _ = std::fs::remove_dir_all(&tmp_dir);
    count
}

/// Build a compact contact-sheet JPEG of rendered pages so the agent can visually inspect
/// its newly created/edited slides or pages in one image without wasting turns.
fn build_contact_sheet_jpeg(pages_dir: &Path, page_count: usize) -> Option<String> {
    if page_count == 0 {
        return None;
    }
    let py = doc_venv_python().ok()?;
    const SCRIPT: &str = r#"
import base64, io, os, sys
from PIL import Image, ImageDraw

pages_dir = sys.argv[1]
count = min(int(sys.argv[2]), 12)
imgs = []
for i in range(1, count + 1):
    p = os.path.join(pages_dir, f"page-{i}.png")
    if os.path.isfile(p):
        im = Image.open(p).convert("RGB")
        imgs.append((i, im))
if not imgs:
    sys.exit(1)

if len(imgs) == 1:
    im = imgs[0][1]
    im.thumbnail((1120, 760), Image.Resampling.LANCZOS)
    buf = io.BytesIO()
    im.save(buf, format="JPEG", quality=82, optimize=True)
    sys.stdout.write(base64.b64encode(buf.getvalue()).decode("ascii"))
    sys.exit(0)

cols = 2 if len(imgs) <= 4 else 3
rows = (len(imgs) + cols - 1) // cols
cell_w = 420
ratio = imgs[0][1].height / max(1, imgs[0][1].width)
cell_h = max(180, min(520, int(cell_w * ratio)))
pad = 14
sheet = Image.new("RGB", (cols * cell_w + (cols + 1) * pad, rows * cell_h + (rows + 1) * pad), (18, 18, 22))
draw = ImageDraw.Draw(sheet)
for idx, (num, im) in enumerate(imgs):
    r, c = divmod(idx, cols)
    im.thumbnail((cell_w, cell_h), Image.Resampling.LANCZOS)
    x = pad + c * (cell_w + pad) + (cell_w - im.width) // 2
    y = pad + r * (cell_h + pad) + (cell_h - im.height) // 2
    sheet.paste(im, (x, y))
    draw.rectangle([x, y, x + 28, y + 18], fill=(15, 23, 42))
    draw.text((x + 6, y + 3), str(num), fill=(248, 250, 252))

buf = io.BytesIO()
sheet.save(buf, format="JPEG", quality=80, optimize=True)
sys.stdout.write(base64.b64encode(buf.getvalue()).decode("ascii"))
"#;
    let out = Command::new(py)
        .args(["-c", SCRIPT, &pages_dir.display().to_string(), &page_count.to_string()])
        .stdin(Stdio::null())
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let b64 = String::from_utf8_lossy(&out.stdout).trim().to_string();
    (!b64.is_empty()).then_some(b64)
}

fn run_engine(cmd: &str, args: &Value) -> Result<Value> {
    let py = doc_venv_python()?;
    let script = ensure_engine_script()?;
    let tmp_args = std::env::temp_dir().join(format!(
        "tm-doc-args-{}-{}.json",
        std::process::id(),
        crate::secret::random_hex(4).unwrap_or_else(|_| "0000".into())
    ));
    std::fs::write(&tmp_args, serde_json::to_vec(args)?)?;
    let out = Command::new(&py)
        .arg(&script)
        .arg(cmd)
        .arg(&tmp_args)
        .stdin(Stdio::null())
        .output()
        .with_context(|| format!("failed to run doc_engine `{cmd}`"))?;
    let _ = std::fs::remove_file(&tmp_args);
    let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
    let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
    if let Ok(val) = serde_json::from_str::<Value>(&stdout) {
        if val.get("ok").and_then(Value::as_bool) == Some(true) {
            return Ok(val);
        }
        let err = val
            .get("error")
            .and_then(Value::as_str)
            .unwrap_or("document engine error");
        bail!("{err}");
    }
    bail!(
        "doc_engine `{cmd}` failed ({}): {}",
        out.status,
        if stderr.is_empty() { stdout } else { stderr }
    )
}

/// Execute a bespoke AI-written Python script inside `~/.taskmaster/doc-venv` with
/// `OUTPUT_PATH`, `WORK_DIR`, and optional `SOURCE_PATH` pre-configured. Enforces a
/// hard 45-second timeout and verifies the output artifact was written cleanly.
fn run_custom_doc_script(
    script_src: &str,
    out_path: &Path,
    source_path: Option<&Path>,
) -> Result<String> {
    if script_src.trim().is_empty() {
        bail!("`script` must not be empty");
    }
    if script_src.len() > 200_000 {
        bail!("`script` exceeds maximum length (200 KB)");
    }
    let _ = ensure_engine_script();
    let py = doc_venv_python()?;
    let engine_dir = docs_root()?;
    let work_dir = std::env::temp_dir().join(format!(
        "tm-doc-script-{}-{}",
        std::process::id(),
        crate::secret::random_hex(4).unwrap_or_else(|_| "0000".into())
    ));
    std::fs::create_dir_all(&work_dir)?;
    let script_file = work_dir.join("build_doc.py");
    std::fs::write(&script_file, script_src)?;

    let pythonpath = match std::env::var("PYTHONPATH") {
        Ok(prev) if !prev.trim().is_empty() => format!("{}:{prev}", engine_dir.display()),
        _ => engine_dir.display().to_string(),
    };
    let mut cmd = Command::new(&py);
    cmd.arg(&script_file)
        .current_dir(&work_dir)
        .env("OUTPUT_PATH", out_path)
        .env("WORK_DIR", &work_dir)
        .env("PYTHONPATH", pythonpath)
        .env("MPLBACKEND", "Agg")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(src) = source_path {
        cmd.env("SOURCE_PATH", src);
    }
    let mut child = cmd.spawn().context("failed to spawn doc-venv python for doc_build_script")?;
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(45);
    loop {
        if let Some(status) = child.try_wait()? {
            let output = child.wait_with_output()?;
            let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
            let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
            let _ = std::fs::remove_dir_all(&work_dir);
            if !status.success() {
                let tail: String = stderr.chars().rev().take(1200).collect::<String>().chars().rev().collect();
                bail!("script failed ({status}): {}", if tail.is_empty() { stdout } else { tail });
            }
            if !out_path.is_file() || std::fs::metadata(out_path).map(|m| m.len()).unwrap_or(0) == 0 {
                bail!(
                    "script exited 0 but did not write a non-empty file to os.environ['OUTPUT_PATH'] ({})",
                    out_path.display()
                );
            }
            return Ok(stdout);
        }
        if std::time::Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            let _ = std::fs::remove_dir_all(&work_dir);
            bail!("doc_build_script timed out after 45 seconds");
        }
        std::thread::sleep(std::time::Duration::from_millis(60));
    }
}

fn finalize_artifact(
    id: String,
    filename: String,
    title: String,
    file_path: &Path,
    source: &str,
    copy_to_documents: bool,
) -> Result<(DocArtifact, Option<String>)> {
    let dir = doc_dir(&id)?;
    let pages_dir = dir.join("pages");
    let page_count = render_preview_pages(file_path, &pages_dir);
    let sheet_b64 = build_contact_sheet_jpeg(&pages_dir, page_count);
    let size_bytes = std::fs::metadata(file_path).map(|m| m.len()).unwrap_or(0);

    let desktop_path = if copy_to_documents {
        user_documents_dir().and_then(|docs_dir| {
            let dest = docs_dir.join(&filename);
            std::fs::copy(file_path, &dest)
                .ok()
                .map(|_| dest.display().to_string())
        })
    } else {
        None
    };

    let preview_urls = (1..=page_count)
        .map(|p| format!("/api/computer/docs/{id}/pages/{p}"))
        .collect();
    let artifact = DocArtifact {
        id: id.clone(),
        filename: filename.clone(),
        kind: infer_kind(&filename),
        title,
        path: file_path.display().to_string(),
        desktop_path,
        size_bytes,
        page_count,
        source: source.to_string(),
        created_at: unix_now(),
        preview_urls,
        download_url: format!("/api/computer/docs/{id}/download"),
    };
    save_meta(&artifact)?;
    Ok((artifact, sheet_b64))
}

/// Save a user-uploaded file (`.pptx`, `.docx`, `.pdf`, `.xlsx`, `.md`, `.txt`) for
/// format-preserving inspection & editing in Computer Use.
pub fn save_uploaded_file(name: &str, data_base64: &str) -> Result<DocArtifact> {
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(data_base64.trim())
        .context("invalid base64 file payload")?;
    save_file_bytes(name, &bytes)
}

/// Copy a file the person picked from their own folders. Its size is known before it is read.
pub fn save_picked_file(path: &Path) -> Result<DocArtifact> {
    let meta = std::fs::metadata(path).with_context(|| format!("{} isn’t there any more", path.display()))?;
    if !path.is_absolute() || !meta.is_file() {
        bail!("only a file can be attached");
    }
    let name = path.file_name().and_then(|n| n.to_str()).context("this file name cannot be read")?;
    if meta.len() > MAX_UPLOAD_BYTES as u64 {
        bail!("{name} is over the 25 MB limit.");
    }
    save_file_bytes(name, &std::fs::read(path).with_context(|| format!("{name} could not be read"))?)
}

fn save_file_bytes(name: &str, bytes: &[u8]) -> Result<DocArtifact> {
    if bytes.is_empty() {
        bail!("{name} is empty");
    }
    if bytes.len() > MAX_UPLOAD_BYTES {
        bail!("uploaded file exceeds 25 MB limit");
    }
    let safe = sanitize_filename(name, "");
    let id = new_doc_id("up");
    let dir = doc_dir(&id)?;
    std::fs::create_dir_all(&dir)?;
    let file_path = dir.join(&safe);
    std::fs::write(&file_path, bytes)?;
    let title = Path::new(&safe)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or(&safe)
        .to_string();
    let (artifact, _) = finalize_artifact(id, safe, title, &file_path, "uploaded", false)?;
    Ok(artifact)
}

/// Resolve a `doc_id` or filesystem path to an existing file path.
fn resolve_input_path(args: &Value) -> Result<PathBuf> {
    if let Some(doc_id) = args.get("doc_id").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) {
        let art = get_artifact(doc_id).with_context(|| format!("unknown document id `{doc_id}`"))?;
        return Ok(PathBuf::from(art.path));
    }
    let raw = args
        .get("path")
        .or_else(|| args.get("source_path"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .context("either `doc_id` or `path` is required")?;
    let expanded = if let Some(rest) = raw.strip_prefix("~/") {
        let home = std::env::var_os("HOME").context("HOME is not set")?;
        PathBuf::from(home).join(rest)
    } else {
        PathBuf::from(raw)
    };
    if !expanded.is_file() {
        bail!("file not found: {}", expanded.display());
    }
    Ok(expanded)
}

/// Open a stored document locally in the user's default desktop app (e.g. LibreOffice).
pub fn open_artifact_locally(id: &str) -> Result<String> {
    let art = get_artifact(id).with_context(|| format!("unknown document `{id}`"))?;
    let target = art.desktop_path.as_deref().unwrap_or(&art.path);
    let opener = if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    Command::new(opener)
        .arg(target)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .with_context(|| format!("failed to open `{target}` with `{opener}`"))?;
    Ok(target.to_string())
}

// ---------------------------------------------------------------------------
// MCP Extension: `DocTools`
// ---------------------------------------------------------------------------

pub type ArtifactSink = Arc<dyn Fn(DocArtifact) + Send + Sync>;

pub struct DocTools {
    on_artifact: Option<ArtifactSink>,
}

impl DocTools {
    pub fn new(on_artifact: Option<ArtifactSink>) -> Arc<Self> {
        Arc::new(Self { on_artifact })
    }

    fn emit(&self, art: &DocArtifact) {
        if let Some(ref sink) = self.on_artifact {
            sink(art.clone());
        }
    }
}

fn mcp_ok(text: &str) -> Value {
    json!({
        "content": [{ "type": "text", "text": text }],
        "isError": false,
    })
}

fn mcp_ok_with_preview(text: &str, sheet_b64: Option<String>) -> Value {
    if let Some(b64) = sheet_b64 {
        json!({
            "content": [
                { "type": "image", "data": b64, "mimeType": "image/jpeg" },
                { "type": "text", "text": text }
            ],
            "isError": false,
        })
    } else {
        mcp_ok(text)
    }
}

fn mcp_err(message: &str) -> Value {
    json!({
        "content": [{ "type": "text", "text": message }],
        "isError": true,
    })
}

#[async_trait::async_trait]
impl Extension for DocTools {
    fn tools(&self, _grant: &Grant) -> Vec<Value> {
        let slide_props = json!({
            "layout": {
                "type": "string",
                "enum": ["hero", "stats", "cards", "two_column", "chart", "table", "timeline", "bullets", "quote", "closing"]
            },
            "kicker": { "type": "string", "description": "Short uppercase eyebrow label above the title" },
            "title": { "type": "string" },
            "subtitle": { "type": "string" },
            "meta": { "type": "string", "description": "Author/date metadata on hero slide" },
            "callout": { "type": "string", "description": "Highlight panel text on bullets/table slide" },
            "body": { "type": "string" },
            "bullets": { "type": "array", "items": { "type": "string" }, "description": "Supports **bold** lead-ins" },
            "stats": { "type": "array", "items": { "type": "object" }, "description": "Array of { value, label, detail? }" },
            "cards": { "type": "array", "items": { "type": "object" }, "description": "Array of { badge?, title, body?, bullets? }" },
            "left": { "type": "object", "description": "{ title, bullets?, body? }" },
            "right": { "type": "object", "description": "{ title, bullets?, body? }" },
            "chart": { "type": "object", "description": "{ type: bar|hbar|line|pie|donut, title?, unit?, labels: string[], values?: number[], series?: [{name, values}] }" },
            "table": { "type": "object", "description": "{ headers: string[], rows: string[][] }" },
            "steps": { "type": "array", "items": { "type": "object" }, "description": "Array of { phase, title, detail }" },
            "quote": { "type": "string" },
            "attribution": { "type": "string" },
            "notes": { "type": "string", "description": "Speaker notes" }
        });
        let section_props = json!({
            "heading": { "type": "string" },
            "level": { "type": "integer", "minimum": 1, "maximum": 3 },
            "body": { "type": "string", "description": "Supports **bold** and *italic*" },
            "paragraphs": { "type": "array", "items": { "type": "string" } },
            "bullets": { "type": "array", "items": { "type": "string" } },
            "numbered": { "type": "array", "items": { "type": "string" } },
            "callout": { "type": "string", "description": "Callout text" },
            "stats": { "type": "array", "items": { "type": "object" } },
            "table": { "type": "object", "description": "{ headers: string[], rows: string[][] }" },
            "chart": { "type": "object", "description": "{ type: bar|hbar|line|pie|donut, title?, unit?, labels, values?, series? }" }
        });
        vec![
            json!({
                "name": "doc_build_script",
                "description": "PREFERRED FOR BESPOKE, DESIGNER-GRADE PPTX & DOCX: Run custom Python code inside Taskmaster's pre-installed doc-venv (`python-pptx`, `python-docx`, `matplotlib`, `PIL`, `numpy`, `lxml`, `openpyxl`, `pypdf`). Helper `from tm_theme import resolve_theme, blend_hex, rgb` is pre-configured on PYTHONPATH so every slide keeps ONE cohesive deck-wide theme & unified color palette! Write the final file to `os.environ['OUTPUT_PATH']` (and read optional `os.environ['SOURCE_PATH']`). Taskmaster automatically renders previews, audits PPTX slide color coherence, and displays an inline preview & download card.",
                "inputSchema": {
                    "type": "object",
                    "required": ["format", "script"],
                    "properties": {
                        "format": { "type": "string", "enum": ["pptx", "docx"], "description": "Output artifact format" },
                        "filename": { "type": "string", "description": "Output filename, e.g. 'Quantum_Computing_Deck.pptx' or 'Q4_Strategy.docx'" },
                        "title": { "type": "string", "description": "Display title for the artifact card" },
                        "script": { "type": "string", "description": "Complete Python 3 script that saves the finished .pptx or .docx to os.environ['OUTPUT_PATH']. Fonts installed: Lato, Liberation Serif, DejaVu Sans." },
                        "doc_id": { "type": "string", "description": "Optional uploaded or prior document ID — its file path is injected as os.environ['SOURCE_PATH'] for template-preserving edits" },
                        "source_path": { "type": "string", "description": "Optional filesystem path injected as os.environ['SOURCE_PATH']" }
                    }
                }
            }),
            json!({
                "name": "doc_create_pptx",
                "description": "Create a polished, designer-grade 16:9 PowerPoint (.pptx) presentation with ONE coherent theme applied identically across every slide, varied visual layouts (hero, stats, cards, two_column, chart, table, timeline, bullets, quote, closing), embedded theme-matched matplotlib charts, and automatic slide preview rendering displayed directly to the user in Taskmaster.",
                "inputSchema": {
                    "type": "object",
                    "required": ["title", "theme", "slides"],
                    "properties": {
                        "filename": { "type": "string", "description": "Output filename, e.g. 'Lofi_Study_Guide.pptx'" },
                        "title": { "type": "string", "description": "Presentation title (also shown in slide footers)" },
                        "theme": {
                            "type": "string",
                            "description": "REQUIRED cohesive theme applied identically to ALL slides ('midnight', 'editorial', 'forest', 'minimal', 'lofi', 'corporate') or JSON string '{name?, bg?, ...}'. Ask the user first if they did not specify one or say 'your wish'."
                        },
                        "slides": {
                            "type": "array",
                            "description": "Ordered array of slide specs. Mix layouts across slides so no two consecutive slides look identical!",
                            "items": {
                                "type": "object",
                                "properties": slide_props
                            }
                        }
                    }
                }
            }),
            json!({
                "name": "doc_create_docx",
                "description": "Create an executive-grade formatted Word document (.docx) with clean typography, cover header, callout boxes, KPI strips, styled tables, embedded high-DPI matplotlib charts, running headers/footers with page numbers, and automatic page preview rendering shown inline to the user.",
                "inputSchema": {
                    "type": "object",
                    "required": ["title", "sections"],
                    "properties": {
                        "filename": { "type": "string", "description": "Output filename, e.g. 'Product_Strategy_Brief.docx'" },
                        "title": { "type": "string" },
                        "subtitle": { "type": "string" },
                        "kicker": { "type": "string" },
                        "meta": { "type": "string", "description": "Author / Date metadata line" },
                        "theme": {
                            "type": "string",
                            "description": "Theme name ('executive', 'editorial', 'technical', 'forest', 'minimal') or JSON string"
                        },
                        "sections": {
                            "type": "array",
                            "items": {
                                "type": "object",
                                "properties": section_props
                            }
                        }
                    }
                }
            }),
            json!({
                "name": "doc_inspect",
                "description": "Inspect any uploaded or local .pptx, .docx, .pdf, .xlsx, .md, or .txt file to extract its exact slide/shape indices, styles, theme colors, tables, and text before editing it.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "doc_id": { "type": "string", "description": "Document ID from an uploaded or previously generated file" },
                        "path": { "type": "string", "description": "Absolute or ~/ filesystem path to inspect" }
                    }
                }
            }),
            json!({
                "name": "doc_edit_pptx",
                "description": "Edit an uploaded or existing .pptx file while preserving its exact Slide Master, theme colors, fonts, logos, and formatting. Saves a new version, renders updated slide previews, and displays it inline to the user.",
                "inputSchema": {
                    "type": "object",
                    "required": ["operations"],
                    "properties": {
                        "doc_id": { "type": "string", "description": "Document ID of the uploaded or generated .pptx to edit" },
                        "source_path": { "type": "string", "description": "Filesystem path of the .pptx if not using doc_id" },
                        "filename": { "type": "string", "description": "Optional output filename for the edited deck" },
                        "operations": {
                            "type": "array",
                            "description": "Ordered edit ops: replace_text, set_shape_text, update_table_cell, duplicate_slide, add_slide_from_layout, add_styled_slide, delete_slide, set_notes",
                            "items": { "type": "object" }
                        }
                    }
                }
            }),
            json!({
                "name": "doc_edit_docx",
                "description": "Edit an uploaded or existing .docx file while preserving its exact styles, margins, headers/footers, and run formatting. Saves a new version, renders updated page previews, and displays it inline to the user.",
                "inputSchema": {
                    "type": "object",
                    "required": ["operations"],
                    "properties": {
                        "doc_id": { "type": "string", "description": "Document ID of the uploaded or generated .docx to edit" },
                        "source_path": { "type": "string", "description": "Filesystem path of the .docx if not using doc_id" },
                        "filename": { "type": "string", "description": "Optional output filename for the edited document" },
                        "operations": {
                            "type": "array",
                            "description": "Ordered edit ops: replace_text, update_paragraph, insert_paragraph, delete_paragraph, update_table_cell, add_table_row, append_section",
                            "items": { "type": "object" }
                        }
                    }
                }
            }),
            json!({
                "name": "doc_create_xlsx",
                "description": "Create a styled multi-sheet Excel (.xlsx) workbook with theme-matched headers, formulas (e.g. '=SUM(B2:B10)'), zebra shading, auto-fit columns, optional native charts (`bar`, `line`, `pie`), and inline LibreOffice preview card.",
                "inputSchema": {
                    "type": "object",
                    "required": ["title", "sheets"],
                    "properties": {
                        "filename": { "type": "string", "description": "Output filename, e.g. 'Budget_2026.xlsx'" },
                        "title": { "type": "string" },
                        "theme": { "type": "string", "description": "Theme name ('executive', 'editorial', 'technical', 'forest', 'minimal')" },
                        "sheets": {
                            "type": "array",
                            "items": {
                                "type": "object",
                                "required": ["rows"],
                                "properties": {
                                    "name": { "type": "string" },
                                    "headers": { "type": "array", "items": { "type": "string" } },
                                    "rows": {
                                        "type": "array",
                                        "items": {
                                            "type": "array",
                                            "items": { "type": "string", "description": "Cell text, number, or formula starting with '='" }
                                        }
                                    },
                                    "freeze_header": { "type": "boolean" },
                                    "chart": { "type": "object", "properties": { "type": { "type": "string" }, "title": { "type": "string" } } }
                                }
                            }
                        }
                    }
                }
            }),
            json!({
                "name": "computer_pdf",
                "description": "Fast PDF reader & toolkit: extract metadata & per-page text (`summary` / `text` with `page_range` like '1-5'), `split` selected pages into a new PDF, or `merge` multiple PDFs into one.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "action": { "type": "string", "enum": ["summary", "text", "split", "merge"] },
                        "doc_id": { "type": "string" },
                        "path": { "type": "string", "description": "Path to source PDF (supports ~/)" },
                        "paths": { "type": "array", "items": { "type": "string" }, "description": "List of PDF paths for merge" },
                        "page_range": { "type": "string", "description": "1-based pages or ranges, e.g. '1-3,6'" },
                        "filename": { "type": "string", "description": "Output filename for split/merge" },
                        "max_chars": { "type": "integer" }
                    }
                }
            }),
        ]
    }

    async fn call(&self, _grant: &Grant, name: &str, args: &Value) -> Option<Value> {
        let stripped = tm_dictionary::strip_dict_prefix(name);
        let tool = stripped
            .strip_prefix("mcp_taskmaster_")
            .or_else(|| stripped.strip_prefix("taskmaster_"))
            .unwrap_or(stripped);
        if !matches!(
            tool,
            "doc_build_script"
                | "doc_create_pptx"
                | "doc_create_docx"
                | "doc_create_xlsx"
                | "doc_inspect"
                | "doc_edit_pptx"
                | "doc_edit_docx"
                | "computer_pdf"
        ) {
            return None;
        }
        let tool_owned = tool.to_string();
        let args_owned = args.clone();

        let res = tokio::task::spawn_blocking(move || -> Result<(String, Option<DocArtifact>, Option<String>)> {
            match tool_owned.as_str() {
                "doc_build_script" => {
                    let fmt = args_owned
                        .get("format")
                        .and_then(Value::as_str)
                        .unwrap_or("pptx")
                        .trim()
                        .to_ascii_lowercase();
                    let ext = match fmt.as_str() {
                        "docx" => ".docx",
                        _ => ".pptx",
                    };
                    let script = args_owned
                        .get("script")
                        .and_then(Value::as_str)
                        .context("`script` is required")?;
                    let title = args_owned
                        .get("title")
                        .and_then(Value::as_str)
                        .filter(|s| !s.trim().is_empty())
                        .unwrap_or(if ext == ".docx" { "Document" } else { "Presentation" })
                        .to_string();
                    let raw_name = args_owned
                        .get("filename")
                        .and_then(Value::as_str)
                        .filter(|s| !s.trim().is_empty())
                        .unwrap_or(&title);
                    let filename = sanitize_filename(raw_name, ext);
                    let src_path = if args_owned.get("doc_id").is_some()
                        || args_owned.get("source_path").is_some()
                        || args_owned.get("path").is_some()
                    {
                        Some(resolve_input_path(&args_owned)?)
                    } else {
                        None
                    };
                    let prefix = if ext == ".docx" { "docx" } else { "pptx" };
                    let id = new_doc_id(prefix);
                    let dir = doc_dir(&id)?;
                    std::fs::create_dir_all(&dir)?;
                    let out_path = dir.join(&filename);
                    let stdout = run_custom_doc_script(script, &out_path, src_path.as_deref())?;
                    let theme_audit = if ext == ".pptx" {
                        run_engine("audit_pptx_theme", &json!({ "path": out_path.display().to_string() })).ok()
                    } else {
                        None
                    };
                    let theme_warning = theme_audit
                        .as_ref()
                        .filter(|v| v.get("coherent").and_then(Value::as_bool) == Some(false))
                        .map(|v| {
                            format!(
                                "WARNING: Slide backgrounds vary ({:?}) — all slides must share the exact same theme! Refine with one unified THEME palette and re-run doc_build_script.",
                                v.get("distinct").cloned().unwrap_or(Value::Null)
                            )
                        });
                    let source_kind = if src_path.is_some() { "edited" } else { "generated" };
                    let (art, sheet) = finalize_artifact(id, filename, title, &out_path, source_kind, true)?;
                    let mut summary = json!({
                        "ok": true,
                        "doc_id": art.id,
                        "filename": art.filename,
                        "page_count": art.page_count,
                        "path": art.desktop_path.as_deref().unwrap_or(&art.path),
                        "internal_path": art.path,
                        "stdout": stdout.chars().take(400).collect::<String>(),
                        "note": "Custom script built and rendered previews successfully, and attached the inline preview card for the user. Visually critique the contact-sheet image above for any clipped text, overlap, or theme consistency before finishing."
                    });
                    if let Some(warn) = theme_warning {
                        summary["theme_warning"] = json!(warn);
                    }
                    Ok((summary.to_string(), Some(art), sheet))
                }
                "doc_create_pptx" => {
                    let title = args_owned.get("title").and_then(Value::as_str).unwrap_or("Presentation").to_string();
                    let raw_name = args_owned
                        .get("filename")
                        .and_then(Value::as_str)
                        .filter(|s| !s.trim().is_empty())
                        .unwrap_or(&title);
                    let filename = sanitize_filename(raw_name, ".pptx");
                    let id = new_doc_id("pptx");
                    let dir = doc_dir(&id)?;
                    std::fs::create_dir_all(&dir)?;
                    let out_path = dir.join(&filename);
                    let mut payload = args_owned.clone();
                    payload["output_path"] = json!(out_path.display().to_string());
                    let engine_res = run_engine("create_pptx", &payload)?;
                    let (art, sheet) = finalize_artifact(id, filename, title, &out_path, "generated", true)?;
                    let summary = json!({
                        "ok": true,
                        "doc_id": art.id,
                        "filename": art.filename,
                        "slide_count": engine_res.get("slide_count").and_then(Value::as_u64).unwrap_or(art.page_count as u64),
                        "rendered_previews": art.page_count,
                        "path": art.desktop_path.as_deref().unwrap_or(&art.path),
                        "internal_path": art.path,
                        "note": "Saved, rendered slide previews, and attached inline preview card for the user. Inspect the preview contact sheet above to verify layout quality; if any text clips or looks off, refine with doc_edit_pptx."
                    });
                    Ok((summary.to_string(), Some(art), sheet))
                }
                "doc_create_docx" => {
                    let title = args_owned.get("title").and_then(Value::as_str).unwrap_or("Document").to_string();
                    let raw_name = args_owned
                        .get("filename")
                        .and_then(Value::as_str)
                        .filter(|s| !s.trim().is_empty())
                        .unwrap_or(&title);
                    let filename = sanitize_filename(raw_name, ".docx");
                    let id = new_doc_id("docx");
                    let dir = doc_dir(&id)?;
                    std::fs::create_dir_all(&dir)?;
                    let out_path = dir.join(&filename);
                    let mut payload = args_owned.clone();
                    payload["output_path"] = json!(out_path.display().to_string());
                    let engine_res = run_engine("create_docx", &payload)?;
                    let (art, sheet) = finalize_artifact(id, filename, title, &out_path, "generated", true)?;
                    let summary = json!({
                        "ok": true,
                        "doc_id": art.id,
                        "filename": art.filename,
                        "page_count": art.page_count,
                        "paragraph_count": engine_res.get("paragraph_count"),
                        "table_count": engine_res.get("table_count"),
                        "path": art.desktop_path.as_deref().unwrap_or(&art.path),
                        "internal_path": art.path,
                        "note": "Saved, rendered page previews, and attached inline preview card for the user. Inspect the preview above to confirm typography and spacing."
                    });
                    Ok((summary.to_string(), Some(art), sheet))
                }
                "doc_inspect" => {
                    let path = resolve_input_path(&args_owned)?;
                    let engine_res = run_engine("inspect", &json!({ "path": path.display().to_string() }))?;
                    Ok((engine_res.to_string(), None, None))
                }
                "doc_edit_pptx" => {
                    let src_path = resolve_input_path(&args_owned)?;
                    let default_name = src_path
                        .file_stem()
                        .and_then(|s| s.to_str())
                        .map(|s| format!("{s}_edited.pptx"))
                        .unwrap_or_else(|| "edited.pptx".into());
                    let raw_name = args_owned
                        .get("filename")
                        .and_then(Value::as_str)
                        .filter(|s| !s.trim().is_empty())
                        .unwrap_or(&default_name);
                    let filename = sanitize_filename(raw_name, ".pptx");
                    let id = new_doc_id("pptx");
                    let dir = doc_dir(&id)?;
                    std::fs::create_dir_all(&dir)?;
                    let out_path = dir.join(&filename);
                    let mut payload = args_owned.clone();
                    payload["source_path"] = json!(src_path.display().to_string());
                    payload["output_path"] = json!(out_path.display().to_string());
                    let engine_res = run_engine("edit_pptx", &payload)?;
                    let title = Path::new(&filename)
                        .file_stem()
                        .and_then(|s| s.to_str())
                        .unwrap_or(&filename)
                        .to_string();
                    let (art, sheet) = finalize_artifact(id, filename, title, &out_path, "edited", true)?;
                    let summary = json!({
                        "ok": true,
                        "doc_id": art.id,
                        "filename": art.filename,
                        "slide_count": engine_res.get("slide_count").and_then(Value::as_u64).unwrap_or(art.page_count as u64),
                        "applied": engine_res.get("applied"),
                        "path": art.desktop_path.as_deref().unwrap_or(&art.path),
                        "note": "Edited preserving original template/master formatting, re-rendered slide previews, and attached inline preview card."
                    });
                    Ok((summary.to_string(), Some(art), sheet))
                }
                "doc_edit_docx" => {
                    let src_path = resolve_input_path(&args_owned)?;
                    let default_name = src_path
                        .file_stem()
                        .and_then(|s| s.to_str())
                        .map(|s| format!("{s}_edited.docx"))
                        .unwrap_or_else(|| "edited.docx".into());
                    let raw_name = args_owned
                        .get("filename")
                        .and_then(Value::as_str)
                        .filter(|s| !s.trim().is_empty())
                        .unwrap_or(&default_name);
                    let filename = sanitize_filename(raw_name, ".docx");
                    let id = new_doc_id("docx");
                    let dir = doc_dir(&id)?;
                    std::fs::create_dir_all(&dir)?;
                    let out_path = dir.join(&filename);
                    let mut payload = args_owned.clone();
                    payload["source_path"] = json!(src_path.display().to_string());
                    payload["output_path"] = json!(out_path.display().to_string());
                    let engine_res = run_engine("edit_docx", &payload)?;
                    let title = Path::new(&filename)
                        .file_stem()
                        .and_then(|s| s.to_str())
                        .unwrap_or(&filename)
                        .to_string();
                    let (art, sheet) = finalize_artifact(id, filename, title, &out_path, "edited", true)?;
                    let summary = json!({
                        "ok": true,
                        "doc_id": art.id,
                        "filename": art.filename,
                        "page_count": art.page_count,
                        "applied": engine_res.get("applied"),
                        "path": art.desktop_path.as_deref().unwrap_or(&art.path),
                        "note": "Edited preserving original styles/headers/footers, re-rendered page previews, and attached inline preview card."
                    });
                    Ok((summary.to_string(), Some(art), sheet))
                }
                "doc_create_xlsx" => {
                    let title = args_owned.get("title").and_then(Value::as_str).unwrap_or("Workbook").to_string();
                    let raw_name = args_owned
                        .get("filename")
                        .and_then(Value::as_str)
                        .filter(|s| !s.trim().is_empty())
                        .unwrap_or(&title);
                    let filename = sanitize_filename(raw_name, ".xlsx");
                    let id = new_doc_id("xlsx");
                    let dir = doc_dir(&id)?;
                    std::fs::create_dir_all(&dir)?;
                    let out_path = dir.join(&filename);
                    let mut payload = args_owned.clone();
                    payload["output_path"] = json!(out_path.display().to_string());
                    let engine_res = run_engine("create_xlsx", &payload)?;
                    let (art, sheet) = finalize_artifact(id, filename, title, &out_path, "generated", true)?;
                    let summary = json!({
                        "ok": true,
                        "doc_id": art.id,
                        "filename": art.filename,
                        "page_count": art.page_count,
                        "sheets": engine_res.get("sheets"),
                        "path": art.desktop_path.as_deref().unwrap_or(&art.path),
                        "internal_path": art.path,
                        "note": "Saved Excel workbook, rendered previews, and attached inline preview card."
                    });
                    Ok((summary.to_string(), Some(art), sheet))
                }
                "computer_pdf" => {
                    let action = args_owned
                        .get("action")
                        .and_then(Value::as_str)
                        .unwrap_or("summary")
                        .trim()
                        .to_ascii_lowercase();
                    if matches!(action.as_str(), "split" | "merge") {
                        let raw_name = args_owned
                            .get("filename")
                            .and_then(Value::as_str)
                            .filter(|s| !s.trim().is_empty())
                            .unwrap_or(if action == "merge" { "Merged.pdf" } else { "Split.pdf" });
                        let filename = sanitize_filename(raw_name, ".pdf");
                        let id = new_doc_id("pdf");
                        let dir = doc_dir(&id)?;
                        std::fs::create_dir_all(&dir)?;
                        let out_path = dir.join(&filename);
                        let mut payload = json!({
                            "action": action,
                            "output_path": out_path.display().to_string(),
                            "page_range": args_owned.get("page_range"),
                        });
                        if action == "merge" {
                            let paths = args_owned
                                .get("paths")
                                .and_then(Value::as_array)
                                .context("`paths` array required for pdf merge")?;
                            let resolved: Result<Vec<String>> = paths
                                .iter()
                                .filter_map(Value::as_str)
                                .map(|p| resolve_input_path(&json!({ "path": p })).map(|pb| pb.display().to_string()))
                                .collect();
                            payload["source_paths"] = json!(resolved?);
                        } else {
                            let src = resolve_input_path(&args_owned)?;
                            payload["source_path"] = json!(src.display().to_string());
                        }
                        let engine_res = run_engine("pdf", &payload)?;
                        let title = Path::new(&filename)
                            .file_stem()
                            .and_then(|s| s.to_str())
                            .unwrap_or(&filename)
                            .to_string();
                        let (art, sheet) = finalize_artifact(id, filename, title, &out_path, "generated", true)?;
                        let summary = json!({
                            "ok": true,
                            "doc_id": art.id,
                            "filename": art.filename,
                            "page_count": engine_res.get("page_count"),
                            "path": art.desktop_path.as_deref().unwrap_or(&art.path),
                            "internal_path": art.path,
                        });
                        Ok((summary.to_string(), Some(art), sheet))
                    } else {
                        let src = resolve_input_path(&args_owned)?;
                        let engine_res = run_engine(
                            "pdf",
                            &json!({
                                "action": action,
                                "source_path": src.display().to_string(),
                                "page_range": args_owned.get("page_range"),
                                "max_chars": args_owned.get("max_chars"),
                            }),
                        )?;
                        Ok((engine_res.to_string(), None, None))
                    }
                }
                _ => unreachable!(),
            }
        })
        .await;

        match res {
            Ok(Ok((summary, art_opt, sheet_b64))) => {
                if let Some(art) = art_opt {
                    self.emit(&art);
                }
                Some(mcp_ok_with_preview(&summary, sheet_b64))
            }
            Ok(Err(err)) => Some(mcp_err(&format!("{tool} failed: {err:#}"))),
            Err(err) => Some(mcp_err(&format!("{tool} panicked: {err}"))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Probe the interpreter used by the engine without installing anything.
    fn doc_tests_ready(module: &str) -> bool {
        let home = std::env::var_os("HOME").unwrap_or_default();
        let py = PathBuf::from(home).join(".taskmaster/doc-venv/bin/python");
        crate::tests::python_ready(&py, module)
    }

    #[test]
    fn sanitizes_filenames_and_blocks_traversal() {
        assert_eq!(sanitize_filename("../../evil deck!!.pptx", ".pptx"), "evil_deck--.pptx");
        assert_eq!(sanitize_filename("Q3 Report", ".docx"), "Q3_Report.docx");
        assert_eq!(sanitize_filename("template.PPTX", ".pptx"), "template.PPTX");
        assert!(!is_valid_doc_id("../secret"));
        assert!(is_valid_doc_id("pptx-a1b2c3d4"));
    }

    #[test]
    fn custom_doc_script_builds_pptx_into_output_path() {
        if !doc_tests_ready("pptx") {
            return;
        }
        let dir = std::env::temp_dir().join(format!("tm-doc-script-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let out = dir.join("bespoke.pptx");
        let script = r#"
import os
from pptx import Presentation
from pptx.dml.color import RGBColor
prs = Presentation()
s1 = prs.slides.add_slide(prs.slide_layouts[6])
s1.background.fill.solid()
s1.background.fill.fore_color.rgb = RGBColor(15, 23, 42)
s2 = prs.slides.add_slide(prs.slide_layouts[6])
s2.background.fill.solid()
s2.background.fill.fore_color.rgb = RGBColor(250, 247, 242)
prs.save(os.environ["OUTPUT_PATH"])
print("built 2 bespoke slides")
"#;
        let stdout = run_custom_doc_script(script, &out, None).unwrap();
        assert!(stdout.contains("built 2 bespoke slides"));
        assert!(out.is_file() && std::fs::metadata(&out).unwrap().len() > 1000);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn create_pptx_enforces_single_coherent_theme_across_all_slides() {
        if !doc_tests_ready("pptx") {
            return;
        }
        let dir = std::env::temp_dir().join(format!("tm-doc-theme-coh-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let out = dir.join("coherent.pptx");
        let res = run_engine(
            "create_pptx",
            &json!({
                "title": "Coherent Deck",
                "theme": "editorial",
                "output_path": out.display().to_string(),
                "slides": [
                    { "layout": "hero", "title": "Intro", "bg": "#000000", "theme": "midnight" },
                    { "layout": "bullets", "title": "Body", "bullets": ["Point A", "Point B"], "accent": "#FF00FF" }
                ]
            }),
        )
        .unwrap();
        assert_eq!(res.get("ok").and_then(Value::as_bool), Some(true));
        let inspected = run_engine("inspect", &json!({ "path": out.display().to_string() })).unwrap();
        assert_eq!(inspected.get("slide_count").and_then(Value::as_u64), Some(2));
        // Inspect slide XML background colors directly: both slides must share editorial #FAF7F2, never #000000 or midnight #0F172A.
        let checker = format!(
            "from pptx import Presentation\nprs = Presentation({:?})\nbgs = [str(s.background.fill.fore_color.rgb) for s in prs.slides]\nassert bgs == ['FAF7F2', 'FAF7F2'], bgs\nprint('THEME_OK', bgs)",
            out.display().to_string()
        );
        let py = doc_venv_python().unwrap();
        let out_py = Command::new(py).args(["-c", &checker]).output().unwrap();
        assert!(out_py.status.success(), "{}", String::from_utf8_lossy(&out_py.stderr));
        let audit = run_engine("audit_pptx_theme", &json!({ "path": out.display().to_string() })).unwrap();
        assert_eq!(audit.get("coherent").and_then(Value::as_bool), Some(true));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn create_xlsx_and_tm_theme_module_work_end_to_end() {
        if !doc_tests_ready("openpyxl") {
            return;
        }
        let dir = std::env::temp_dir().join(format!("tm-xlsx-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let out = dir.join("budget.xlsx");
        let res = run_engine(
            "create_xlsx",
            &json!({
                "title": "Q1 Budget",
                "theme": "executive",
                "output_path": out.display().to_string(),
                "sheets": [{
                    "name": "Summary",
                    "headers": ["Item", "Amount"],
                    "rows": [["Compute", 1200], ["Storage", 300], ["Total", "=SUM(B2:B3)"]]
                }]
            }),
        )
        .unwrap();
        assert_eq!(res.get("ok").and_then(Value::as_bool), Some(true));
        assert!(out.is_file() && std::fs::metadata(&out).unwrap().len() > 1000);

        let _ = ensure_engine_script().unwrap();
        let py_dir = docs_root().unwrap();
        let py = doc_venv_python().unwrap();
        let test_py = Command::new(py)
            .env("PYTHONPATH", &py_dir)
            .args(["-c", "from tm_theme import resolve_theme; t = resolve_theme('forest'); assert t['bg'] == '#0B1F1A'"])
            .output()
            .unwrap();
        assert!(test_py.status.success(), "{}", String::from_utf8_lossy(&test_py.stderr));
        let _ = std::fs::remove_dir_all(&dir);
    }
}

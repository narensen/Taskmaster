//! Which free checks apply to a project, and how long each took.
//!
//! Default verification never calls a model: static checks, the project's own build and
//! tests, and one quick browser smoke check. A check whose tool is missing is left out;
//! nothing is installed.

use std::path::Path;
use std::time::Duration;

use crate::{runtime, static_site};

/// Static checks (type checker, linter, html sanity) may take this long.
pub const STATIC_TIMEOUT: Duration = Duration::from_secs(60);
/// The project's own build or test script may take this long, per step.
pub const STEP_TIMEOUT: Duration = Duration::from_secs(180);
/// Opening the pages in a headless browser, with the UI checks on each, may take this long.
pub const SMOKE_TIMEOUT: Duration = Duration::from_secs(90);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Check {
    Html,
    Tsc,
    Eslint,
    Clippy,
    Ruff,
    Build,
    Test,
    Smoke,
}

impl Check {
    pub fn name(self) -> &'static str {
        match self {
            Check::Html => "html",
            Check::Tsc => "tsc",
            Check::Eslint => "eslint",
            Check::Clippy => "clippy",
            Check::Ruff => "ruff",
            Check::Build => "build",
            Check::Test => "test",
            Check::Smoke => "smoke",
        }
    }

    /// Static checks run first, and together with the build.
    pub fn is_static(self) -> bool {
        matches!(self, Check::Html | Check::Tsc | Check::Eslint | Check::Clippy | Check::Ruff)
    }
}

fn on_path(program: &str) -> bool {
    let names = tm_harness::sandbox::program_names(program);
    std::env::var_os("PATH").is_some_and(|paths| std::env::split_paths(&paths).any(|dir| names.iter().any(|name| dir.join(name).is_file())))
}

fn has(files: &[String], exts: &[&str]) -> bool {
    files.iter().any(|file| exts.iter().any(|ext| file.ends_with(&format!(".{ext}"))))
}

/// A project that is only HTML: no script of its own, and a start page to open.
pub fn is_static_site(tree: &Path) -> bool {
    static_site::has_no_scripts(tree) && static_site::start_page(tree).is_some() && !tree.join("Cargo.toml").is_file()
}

fn has_pkg_tool(tree: &Path, changed: &[String], exts: &[&str], has_cfg: impl Fn(&Path) -> bool, bin_name: &str) -> bool {
    for file in changed {
        if !exts.iter().any(|ext| file.ends_with(&format!(".{ext}"))) {
            continue;
        }
        let abs = tree.join(file);
        let mut dir = if abs.is_dir() { abs } else { abs.parent().unwrap_or(tree).to_path_buf() };
        loop {
            if has_cfg(&dir) {
                let has_bin = dir.join("node_modules/.bin").join(bin_name).exists()
                    || tree.join("node_modules/.bin").join(bin_name).exists();
                if has_bin {
                    return true;
                }
                break;
            }
            if dir == tree {
                break;
            }
            let Some(parent) = dir.parent() else { break };
            if !parent.starts_with(tree) {
                break;
            }
            dir = parent.to_path_buf();
        }
    }
    false
}

fn has_cargo_manifest_for(tree: &Path, changed: &[String]) -> bool {
    if tree.join("Cargo.toml").is_file() {
        return true;
    }
    changed.iter().any(|file| {
        if !(file.ends_with(".rs") || file.ends_with("Cargo.toml") || file.ends_with("Cargo.lock")) {
            return false;
        }
        let abs = tree.join(file);
        let mut dir = if abs.is_dir() { abs } else { abs.parent().unwrap_or(tree).to_path_buf() };
        loop {
            if dir.join("Cargo.toml").is_file() {
                return true;
            }
            if dir == tree {
                return false;
            }
            let Some(parent) = dir.parent() else { return false };
            if !parent.starts_with(tree) {
                return false;
            }
            dir = parent.to_path_buf();
        }
    })
}

/// The checks that apply to `tree`, in the order they are reported. `changed` is what the
/// run built. Cheap file tests only: no tool is started to find out.
pub fn select(tree: &Path, changed: &[String]) -> Vec<Check> {
    let mut out = Vec::new();
    if is_static_site(tree) {
        out.push(Check::Html);
        out.push(Check::Smoke);
        return out;
    }
    if has(changed, &["html", "htm", "md"]) {
        out.push(Check::Html);
    }
    if has_pkg_tool(
        tree,
        changed,
        &["ts", "tsx", "mts", "cts"],
        |d| d.join("tsconfig.json").is_file(),
        "tsc",
    ) {
        out.push(Check::Tsc);
    }
    let has_eslint_cfg = |d: &Path| {
        ESLINT_CONFIGS.iter().any(|file| d.join(file).is_file())
            || std::fs::read_to_string(d.join("package.json")).is_ok_and(|t| t.contains("\"eslint\""))
    };
    let has_oxlint_cfg = |d: &Path| {
        d.join("oxlint.json").is_file()
            || d.join(".oxlintrc.json").is_file()
            || std::fs::read_to_string(d.join("package.json")).is_ok_and(|t| t.contains("\"oxlint\""))
    };
    let has_biome_cfg = |d: &Path| d.join("biome.json").is_file() || d.join("biome.jsonc").is_file();
    if has_pkg_tool(
        tree,
        changed,
        &["js", "jsx", "ts", "tsx", "mjs", "cjs"],
        has_eslint_cfg,
        "eslint",
    ) || has_pkg_tool(
        tree,
        changed,
        &["js", "jsx", "ts", "tsx", "mjs", "cjs"],
        has_oxlint_cfg,
        "oxlint",
    ) || has_pkg_tool(
        tree,
        changed,
        &["js", "jsx", "ts", "tsx", "mjs", "cjs", "json", "css"],
        has_biome_cfg,
        "biome",
    ) {
        out.push(Check::Eslint);
    }
    let has_rust_change = changed
        .iter()
        .any(|f| f.ends_with(".rs") || f.ends_with("Cargo.toml") || f.ends_with("Cargo.lock"));
    if has_rust_change && has_cargo_manifest_for(tree, changed) && on_path("cargo") {
        out.push(Check::Clippy);
    }
    if has(changed, &["py"]) && (on_path("ruff") || on_path("python3") || on_path("mypy")) {
        out.push(Check::Ruff);
    }
    let scope = (!changed.is_empty()).then_some(changed);
    for step in runtime::steps_for_changes(tree, &tree.join(".taskmaster/venv"), scope, true) {
        match step.name.as_str() {
            "build" => out.push(Check::Build),
            "test" => out.push(Check::Test),
            _ => {}
        }
    }
    if runtime::can_browse(tree) {
        out.push(Check::Smoke);
    }
    out
}

/// What the deterministic fixers did: which of them ran, and which files they rewrote.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Fixed {
    pub ran: Vec<&'static str>,
    pub changed: Vec<String>,
}

/// Zero-token deterministic auto-fixers run before static checks so LLMs never burn a repair
/// round on auto-fixable lint or formatting issues. Only the project's own configured tools
/// run, and only on `changed`; nothing is installed. The caller commits [`Fixed::changed`].
pub async fn autofix(tree: &Path, changed: &[String]) -> Fixed {
    let mut fixed = Fixed::default();
    let has_eslint_cfg = |d: &Path| {
        ESLINT_CONFIGS.iter().any(|file| d.join(file).is_file())
            || std::fs::read_to_string(d.join("package.json")).is_ok_and(|t| t.contains("\"eslint\""))
    };
    let mut eslint_batches: std::collections::BTreeMap<(std::path::PathBuf, std::path::PathBuf), Vec<String>> =
        std::collections::BTreeMap::new();
    for f in changed {
        if !["js", "jsx", "ts", "tsx", "mjs", "cjs"]
            .iter()
            .any(|ext| f.ends_with(&format!(".{ext}")))
            || !tree.join(f).is_file()
        {
            continue;
        }
        let abs = tree.join(f);
        let mut dir = abs.parent().unwrap_or(tree).to_path_buf();
        loop {
            if has_eslint_cfg(&dir) {
                let bin = [
                    dir.join("node_modules/.bin/eslint"),
                    tree.join("node_modules/.bin/eslint"),
                ]
                .into_iter()
                .find(|p| p.exists());
                if let Some(bin_path) = bin
                    && let Ok(rel) = abs.strip_prefix(&dir)
                {
                    eslint_batches
                        .entry((dir.clone(), bin_path))
                        .or_default()
                        .push(rel.to_string_lossy().replace('\\', "/"));
                }
                break;
            }
            if dir == tree {
                break;
            }
            let Some(parent) = dir.parent() else { break };
            if !parent.starts_with(tree) {
                break;
            }
            dir = parent.to_path_buf();
        }
    }
    let py_files: Vec<&String> = changed.iter().filter(|f| f.ends_with(".py") && tree.join(f).is_file()).collect();
    let run_eslint = !eslint_batches.is_empty();
    let run_ruff = !py_files.is_empty() && on_path("ruff");
    if !run_eslint && !run_ruff {
        return fixed;
    }
    let mut before: Vec<(&String, Vec<u8>)> = Vec::new();
    for file in changed {
        let is_js = ["js", "jsx", "ts", "tsx", "mjs", "cjs"]
            .iter()
            .any(|ext| file.ends_with(&format!(".{ext}")));
        if ((run_eslint && is_js) || (run_ruff && file.ends_with(".py")))
            && let Ok(bytes) = std::fs::read(tree.join(file))
        {
            before.push((file, bytes));
        }
    }
    if run_eslint {
        for ((cwd, bin), batch_files) in eslint_batches {
            let mut cmd = tokio::process::Command::new(&bin);
            cmd.arg("--fix").args(&batch_files).current_dir(&cwd).kill_on_drop(true);
            let _ = tokio::time::timeout(Duration::from_secs(25), cmd.output()).await;
        }
        fixed.ran.push("eslint --fix");
    }
    if run_ruff {
        let mut cmd = tokio::process::Command::new("ruff");
        cmd.args(["check", "--fix", "--quiet"]).args(&py_files).current_dir(tree).kill_on_drop(true);
        let _ = tokio::time::timeout(Duration::from_secs(20), cmd.output()).await;
        fixed.ran.push("ruff --fix");
    }
    fixed.changed = before
        .into_iter()
        .filter(|(file, old)| std::fs::read(tree.join(file)).is_ok_and(|now| now != *old))
        .map(|(file, _)| file.clone())
        .collect();
    fixed
}

const ESLINT_CONFIGS: [&str; 7] =
    ["eslint.config.js", "eslint.config.mjs", "eslint.config.cjs", ".eslintrc", ".eslintrc.js", ".eslintrc.json", ".eslintrc.cjs"];

#[derive(Debug, Clone, PartialEq)]
pub struct Timing {
    pub name: String,
    pub took: Duration,
    /// `ok`, `failed`, `timeout` or `skipped`.
    pub status: &'static str,
    /// Optional detail explaining why a check was skipped or failed to start.
    pub reason: Option<String>,
}

impl Timing {
    pub fn new(name: impl Into<String>, took: Duration, status: &'static str) -> Self {
        Timing { name: name.into(), took, status, reason: None }
    }

    pub fn with_reason(
        name: impl Into<String>,
        took: Duration,
        status: &'static str,
        reason: impl Into<String>,
    ) -> Self {
        Timing { name: name.into(), took, status, reason: Some(reason.into()) }
    }
}

/// `verify: eslint 1.2s ok, smoke 3.4s ok`
pub fn report(timings: &[Timing]) -> String {
    if timings.is_empty() {
        return "verify: no checks apply".into();
    }
    let parts: Vec<String> = timings
        .iter()
        .map(|t| match &t.reason {
            Some(reason) if !reason.trim().is_empty() => {
                format!("{} {:.1}s {} ({})", t.name, t.took.as_secs_f64(), t.status, reason.trim())
            }
            _ => format!("{} {:.1}s {}", t.name, t.took.as_secs_f64(), t.status),
        })
        .collect();
    format!("verify: {}", parts.join(", "))
}

/// Obvious breakage in a static page: nothing in it, or no document at all. Returns the
/// problem per file.
pub fn html_sanity(tree: &Path, files: &[String]) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for file in files.iter().filter(|f| f.ends_with(".html") || f.ends_with(".htm")) {
        let Ok(text) = std::fs::read_to_string(tree.join(file)) else { continue };
        let lower = text.to_ascii_lowercase();
        let problem = if text.trim().is_empty() {
            Some("the page is empty")
        } else if !lower.contains("<html") && !lower.contains("<!doctype") && !lower.contains("<body") {
            Some("the page has no <html> or <body>")
        } else if lower.contains("<html") && !lower.contains("</html>") {
            Some("the page is cut off: no closing </html>")
        } else if lower.contains("<script") && lower.matches("<script").count() > lower.matches("</script>").count() {
            Some("a <script> tag is never closed")
        } else {
            None
        };
        if let Some(problem) = problem {
            out.push((file.clone(), format!("{file}:1 {problem}")));
        }
    }
    out
}

/// Broken local `<a href>`, `<link href>`, `<script src>`, `<img src>`, `<source src>` targets in HTML files.
pub fn html_links(tree: &Path, files: &[String]) -> Vec<(String, String)> {
    let static_mode = is_static_site(tree);
    let mut out = Vec::new();
    for file in files.iter().filter(|f| f.ends_with(".html") || f.ends_with(".htm")) {
        let abs_file = tree.join(file);
        let Ok(text) = std::fs::read_to_string(&abs_file) else { continue };
        let base_dir = abs_file.parent().unwrap_or(tree);
        let lower = text.to_ascii_lowercase();
        for (tag, attr_name) in [
            ("<a", "href"),
            ("<link", "href"),
            ("<script", "src"),
            ("<img", "src"),
            ("<source", "src"),
        ] {
            for (at, _) in lower.match_indices(tag) {
                let next_ch = lower.as_bytes().get(at + tag.len()).copied();
                if !matches!(next_ch, Some(b'>' | b'/' | b' ' | b'\t' | b'\r' | b'\n')) {
                    continue;
                }
                let end = lower[at..].find('>').map_or(lower.len(), |e| at + e);
                let tag_raw = &text[at..end];
                let tag_low = &lower[at..end];
                let Some(val) = attr_preserve_case(tag_raw, tag_low, attr_name) else {
                    continue;
                };
                if !should_check_local_link(&val, tag == "<a", static_mode) {
                    continue;
                }
                if !local_target_exists(tree, base_dir, &val) {
                    let line = text[..at].matches('\n').count() + 1;
                    out.push((
                        file.clone(),
                        format!("{file}:{line} broken link target `{val}`: file does not exist"),
                    ));
                }
            }
        }
    }
    out
}

/// Broken relative file links (`[text](path)`) inside Markdown files.
pub fn markdown_links(tree: &Path, files: &[String]) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for file in files.iter().filter(|f| f.ends_with(".md")) {
        let abs_file = tree.join(file);
        let Ok(text) = std::fs::read_to_string(&abs_file) else { continue };
        let base_dir = abs_file.parent().unwrap_or(tree);
        let mut in_fence = false;
        for (idx, line) in text.lines().enumerate() {
            let trimmed = line.trim_start();
            if trimmed.starts_with("```") {
                in_fence = !in_fence;
                continue;
            }
            if in_fence {
                continue;
            }
            let mut rest = line;
            while let Some(open) = rest.find("](") {
                let after = &rest[open + 2..];
                let Some(close) = after.find(')') else { break };
                let raw_target = after[..close].split_whitespace().next().unwrap_or("");
                let clean = raw_target.trim_matches(['<', '>']);
                if !clean.is_empty()
                    && !clean.contains("://")
                    && !clean.starts_with('#')
                    && !clean.starts_with("mailto:")
                    && !clean.starts_with('{')
                    && !clean.starts_with('/')
                    && (clean.contains('/') || clean.contains('.'))
                    && !local_target_exists(tree, base_dir, clean)
                {
                    out.push((
                        file.clone(),
                        format!("{file}:{} broken markdown link target `{clean}`", idx + 1),
                    ));
                }
                rest = &after[close + 1..];
            }
        }
    }
    out
}

fn attr_preserve_case(raw_tag: &str, low_tag: &str, name: &str) -> Option<String> {
    let mut from = 0;
    while let Some(i) = low_tag[from..].find(name) {
        let at = from + i;
        from = at + name.len();
        let boundary = at == 0 || low_tag.as_bytes()[at - 1].is_ascii_whitespace();
        let rest_low = low_tag[at + name.len()..].trim_start();
        if !boundary || !rest_low.starts_with('=') {
            continue;
        }
        let eq_offset = low_tag[at + name.len()..].find('=')?;
        let rest_raw = raw_tag[at + name.len() + eq_offset + 1..].trim_start();
        let value = match rest_raw.chars().next() {
            Some(q @ ('"' | '\'')) => rest_raw[1..].split(q).next().unwrap_or_default(),
            _ => rest_raw.split(|c: char| c.is_ascii_whitespace() || c == '/').next().unwrap_or_default(),
        };
        return Some(value.trim().to_string());
    }
    None
}

fn should_check_local_link(target: &str, is_anchor: bool, static_mode: bool) -> bool {
    let t = target.trim();
    if t.is_empty() || t.starts_with('#') || t.starts_with("//") || t.contains("{{") || t.contains("${") || t.contains("<%") {
        return false;
    }
    let low = t.to_ascii_lowercase();
    if low.starts_with("http://")
        || low.starts_with("https://")
        || low.starts_with("mailto:")
        || low.starts_with("tel:")
        || low.starts_with("data:")
        || low.starts_with("blob:")
        || low.starts_with("javascript:")
    {
        return false;
    }
    if t.starts_with('/') && is_anchor && !static_mode {
        // Avoid false positives on SPA router paths like `/settings` unless referencing an explicit file extension.
        let path_part = t.split(['?', '#']).next().unwrap_or("");
        let last_seg = path_part.rsplit('/').next().unwrap_or("");
        return last_seg.contains('.');
    }
    true
}

fn local_target_exists(tree: &Path, base_dir: &Path, raw: &str) -> bool {
    let path_only = raw.split(['?', '#']).next().unwrap_or("").trim();
    if path_only.is_empty() {
        return true;
    }
    let resolved = if let Some(rooted) = path_only.strip_prefix('/') {
        tree.join(rooted)
    } else {
        base_dir.join(path_only)
    };
    if resolved.exists() {
        return true;
    }
    if let Ok(resolved_canon) = tm_harness::paths::canonicalize(&resolved)
        && resolved_canon.starts_with(tree)
    {
        return true;
    }
    let no_slash = path_only.trim_end_matches('/');
    if !no_slash.is_empty() && !no_slash.rsplit('/').next().unwrap_or("").contains('.') {
        let base = if let Some(rooted) = no_slash.strip_prefix('/') {
            tree.join(rooted)
        } else {
            base_dir.join(no_slash)
        };
        if base.with_extension("html").is_file() || base.join("index.html").is_file() {
            return true;
        }
    }
    false
}

/// Quality bars a static page must meet, checked from its files: a viewport meta tag, some
/// CSS applied, and a label or aria-label on every form control, including controls the
/// page's scripts create. Returns the problem per file, like [`html_sanity`].
pub fn html_quality(tree: &Path, files: &[String]) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for file in files.iter().filter(|f| f.ends_with(".html") || f.ends_with(".htm")) {
        let Ok(text) = std::fs::read_to_string(tree.join(file)) else { continue };
        let lower = text.to_ascii_lowercase();
        if lower.trim().is_empty() {
            continue;
        }
        if !["name=\"viewport\"", "name='viewport'", "name=viewport"].iter().any(|v| lower.contains(v)) {
            out.push((file.clone(), format!("{file}:1 no viewport meta tag: add <meta name=\"viewport\" content=\"width=device-width, initial-scale=1\"> to <head>")));
        }
        let linked = lower.contains("<style") || (lower.contains("<link") && lower.contains("stylesheet"));
        if !linked && !lower.contains("style=") {
            out.push((file.clone(), format!("{file}:1 the page is unstyled: no stylesheet is linked and no <style> is present")));
        }
        for (line, control) in unlabeled_controls(&text) {
            out.push((file.clone(), format!("{file}:{line} {control} has no label: give it a <label for> or aria-label")));
        }
    }
    for file in files.iter().filter(|f| f.ends_with(".js") || f.ends_with(".mjs")) {
        let Ok(text) = std::fs::read_to_string(tree.join(file)) else { continue };
        let creates = text.contains("createElement(\"input\")") || text.contains("createElement('input')") || text.contains("createElement(`input`)");
        let templated = text.contains("<input");
        let labelled = text.contains("aria-label") || text.contains("ariaLabel") || text.contains("createElement(\"label\")") || text.contains("createElement('label')") || text.contains("<label") || text.contains("aria-labelledby") || text.contains("labels");
        if (creates || templated) && !labelled {
            let line = text.lines().position(|l| l.contains("createElement") && l.contains("input") || l.contains("<input")).map_or(1, |i| i + 1);
            out.push((file.clone(), format!("{file}:{line} an input made in script has no label: set aria-label or wrap it in a <label>")));
        }
    }
    out
}

/// Form controls in an HTML document with no label: not inside a `<label>`, no `aria-label`
/// or `aria-labelledby`, and no `<label for>` naming their id. Hidden and button inputs are
/// skipped. Returns the 1-based line and a short name for each.
fn unlabeled_controls(html: &str) -> Vec<(usize, String)> {
    let lower = html.to_ascii_lowercase();
    let label_for: Vec<String> = lower
        .match_indices("<label")
        .filter_map(|(at, _)| {
            let tag = &lower[at..at + lower[at..].find('>').unwrap_or(0)];
            attr(tag, "for")
        })
        .collect();
    let mut out = Vec::new();
    for name in ["<input", "<select", "<textarea"] {
        for (at, _) in lower.match_indices(name) {
            let end = lower[at..].find('>').map_or(lower.len(), |e| at + e);
            let tag = &lower[at..end];
            let kind = attr(tag, "type").unwrap_or_default();
            if name == "<input" && matches!(kind.as_str(), "hidden" | "submit" | "button" | "reset" | "image") {
                continue;
            }
            if tag.contains("aria-label") || tag.contains("aria-labelledby") || tag.contains("title=") {
                continue;
            }
            if attr(tag, "id").is_some_and(|id| label_for.contains(&id)) {
                continue;
            }
            let before = &lower[..at];
            if before.matches("<label").count() > before.matches("</label").count() {
                continue;
            }
            let line = html[..at].matches('\n').count() + 1;
            let what = if kind.is_empty() { name[1..].to_string() } else { format!("{} type={kind}", &name[1..]) };
            out.push((line, format!("<{what}>")));
        }
    }
    out
}

/// The value of `name` in an opening tag (already lowercased), quoted or not.
fn attr(tag: &str, name: &str) -> Option<String> {
    let mut from = 0;
    while let Some(i) = tag[from..].find(name) {
        let at = from + i;
        from = at + name.len();
        let boundary = at == 0 || tag.as_bytes()[at - 1].is_ascii_whitespace();
        let rest = tag[at + name.len()..].trim_start();
        if !boundary || !rest.starts_with('=') {
            continue;
        }
        let rest = rest[1..].trim_start();
        let value = match rest.chars().next() {
            Some(q @ ('"' | '\'')) => rest[1..].split(q).next().unwrap_or_default(),
            _ => rest.split(|c: char| c.is_ascii_whitespace() || c == '/').next().unwrap_or_default(),
        };
        return Some(value.to_string());
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("tm-checks-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn a_static_site_gets_html_sanity_and_the_smoke_check_only() {
        let tree = dir("static");
        std::fs::write(tree.join("index.html"), "<html><body>hi</body></html>").unwrap();
        assert_eq!(select(&tree, &["index.html".into()]), vec![Check::Html, Check::Smoke]);
        let _ = std::fs::remove_dir_all(tree);
    }

    #[test]
    fn a_node_project_gets_tsc_eslint_and_build_when_the_tools_exist() {
        let tree = dir("node");
        std::fs::write(tree.join("package.json"), r#"{"scripts":{"build":"next build","dev":"next dev"},"dependencies":{"next":"1"}}"#).unwrap();
        std::fs::write(tree.join("tsconfig.json"), "{}").unwrap();
        std::fs::write(tree.join("eslint.config.mjs"), "export default []").unwrap();
        let changed = vec!["app/page.tsx".to_string()];
        // No node_modules yet: local tsc/eslint bins are skipped, while build (with auto-install) and smoke apply.
        let initial = select(&tree, &changed);
        assert!(initial.iter().all(|c| !matches!(c, Check::Tsc | Check::Eslint)));
        if on_path("npm") {
            assert!(initial.contains(&Check::Build));
        }
        assert_eq!(initial.last(), Some(&Check::Smoke));
        std::fs::create_dir_all(tree.join("node_modules/.bin")).unwrap();
        std::fs::write(tree.join("node_modules/.bin/tsc"), "").unwrap();
        std::fs::write(tree.join("node_modules/.bin/eslint"), "").unwrap();
        let picked = select(&tree, &changed);
        assert!(picked.contains(&Check::Tsc) && picked.contains(&Check::Eslint));
        assert!(!picked.contains(&Check::Html));
        if on_path("npm") {
            assert!(picked.contains(&Check::Build));
        }
        assert_eq!(picked.last(), Some(&Check::Smoke));
        // Untyped changes do not need the type checker.
        assert!(!select(&tree, &["app/x.css".into()]).contains(&Check::Tsc));
        let _ = std::fs::remove_dir_all(tree);
    }

    #[test]
    fn the_report_names_each_check_with_its_duration() {
        let text = report(&[
            Timing::new("eslint", Duration::from_millis(1234), "ok"),
            Timing::new("smoke", Duration::from_millis(3400), "failed"),
        ]);
        assert_eq!(text, "verify: eslint 1.2s ok, smoke 3.4s failed");
        assert_eq!(report(&[]), "verify: no checks apply");

        let skipped = report(&[
            Timing::with_reason("smoke", Duration::from_millis(100), "skipped", "failed to start: chrome missing"),
        ]);
        assert_eq!(skipped, "verify: smoke 0.1s skipped (failed to start: chrome missing)");
    }

    #[test]
    fn html_sanity_flags_empty_and_cut_off_pages() {
        let tree = dir("html");
        std::fs::write(tree.join("a.html"), "<!doctype html><html><body></body></html>").unwrap();
        std::fs::write(tree.join("b.html"), "  ").unwrap();
        std::fs::write(tree.join("c.html"), "<html><body>x").unwrap();
        let files: Vec<String> = ["a.html", "b.html", "c.html"].map(String::from).to_vec();
        let found = html_sanity(&tree, &files);
        assert_eq!(found.iter().map(|(f, _)| f.as_str()).collect::<Vec<_>>(), vec!["b.html", "c.html"]);
        let _ = std::fs::remove_dir_all(tree);
    }

    #[test]
    fn quality_bars_catch_a_bare_page_and_pass_a_finished_one() {
        let tree = dir("quality");
        std::fs::write(
            tree.join("bare.html"),
            "<!doctype html><html><body><form><input id=\"t\" type=\"text\"><button>Add</button></form><script src=\"a.js\"></script></body></html>",
        )
        .unwrap();
        std::fs::write(tree.join("a.js"), "const c = document.createElement('input'); c.type = 'checkbox';").unwrap();
        std::fs::write(
            tree.join("good.html"),
            "<!doctype html><html><head><meta name=\"viewport\" content=\"width=device-width\"><link rel=\"stylesheet\" href=\"s.css\"></head>\
             <body><label for=\"t\">New todo</label><input id=\"t\" type=\"text\"><label><input type=\"checkbox\"> Done</label>\
             <input type=\"search\" aria-label=\"Filter\"><input type=\"hidden\" name=\"x\"></body></html>",
        )
        .unwrap();
        std::fs::write(tree.join("b.js"), "const c = document.createElement('input'); c.setAttribute('aria-label', 'Done');").unwrap();
        let bare = html_quality(&tree, &["bare.html".into(), "a.js".into()]);
        let text: Vec<&str> = bare.iter().map(|(_, l)| l.as_str()).collect();
        assert!(text.iter().any(|l| l.contains("viewport")), "{text:?}");
        assert!(text.iter().any(|l| l.contains("unstyled")), "{text:?}");
        assert!(text.iter().any(|l| l.starts_with("bare.html:1 <input type=text> has no label")), "{text:?}");
        assert!(text.iter().any(|l| l.starts_with("a.js:1 an input made in script")), "{text:?}");
        assert!(html_quality(&tree, &["good.html".into(), "b.js".into()]).is_empty());
        let _ = std::fs::remove_dir_all(tree);
    }

    #[test]
    fn html_and_markdown_link_checks_flag_missing_local_targets() {
        let tree = dir("links");
        std::fs::write(tree.join("styles.css"), "body{}").unwrap();
        std::fs::create_dir_all(tree.join("docs")).unwrap();
        std::fs::write(tree.join("docs/guide.md"), "# guide").unwrap();
        std::fs::write(
            tree.join("index.html"),
            r#"<!doctype html><html><head><link rel="stylesheet" href="styles.css"><script src="./missing.js"></script></head><body><a href="missing.html">broken</a><a href="https://example.com">ok</a></body></html>"#,
        )
        .unwrap();
        std::fs::write(
            tree.join("README.md"),
            "See [guide](docs/guide.md) and [missing](docs/nope.md).\n",
        )
        .unwrap();

        let html_errs = html_links(&tree, &["index.html".into()]);
        assert_eq!(html_errs.len(), 2, "{html_errs:?}");
        assert!(html_errs.iter().any(|(_, l)| l.contains("missing.js")));
        assert!(html_errs.iter().any(|(_, l)| l.contains("missing.html")));

        let md_errs = markdown_links(&tree, &["README.md".into()]);
        assert_eq!(md_errs.len(), 1, "{md_errs:?}");
        assert!(md_errs[0].1.contains("docs/nope.md"));

        let _ = std::fs::remove_dir_all(tree);
    }

    #[test]
    fn monorepo_subproject_tsc_and_eslint_are_selected() {
        let tree = dir("monorepo-select");
        std::fs::create_dir_all(tree.join("web/src")).unwrap();
        std::fs::create_dir_all(tree.join("web/node_modules/.bin")).unwrap();
        std::fs::write(tree.join("web/tsconfig.json"), "{}").unwrap();
        std::fs::write(tree.join("web/eslint.config.mjs"), "export default [];").unwrap();
        std::fs::write(tree.join("web/node_modules/.bin/tsc"), "").unwrap();
        std::fs::write(tree.join("web/node_modules/.bin/eslint"), "").unwrap();
        std::fs::write(tree.join("web/src/App.tsx"), "export const x = 1;").unwrap();

        let picked = select(&tree, &["web/src/App.tsx".into()]);
        assert!(picked.contains(&Check::Tsc), "{picked:?}");
        assert!(picked.contains(&Check::Eslint), "{picked:?}");
        let _ = std::fs::remove_dir_all(tree);
    }
}

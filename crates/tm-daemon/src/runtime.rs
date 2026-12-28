//! Checks that run the code. They cost no tokens.
//!
//! [`run_steps`] runs the project's own build and tests: the `build` and `test` scripts
//! in `package.json`, `cargo test` for a Rust project, and pytest wherever there are Python
//! tests, through the project's own runner (poetry, uv, hatch) or pip, in a venv the run makes
//! for itself with nothing inherited from the daemon's environment. [`browse`] starts a built Next.js app, opens every
//! page's route in headless Chrome over the DevTools protocol, and reports uncaught
//! errors, console errors, failed loads and error statuses. It keeps a screenshot of each
//! page.
//!
//! [`attribute`] sends each line of output to the page whose file or route it names.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant};

use anyhow::{Context, bail};
use base64::Engine;
use serde_json::{Value, json};
use crate::browser::Browser;
use crate::checks::Timing;
use tm_core::PageId;
use tm_verify::Owners;
use tokio::io::AsyncReadExt;
use tokio::process::Command;

/// Output kept from a failed step: the end, where the errors are.
pub(crate) const KEEP: usize = 4096;

/// The UI checks of one page may take this long.
const AUDIT_TIMEOUT: Duration = Duration::from_secs(20);

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Step {
    pub name: String,
    pub program: String,
    pub args: Vec<String>,
    /// Set on top of the cleaned environment (see [`clean_env`]).
    pub env: Vec<(String, String)>,
    /// Preparing the environment (a venv, an install). A failure here is kept and shown with
    /// the next check's output, but does not stop the checks: an install that cannot reach
    /// the network may still leave enough to run the tests.
    pub setup: bool,
    /// Written once the step succeeds, so an unchanged environment is not prepared twice.
    pub stamp: Option<(PathBuf, String)>,
    /// When set, `run_steps` records a `skipped` timing with this reason instead of running.
    pub skip_reason: Option<String>,
}

impl Step {
    fn new(name: &str, program: impl Into<String>, args: &[&str]) -> Self {
        Step { name: name.into(), program: program.into(), args: args.iter().map(|a| a.to_string()).collect(), ..Default::default() }
    }

    /// How the step reads in a log line.
    pub fn line(&self) -> String {
        format!("{} {}", self.program, self.args.join(" ")).trim().to_string()
    }
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Failure {
    pub step: String,
    pub output: String,
    /// True when the step hit the timeout limit rather than exiting with a non-zero status.
    pub timed_out: bool,
}

/// Variables that tie a process to someone else's Python or Conda environment. Verify and the
/// workers' shells run without them, so a venv the daemon was started from never leaks in.
pub use tm_harness::sandbox::LEAKY_VARS;

/// `PATH` without any directory that belongs to a virtualenv or a Conda environment.
pub fn clean_path() -> std::ffi::OsString {
    tm_harness::sandbox::clean_path()
}

/// Strip what [`LEAKY_VARS`] names and every `CONDA_*` variable, and use [`clean_path`].
pub fn clean_env(cmd: &mut Command) {
    for name in LEAKY_VARS {
        cmd.env_remove(name);
    }
    for (name, _) in std::env::vars_os() {
        if name.to_string_lossy().starts_with("CONDA_") {
            cmd.env_remove(name);
        }
    }
    cmd.env("PATH", clean_path());
}

fn on_path(program: &str) -> bool {
    let names = tm_harness::sandbox::program_names(program);
    std::env::split_paths(&clean_path()).any(|dir| names.iter().any(|name| dir.join(name).is_file()))
}

/// Python test files: a `tests/` or `test/` directory with Python in it, or `test_*.py` and
/// `*_test.py` beside the code.
pub fn python_tests(tree: &Path) -> bool {
    let is_test = |name: &str| name.ends_with(".py") && (name.starts_with("test_") || name.ends_with("_test.py"));
    let any_py = |dir: &Path| {
        walk(dir, 3).into_iter().any(|p| p.extension().is_some_and(|e| e == "py"))
    };
    if ["tests", "test"].iter().any(|d| tree.join(d).is_dir() && any_py(&tree.join(d))) {
        return true;
    }
    walk(tree, 2).into_iter().any(|p| p.file_name().and_then(|n| n.to_str()).is_some_and(is_test))
}

/// Files under `dir`, `depth` levels down, skipping hidden directories and environments.
fn walk(dir: &Path, depth: usize) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let Ok(entries) = std::fs::read_dir(dir) else { return out };
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();
        if path.is_dir() {
            let skip = name.starts_with('.') || ["node_modules", "venv", "target", "__pycache__", "site-packages"].contains(&name.as_str());
            if depth > 1 && !skip {
                out.extend(walk(&path, depth - 1));
            }
        } else {
            out.push(path);
        }
    }
    out
}

/// Standalone Node built-in test files (`*.test.mjs`, `*.test.js`, `*.test.cjs`) in a
/// project without `package.json`, relative to `tree`.
pub fn node_test_files(tree: &Path) -> Vec<String> {
    if tree.join("package.json").is_file() {
        return Vec::new();
    }
    let mut found: Vec<String> = walk(tree, 4)
        .into_iter()
        .filter_map(|p| {
            let rel = p.strip_prefix(tree).ok()?;
            let name = p.file_name()?.to_str()?;
            let is_test = name.ends_with(".test.mjs") || name.ends_with(".test.js") || name.ends_with(".test.cjs");
            is_test.then(|| rel.to_string_lossy().replace('\\', "/"))
        })
        .collect();
    found.sort();
    found
}

/// Whether the project has tests of its own. Such a project must have them run: a verify
/// that ran nothing is a failure, not a pass.
pub fn has_tests(tree: &Path) -> bool {
    if let Ok(Some(loaded)) = crate::project_config::load(tree)
        && loaded.trusted
        && loaded.config.test.as_deref().is_some_and(|s| !s.trim().is_empty())
    {
        return true;
    }
    let npm_test = std::fs::read_to_string(tree.join("package.json"))
        .ok()
        .and_then(|text| serde_json::from_str::<Value>(&text).ok())
        .and_then(|package| package["scripts"]["test"].as_str().map(|s| !s.contains("no test specified")))
        .unwrap_or(false);
    python_tests(tree) || tree.join("Cargo.toml").is_file() || npm_test || !node_test_files(tree).is_empty()
}

/// Dependency-relevant subset extracted from `pyproject.toml`.
/// Cosmetic edits (`version`, `description`, `[tool.pytest.ini_options]`, `[tool.ruff]`, empty
/// `dependencies = []`, etc.) leave this empty so adding a stdlib-only `pyproject.toml` mid-run
/// never invalidates a working shared venv.
#[derive(Debug, Default, PartialEq, Eq)]
struct PyprojectDepInfo {
    deps: Vec<String>,
    scripts: Vec<String>,
    env_lines: Vec<String>,
}

impl PyprojectDepInfo {
    fn has_third_party_deps(&self) -> bool {
        self.deps.iter().any(|d| is_third_party_python_spec(d))
    }

    fn has_scripts(&self) -> bool {
        !self.scripts.is_empty()
    }

    fn fingerprint(&self) -> Vec<String> {
        let mut out = Vec::with_capacity(self.deps.len() + self.scripts.len() + self.env_lines.len());
        for d in &self.deps {
            out.push(format!("dep:{d}"));
        }
        for s in &self.scripts {
            out.push(format!("script:{s}"));
        }
        for e in &self.env_lines {
            out.push(format!("env:{e}"));
        }
        out
    }
}

fn strip_toml_comment(line: &str) -> &str {
    let mut in_single = false;
    let mut in_double = false;
    let mut escaped = false;
    for (idx, ch) in line.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        match ch {
            '\\' if in_double => escaped = true,
            '"' if !in_single => in_double = !in_double,
            '\'' if !in_double => in_single = !in_single,
            '#' if !in_single && !in_double => return &line[..idx],
            _ => {}
        }
    }
    line
}

fn extract_quoted_strings(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '"' || ch == '\'' {
            let quote = ch;
            let mut val = String::new();
            while let Some(c) = chars.next() {
                if c == '\\' && quote == '"' {
                    if let Some(next) = chars.next() {
                        val.push(next);
                    }
                    continue;
                }
                if c == quote {
                    break;
                }
                val.push(c);
            }
            let trimmed = val.trim();
            if !trimmed.is_empty() {
                out.push(trimmed.to_string());
            }
        }
    }
    out
}

fn is_third_party_python_spec(spec: &str) -> bool {
    let trimmed = spec.trim();
    if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with('-') {
        return false;
    }
    let pkg: String = trimmed
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
        .collect();
    let norm = pkg.to_ascii_lowercase().replace(['_', '.'], "-");
    !norm.is_empty() && norm != "pytest" && norm != "python"
}

fn requirement_file_has_third_party(path: &Path) -> bool {
    std::fs::read_to_string(path)
        .ok()
        .is_some_and(|raw| raw.lines().any(is_third_party_python_spec))
}

fn parse_pyproject_dep_info(pyproject: &str) -> PyprojectDepInfo {
    let mut info = PyprojectDepInfo::default();
    let mut section = String::new();
    let mut collecting_array_key: Option<String> = None;
    let mut array_buf = String::new();

    for raw in pyproject.lines() {
        let clean = strip_toml_comment(raw).trim();
        if clean.is_empty() {
            continue;
        }
        if let Some(key) = collecting_array_key.clone() {
            array_buf.push(' ');
            array_buf.push_str(clean);
            if clean.contains(']') {
                for item in extract_quoted_strings(&array_buf) {
                    if section == "[project.optional-dependencies]" {
                        info.deps.push(format!("{key}:{item}"));
                    } else {
                        info.deps.push(item);
                    }
                }
                collecting_array_key = None;
                array_buf.clear();
            }
            continue;
        }
        if clean.starts_with('[') && clean.ends_with(']') {
            section = clean.to_ascii_lowercase();
            continue;
        }
        if section == "[project]" {
            if let Some((k, v)) = clean.split_once('=')
                && k.trim() == "dependencies"
            {
                let v = v.trim();
                if v.starts_with('[') {
                    if v.contains(']') {
                        info.deps.extend(extract_quoted_strings(v));
                    } else {
                        collecting_array_key = Some("dependencies".into());
                        array_buf = v.to_string();
                    }
                }
            }
        } else if section == "[project.optional-dependencies]" {
            if let Some((k, v)) = clean.split_once('=') {
                let key = k.trim().trim_matches('"').to_string();
                let v = v.trim();
                if v.starts_with('[') {
                    if v.contains(']') {
                        for item in extract_quoted_strings(v) {
                            info.deps.push(format!("{key}:{item}"));
                        }
                    } else {
                        collecting_array_key = Some(key);
                        array_buf = v.to_string();
                    }
                }
            }
        } else if section == "[project.scripts]"
            || section == "[project.gui-scripts]"
            || section.starts_with("[project.entry-points")
            || section == "[tool.poetry.scripts]"
        {
            if clean.contains('=') {
                info.scripts.push(clean.to_string());
            }
        } else if section == "[tool.poetry.dependencies]"
            || section == "[tool.poetry.dev-dependencies]"
            || section.starts_with("[tool.poetry.group.")
        {
            if let Some((k, v)) = clean.split_once('=') {
                let pkg = k.trim().trim_matches('"');
                if !pkg.eq_ignore_ascii_case("python") {
                    info.deps.push(format!("{pkg}={}", v.trim()));
                }
            }
        } else if section.starts_with("[tool.uv") || section.starts_with("[tool.hatch.envs") {
            info.env_lines.push(format!("{section}:{clean}"));
        }
    }

    info.deps.sort();
    info.deps.dedup();
    info.scripts.sort();
    info.scripts.dedup();
    info.env_lines.sort();
    info.env_lines.dedup();
    info
}

/// True when `tree` has a `pyproject.toml` declaring console/entry-point scripts (requiring
/// editable installation so `venv/bin/<script>` is generated).
pub(crate) fn pyproject_has_scripts(tree: &Path) -> bool {
    std::fs::read_to_string(tree.join("pyproject.toml"))
        .ok()
        .is_some_and(|raw| parse_pyproject_dep_info(&raw).has_scripts())
}

/// True when `tree` declares external third-party packages (Node, Python, Rust, or Go),
/// indicating the local `docs(package)` MCP tool may be useful or a venv needs third-party installs.
pub(crate) fn project_has_external_deps(tree: &Path) -> bool {
    if tree.join("node_modules").is_dir() {
        return true;
    }
    if let Ok(raw) = std::fs::read_to_string(tree.join("package.json"))
        && let Ok(val) = serde_json::from_str::<Value>(&raw)
    {
        for key in ["dependencies", "devDependencies", "peerDependencies"] {
            if val[key].as_object().is_some_and(|m| !m.is_empty()) {
                return true;
            }
        }
    }
    for req in requirement_files(tree) {
        if requirement_file_has_third_party(&tree.join(req)) {
            return true;
        }
    }
    if let Ok(raw) = std::fs::read_to_string(tree.join("pyproject.toml"))
        && parse_pyproject_dep_info(&raw).has_third_party_deps()
    {
        return true;
    }
    if let Ok(raw) = std::fs::read_to_string(tree.join("Cargo.toml"))
        && let Some((_, rest)) = raw.split_once("[dependencies]")
    {
        let has_crate = rest
            .lines()
            .take_while(|l| !l.trim_start().starts_with('['))
            .map(str::trim)
            .any(|l| !l.is_empty() && !l.starts_with('#') && l.contains('='));
        if has_crate {
            return true;
        }
    }
    if let Ok(raw) = std::fs::read_to_string(tree.join("go.mod"))
        && raw.lines().any(|l| l.trim_start().starts_with("require "))
    {
        return true;
    }
    false
}

/// The dependency files that decide what a Python environment holds, as one stamp.
/// Only dependency-affecting fields of `pyproject.toml` are hashed so cosmetic metadata or
/// `[tool.pytest.ini_options]` changes never invalidate an existing venv.
pub(crate) fn python_stamp(tree: &Path) -> String {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    if let Ok(raw) = std::fs::read_to_string(tree.join("pyproject.toml")) {
        let fp = parse_pyproject_dep_info(&raw).fingerprint();
        if !fp.is_empty() {
            "pyproject.toml".hash(&mut hasher);
            fp.hash(&mut hasher);
        }
    }
    let mut names: Vec<PathBuf> = ["poetry.lock", "uv.lock", "setup.py", "setup.cfg", "Pipfile.lock"]
        .iter()
        .map(|f| tree.join(f))
        .collect();
    names.extend(requirement_files(tree).into_iter().map(|f| tree.join(f)));
    for name in names {
        if let Ok(bytes) = std::fs::read(&name) {
            // Skip requirements files that only declare `pytest` (already in the shared venv).
            if name
                .file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.ends_with(".txt"))
                && !requirement_file_has_third_party(&name)
            {
                continue;
            }
            name.file_name().hash(&mut hasher);
            bytes.hash(&mut hasher);
        }
    }
    format!("{:x}", hasher.finish())
}

fn requirement_files(tree: &Path) -> Vec<String> {
    let mut out: Vec<String> = ["requirements.txt", "requirements-dev.txt", "requirements_dev.txt", "requirements-test.txt", "requirements_test.txt", "dev-requirements.txt", "test-requirements.txt"]
        .iter()
        .filter(|f| tree.join(f).is_file())
        .map(|f| f.to_string())
        .collect();
    if let Ok(entries) = std::fs::read_dir(tree.join("requirements")) {
        let mut more: Vec<String> = entries.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).filter(|n| n.ends_with(".txt")).map(|n| format!("requirements/{n}")).collect();
        more.sort();
        out.extend(more);
    }
    out
}

/// The extras of `[project.optional-dependencies]` that hold what tests need.
fn test_extras(pyproject: &str) -> Vec<String> {
    let mut inside = false;
    let mut out = Vec::new();
    for line in pyproject.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            inside = line == "[project.optional-dependencies]";
            continue;
        }
        if !inside {
            continue;
        }
        if let Some((key, _)) = line.split_once('=') {
            let key = key.trim().trim_matches('"');
            if ["dev", "test", "tests", "testing"].contains(&key) {
                out.push(key.to_string());
            }
        }
    }
    out
}

/// Absolute `PYTHONPATH` entries for importing Python packages from `tree` regardless of a child
/// process's working directory (e.g. acceptance tests running `python -m pkg` with `cwd=tmpdir`).
///
/// Includes `<abs_tree>/src` first when `tree` uses a PEP 517 `src/` layout (`src/` directory
/// without `src/__init__.py`), followed by `<abs_tree>`, followed by any non-empty entries from
/// `existing` (deduplicated, preserving order).
pub fn pythonpath_for_tree(tree: &Path, existing: Option<&str>) -> String {
    let abs = if tree.is_absolute() {
        tree.to_path_buf()
    } else {
        std::env::current_dir()
            .map(|cwd| cwd.join(tree))
            .unwrap_or_else(|_| tree.to_path_buf())
    };
    let mut entries: Vec<PathBuf> = Vec::new();
    let src = abs.join("src");
    if src.is_dir() && !src.join("__init__.py").is_file() {
        entries.push(src);
    }
    entries.push(abs);
    if let Some(prev) = existing {
        for p in std::env::split_paths(prev) {
            if !p.as_os_str().is_empty() && !entries.contains(&p) {
                entries.push(p);
            }
        }
    }
    std::env::join_paths(&entries)
        .ok()
        .and_then(|s| s.into_string().ok())
        .unwrap_or_else(|| {
            let sep = if cfg!(windows) { ";" } else { ":" };
            entries
                .iter()
                .map(|p| p.display().to_string())
                .collect::<Vec<_>>()
                .join(sep)
        })
}

/// Prepend [`pythonpath_for_tree`] into `env`'s `PYTHONPATH` entry (updating in place if present,
/// or appending a new entry). Idempotent when called repeatedly for the same `tree`.
pub fn prepend_pythonpath(env: &mut Vec<(String, String)>, tree: &Path) {
    if let Some((_, val)) = env.iter_mut().find(|(k, _)| k == "PYTHONPATH") {
        *val = pythonpath_for_tree(tree, Some(val.as_str()));
    } else {
        env.push(("PYTHONPATH".into(), pythonpath_for_tree(tree, None)));
    }
}

pub(crate) fn python_has_ensurepip(python: &str) -> bool {
    static CACHED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *CACHED.get_or_init(|| {
        std::process::Command::new(python)
            .args(["-c", "import ensurepip"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
    })
}

/// How a Python project's tests are run, in its own runner where it has one, in `venv`.
fn python_steps(tree: &Path, venv: &Path) -> Vec<Step> {
    let pyproject = std::fs::read_to_string(tree.join("pyproject.toml")).unwrap_or_default();
    let python = if on_path("python3") { "python3" } else if on_path("python") { "python" } else { return Vec::new() };
    let bin = venv.join(if cfg!(windows) { "Scripts" } else { "bin" });
    let mut path = std::ffi::OsString::from(bin.as_os_str());
    path.push(if cfg!(windows) { ";" } else { ":" });
    path.push(clean_path());
    let path = path.to_string_lossy().into_owned();
    let venv_env = vec![
        ("VIRTUAL_ENV".to_string(), venv.display().to_string()),
        ("PATH".to_string(), path),
        ("PIP_DISABLE_PIP_VERSION_CHECK".into(), "1".into()),
        // Never let host `~/.local/lib` user site-packages mask missing venv installs: workers run
        // inside bubblewrap with `--tmpfs $HOME`, so every dependency must live inside `venv` (or
        // system site-packages under `/usr`).
        ("PYTHONNOUSERSITE".into(), "1".into()),
        ("PIP_USER".into(), "0".into()),
    ];
    let python_bin = bin.join(if cfg!(windows) { "python.exe" } else { "python" });
    let stamp = python_stamp(tree);
    let stamp_file = venv.join(".taskmaster-deps");
    let ready = std::fs::read_to_string(&stamp_file).is_ok_and(|have| have == stamp) && python_bin.is_file();
    let mut out = Vec::new();
    let with_env = |mut step: Step| {
        step.env = venv_env.clone();
        step
    };
    let setup = |mut step: Step| {
        step.setup = true;
        step
    };
    let has_ensurepip = python_has_ensurepip(python);
    // Never recreate an existing venv over a working `bin/python`: only create it when missing.
    if !python_bin.is_file() {
        // System packages stay visible underneath, so a machine with no network still has pytest.
        let venv_str = venv.display().to_string();
        let venv_args: &[&str] = if has_ensurepip {
            &["-m", "venv", "--system-site-packages", &venv_str]
        } else {
            &["-m", "venv", "--without-pip", "--system-site-packages", &venv_str]
        };
        out.push(setup(Step::new("setup", python, venv_args)));
    }
    let venv_python = python_bin.display().to_string();
    let py_info = parse_pyproject_dep_info(&pyproject);
    let poetry = (pyproject.contains("[tool.poetry") || tree.join("poetry.lock").is_file()) && on_path("poetry");
    let uv = (tree.join("uv.lock").is_file() || pyproject.contains("[tool.uv")) && on_path("uv");
    let hatch = pyproject.contains("[tool.hatch.envs") && on_path("hatch");
    let mut install: Vec<Step> = Vec::new();
    let test = if poetry {
        install.push(with_env(Step::new("setup", "poetry", &["install", "--no-interaction"])));
        with_env(Step::new("test", "poetry", &["run", "pytest", "-q", "-x", "--tb=short"]))
    } else if uv {
        let mut sync = with_env(Step::new("setup", "uv", &["sync", "--all-extras"]));
        sync.env.push(("UV_PROJECT_ENVIRONMENT".into(), venv.display().to_string()));
        install.push(sync);
        let mut run = with_env(Step::new("test", "uv", &["run", "pytest", "-q", "-x", "--tb=short"]));
        run.env.push(("UV_PROJECT_ENVIRONMENT".into(), venv.display().to_string()));
        run
    } else if hatch {
        with_env(Step::new("test", "hatch", &["run", "pytest", "-q", "-x", "--tb=short"]))
    } else {
        let mut args: Vec<String> = vec!["-m".into(), "pip".into(), "install".into(), "-q".into()];
        let has_legacy_setup = tree.join("setup.py").is_file() || tree.join("setup.cfg").is_file();
        let reqs = requirement_files(tree);
        let has_external = py_info.has_third_party_deps()
            || has_legacy_setup
            || reqs.iter().any(|f| requirement_file_has_third_party(&tree.join(f)));
        let installable = pyproject.contains("[project]") || pyproject.contains("[build-system]") || has_legacy_setup;
        if installable {
            if !has_external && !py_info.has_scripts() {
                // Pure stdlib package with no console scripts: skip `-e .` so offline runs never
                // invoke PEP 517 build isolation against PyPI.
            } else if !has_external && py_info.has_scripts() {
                // Stdlib package with `[project.scripts]`: install console entry points offline-safely.
                args.push("--no-build-isolation".into());
                args.push("--no-deps".into());
                args.push("-e".into());
                args.push(".".into());
            } else {
                let extras = test_extras(&pyproject);
                args.push("-e".into());
                args.push(if extras.is_empty() { ".".into() } else { format!(".[{}]", extras.join(",")) });
            }
        }
        for file in reqs {
            if requirement_file_has_third_party(&tree.join(&file)) {
                args.push("-r".into());
                args.push(file);
            }
        }
        if !args.iter().any(|a| a == "--no-deps") {
            args.push("pytest".into());
        }
        let refs: Vec<&str> = args.iter().map(String::as_str).collect();
        install.push(with_env(Step::new("setup", venv_python.clone(), &refs)));
        let mut run = with_env(Step::new("test", venv_python, &["-m", "pytest", "-q", "-x", "--tb=short"]));
        // Always set an absolute per-tree PYTHONPATH (never relative `.`) so subprocesses spawned
        // from other working directories (e.g. `python -m pkg` with `cwd=tmpdir`) import this tree's
        // package reliably even when `-e .` is skipped or a shared read-only venv is reused.
        prepend_pythonpath(&mut run.env, tree);
        run
    };
    if !ready {
        for step in install {
            out.push(setup(step));
        }
        if let Some(last) = out.last_mut() {
            last.stamp = Some((stamp_file, stamp));
        }
    }
    out.push(test);
    out
}

/// The dependency files that decide what `node_modules` holds, as one stamp.
fn node_stamp(tree: &Path) -> String {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    for file in ["package.json", "package-lock.json", "pnpm-lock.yaml", "yarn.lock", "bun.lock", "bun.lockb"] {
        file.hash(&mut hasher);
        std::fs::read(tree.join(file)).unwrap_or_default().hash(&mut hasher);
    }
    format!("{:x}", hasher.finish())
}

fn package_has_deps(package: &Value) -> bool {
    let lists = |key: &str| package[key].as_object().is_some_and(|deps| !deps.is_empty());
    lists("dependencies") || lists("devDependencies")
}

/// Whether a `package.json` script invokes a command that is already on `PATH` (for example
/// `node --test tests/app.test.mjs`), so it does not require `node_modules/.bin`.
fn script_runs_without_modules(body: &str) -> bool {
    let first = body
        .split_whitespace()
        .find(|token| !token.contains('=') || token.starts_with('='))
        .unwrap_or("");
    !first.is_empty() && on_path(first)
}

fn detect_package_manager(dir: &Path, fallback_root: Option<&Path>) -> &'static str {
    let check = |d: &Path| -> Option<&'static str> {
        if d.join("pnpm-lock.yaml").is_file() {
            Some("pnpm")
        } else if d.join("yarn.lock").is_file() {
            Some("yarn")
        } else if d.join("bun.lockb").is_file() || d.join("bun.lock").is_file() {
            Some("bun")
        } else {
            None
        }
    };
    check(dir)
        .or_else(|| fallback_root.and_then(check))
        .unwrap_or("npm")
}

fn crate_package_name(tree: &Path, dir_name: &str) -> String {
    let manifest = tree.join("crates").join(dir_name).join("Cargo.toml");
    if let Ok(raw) = std::fs::read_to_string(manifest) {
        let mut in_package = false;
        for line in raw.lines() {
            let trimmed = strip_toml_comment(line).trim();
            if trimmed.starts_with('[') && trimmed.ends_with(']') {
                in_package = trimmed == "[package]";
                continue;
            }
            if in_package
                && let Some((k, v)) = trimmed.split_once('=')
                && k.trim() == "name"
            {
                let name = v.trim().trim_matches(|c| c == '"' || c == '\'');
                if !name.is_empty() {
                    return name.to_string();
                }
            }
        }
    }
    dir_name.to_string()
}

fn root_package_steps(tree: &Path, out: &mut Vec<Step>) {
    if let Ok(text) = std::fs::read_to_string(tree.join("package.json"))
        && let Ok(package) = serde_json::from_str::<Value>(&text)
    {
        let has_deps = package_has_deps(&package);
        let has_modules = tree.join("node_modules").exists();
        let manager = detect_package_manager(tree, None);
        if on_path(manager) {
            if has_deps {
                let stamp = node_stamp(tree);
                let stamp_file = tree.join("node_modules/.taskmaster-deps");
                let stale = std::fs::read_to_string(&stamp_file).is_ok_and(|have| have != stamp);
                if !has_modules || stale {
                    let args: &[&str] = match manager {
                        "npm" => &["install", "--no-audit", "--no-fund", "--loglevel=error"],
                        _ => &["install"],
                    };
                    let mut install = Step::new("setup", manager, args);
                    install.setup = true;
                    install.stamp = Some((stamp_file, stamp));
                    out.push(install);
                }
            }
            for script in ["lint", "typecheck", "build", "test"] {
                let Some(body) = package["scripts"][script].as_str() else { continue };
                if body.trim().is_empty() {
                    continue;
                }
                // What `npm init` writes: a test script that only fails.
                if script == "test" && body.contains("no test specified") {
                    continue;
                }
                if !has_modules && !has_deps && !script_runs_without_modules(body) {
                    continue;
                }
                out.push(Step::new(script, manager, &["run", script]));
            }
        }
    }
}

fn subproject_script_args(manager: &str, sub: &str, script: &str) -> Vec<String> {
    match manager {
        "pnpm" => vec!["--dir".into(), sub.into(), "run".into(), script.into()],
        "yarn" | "bun" => vec!["--cwd".into(), sub.into(), "run".into(), script.into()],
        _ => vec!["run".into(), script.into(), "--prefix".into(), sub.into()],
    }
}

fn subproject_js_steps(tree: &Path, sub: &str, include_build: bool, out: &mut Vec<Step>) {
    let sub_dir = tree.join(sub);
    let Ok(text) = std::fs::read_to_string(sub_dir.join("package.json")) else {
        return;
    };
    let Ok(package) = serde_json::from_str::<Value>(&text) else {
        return;
    };
    let has_deps = package_has_deps(&package);
    let has_modules = sub_dir.join("node_modules").exists() || tree.join("node_modules").exists();
    let manager = detect_package_manager(&sub_dir, Some(tree));
    let has_typecheck = package["scripts"]["typecheck"].as_str().is_some_and(|s| !s.trim().is_empty());
    let has_lint = package["scripts"]["lint"].as_str().is_some_and(|s| !s.trim().is_empty());
    let scripts_to_consider: Vec<&str> = ["lint", "typecheck", "build", "test"]
        .into_iter()
        .filter(|&name| match name {
            "lint" => has_lint,
            "typecheck" => has_typecheck,
            "build" => {
                package["scripts"]["build"].as_str().is_some_and(|s| !s.trim().is_empty())
                    && (include_build || !has_typecheck)
            }
            "test" => package["scripts"]["test"]
                .as_str()
                .is_some_and(|s| !s.trim().is_empty() && !s.contains("no test specified")),
            _ => false,
        })
        .collect();
    for script in scripts_to_consider {
        let body = package["scripts"][script].as_str().unwrap_or("");
        let skip_reason = if !on_path(manager) {
            Some(format!("{manager} is not on PATH"))
        } else if !has_modules && (has_deps || !script_runs_without_modules(body)) {
            Some(format!("{sub}/node_modules is missing"))
        } else {
            None
        };
        out.push(Step {
            name: script.to_string(),
            program: manager.to_string(),
            args: subproject_script_args(manager, sub, script),
            skip_reason,
            ..Default::default()
        });
    }
}

fn default_steps(tree: &Path, venv: &Path) -> Vec<Step> {
    let mut out = Vec::new();
    root_package_steps(tree, &mut out);
    let node_tests = node_test_files(tree);
    if !node_tests.is_empty() && on_path("node") {
        let mut args: Vec<String> = vec!["--test".into()];
        args.extend(node_tests);
        out.push(Step { name: "test".into(), program: "node".into(), args, ..Default::default() });
    }
    if tree.join("Cargo.toml").is_file() && on_path("cargo") {
        out.push(Step::new("test", "cargo", &["test", "--quiet"]));
    }
    if python_tests(tree) {
        out.extend(python_steps(tree, venv));
    }
    out
}

/// What to run in `tree`, in order. A step whose tool is missing is left out. Python runs in
/// `venv`, an environment of the run's own that is made and filled on first use.
pub fn steps(tree: &Path, venv: &Path) -> Vec<Step> {
    steps_for_changes(tree, venv, None, true)
}

/// Directory- and file-aware variant of [`steps`] when changed paths are known.
/// Falls back to full-project steps when `changed` is `None` or empty, or when root config /
/// lockfiles changed. Reads trusted `taskmaster.yaml` overrides (`checks:` / `test:`) first.
pub fn steps_for_changes(
    tree: &Path,
    venv: &Path,
    changed: Option<&[String]>,
    include_build: bool,
) -> Vec<Step> {
    let mut out = Vec::new();
    if let Ok(Some(loaded)) = crate::project_config::load(tree)
        && loaded.trusted
    {
        if !loaded.config.checks.is_empty() {
            let matched = crate::project_config::matching_check_commands(&loaded.config.checks, changed);
            if !matched.is_empty() {
                for cmd in matched {
                    out.push(Step::new("test", "sh", &["-c", &cmd]));
                }
                return out;
            }
        } else if let Some(test_cmd) = loaded.config.test.as_deref().filter(|s| !s.trim().is_empty()) {
            out.push(Step::new("test", "sh", &["-c", test_cmd]));
            return out;
        }
    }

    let files: Vec<String> = changed
        .unwrap_or(&[])
        .iter()
        .map(|f| f.trim().trim_start_matches("./").replace('\\', "/"))
        .filter(|f| !f.is_empty())
        .collect();
    if files.is_empty() {
        return default_steps(tree, venv);
    }

    let meaningful: Vec<&str> = files
        .iter()
        .map(String::as_str)
        .filter(|f| !tm_verify::is_flow_path(f) && !f.starts_with(".taskmaster/"))
        .collect();
    if meaningful.is_empty() {
        return out;
    }

    let all_node_tests = node_test_files(tree);
    let mut full_all = false;
    let mut full_js = false;
    let mut root_js = false;
    let mut rust_all = false;
    let mut want_python = false;
    let mut crates: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
    let mut cargo_subdirs: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
    let mut js_subdirs: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
    let mut node_dirs: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
    let mut node_root = false;

    for f in &meaningful {
        if *f == "taskmaster.yaml"
            || *f == ".gitignore"
            || f.starts_with(".github/")
            || *f == "Makefile"
            || *f == "justfile"
        {
            full_all = true;
            continue;
        }
        if matches!(*f, "Cargo.toml" | "Cargo.lock" | ".cargo/config.toml") {
            rust_all = true;
            continue;
        }
        if matches!(
            *f,
            "package.json"
                | "package-lock.json"
                | "pnpm-lock.yaml"
                | "yarn.lock"
                | "bun.lock"
                | "bun.lockb"
                | "tsconfig.json"
        ) {
            root_js = true;
            full_js = true;
            continue;
        }
        if matches!(
            *f,
            "pyproject.toml" | "setup.py" | "setup.cfg" | "poetry.lock" | "uv.lock" | "Pipfile.lock"
        ) || (f.starts_with("requirements") && f.ends_with(".txt"))
        {
            want_python = true;
            continue;
        }
        if let Some(rest) = f.strip_prefix("crates/") {
            if let Some((dir_name, _)) = rest.split_once('/')
                && tree.join("crates").join(dir_name).join("Cargo.toml").is_file()
            {
                crates.insert(crate_package_name(tree, dir_name));
            } else {
                rust_all = true;
            }
            continue;
        }
        if f.ends_with(".rs") || f.ends_with("Cargo.toml") || f.ends_with("Cargo.lock") {
            if tree.join("Cargo.toml").is_file() {
                rust_all = true;
                continue;
            }
            if let Some((top, _)) = f.split_once('/')
                && tree.join(top).join("Cargo.toml").is_file()
            {
                cargo_subdirs.insert(top.to_string());
                continue;
            }
        }
        if f.ends_with(".py") {
            want_python = true;
            continue;
        }
        if let Some((top, _)) = f.split_once('/') {
            let sub_pkg = tree.join(top).join("package.json");
            if sub_pkg.is_file() {
                js_subdirs.insert(top.to_string());
            }
            let prefix = format!("{top}/");
            if all_node_tests.iter().any(|t| t.starts_with(&prefix)) {
                node_dirs.insert(top.to_string());
            } else if !sub_pkg.is_file() && tree.join("package.json").is_file() {
                root_js = true;
            }
        } else {
            if tree.join("package.json").is_file()
                && [".js", ".jsx", ".ts", ".tsx", ".mjs", ".cjs", ".css", ".html"]
                    .iter()
                    .any(|ext| f.ends_with(ext))
            {
                root_js = true;
            }
            if all_node_tests.iter().any(|t| !t.contains('/') || t == f) {
                node_root = true;
            }
        }
    }

    if full_all || root_js {
        root_package_steps(tree, &mut out);
    }
    if full_all || full_js {
        for candidate in ["web", "frontend", "site"] {
            if tree.join(candidate).join("package.json").is_file() {
                js_subdirs.insert(candidate.to_string());
            }
        }
    }
    for sub in &js_subdirs {
        subproject_js_steps(tree, sub, include_build, &mut out);
    }

    if !all_node_tests.is_empty() && on_path("node") {
        let selected: Vec<String> = if full_all || full_js {
            all_node_tests
        } else {
            all_node_tests
                .into_iter()
                .filter(|t| {
                    node_dirs.iter().any(|d| t.starts_with(&format!("{d}/")))
                        || (node_root && !t.contains('/'))
                        || meaningful.iter().any(|f| *f == t)
                })
                .collect()
        };
        if !selected.is_empty() {
            let mut args: Vec<String> = vec!["--test".into()];
            args.extend(selected);
            out.push(Step { name: "test".into(), program: "node".into(), args, ..Default::default() });
        }
    }

    if tree.join("Cargo.toml").is_file() && on_path("cargo") {
        if full_all || rust_all {
            out.push(Step::new("test", "cargo", &["test", "--quiet"]));
        } else if !crates.is_empty() {
            let mut args: Vec<String> = vec!["test".into()];
            for pkg in &crates {
                args.push("-p".into());
                args.push(pkg.clone());
            }
            args.push("--quiet".into());
            out.push(Step { name: "test".into(), program: "cargo".into(), args, ..Default::default() });
        }
    } else if !cargo_subdirs.is_empty() && on_path("cargo") {
        for sub in &cargo_subdirs {
            let manifest = format!("{sub}/Cargo.toml");
            out.push(Step::new("test", "cargo", &["test", "--manifest-path", &manifest, "--quiet"]));
        }
    }

    if (full_all || want_python) && python_tests(tree) {
        out.extend(python_steps(tree, venv));
    }

    let handled_area = full_all
        || full_js
        || root_js
        || rust_all
        || want_python
        || !crates.is_empty()
        || !cargo_subdirs.is_empty()
        || !js_subdirs.is_empty()
        || !node_dirs.is_empty()
        || node_root;
    if out.is_empty() && !handled_area {
        return default_steps(tree, venv);
    }

    out
}

/// Inject a shared `CARGO_TARGET_DIR` onto Cargo runtime steps so worktrees share compiled
/// artifacts instead of cold-rebuilding dependencies per worktree. Returns `true` if any
/// step was modified (or already configured with `CARGO_TARGET_DIR`).
pub fn attach_cargo_target_dir(steps: &mut [Step], target_dir: &Path) -> bool {
    let dir = target_dir.display().to_string();
    let mut attached = false;
    for step in steps.iter_mut() {
        if step.skip_reason.is_some() {
            continue;
        }
        let is_cargo = step.program == "cargo"
            || (step.program == "sh" && step.args.iter().any(|a| a.contains("cargo")));
        if is_cargo {
            if !step.env.iter().any(|(k, _)| k == "CARGO_TARGET_DIR") {
                step.env.push(("CARGO_TARGET_DIR".into(), dir.clone()));
            }
            attached = true;
        }
    }
    attached
}

/// Derive `.flow/env.json` facts from a set of verified [`Step`]s that just passed.
pub fn env_facts_from_steps(steps: &[Step], venv: &Path) -> Option<tm_flow::EnvFacts> {
    let test_step = steps
        .iter()
        .rev()
        .find(|s| s.name == "test" && !s.setup)
        .or_else(|| steps.iter().rev().find(|s| !s.setup))?;
    let test_cmd = test_step.line();
    if test_cmd.is_empty() {
        return None;
    }
    let is_pytest = is_pytest_step(test_step);
    let runner = if is_pytest {
        if matches!(test_step.program.as_str(), "poetry" | "uv" | "hatch") {
            test_step.program.clone()
        } else {
            "pytest".to_string()
        }
    } else if test_step.program == "cargo" {
        "cargo".to_string()
    } else if matches!(test_step.program.as_str(), "npm" | "pnpm" | "yarn" | "bun") {
        test_step.program.clone()
    } else {
        "custom".to_string()
    };

    let env_venv = test_step
        .env
        .iter()
        .find(|(k, _)| k == "VIRTUAL_ENV" || k == "UV_PROJECT_ENVIRONMENT")
        .map(|(_, v)| PathBuf::from(v))
        .or_else(|| {
            (is_pytest && venv.join("pyvenv.cfg").is_file()).then(|| venv.to_path_buf())
        });
    let venv_str = env_venv
        .as_ref()
        .filter(|p| p.is_dir())
        .map(|p| p.display().to_string());

    let python = env_venv.as_ref().and_then(|v| {
        let bin = v.join(if cfg!(windows) { "Scripts/python.exe" } else { "bin/python" });
        if bin.is_file() {
            Some(bin.display().to_string())
        } else if test_step.program.contains("python") {
            Some(test_step.program.clone())
        } else {
            None
        }
    });

    let install_cmd = steps
        .iter()
        .rev()
        .find(|s| s.setup && !s.args.iter().any(|a| a == "venv"))
        .map(Step::line);

    Some(tm_flow::EnvFacts {
        runner,
        test_cmd,
        venv: venv_str,
        python,
        install_cmd,
    })
}

/// Derive `.flow/env.json` facts from a set of verified [`Step`]s and relativize paths against
/// `base` (the project root) so committed `.flow/env.json` files never store absolute machine paths.
pub fn env_facts_from_steps_rel(steps: &[Step], venv: &Path, base: &Path) -> Option<tm_flow::EnvFacts> {
    env_facts_from_steps(steps, venv).map(|facts| facts.relativize(base))
}

/// Default user cache root for reusable Python venvs keyed by dependency stamp:
/// `$XDG_CACHE_HOME/taskmaster/venvs` (or `~/.cache/taskmaster/venvs`).
pub fn default_venv_cache_root() -> Option<PathBuf> {
    if std::env::var_os("TASKMASTER_DISABLE_VENV_CACHE").is_some_and(|v| !v.is_empty() && v != "0") {
        return None;
    }
    let base = std::env::var_os("XDG_CACHE_HOME")
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").filter(|s| !s.is_empty()).map(|h| PathBuf::from(h).join(".cache")))?;
    Some(base.join("taskmaster").join("venvs"))
}

fn step_has_editable_install(step: &Step) -> bool {
    step.args.iter().any(|a| a == "-e" || a == "--editable")
        || step.program == "poetry"
        || step.program == "uv"
        || step.program == "hatch"
}

fn link_cached_venv(cached: &Path, venv: &Path) -> bool {
    if venv.exists() || venv.symlink_metadata().is_ok() {
        return false;
    }
    if let Some(parent) = venv.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(cached, venv).is_ok()
    }
    #[cfg(not(unix))]
    {
        let _ = cached;
        false
    }
}

/// Prepare the run's test/runtime environment BEFORE wave 1 starts (creating and verifying the
/// shared Python venv if needed, without running the project's tests themselves yet) and return
/// relative [`tm_flow::EnvFacts`] ready to commit into `.flow/env.json`.
pub async fn prepare_env(
    tree: &Path,
    venv: &Path,
    project_root: &Path,
    plan_has_python: bool,
    timeout: Duration,
) -> Option<tm_flow::EnvFacts> {
    let cache_root = if cfg!(test) { None } else { default_venv_cache_root() };
    prepare_env_with_cache(tree, venv, project_root, plan_has_python, timeout, cache_root.as_deref()).await
}

/// Variant of [`prepare_env`] allowing callers/tests to inject an explicit shared cache directory.
pub async fn prepare_env_with_cache(
    tree: &Path,
    venv: &Path,
    project_root: &Path,
    plan_has_python: bool,
    timeout: Duration,
    cache_root: Option<&Path>,
) -> Option<tm_flow::EnvFacts> {
    let mut all_steps = steps(tree, venv);
    if all_steps.is_empty() && plan_has_python {
        all_steps = python_steps(tree, venv);
    }
    if all_steps.is_empty() {
        return None;
    }

    let is_python_plan = all_steps.iter().any(is_pytest_step);
    let cacheable = is_python_plan
        && !all_steps.iter().any(step_has_editable_install)
        && !venv.exists()
        && cache_root.is_some();
    if cacheable
        && let Some(cache_root) = cache_root
    {
        let stamp = python_stamp(tree);
        let cached = cache_root.join(format!("py-{stamp}"));
        let cached_stamp = cached.join(".taskmaster-deps");
        let cached_bin = cached.join(if cfg!(windows) { "Scripts/python.exe" } else { "bin/python" });
        // Fast path: cached venv already exists for this exact dependency signature and pytest imports cleanly.
        if std::fs::read_to_string(&cached_stamp).is_ok_and(|have| have == stamp)
            && cached_bin.is_file()
            && venv_has_pytest(&cached).await
            && link_cached_venv(&cached, venv)
        {
            let mut cached_steps = steps(tree, &cached);
            if cached_steps.is_empty() && plan_has_python {
                cached_steps = python_steps(tree, &cached);
            }
            return env_facts_from_steps_rel(&cached_steps, &cached, project_root);
        }
        // Cache miss: build directly inside `cached` (so shebangs/pyvenv.cfg use the permanent path)
        // under a simple create_new lockfile, then symlink `venv -> cached`.
        let _ = std::fs::create_dir_all(cache_root);
        let lock_path = cache_root.join(format!(".lock-py-{stamp}"));
        let locked = std::fs::OpenOptions::new().write(true).create_new(true).open(&lock_path);
        if locked.is_ok() {
            drop(locked);
            let mut c_steps = steps(tree, &cached);
            if c_steps.is_empty() && plan_has_python {
                c_steps = python_steps(tree, &cached);
            }
            let setup: Vec<Step> = c_steps.iter().filter(|s| s.setup).cloned().collect();
            for step in &setup {
                let is_bare_pytest_install = step.args.iter().any(|a| a == "pip")
                    && step.args.iter().any(|a| a == "pytest")
                    && !step.args.iter().any(|a| a == "-e" || a == "-r");
                if is_bare_pytest_install && venv_has_pytest(&cached).await {
                    if let Some((file, st)) = &step.stamp {
                        let _ = std::fs::write(file, st);
                    }
                    continue;
                }
                let _ = run_steps(tree, std::slice::from_ref(step), timeout).await;
            }
            let ready = venv_has_pytest(&cached).await;
            if ready {
                let _ = std::fs::write(&cached_stamp, &stamp);
            }
            let _ = std::fs::remove_file(&lock_path);
            if ready && link_cached_venv(&cached, venv) {
                return env_facts_from_steps_rel(&c_steps, &cached, project_root);
            }
        } else {
            // Another worker/daemon is building this exact signature; wait briefly for it to finish.
            for _ in 0..30 {
                tokio::time::sleep(Duration::from_millis(200)).await;
                if std::fs::read_to_string(&cached_stamp).is_ok_and(|have| have == stamp)
                    && cached_bin.is_file()
                    && venv_has_pytest(&cached).await
                    && link_cached_venv(&cached, venv)
                {
                    let mut cached_steps = steps(tree, &cached);
                    if cached_steps.is_empty() && plan_has_python {
                        cached_steps = python_steps(tree, &cached);
                    }
                    return env_facts_from_steps_rel(&cached_steps, &cached, project_root);
                }
            }
        }
    }

    let stamp_file = venv.join(".taskmaster-deps");
    // Self-heal a stale `.taskmaster-deps` stamp (e.g. created when host `~/.local/lib` masked a
    // missing venv pytest): clear the stamp and re-generate setup steps so pytest is installed
    // into the shared venv itself.
    if is_python_plan && stamp_file.is_file() && !venv_has_pytest(venv).await {
        let _ = std::fs::remove_file(&stamp_file);
        all_steps = steps(tree, venv);
        if all_steps.is_empty() && plan_has_python {
            all_steps = python_steps(tree, venv);
        }
    }

    let setup_steps: Vec<Step> = all_steps.iter().filter(|s| s.setup).cloned().collect();
    if !setup_steps.is_empty() {
        let mut idx = 0usize;
        while idx < setup_steps.len() {
            let step = &setup_steps[idx];
            // Only skip a bare `pip install -q pytest` when `pytest` is ALREADY importable inside
            // the same sandbox view workers get (e.g. system site-packages under `/usr`, never `~/.local`).
            let is_bare_pytest_install = step.args.iter().any(|a| a == "pip")
                && step.args.iter().any(|a| a == "pytest")
                && !step.args.iter().any(|a| a == "-e" || a == "-r");
            if is_bare_pytest_install && venv_has_pytest(venv).await {
                if let Some((file, stamp)) = &step.stamp {
                    let _ = std::fs::write(file, stamp);
                }
                idx += 1;
                continue;
            }
            let _ = run_steps(tree, std::slice::from_ref(step), timeout).await;
            idx += 1;
        }
        // Stamp only when pytest is genuinely importable inside the sandbox view.
        if venv_has_pytest(venv).await {
            if !stamp_file.is_file() {
                let _ = std::fs::write(&stamp_file, python_stamp(tree));
            }
        } else if is_python_plan {
            let _ = std::fs::remove_file(&stamp_file);
        }
    }

    if is_python_plan && venv.is_dir() && !venv_has_pytest(venv).await {
        let _ = std::fs::remove_file(&stamp_file);
        // Venv exists but pytest is unavailable inside the worker sandbox; record safe fallback without broken venv.
        return Some(tm_flow::EnvFacts {
            runner: "pytest".into(),
            test_cmd: "pytest -q -x --tb=short".into(),
            venv: None,
            python: None,
            install_cmd: None,
        });
    }

    env_facts_from_steps_rel(&all_steps, venv, project_root)
}

/// True when `step` is a non-setup test step that runs `pytest`.
pub(crate) fn is_pytest_step(step: &Step) -> bool {
    !step.setup
        && (step.program.ends_with("pytest")
            || step.program.ends_with("pytest.exe")
            || step.args.iter().any(|a| a == "pytest"))
}

/// Check whether `venv`'s Python can import `pytest` under the same sandbox view workers get:
/// bubblewrap with `--tmpfs $HOME` when usable, plus `-s` and `PYTHONNOUSERSITE=1` everywhere
/// so host `~/.local/lib` user site-packages can never mask a missing venv package.
pub(crate) async fn venv_has_pytest(venv: &Path) -> bool {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    venv_has_pytest_with_home(venv, home.as_deref()).await
}

async fn venv_has_pytest_with_home(venv: &Path, home: Option<&Path>) -> bool {
    let ro_venv = tm_harness::paths::canonicalize(venv).unwrap_or_else(|_| venv.to_path_buf());
    let bin = ro_venv.join(if cfg!(windows) { "Scripts/python.exe" } else { "bin/python" });
    if !bin.is_file() {
        return false;
    }
    let mut cmd = if tm_harness::sandbox::bwrap_usable()
        && let Some(home) = home
    {
        let sandbox = tm_harness::sandbox::Sandbox {
            home: home.to_path_buf(),
            state_dirs: Vec::new(),
        };
        let args = sandbox.bwrap_ro_probe_args(
            &bin,
            &["-s".into(), "-m".into(), "pytest".into(), "--version".into()],
            std::slice::from_ref(&ro_venv),
            &[
                ("PYTHONDONTWRITEBYTECODE".into(), "1".into()),
                ("PYTHONNOUSERSITE".into(), "1".into()),
            ],
        );
        let mut c = Command::new("bwrap");
        c.args(args);
        c
    } else {
        let mut c = Command::new(&bin);
        clean_env(&mut c);
        c.args(["-s", "-m", "pytest", "--version"])
            .env("PYTHONDONTWRITEBYTECODE", "1")
            .env("PYTHONNOUSERSITE", "1")
            .env_remove("PYTHONUSERBASE");
        c
    };
    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    tokio::time::timeout(Duration::from_secs(15), cmd.status())
        .await
        .ok()
        .and_then(Result::ok)
        .is_some_and(|s| s.success())
}

/// Exclude later-phase contract test paths from test runner steps (e.g. pytest `--ignore=<path>`)
/// so intermediate-phase verify does not execute tests for phases that have not been built yet.
pub fn deselect_test_paths(steps: &mut [Step], ignore_paths: &[String]) {
    if ignore_paths.is_empty() {
        return;
    }
    for step in steps.iter_mut() {
        if step.name != "test" {
            continue;
        }
        if is_pytest_step(step) {
            for path in ignore_paths {
                let flag = format!("--ignore={path}");
                if !step.args.contains(&flag) {
                    step.args.push(flag);
                }
            }
        }
    }
}

/// Narrow non-setup `test` steps to explicit target test paths/filters (e.g. `tests/test_foo.py`,
/// `tests/test_foo.py::test_bar`, `tests/integration.rs`). When `targets` is empty, steps are
/// left untouched so bare `test()` continues to run the full suite (including acceptance checks).
pub fn filter_test_steps(steps: &mut [Step], targets: &[String]) {
    let mut unique: Vec<&str> = Vec::new();
    for raw in targets {
        let t = raw.trim();
        if !t.is_empty() && !unique.contains(&t) {
            unique.push(t);
        }
    }
    if unique.is_empty() {
        return;
    }
    for step in steps.iter_mut() {
        if step.setup || step.name != "test" {
            continue;
        }
        if is_pytest_step(step) {
            for t in &unique {
                let s = (*t).to_string();
                if !step.args.contains(&s) {
                    step.args.push(s);
                }
            }
        } else if step.program == "cargo" && step.args.first().is_some_and(|a| a == "test") {
            for t in &unique {
                let norm = t.trim_start_matches("./");
                if let Some(rest) = norm
                    .strip_prefix("tests/")
                    .or_else(|| norm.split_once("/tests/").map(|(_, r)| r))
                    .and_then(|s| s.strip_suffix(".rs"))
                    && !rest.is_empty()
                    && !rest.contains('/')
                {
                    step.args.push("--test".into());
                    step.args.push(rest.to_string());
                } else {
                    let filter = Path::new(norm)
                        .file_stem()
                        .and_then(|s| s.to_str())
                        .filter(|s| !s.is_empty())
                        .unwrap_or(norm);
                    step.args.push(filter.to_string());
                }
            }
        } else if step.program == "node" && step.args.first().is_some_and(|a| a == "--test") {
            let matching: Vec<String> = unique
                .iter()
                .map(|t| t.trim_start_matches("./").replace('\\', "/"))
                .filter(|t| step.args.iter().any(|existing| existing == t))
                .collect();
            if !matching.is_empty() {
                step.args.truncate(1);
                step.args.extend(matching);
            }
        } else if matches!(step.program.as_str(), "npm" | "pnpm" | "yarn" | "bun") {
            if step.program == "npm" && !step.args.iter().any(|a| a == "--") {
                step.args.push("--".into());
            }
            for t in &unique {
                step.args.push((*t).to_string());
            }
        }
    }
}

/// True when the project (root or `web/`/`frontend/`) declares a Playwright configuration or dependency.
pub fn has_playwright(tree: &Path) -> bool {
    const CFGS: [&str; 4] = [
        "playwright.config.ts",
        "playwright.config.js",
        "playwright.config.mjs",
        "playwright.config.cjs",
    ];
    for sub in ["", "web", "frontend"] {
        let dir = if sub.is_empty() { tree.to_path_buf() } else { tree.join(sub) };
        if CFGS.iter().any(|c| dir.join(c).is_file()) {
            return true;
        }
        if let Ok(text) = std::fs::read_to_string(dir.join("package.json"))
            && (text.contains("\"@playwright/test\"") || text.contains("\"playwright\""))
        {
            return true;
        }
    }
    false
}

/// Playwright / E2E verification commands available in `tree` (root or `web/`/`frontend/`),
/// optionally scoped to specific spec files in `targets`.
pub fn e2e_steps(tree: &Path, targets: &[String]) -> Vec<Step> {
    let mut out = Vec::new();
    let unique: Vec<String> = targets
        .iter()
        .map(|t| t.trim().to_string())
        .filter(|t| !t.is_empty())
        .collect();
    for sub in ["", "web", "frontend"] {
        let dir = if sub.is_empty() { tree.to_path_buf() } else { tree.join(sub) };
        let Ok(text) = std::fs::read_to_string(dir.join("package.json")) else { continue };
        let Ok(pkg) = serde_json::from_str::<Value>(&text) else { continue };
        let has_pw = dir.join("node_modules/@playwright/test").exists()
            || ["playwright.config.ts", "playwright.config.js", "playwright.config.mjs", "playwright.config.cjs"]
                .iter()
                .any(|c| dir.join(c).is_file());
        if !has_pw {
            continue;
        }
        let pw_bin = dir.join("node_modules/.bin/playwright");
        let prefix = if sub.is_empty() {
            String::new()
        } else {
            format!("cd {sub} && ")
        };
        if !unique.is_empty() && pw_bin.exists() {
            let quoted: Vec<String> = unique
                .iter()
                .map(|t| format!("'{}'", t.replace('\'', "'\\''")))
                .collect();
            let cmd = format!("{prefix}./node_modules/.bin/playwright test {}", quoted.join(" "));
            out.push(Step::new("e2e", "sh", &["-c", &cmd]));
            return out;
        }
        for script in ["e2e:only", "test:e2e", "e2e"] {
            if pkg["scripts"][script].as_str().is_some() && on_path("npm") {
                let mut cmd = format!("{prefix}npm run {script}");
                if !unique.is_empty() {
                    let quoted: Vec<String> = unique
                        .iter()
                        .map(|t| format!("'{}'", t.replace('\'', "'\\''")))
                        .collect();
                    cmd.push_str(" -- ");
                    cmd.push_str(&quoted.join(" "));
                }
                out.push(Step::new("e2e", "sh", &["-c", &cmd]));
                return out;
            }
        }
        if pw_bin.exists() {
            let cmd = format!("{prefix}./node_modules/.bin/playwright test");
            out.push(Step::new("e2e", "sh", &["-c", &cmd]));
            return out;
        }
    }
    out
}

/// Why a project with tests has nothing to run them with, when that is so.
pub fn missing_runner(tree: &Path) -> Option<String> {
    if python_tests(tree) && !on_path("python3") && !on_path("python") {
        return Some("the project has Python tests, but no python3 is on PATH".into());
    }
    if tree.join("Cargo.toml").is_file() && !on_path("cargo") {
        return Some("the project is a Rust crate, but cargo is not on PATH".into());
    }
    if let Ok(text) = std::fs::read_to_string(tree.join("package.json"))
        && let Ok(package) = serde_json::from_str::<Value>(&text)
        && let Some(body) = package["scripts"]["test"].as_str()
        && !body.contains("no test specified")
    {
        let manager = detect_package_manager(tree, None);
        if !on_path(manager) {
            return Some(format!("the project has a test script, but {manager} is not on PATH"));
        }
        if !tree.join("node_modules").exists()
            && !package_has_deps(&package)
            && !script_runs_without_modules(body)
        {
            return Some("the project has a test script, but its packages are not installed (no node_modules)".into());
        }
    }
    None
}

fn tail(text: &str) -> String {
    if text.len() <= KEEP {
        return text.to_string();
    }
    let mut start = text.len() - KEEP;
    while !text.is_char_boundary(start) {
        start += 1;
    }
    format!("…\n{}", &text[start..])
}

fn last_failure_reason(stdout: &[u8], stderr: &[u8]) -> Option<String> {
    for raw in [stderr, stdout] {
        let text = String::from_utf8_lossy(raw);
        if let Some(line) = text.lines().rev().map(str::trim).find(|l| !l.is_empty()) {
            let capped: String = line.chars().take(200).collect();
            return Some(capped);
        }
    }
    None
}

/// Run the steps in order and stop at the first check that fails: tests after a failed build
/// say nothing new. A failed setup step is kept and shown with the next failure.
pub async fn run_steps(tree: &Path, steps: &[Step], timeout: Duration) -> (Vec<Timing>, Option<Failure>) {
    let mut timings = Vec::new();
    let mut setup_said = String::new();
    for step in steps {
        if let Some(reason) = &step.skip_reason {
            eprintln!("taskmaster: skipping `{}` ({reason})", step.line());
            timings.push(Timing::with_reason(&step.name, Duration::ZERO, "skipped", reason.clone()));
            continue;
        }
        let began = Instant::now();
        eprintln!("taskmaster: running `{}`", step.line());
        let mut cmd = Command::new(&step.program);
        clean_env(&mut cmd);
        cmd.args(&step.args)
            .current_dir(tree)
            .env("CI", "1")
            .env("NEXT_TELEMETRY_DISABLED", "1")
            .env("FORCE_COLOR", "0")
            .env("NO_COLOR", "1")
            .env("PYTHONDONTWRITEBYTECODE", "1");
        for (key, value) in &step.env {
            cmd.env(key, value);
        }
        let child = cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).kill_on_drop(true).spawn();
        let mut child = match child {
            Ok(child) => child,
            Err(err) => {
                let said = format!("could not start {}: {err}", step.program);
                timings.push(Timing::with_reason(&step.name, began.elapsed(), "failed", said.clone()));
                if step.setup {
                    setup_said.push_str(&format!("`{}` failed: {said}\n", step.line()));
                    continue;
                }
                return (
                    timings,
                    Some(Failure {
                        step: step.name.clone(),
                        output: format!("{setup_said}{said}"),
                        timed_out: false,
                    }),
                );
            }
        };
        let (mut out, mut err) = (child.stdout.take().unwrap(), child.stderr.take().unwrap());
        let read = async {
            let (mut a, mut b) = (Vec::new(), Vec::new());
            let _ = tokio::join!(out.read_to_end(&mut a), err.read_to_end(&mut b));
            let status = child.wait().await;
            (status, a, b)
        };
        match tokio::time::timeout(timeout, read).await {
            Ok((Ok(status), _, _)) if status.success() => {
                timings.push(Timing::new(&step.name, began.elapsed(), "ok"));
                if let Some((file, stamp)) = &step.stamp {
                    let _ = std::fs::write(file, stamp);
                }
            }
            Ok((_, a, b)) => {
                let text = format!("{}\n{}", String::from_utf8_lossy(&a), String::from_utf8_lossy(&b));
                let reason = last_failure_reason(&a, &b);
                let timing = match &reason {
                    Some(why) => Timing::with_reason(&step.name, began.elapsed(), "failed", why.clone()),
                    None => Timing::new(&step.name, began.elapsed(), "failed"),
                };
                timings.push(timing);
                if step.setup {
                    match &reason {
                        Some(why) => eprintln!("taskmaster: `{}` failed: {why}", step.line()),
                        None => eprintln!("taskmaster: `{}` failed", step.line()),
                    }
                    setup_said.push_str(&format!("`{}` failed:\n{}\n", step.line(), tail(text.trim())));
                    continue;
                }
                return (
                    timings,
                    Some(Failure {
                        step: step.name.clone(),
                        output: tail(&format!("{setup_said}{}", text.trim())),
                        timed_out: false,
                    }),
                );
            }
            Err(_) => {
                timings.push(Timing::new(&step.name, began.elapsed(), "timeout"));
                let said = format!("`{}` did not finish in {} seconds", step.line(), timeout.as_secs());
                if step.setup {
                    setup_said.push_str(&format!("{said}\n"));
                    continue;
                }
                return (
                    timings,
                    Some(Failure {
                        step: step.name.clone(),
                        output: format!("{setup_said}{said}"),
                        timed_out: true,
                    }),
                );
            }
        }
    }
    (timings, None)
}

/// Paths in output, as `./app/x/page.tsx:12:5`, `app/x/page.tsx(12,5)` or `src/x.rs:3`.
pub fn paths_in(line: &str) -> Vec<String> {
    let mut out = Vec::new();
    for word in line.split(|c: char| c.is_whitespace() || matches!(c, '\'' | '"' | '`' | '(' | ')' | ',' | '<' | '>')) {
        let word = word.trim_start_matches("./").trim_end_matches(|c: char| c == ':' || c == '.' || c.is_ascii_digit());
        let word = word.split(':').next().unwrap_or("");
        let has_ext = [".ts", ".tsx", ".js", ".jsx", ".mjs", ".cjs", ".css", ".rs", ".py"].iter().any(|ext| word.ends_with(ext));
        if has_ext && !word.starts_with('/') && !word.contains("node_modules") && !word.contains("://") {
            out.push(word.to_string());
        }
    }
    // A route group or segment in brackets is split off by the separators above.
    if let Some(start) = line.find("./") {
        let rest = &line[start + 2..];
        let end = rest.find(|c: char| c.is_whitespace() || c == ':' || c == '\'' || c == '"').unwrap_or(rest.len());
        let candidate = &rest[..end];
        if candidate.contains('.') && !out.iter().any(|have| have == candidate) {
            out.push(candidate.to_string());
        }
    }
    out
}

/// Which page each line of `output` is about, by a file it names or the route it names
/// (`prerendering page "/books"`). Lines that name no page are returned apart.
pub fn attribute(output: &str, owners: &Owners, routes: &[(PageId, String)]) -> (BTreeMap<PageId, String>, String) {
    let mut pages: BTreeMap<PageId, String> = BTreeMap::new();
    let mut rest = String::new();
    let mut current: Option<PageId> = None;
    for line in output.lines() {
        let by_file = paths_in(line).iter().find_map(|path| owners.owner(path).cloned());
        let by_route = routes.iter().find_map(|(page, route)| {
            let quoted = [format!("\"{route}\""), format!("'{route}'"), format!("page {route}"), format!("route {route}")];
            quoted.iter().any(|q| line.contains(q.as_str())).then(|| page.clone())
        });
        if let Some(page) = by_file.or(by_route) {
            current = Some(page);
        } else if line.trim().is_empty() {
            current = None;
        }
        match &current {
            Some(page) => {
                let text = pages.entry(page.clone()).or_default();
                text.push_str(line);
                text.push('\n');
            }
            None => {
                rest.push_str(line);
                rest.push('\n');
            }
        }
    }
    (pages, rest.trim().to_string())
}

/// True when a test step's failure output clearly points to a deterministic assertion, logic,
/// import, syntax, or compile error rather than a transient/flaky failure (such as a timeout,
/// connection reset, port collision, or lock contention). Used to skip wasteful flaky-test reruns.
pub fn is_deterministic_test_failure(output: &str) -> bool {
    if output.trim().is_empty() {
        return false;
    }
    let lower = output.to_ascii_lowercase();
    const TRANSIENT_MARKERS: &[&str] = &[
        "timeout",
        "timed out",
        "deadline exceeded",
        "econnrefused",
        "econnreset",
        "etimedout",
        "ehostunreach",
        "enetunreach",
        "eaddrinuse",
        "eaddrnotavail",
        "epipe",
        "eagain",
        "connection refused",
        "connection reset",
        "connection aborted",
        "connection closed",
        "connectionerror",
        "broken pipe",
        "socket hang up",
        "address already in use",
        "port already in use",
        "temporarily unavailable",
        "service unavailable",
        "too many requests",
        "rate limit",
        "http 429",
        "http 503",
        "502 bad gateway",
        "504 gateway",
        "deadlock",
        "database is locked",
        "sqlite_busy",
        "getaddrinfo",
        "name or service not known",
        "temporary failure in name resolution",
        "segmentation fault",
        "segfault",
        "sigkill",
        "sigterm",
    ];
    if TRANSIENT_MARKERS.iter().any(|m| lower.contains(m)) {
        return false;
    }

    const DETERMINISTIC_MARKERS: &[&str] = &[
        // Python / pytest / JS / Java
        "AssertionError",
        "SyntaxError",
        "IndentationError",
        "TabError",
        "ImportError",
        "ModuleNotFoundError",
        "NameError",
        "TypeError",
        "AttributeError",
        "KeyError",
        "IndexError",
        "ValueError",
        "ZeroDivisionError",
        "UnboundLocalError",
        "NotImplementedError",
        "RecursionError",
        // JS / TS
        "ReferenceError",
        "RangeError",
        "Cannot find module",
        "ERR_MODULE_NOT_FOUND",
        "ERR_ASSERTION",
        // Rust
        "assertion failed",
        "assertion `left == right` failed",
        "assertion left == right failed",
        "panicked at",
        "error[E",
        // Go
        "[build failed]",
        "compilation failed",
    ];
    if DETERMINISTIC_MARKERS.iter().any(|m| output.contains(m)) {
        return true;
    }
    // Pytest short-traceback assertion lines (`E   assert ...`).
    if output.lines().any(|line| {
        line.trim_start()
            .strip_prefix("E ")
            .is_some_and(|rest| rest.trim_start().starts_with("assert "))
    }) {
        return true;
    }
    // Jest / Vitest expectation diff (`Expected:` + `Received:`).
    if output.contains("Expected:") && output.contains("Received:") {
        return true;
    }
    // C / C++ assert macro (`Assertion `...` failed`).
    output.contains("Assertion `") && output.contains("` failed")
}

// The browser.

/// A Chrome or Chromium to drive: `$TASKMASTER_CHROME`, or one on `PATH`.
pub fn chrome() -> Option<PathBuf> {
    if let Some(path) = std::env::var_os("TASKMASTER_CHROME").map(PathBuf::from)
        && path.is_file()
    {
        return Some(path);
    }
    let paths = std::env::var_os("PATH")?;
    for name in ["google-chrome", "google-chrome-stable", "chromium", "chromium-browser", "chrome"] {
        for dir in std::env::split_paths(&paths) {
            let path = dir.join(name);
            if path.is_file() {
                return Some(path);
            }
        }
    }
    None
}

/// Whether `tree` is a Next.js app that has been built.
pub fn is_built_next(tree: &Path) -> bool {
    let next = tree.join("node_modules/.bin/next");
    let package = std::fs::read_to_string(tree.join("package.json")).unwrap_or_default();
    next.exists() && package.contains("\"next\"") && tree.join(".next/BUILD_ID").is_file()
}

/// Whether `tree` declares a Node server/SSR backend that needs its own server process
/// rather than serving a static `dist/` or `build/` bundle directly.
fn has_server_backend(tree: &Path) -> bool {
    let Ok(text) = std::fs::read_to_string(tree.join("package.json")) else { return false };
    let Ok(package) = serde_json::from_str::<Value>(&text) else { return false };
    let has_dep = |name: &str| package["dependencies"][name].is_string() || package["devDependencies"][name].is_string();
    const BACKEND_DEPS: [&str; 13] = [
        "express",
        "fastify",
        "koa",
        "hono",
        "@hono/node-server",
        "next",
        "nuxt",
        "@sveltejs/kit",
        "remix",
        "@remix-run/node",
        "socket.io",
        "ws",
        "@nestjs/core",
    ];
    if BACKEND_DEPS.iter().any(|dep| has_dep(dep)) {
        return true;
    }
    if let Some(start) = package["scripts"]["start"].as_str() {
        let lower = start.to_ascii_lowercase();
        if ["node ", "tsx ", "ts-node ", "bun ", "deno "].iter().any(|k| lower.contains(k)) {
            return true;
        }
    }
    false
}

/// A built static SPA output directory (`dist/` or `build/`), when there is no backend server.
pub(crate) fn built_spa_dir(tree: &Path) -> Option<PathBuf> {
    if has_server_backend(tree) {
        return None;
    }
    ["dist", "build"]
        .into_iter()
        .map(|dir| tree.join(dir))
        .find(|dir| dir.join("index.html").is_file())
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum WebApp {
    /// Built Next.js app started with `next start`.
    Next,
    /// Built static SPA (`dist/` or `build/`) served directly with SPA fallback.
    BuiltSpa(PathBuf),
    /// Any web project with a `dev`, `start`, or `preview` script (or `.taskmaster.yaml` preview).
    DevServer,
    /// Pure static HTML site (no package.json dev/start/preview scripts).
    Static(&'static str),
}

fn detect_web_app(tree: &Path) -> Option<WebApp> {
    if is_built_next(tree) {
        return Some(WebApp::Next);
    }
    if let Some(dir) = built_spa_dir(tree) {
        return Some(WebApp::BuiltSpa(dir));
    }
    if let Ok(Some(loaded)) = crate::project_config::load(tree)
        && loaded.trusted
        && loaded.config.preview.as_deref().is_some_and(|s| !s.trim().is_empty())
    {
        return Some(WebApp::DevServer);
    }
    if crate::preview::dev_command(tree, "", 1).is_some() {
        return Some(WebApp::DevServer);
    }
    if crate::static_site::has_no_scripts(tree)
        && let Some(start) = crate::static_site::start_page(tree)
    {
        return Some(WebApp::Static(start));
    }
    None
}

/// Whether `browse()` knows how to launch and verify `tree` in a browser.
pub fn can_browse(tree: &Path) -> bool {
    detect_web_app(tree).is_some()
}

#[derive(Debug, Default)]
pub struct Browsed {
    /// Errors per page, ready to hand to the page's owner.
    pub pages: BTreeMap<PageId, String>,
    /// What the free UI checks found on each page (see `audit.rs`).
    pub audits: BTreeMap<PageId, crate::audit::Audit>,
    pub screenshots: Vec<(PageId, Vec<u8>)>,
    /// Multi-viewport / visual-diff captures (`<page>--mobile`, etc.).
    pub extra_screenshots: Vec<(String, Vec<u8>)>,
    /// What could not be checked, and why.
    pub notes: Vec<String>,
}

/// A route with its dynamic segments filled in, and whether it had any. `[id]` becomes
/// `1` and an optional catch-all is dropped. A dynamic page may answer 404 for a made-up
/// id, so that is not held against it.
pub fn sample_path(route: &str) -> (String, bool) {
    let mut dynamic = false;
    let mut parts = Vec::new();
    for segment in route.split('/') {
        if segment.starts_with("[[") {
            dynamic = true;
            continue;
        }
        if segment.starts_with('[') {
            dynamic = true;
            parts.push("1".to_string());
        } else if !(segment.starts_with('(') && segment.ends_with(')')) {
            parts.push(segment.to_string());
        }
    }
    let path = parts.join("/");
    let path = if path.starts_with('/') { path } else { format!("/{path}") };
    (path.replace("//", "/"), dynamic)
}

struct Server(tokio::process::Child);

impl Drop for Server {
    fn drop(&mut self) {
        #[cfg(unix)]
        if let Some(pid) = self.0.id() {
            let _ = std::process::Command::new("kill")
                .args(["-TERM", &format!("-{pid}")])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
        }
        let _ = self.0.start_kill();
    }
}

struct AbortOnDrop(tokio::task::JoinHandle<()>);

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

pub(crate) async fn free_port() -> anyhow::Result<u16> {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    Ok(listener.local_addr()?.port())
}

/// Wait until `127.0.0.1:port` accepts a TCP connection or the process exits / times out.
async fn wait_for_server(
    mut child: tokio::process::Child,
    port: u16,
    label: &str,
    within: Duration,
) -> anyhow::Result<(Server, u16)> {
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    let mut server = Server(child);
    let deadline = Instant::now() + within;
    while Instant::now() < deadline {
        if tokio::net::TcpStream::connect(("127.0.0.1", port)).await.is_ok() {
            return Ok((server, port));
        }
        if let Ok(Some(status)) = server.0.try_wait() {
            let mut out = String::new();
            let mut err = String::new();
            if let Some(mut s) = stdout {
                let _ = tokio::time::timeout(Duration::from_secs(1), s.read_to_string(&mut out)).await;
            }
            if let Some(mut s) = stderr {
                let _ = tokio::time::timeout(Duration::from_secs(1), s.read_to_string(&mut err)).await;
            }
            let combined = format!("{}\n{}", out.trim(), err.trim());
            bail!("`{label}` exited early ({status}): {}", tail(combined.trim()));
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    let mut out = String::new();
    let mut err = String::new();
    if let Some(mut s) = stdout {
        let _ = tokio::time::timeout(Duration::from_secs(1), s.read_to_string(&mut out)).await;
    }
    if let Some(mut s) = stderr {
        let _ = tokio::time::timeout(Duration::from_secs(1), s.read_to_string(&mut err)).await;
    }
    let combined = format!("{}\n{}", out.trim(), err.trim());
    bail!("`{label}` did not start in {} seconds: {}", within.as_secs(), tail(combined.trim()))
}

/// Start a built Next.js app and wait until it answers.
async fn start_next_app(tree: &Path) -> anyhow::Result<(Server, u16)> {
    let port = free_port().await?;
    let mut cmd = Command::new(tree.join("node_modules/.bin/next"));
    clean_env(&mut cmd);
    cmd.args(["start", "-p", &port.to_string(), "-H", "127.0.0.1"])
        .current_dir(tree)
        .env("NEXT_TELEMETRY_DISABLED", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    #[cfg(unix)]
    cmd.process_group(0);
    let child = cmd.spawn().context("could not start the app with `next start`")?;
    wait_for_server(child, port, "next start", Duration::from_secs(60)).await
}

/// Start a dev/start/preview server (Vite, Express, React, etc.) and wait until it answers.
async fn start_dev_app(tree: &Path) -> anyhow::Result<(Server, u16)> {
    let port = free_port().await?;
    let yaml_preview = crate::project_config::load(tree)
        .ok()
        .flatten()
        .filter(|l| l.trusted)
        .and_then(|l| l.config.preview.as_deref().map(str::to_string))
        .map(|cmd| cmd.replace("$PORT", &port.to_string()).replace("${PORT}", &port.to_string()));
    let command = yaml_preview
        .or_else(|| crate::preview::dev_command(tree, "", port))
        .context("no dev/start/preview command available")?;
    let within = if command.contains(" install") && command.contains(" && ") {
        Duration::from_secs(180)
    } else {
        Duration::from_secs(60)
    };
    let mut cmd = Command::new("sh");
    clean_env(&mut cmd);
    cmd.args(["-c", &command])
        .current_dir(tree)
        .env("PORT", port.to_string())
        .env("HOST", "127.0.0.1")
        .env("BROWSER", "none")
        .env("CI", "1")
        .env("NEXT_TELEMETRY_DISABLED", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    #[cfg(unix)]
    cmd.process_group(0);
    let child = cmd.spawn().with_context(|| format!("could not start `{command}`"))?;
    wait_for_server(child, port, &command, within).await
}

fn is_checked_subresource(kind: &str) -> bool {
    matches!(kind, "Image" | "Script" | "Stylesheet" | "Fetch" | "XHR" | "Media")
}

/// What went wrong on one page, from the events Chrome sent for its session.
pub(crate) fn problems(events: &[Value], session: &str, url: &str, dynamic: bool) -> Vec<String> {
    let mut request_urls: BTreeMap<String, String> = BTreeMap::new();
    for event in events.iter().filter(|e| e["sessionId"] == session) {
        if event["method"].as_str() == Some("Network.requestWillBeSent") {
            let params = &event["params"];
            if let (Some(id), Some(req_url)) = (params["requestId"].as_str(), params["request"]["url"].as_str()) {
                request_urls.insert(id.to_string(), req_url.to_string());
            }
        }
    }
    let mut reported_urls: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
    let mut out = Vec::new();
    for event in events.iter().filter(|e| e["sessionId"] == session) {
        let params = &event["params"];
        match event["method"].as_str().unwrap_or("") {
            "Network.responseReceived" => {
                let kind = params["type"].as_str().unwrap_or("");
                let status = params["response"]["status"].as_u64().unwrap_or(0);
                let resp_url = params["response"]["url"].as_str().unwrap_or("");
                if kind == "Document" {
                    if status >= 400 && !(status == 404 && dynamic) {
                        out.push(format!("the page answered HTTP {status}"));
                    }
                } else if status >= 400
                    && is_checked_subresource(kind)
                    && !resp_url.ends_with("/favicon.ico")
                    && !resp_url.starts_with("data:")
                {
                    if !resp_url.is_empty() {
                        reported_urls.insert(resp_url.to_string());
                    }
                    out.push(format!("FAILED_RESOURCE ({kind}): HTTP {status} loading {resp_url}"));
                }
            }
            "Network.loadingFailed" => {
                let kind = params["type"].as_str().unwrap_or("");
                let err_text = params["errorText"].as_str().unwrap_or("unknown error");
                let canceled = params["canceled"].as_bool().unwrap_or(false);
                if kind == "Document" {
                    out.push(format!("the page did not load: {err_text}"));
                } else if !canceled && err_text != "net::ERR_ABORTED" && is_checked_subresource(kind) {
                    let req_url = params["requestId"]
                        .as_str()
                        .and_then(|id| request_urls.get(id))
                        .map(String::as_str)
                        .unwrap_or("");
                    if req_url.ends_with("/favicon.ico") {
                        continue;
                    }
                    if !req_url.is_empty() {
                        reported_urls.insert(req_url.to_string());
                    }
                    let target = if req_url.is_empty() { String::new() } else { format!(" loading {req_url}") };
                    out.push(format!("FAILED_RESOURCE ({kind}): {err_text}{target}"));
                }
            }
            "Runtime.exceptionThrown" => {
                let details = &params["exceptionDetails"];
                let text = details["exception"]["description"].as_str().or(details["text"].as_str()).unwrap_or("an exception");
                let at = details["url"].as_str().map(|u| format!(" at {u}:{}", details["lineNumber"])).unwrap_or_default();
                // The message and the first frame; the rest is the framework.
                out.push(format!("uncaught error{at}: {}", text.lines().take(2).collect::<Vec<_>>().join("\n  ")));
            }
            "Runtime.consoleAPICalled" if params["type"] == "error" => {
                let args: Vec<String> = params["args"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|a| a["value"].as_str().map(str::to_string).or(a["description"].as_str().map(str::to_string)).unwrap_or_default())
                    .collect();
                out.push(format!("console error: {}", args.join(" ").lines().take(6).collect::<Vec<_>>().join("\n  ")));
            }
            "Log.entryAdded" if params["entry"]["level"] == "error" => {
                let entry = &params["entry"];
                let source = entry["url"].as_str().unwrap_or("");
                // The page's own status is reported above. A browser asks for a favicon by
                // itself, and no page asked for one. Subresources already reported via
                // Network.responseReceived/loadingFailed are not duplicated.
                let about_page = source.trim_end_matches('/') == url.trim_end_matches('/');
                if about_page || source.ends_with("/favicon.ico") || (!source.is_empty() && reported_urls.contains(source)) {
                    continue;
                }
                let at = entry["url"].as_str().map(|u| format!(" ({u})")).unwrap_or_default();
                out.push(format!("browser error: {}{at}", entry["text"].as_str().unwrap_or("")));
            }
            _ => {}
        }
    }
    out.dedup();
    out
}

/// Wait for in-DOM images to finish loading, then report broken `<img>` tags (`naturalWidth === 0`)
/// and completely blank rendered pages.
const DOM_HEALTH_JS: &str = r##"(async () => {
  const sleep = (ms) => new Promise((done) => setTimeout(done, ms));
  const imgs = [...document.querySelectorAll("img")].filter((img) => (img.getAttribute("src") || "").trim());
  const pending = imgs.filter((img) => !img.complete);
  if (pending.length) {
    await Promise.race([
      Promise.all(
        pending.map(
          (img) =>
            new Promise((done) => {
              img.addEventListener("load", done, { once: true });
              img.addEventListener("error", done, { once: true });
            }),
        ),
      ),
      sleep(4000),
    ]);
  }
  const issues = [];
  const broken = [];
  for (const img of document.querySelectorAll("img")) {
    const style = getComputedStyle(img);
    if (style.display === "none" || style.visibility === "hidden") continue;
    const rawSrc = (img.getAttribute("src") || "").trim();
    if (!rawSrc || !img.complete || img.naturalWidth === 0 || img.naturalHeight === 0) {
      const alt = (img.getAttribute("alt") || "").trim().slice(0, 40);
      const shown = rawSrc ? rawSrc.slice(0, 120) : "(empty src)";
      broken.push(alt ? `alt="${alt}" src="${shown}"` : `src="${shown}"`);
    }
  }
  if (broken.length) {
    const sample = broken.slice(0, 4).join(", ");
    const extra = broken.length > 4 ? ` (+${broken.length - 4} more)` : "";
    issues.push(`BROKEN_IMAGE: ${broken.length} <img> element(s) failed to load (naturalWidth=0): ${sample}${extra}`);
  }
  const textLen = (document.body?.innerText || "").trim().length;
  const hasVisibleMedia = [...document.querySelectorAll("img, svg, canvas, video")].some((el) => {
    const r = el.getBoundingClientRect();
    return r.width > 4 && r.height > 4;
  });
  if (textLen === 0 && !hasVisibleMedia) {
    issues.push("BLANK_PAGE: the page rendered completely blank (no visible text or media)");
  }
  const seenLinks = new Set();
  const brokenLinks = [];
  for (const a of document.querySelectorAll("a[href]")) {
    const raw = (a.getAttribute("href") || "").trim();
    if (!raw || raw.startsWith("#") || raw.startsWith("mailto:") || raw.startsWith("tel:") || raw.startsWith("javascript:")) continue;
    let url;
    try { url = new URL(raw, location.href); } catch { continue; }
    if (url.origin !== location.origin) continue;
    const key = url.pathname + url.search;
    if (seenLinks.has(key) || seenLinks.size >= 20) continue;
    seenLinks.add(key);
    try {
      let res = await fetch(url.href, { method: "HEAD", credentials: "same-origin" });
      if (res.status === 405 || res.status === 501) {
        res = await fetch(url.href, { method: "GET", credentials: "same-origin" });
      }
      if (res.status >= 400) {
        brokenLinks.push(`${raw} (HTTP ${res.status})`);
      }
    } catch {
      brokenLinks.push(`${raw} (network error)`);
    }
  }
  if (brokenLinks.length) {
    const sample = brokenLinks.slice(0, 4).join(", ");
    const extra = brokenLinks.length > 4 ? ` (+${brokenLinks.length - 4} more)` : "";
    issues.push(`BROKEN_LINK: ${brokenLinks.length} internal link(s) failed: ${sample}${extra}`);
  }
  return issues;
})()"##;

pub(crate) async fn dom_health_issues(browser: &mut Browser, session: &str) -> Vec<String> {
    let Ok(out) = browser
        .call("Runtime.evaluate", json!({ "expression": DOM_HEALTH_JS, "returnByValue": true, "awaitPromise": true }), Some(session))
        .await
    else {
        return Vec::new();
    };
    out["result"]["value"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|v| v.as_str().map(str::to_string))
        .collect()
}

/// Resolve every planned UI `(page, route)` for a static site (`start` is e.g. `index.html` or
/// `app/index.html`) so secondary pages (`/history`, `/settings.html`, ...) are visited too
/// rather than discarded after the first route.
fn resolve_static_routes(tree: &Path, start: &str, routes: &[(PageId, String)]) -> Vec<(PageId, String)> {
    let start_prefix = Path::new(start)
        .parent()
        .and_then(|p| (!p.as_os_str().is_empty()).then(|| p.to_string_lossy().into_owned()));
    let mut out = Vec::with_capacity(routes.len());
    for (idx, (page, raw)) in routes.iter().enumerate() {
        let trimmed = raw.trim();
        let path = if trimmed.is_empty() || trimmed == "/" {
            format!("/{start}")
        } else {
            let norm = if trimmed.starts_with('/') { trimmed.to_string() } else { format!("/{trimmed}") };
            let rel = norm.trim_start_matches('/');
            let mut candidates = vec![
                format!("/{}.html", rel.trim_end_matches('/')),
                format!("/{}/index.html", rel.trim_end_matches('/')),
                norm.clone(),
            ];
            if let Some(prefix) = &start_prefix {
                candidates.push(format!("/{prefix}/{}.html", rel.trim_end_matches('/')));
                candidates.push(format!("/{prefix}/{}/index.html", rel.trim_end_matches('/')));
                candidates.push(format!("/{prefix}/{rel}"));
            }
            if let Some(found) = candidates.into_iter().find(|c| crate::static_site::resolve(tree, c).is_some()) {
                found
            } else if idx == 0 {
                format!("/{start}")
            } else {
                norm
            }
        };
        out.push((page.clone(), path));
    }
    out
}

/// Open each page in Chrome. `None` when the project is not a browsable web app, or there
/// is no Chrome; the reason is printed.
pub async fn browse(tree: &Path, routes: &[(PageId, String)]) -> anyhow::Result<Option<Browsed>> {
    let Some(app) = detect_web_app(tree) else {
        return Ok(None);
    };
    let Some(chrome) = chrome() else {
        eprintln!("taskmaster: no Chrome or Chromium found, so pages were not opened in a browser (set TASKMASTER_CHROME)");
        return Ok(None);
    };
    let mut browsed = Browsed::default();
    let static_start = match &app {
        WebApp::Static(start) => Some(*start),
        _ => None,
    };
    let (_server, port, _site) = match app {
        WebApp::Static(_) => {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
            let port = listener.local_addr()?.port();
            let site = tokio::spawn(crate::static_site::serve(listener, tree.to_path_buf()));
            (None, port, Some(AbortOnDrop(site)))
        }
        WebApp::BuiltSpa(dist_dir) => {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
            let port = listener.local_addr()?.port();
            let site = tokio::spawn(crate::static_site::serve_spa(listener, dist_dir));
            (None, port, Some(AbortOnDrop(site)))
        }
        WebApp::Next => match start_next_app(tree).await {
            Ok((server, port)) => (Some(server), port, None),
            Err(err) => {
                let msg = format!("APP_START_FAILED: the app server failed to start:\n{err:#}");
                browsed.notes.push(msg.clone());
                if let Some((page, _)) = routes.first() {
                    browsed.pages.insert(page.clone(), msg);
                }
                return Ok(Some(browsed));
            }
        },
        WebApp::DevServer => match start_dev_app(tree).await {
            Ok((server, port)) => (Some(server), port, None),
            Err(err) => {
                let msg = format!("APP_START_FAILED: the app server failed to start:\n{err:#}");
                browsed.notes.push(msg.clone());
                if let Some((page, _)) = routes.first() {
                    browsed.pages.insert(page.clone(), msg);
                }
                return Ok(Some(browsed));
            }
        },
    };
    let mut browser = Browser::launch(&chrome).await?;
    let static_routes: Vec<(PageId, String)> = match static_start {
        Some(start) => resolve_static_routes(tree, start, routes),
        None => Vec::new(),
    };
    let routes = if static_start.is_some() { &static_routes[..] } else { routes };
    for (page, route) in routes {
        let (path, dynamic) = sample_path(route);
        let url = format!("http://127.0.0.1:{port}{path}");
        let target = browser.call("Target.createTarget", json!({ "url": "about:blank" }), None).await?;
        let target_id = target["targetId"].as_str().context("no target")?.to_string();
        let attached = browser.call("Target.attachToTarget", json!({ "targetId": target_id, "flatten": true }), None).await?;
        let session = attached["sessionId"].as_str().context("no session")?.to_string();
        for domain in ["Page.enable", "Runtime.enable", "Log.enable", "Network.enable"] {
            browser.call(domain, json!({}), Some(&session)).await?;
        }
        let _ = browser
            .call(
                "Emulation.setDeviceMetricsOverride",
                json!({ "width": 1280, "height": 800, "deviceScaleFactor": 1, "mobile": false }),
                Some(&session),
            )
            .await;
        browser.events.clear();
        browser.call("Page.navigate", json!({ "url": url }), Some(&session)).await?;
        let mine = session.clone();
        browser.wait_for(Duration::from_secs(20), move |e| e["sessionId"] == mine.as_str() && e["method"] == "Page.loadEventFired").await;
        // Errors from hydration and effects come just after the load.
        browser.wait_for(Duration::from_millis(1500), |_| false).await;
        let mut found = problems(&browser.events, &session, &url, dynamic);
        let doc_ok = found.iter().all(|p| !p.starts_with("the page answered") && !p.starts_with("the page did not load"));
        let dynamic_404 = dynamic
            && browser.events.iter().any(|e| {
                e["sessionId"] == session
                    && e["method"] == "Network.responseReceived"
                    && e["params"]["type"] == "Document"
                    && e["params"]["response"]["status"].as_u64() == Some(404)
            });
        // Wait for images and check for broken <img> elements and blank rendered pages before screenshot.
        if doc_ok && !dynamic_404 {
            let dom_issues = dom_health_issues(&mut browser, &session).await;
            // Re-read events so any late image/fetch failures that occurred during waitImages are captured too.
            found = problems(&browser.events, &session, &url, dynamic);
            for issue in dom_issues {
                if !found.contains(&issue) {
                    found.push(issue);
                }
            }
        }
        if let Ok(shot) = browser.call("Page.captureScreenshot", json!({ "format": "png" }), Some(&session)).await
            && let Some(data) = shot["data"].as_str()
            && let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(data)
        {
            browsed.screenshots.push((page.clone(), bytes));
        }
        // A page that loaded gets the UI checks; one that failed to has nothing to look at.
        if doc_ok && !dynamic_404 {
            match tokio::time::timeout(AUDIT_TIMEOUT, crate::audit::audit(&mut browser, &session)).await {
                Ok(Ok(audit)) => {
                    let entry = browsed.audits.entry(page.clone()).or_default();
                    entry.probed |= audit.probed;
                    entry.stored |= audit.stored;
                    for f in audit.found {
                        if !entry.found.contains(&f) {
                            entry.found.push(f);
                        }
                    }
                }
                Ok(Err(err)) => browsed.notes.push(format!("the UI checks of {path} did not finish: {err:#}")),
                Err(_) => browsed.notes.push(format!("the UI checks of {path} took longer than {} seconds", AUDIT_TIMEOUT.as_secs())),
            }
            // Capture mobile viewport (`390x844`) for responsive visual verification.
            if browser
                .call(
                    "Emulation.setDeviceMetricsOverride",
                    json!({ "width": 390, "height": 844, "deviceScaleFactor": 2, "mobile": true }),
                    Some(&session),
                )
                .await
                .is_ok()
            {
                browser.wait_for(Duration::from_millis(120), |_| false).await;
                if let Ok(mshot) = browser.call("Page.captureScreenshot", json!({ "format": "png" }), Some(&session)).await
                    && let Some(data) = mshot["data"].as_str()
                    && let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(data)
                {
                    let key = screen_variant_key(page, "mobile");
                    browsed.extra_screenshots.push((key, bytes));
                }
                let _ = browser.call("Emulation.clearDeviceMetricsOverride", json!({}), Some(&session)).await;
            }
        }
        if !found.is_empty() {
            let text = found.iter().map(|p| format!("In the browser at {path}: {p}")).collect::<Vec<_>>().join("\n");
            let entry = browsed.pages.entry(page.clone()).or_default();
            if !entry.is_empty() {
                entry.push('\n');
            }
            entry.push_str(&text);
        }
        let _ = browser.call("Target.closeTarget", json!({ "targetId": target_id }), None).await;
    }
    Ok(Some(browsed))
}

/// Format a valid screen key variant (`<page>--<suffix>`) within the 64-char `valid_key` budget.
pub fn screen_variant_key(page: &str, suffix: &str) -> String {
    let tail = format!("--{suffix}");
    let max_head = 64usize.saturating_sub(tail.len());
    let head: String = page.chars().take(max_head).collect();
    format!("{head}{tail}")
}

/// Compute a perceptual pixel diff percentage and highlighted magenta diff PNG using headless
/// Chrome Canvas when Chrome is available. Returns `None` smoothly when Chrome is absent or fails.
pub async fn compute_visual_diff(before_png: &[u8], after_png: &[u8]) -> Option<(f64, Vec<u8>)> {
    if before_png.is_empty() || after_png.is_empty() || before_png == after_png {
        return None;
    }
    let chrome = chrome()?;
    let mut browser = tokio::time::timeout(Duration::from_secs(6), Browser::launch(&chrome))
        .await
        .ok()?
        .ok()?;
    let target = browser.call("Target.createTarget", json!({ "url": "about:blank" }), None).await.ok()?;
    let target_id = target["targetId"].as_str()?.to_string();
    let attached = browser
        .call("Target.attachToTarget", json!({ "targetId": target_id, "flatten": true }), None)
        .await
        .ok()?;
    let session = attached["sessionId"].as_str()?.to_string();
    browser.call("Runtime.enable", json!({}), Some(&session)).await.ok()?;

    let b_before = base64::engine::general_purpose::STANDARD.encode(before_png);
    let b_after = base64::engine::general_purpose::STANDARD.encode(after_png);
    let expr = format!(
        r#"(async () => {{
          const load = (b64) => new Promise((resolve, reject) => {{
            const img = new Image();
            img.onload = () => resolve(img);
            img.onerror = reject;
            img.src = "data:image/png;base64," + b64;
          }});
          const [a, b] = await Promise.all([load("{b_before}"), load("{b_after}")]);
          const w = Math.min(Math.max(a.width, b.width), 1600);
          const h = Math.min(Math.max(a.height, b.height), 1600);
          const cA = document.createElement("canvas");
          const cB = document.createElement("canvas");
          const cD = document.createElement("canvas");
          cA.width = cB.width = cD.width = w;
          cA.height = cB.height = cD.height = h;
          const xA = cA.getContext("2d"), xB = cB.getContext("2d"), xD = cD.getContext("2d");
          xA.drawImage(a, 0, 0); xB.drawImage(b, 0, 0);
          const dA = xA.getImageData(0, 0, w, h).data;
          const dB = xB.getImageData(0, 0, w, h).data;
          const out = xD.createImageData(w, h);
          let diffPixels = 0;
          for (let i = 0; i < dB.length; i += 4) {{
            const delta = Math.abs(dA[i] - dB[i]) + Math.abs(dA[i+1] - dB[i+1]) + Math.abs(dA[i+2] - dB[i+2]);
            if (delta > 36) {{
              diffPixels++;
              out.data[i] = 244; out.data[i+1] = 63; out.data[i+2] = 94; out.data[i+3] = 255;
            }} else {{
              out.data[i] = dB[i] * 0.35; out.data[i+1] = dB[i+1] * 0.35; out.data[i+2] = dB[i+2] * 0.35; out.data[i+3] = 255;
            }}
          }}
          xD.putImageData(out, 0, 0);
          const pct = Number(((diffPixels / Math.max(1, w * h)) * 100).toFixed(2));
          const png = cD.toDataURL("image/png").split(",")[1] || "";
          return {{ pct, png }};
        }})()"#
    );
    let eval = tokio::time::timeout(
        Duration::from_secs(6),
        browser.call("Runtime.evaluate", json!({ "expression": expr, "returnByValue": true, "awaitPromise": true }), Some(&session)),
    )
    .await
    .ok()?
    .ok()?;
    let _ = browser.call("Target.closeTarget", json!({ "targetId": target_id }), None).await;
    let val = &eval["result"]["value"];
    let pct = val["pct"].as_f64()?;
    let png_b64 = val["png"].as_str()?;
    let bytes = base64::engine::general_purpose::STANDARD.decode(png_b64).ok()?;
    Some((pct, bytes))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tm_core::{PagePlan, Plan};

    fn owners() -> Owners {
        let page = |id: &str, glob: &str| PagePlan {
            id: id.into(),
            route: format!("/{id}"),
            owned_glob: glob.into(),
            ..Default::default()
        };
        Owners::from_plan(&Plan {
            pages: vec![page("book", "app/books/**"), page("cart", "app/cart/**")],
            ..Default::default()
        })
        .unwrap()
    }

    #[test]
    fn build_output_goes_to_the_page_whose_file_or_route_it_names() {
        let output = "Creating an optimized production build ...\n\
                      Failed to compile.\n\
                      \n\
                      ./app/books/[id]/page.tsx:12:5\n\
                      Type error: Property 'title' does not exist on type 'Book'.\n\
                      \n\
                      Error occurred prerendering page \"/cart\". Read more\n\
                      TypeError: Cannot read properties of undefined (reading 'map')\n\
                      \n\
                      next.config.mjs is invalid";
        let routes = vec![("book".to_string(), "/books/[id]".to_string()), ("cart".to_string(), "/cart".to_string())];
        let (pages, rest) = attribute(output, &owners(), &routes);
        assert!(pages["book"].contains("Property 'title'"), "{pages:?}");
        assert!(pages["cart"].contains("reading 'map'"), "{pages:?}");
        assert!(rest.contains("next.config.mjs is invalid") && !rest.contains("title"), "{rest}");
        let (none, _) = attribute("src/app/books/page.tsx(3,1): error", &owners(), &routes);
        assert!(none.is_empty(), "a path outside every page's files goes to nobody");
    }

    #[test]
    fn a_dynamic_route_is_opened_with_a_sample_id() {
        assert_eq!(sample_path("/books/[id]"), ("/books/1".into(), true));
        assert_eq!(sample_path("/"), ("/".into(), false));
        assert_eq!(sample_path("/docs/[[...slug]]"), ("/docs".into(), true));
        assert_eq!(sample_path("/(shop)/cart"), ("/cart".into(), false));
    }

    #[test]
    fn browser_events_become_problems_for_that_page_only() {
        let s = "S1";
        let events = vec![
            json!({ "sessionId": s, "method": "Network.responseReceived", "params": { "type": "Document", "response": { "status": 500 } } }),
            json!({ "sessionId": s, "method": "Runtime.exceptionThrown", "params": { "exceptionDetails": { "text": "Uncaught", "url": "http://x/app.js", "lineNumber": 3, "exception": { "description": "TypeError: books.map is not a function" } } } }),
            json!({ "sessionId": s, "method": "Runtime.consoleAPICalled", "params": { "type": "error", "args": [{ "value": "Warning: Each child needs a key" }] } }),
            json!({ "sessionId": s, "method": "Runtime.consoleAPICalled", "params": { "type": "log", "args": [{ "value": "fine" }] } }),
            json!({ "sessionId": "other", "method": "Runtime.exceptionThrown", "params": { "exceptionDetails": { "text": "elsewhere" } } }),
        ];
        let found = problems(&events, s, "http://x/books", false);
        assert_eq!(found.len(), 3, "{found:?}");
        assert!(found[0].contains("HTTP 500") && found[1].contains("books.map") && found[2].contains("key"));

        let missing = vec![
            json!({ "sessionId": s, "method": "Network.responseReceived", "params": { "type": "Document", "response": { "status": 404 } } }),
            json!({ "sessionId": s, "method": "Log.entryAdded", "params": { "entry": { "level": "error", "text": "Failed to load resource: 404", "url": "http://x/books/1" } } }),
        ];
        assert!(problems(&missing, s, "http://x/books/1", true).is_empty(), "a made-up id may be missing");
        assert_eq!(problems(&missing, s, "http://x/books/1", false), vec!["the page answered HTTP 404".to_string()]);
        let favicon = vec![json!({ "sessionId": s, "method": "Log.entryAdded", "params": { "entry": { "level": "error", "text": "404", "url": "http://x/favicon.ico" } } })];
        assert!(problems(&favicon, s, "http://x/", false).is_empty());
    }

    #[tokio::test]
    async fn the_projects_own_scripts_run_and_a_failure_keeps_its_output() {
        let dir = std::env::temp_dir().join(format!("tm-runtime-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let ok = Step::new("build", "sh", &["-c", "echo built"]);
        let bad = Step::new("test", "sh", &["-c", "echo 'app/cart/page.tsx:1 boom' >&2; exit 1"]);
        let never = Step::new("after", "sh", &["-c", "touch ran"]);
        let (timed, failure) = run_steps(&dir, &[ok, bad, never], Duration::from_secs(10)).await;
        let failure = failure.unwrap();
        assert_eq!(timed.iter().map(|t| (t.name.as_str(), t.status)).collect::<Vec<_>>(), vec![("build", "ok"), ("test", "failed")]);
        assert_eq!(failure.step, "test");
        assert!(failure.output.contains("boom"));
        assert!(!dir.join("ran").exists(), "nothing runs after a failure");
        let slow = Step::new("build", "sleep", &["5"]);
        let (timed, slow_failure) = run_steps(&dir, &[slow], Duration::from_millis(200)).await;
        assert!(slow_failure.unwrap().output.contains("did not finish"));
        assert_eq!(timed[0].status, "timeout");

        std::fs::write(dir.join("package.json"), r#"{"scripts":{"build":"next build","test":"echo \"Error: no test specified\" && exit 1"}}"#).unwrap();
        let venv = dir.join("venv");
        assert!(steps(&dir, &venv).is_empty(), "nothing is installed yet");
        std::fs::create_dir_all(dir.join("node_modules")).unwrap();
        let found = steps(&dir, &venv);
        if on_path("npm") {
            assert_eq!(found.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(), vec!["build"]);
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn python_tests_are_found_without_any_config_file() {
        let dir = std::env::temp_dir().join(format!("tm-pytests-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("toyredis")).unwrap();
        std::fs::write(dir.join("toyredis/server.py"), "x = 1\n").unwrap();
        assert!(!python_tests(&dir) && !has_tests(&dir));
        std::fs::create_dir_all(dir.join("tests")).unwrap();
        std::fs::write(dir.join("tests/test_server.py"), "def test(): pass\n").unwrap();
        assert!(python_tests(&dir) && has_tests(&dir), "a tests/ directory alone means pytest");
        let _ = std::fs::remove_dir_all(dir.join("tests"));
        std::fs::write(dir.join("test_server.py"), "def test(): pass\n").unwrap();
        assert!(python_tests(&dir), "so does a test_*.py beside the code");
        assert_eq!(test_extras("[project]\nname='x'\n[project.optional-dependencies]\ndev = ['pytest-cov']\ndocs = ['x']\ntest=['y']\n"), vec!["dev", "test"]);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Runs pytest for real, in a venv the run makes, where Python and pytest are installed.
    #[tokio::test]
    async fn python_tests_run_in_the_runs_own_venv_and_a_failure_is_kept() {
        let pytest = std::process::Command::new("python3").args(["-c", "import pytest"]).status().is_ok_and(|s| s.success());
        if !pytest {
            eprintln!("python3 with pytest is not installed; skipping");
            return;
        }
        let dir = std::env::temp_dir().join(format!("tm-pyvenv-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("tests")).unwrap();
        std::fs::write(dir.join("calc.py"), "def add(a, b):\n    return a - b\n").unwrap();
        std::fs::write(dir.join("conftest.py"), "").unwrap();
        std::fs::write(dir.join("tests/test_calc.py"), "from calc import add\n\ndef test_add():\n    assert add(1, 1) == 2\n").unwrap();
        let venv = dir.join(".run/venv");
        let found = steps(&dir, &venv);
        let names: Vec<&str> = found.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names.last(), Some(&"test"), "{names:?}");
        assert!(found.iter().filter(|s| s.setup).count() >= 2, "a venv, then an install: {names:?}");
        assert!(found.last().unwrap().program.starts_with(&venv.display().to_string()), "pytest runs from the run's venv");
        let (_, failure) = run_steps(&dir, &found, Duration::from_secs(120)).await;
        let failure = failure.expect("the broken add fails its test");
        assert_eq!(failure.step, "test");
        assert!(failure.output.contains("test_add") && failure.output.contains("1 failed"), "{}", failure.output);
        assert!(venv.join("pyvenv.cfg").is_file());
        assert!(!dir.join("tests/__pycache__").exists(), "no bytecode is left in the tree");
        // The environment is kept: the second verify only runs the tests.
        std::fs::write(dir.join("calc.py"), "def add(a, b):\n    return a + b\n").unwrap();
        let again = steps(&dir, &venv);
        assert_eq!(again.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(), vec!["test"]);
        let (_, failure) = run_steps(&dir, &again, Duration::from_secs(120)).await;
        assert!(failure.is_none(), "{failure:?}");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn env_facts_extracted_from_python_cargo_and_npm_steps() {
        let dir = std::env::temp_dir().join(format!("tm-env-facts-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let venv = dir.join("venv");
        let bin = venv.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::write(venv.join("pyvenv.cfg"), "home = /usr/bin\n").unwrap();
        let py = bin.join("python");
        std::fs::write(&py, "#!/bin/sh\n").unwrap();

        let py_step = Step {
            name: "test".into(),
            program: py.display().to_string(),
            args: vec!["-m".into(), "pytest".into(), "-q".into()],
            env: vec![("VIRTUAL_ENV".into(), venv.display().to_string())],
            setup: false,
            stamp: None,
            ..Default::default()
        };
        let facts = env_facts_from_steps(&[py_step], &venv).unwrap();
        assert_eq!(facts.runner, "pytest");
        assert!(facts.test_cmd.contains("-m pytest -q"), "{}", facts.test_cmd);
        assert_eq!(facts.venv.as_deref(), Some(venv.to_str().unwrap()));
        assert_eq!(facts.python.as_deref(), Some(py.to_str().unwrap()));

        let cargo_facts = env_facts_from_steps(&[Step::new("test", "cargo", &["test", "--quiet"])], &venv).unwrap();
        assert_eq!(cargo_facts.runner, "cargo");
        assert_eq!(cargo_facts.test_cmd, "cargo test --quiet");
        assert_eq!(cargo_facts.venv, None);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn venv_has_pytest_rejects_user_site_pytest_hidden_by_sandbox() {
        let has_python3 = std::process::Command::new("python3")
            .arg("--version")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success());
        if !has_python3 {
            eprintln!("python3 not installed; skipping");
            return;
        }
        // Discover Python's major.minor for site-packages layout.
        let ver_out = std::process::Command::new("python3")
            .args(["-c", "import sys; print(f'{sys.version_info.major}.{sys.version_info.minor}')"])
            .output()
            .unwrap();
        let py_mm = String::from_utf8_lossy(&ver_out.stdout).trim().to_string();

        let dir = std::env::temp_dir().join(format!("tm-venv-hidden-local-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let fake_home = dir.join("home");
        let user_site = fake_home.join(format!(".local/lib/python{py_mm}/site-packages/pytest"));
        std::fs::create_dir_all(&user_site).unwrap();
        std::fs::write(user_site.join("__init__.py"), "__version__ = '0.0.0-user'\n").unwrap();
        std::fs::write(user_site.join("__main__.py"), "print('pytest 0.0.0-user')\n").unwrap();

        // Create a venv WITHOUT `--system-site-packages`? Wait: `--system-site-packages` is what
        // `python_steps` uses, and we want to reproduce the exact case where host `~/.local/lib`
        // makes `pytest` importable outside bwrap while hidden inside bwrap (`--tmpfs $HOME`).
        // If the host happens to have system-wide `/usr/lib/python3/dist-packages/pytest`, test a
        // plain venv so system pytest cannot mask the assertion; otherwise use `--system-site-packages`
        // directly to reproduce the exact production path.
        let system_has_pytest = std::process::Command::new("python3")
            .args(["-s", "-m", "pytest", "--version"])
            .env("PYTHONNOUSERSITE", "1")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success());
        let venv = dir.join("venv");
        let mut mk_args = vec!["-m", "venv", "--without-pip"];
        if !system_has_pytest {
            mk_args.push("--system-site-packages");
        }
        let venv_s = venv.display().to_string();
        mk_args.push(&venv_s);
        let mk = std::process::Command::new("python3").args(&mk_args).status().unwrap();
        assert!(mk.success(), "failed to create venv");

        // Reproduce the old bug: outside bwrap without `-s` / `PYTHONNOUSERSITE=1`, user site-packages
        // under `fake_home/.local/lib` makes `venv/bin/python -m pytest --version` appear to succeed
        // (when `--system-site-packages` is active).
        let venv_python = venv.join("bin/python");
        if !system_has_pytest {
            let unisolated = std::process::Command::new(&venv_python)
                .args(["-m", "pytest", "--version"])
                .env("HOME", &fake_home)
                .env("PYTHONUSERBASE", fake_home.join(".local"))
                .env_remove("PYTHONNOUSERSITE")
                .output()
                .unwrap();
            assert!(
                unisolated.status.success(),
                "expected unisolated host probe to see fake_home/.local pytest: stderr={}",
                String::from_utf8_lossy(&unisolated.stderr)
            );
        }

        // Under the sandbox view (`venv_has_pytest_with_home`), `~/.local/lib` is hidden so the
        // empty venv MUST report false — never fooling `prepare_env` into skipping installation.
        assert!(
            !venv_has_pytest_with_home(&venv, Some(&fake_home)).await,
            "venv_has_pytest must reject a venv whose pytest only exists in hidden ~/.local/lib"
        );

        // Also check `python_steps` sets `PYTHONNOUSERSITE=1` and `PIP_USER=0` so `pip install`
        // installs into the venv instead of saying "Requirement already satisfied" in ~/.local.
        let proj = dir.join("proj");
        std::fs::create_dir_all(proj.join("tests")).unwrap();
        std::fs::write(proj.join("tests/test_a.py"), "def test_ok(): pass\n").unwrap();
        let py_steps = python_steps(&proj, &venv);
        let pip_step = py_steps.iter().find(|s| s.setup && s.args.iter().any(|a| a == "pip")).expect("pip setup step");
        assert!(
            pip_step.env.iter().any(|(k, v)| k == "PYTHONNOUSERSITE" && v == "1"),
            "pip setup step must set PYTHONNOUSERSITE=1: {:?}",
            pip_step.env
        );
        assert!(
            pip_step.env.iter().any(|(k, v)| k == "PIP_USER" && v == "0"),
            "pip setup step must set PIP_USER=0: {:?}",
            pip_step.env
        );

        // Now install a self-contained `pytest` directly inside `venv`'s own `site-packages`:
        // `venv_has_pytest_with_home` must now succeed inside the sandbox view!
        let venv_site = venv.join(format!("lib/python{py_mm}/site-packages/pytest"));
        std::fs::create_dir_all(&venv_site).unwrap();
        std::fs::write(venv_site.join("__init__.py"), "__version__ = '0.0.0-venv'\n").unwrap();
        std::fs::write(venv_site.join("__main__.py"), "print('pytest 0.0.0-venv')\n").unwrap();
        assert!(
            venv_has_pytest_with_home(&venv, Some(&fake_home)).await,
            "self-contained venv with pytest in its own site-packages must pass sandbox check"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn tok14_default_pytest_args_are_compact_and_tail_caps_output_preserving_traceback() {
        let dir = std::env::temp_dir().join(format!("tm-tok14-pytest-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("tests")).unwrap();
        std::fs::write(dir.join("tests/test_sample.py"), "def test_ok():\n    assert True\n").unwrap();
        let venv = dir.join("venv");

        let py_steps = python_steps(&dir, &venv);
        let test_step = py_steps.iter().find(|s| s.name == "test" && !s.setup).expect("pytest step");
        assert!(
            test_step.args.windows(4).any(|w| w == ["pytest", "-q", "-x", "--tb=short"]),
            "default pytest args should include `-q -x --tb=short`, got: {:?}",
            test_step.args
        );

        // Long output is capped around 4 KB while preserving the trailing traceback/failure summary.
        let noise = "passing line of noisy stdout output from earlier tests\n".repeat(200);
        let tb = "FAILED tests/test_sample.py::test_boom - AssertionError: expected 42\n1 failed in 0.12s\n";
        let combined = format!("{noise}{tb}");
        assert!(combined.len() > KEEP * 2);
        let clipped = tail(&combined);
        assert!(clipped.len() <= KEEP + 8, "clipped len {} exceeded ~4KB cap", clipped.len());
        assert!(clipped.starts_with("…\n"), "expected truncation marker: {clipped}");
        assert!(clipped.ends_with(tb), "must keep trailing traceback: {clipped}");
        assert!(!clipped.contains(&noise), "noisy prefix must be dropped");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn is_pytest_step_matches_runners_and_ignores_setup_steps() {
        assert!(is_pytest_step(&Step::new("test", "/venv/bin/python", &["-m", "pytest", "-q"])));
        assert!(is_pytest_step(&Step::new("test", "pytest", &["-q"])));
        assert!(is_pytest_step(&Step::new("test", "C:\\venv\\Scripts\\pytest.exe", &["-q"])));
        assert!(is_pytest_step(&Step::new("test", "uv", &["run", "pytest", "-q"])));
        let mut setup_step = Step::new("setup", "/venv/bin/python", &["-m", "pip", "install", "pytest"]);
        setup_step.setup = true;
        assert!(!is_pytest_step(&setup_step));
        assert!(!is_pytest_step(&Step::new("test", "cargo", &["test", "--quiet"])));
    }

    #[test]
    fn fix_n9_deterministic_test_failure_detection() {
        // Real pytest AssertionError output from tb15-mdtodo-tmhcode.
        let pytest_assert = concat!(
            "F\n",
            "=================================== FAILURES ===================================\n",
            "tests/test_acceptance_contract.py:44: in test_storage_format_and_core_commands\n",
            "    assert todo.read_text(encoding=\"utf-8\") == expected_md\n",
            "E   AssertionError: assert '# Todo\\n- [ ' == '# Todo\\n<!-- next-id: 4 -->\\n'\n",
            "FAILED tests/test_acceptance_contract.py::test_storage_format_and_core_commands - AssertionError\n",
        );
        assert!(is_deterministic_test_failure(pytest_assert));
        assert!(is_deterministic_test_failure("E   assert 1 == 2\n1 failed in 0.05s"));
        assert!(is_deterministic_test_failure("ModuleNotFoundError: No module named 'mdtodo'"));
        assert!(is_deterministic_test_failure("SyntaxError: invalid syntax"));
        assert!(is_deterministic_test_failure("thread 'main' panicked at 'assertion `left == right` failed'"));
        assert!(is_deterministic_test_failure("ReferenceError: foo is not defined"));
        assert!(is_deterministic_test_failure("Expected: 42\nReceived: 41"));

        // Transient / flaky failures must still return false so the flaky rerun stays active.
        assert!(!is_deterministic_test_failure("timeout waiting for port 3000"));
        assert!(!is_deterministic_test_failure("Error: connect ECONNREFUSED 127.0.0.1:8080"));
        assert!(!is_deterministic_test_failure("OSError: [Errno 98] Address already in use"));
        assert!(!is_deterministic_test_failure("AssertionError: timed out waiting for server"));
        assert!(!is_deterministic_test_failure(""));
        assert!(!is_deterministic_test_failure("exit status 1"));
    }

    #[test]
    fn tb18_filter_test_steps_targets_pytest_npm_and_cargo_and_preserves_bare_full_suite() {
        let mut py = vec![
            Step { setup: true, ..Step::new("setup", "python3", &["-m", "venv", "venv"]) },
            Step::new("test", "/venv/bin/python", &["-m", "pytest", "-q", "-x", "--tb=short"]),
        ];
        // Empty targets must keep bare full suite untouched.
        filter_test_steps(&mut py, &[]);
        assert_eq!(py[1].args, vec!["-m", "pytest", "-q", "-x", "--tb=short"]);

        // Explicit pytest targets are appended and deduplicated; setup steps are untouched.
        filter_test_steps(
            &mut py,
            &["tests/test_parser.py".into(), "tests/test_parser.py".into(), "tests/test_cli.py::test_help".into()],
        );
        assert_eq!(py[0].args, vec!["-m", "venv", "venv"]);
        assert_eq!(
            py[1].args,
            vec!["-m", "pytest", "-q", "-x", "--tb=short", "tests/test_parser.py", "tests/test_cli.py::test_help"]
        );

        // npm receives `--` separator before target paths.
        let mut npm = vec![Step::new("test", "npm", &["run", "test"])];
        filter_test_steps(&mut npm, &["tests/alpha.test.ts".into()]);
        assert_eq!(npm[0].args, vec!["run", "test", "--", "tests/alpha.test.ts"]);

        // cargo maps `tests/<stem>.rs` to `--test <stem>` and other paths to stem filters.
        let mut cargo = vec![Step::new("test", "cargo", &["test", "--quiet"])];
        filter_test_steps(&mut cargo, &["tests/integration.rs".into(), "src/parser.rs".into()]);
        assert_eq!(cargo[0].args, vec!["test", "--quiet", "--test", "integration", "parser"]);
    }

    #[test]
    fn tb18_pyproject_cosmetic_change_preserves_stamp_and_existing_venv_not_recreated() {
        let dir = std::env::temp_dir().join(format!("tm-tb18-venv-stamp-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("tests")).unwrap();
        std::fs::write(dir.join("tests/test_calc.py"), "def test_ok(): assert True\n").unwrap();
        let venv = dir.join("venv");
        let bin = venv.join(if cfg!(windows) { "Scripts" } else { "bin" });
        std::fs::create_dir_all(&bin).unwrap();
        let py_bin = bin.join(if cfg!(windows) { "python.exe" } else { "python" });
        std::fs::write(&py_bin, "#!/bin/sh\n").unwrap();

        let stamp_before = python_stamp(&dir);
        std::fs::write(venv.join(".taskmaster-deps"), &stamp_before).unwrap();

        // 1. Adding a stdlib-only `pyproject.toml` with `[tool.pytest.ini_options]` and empty
        //    `dependencies = []` keeps the EXACT same stamp and emits zero setup steps!
        std::fs::write(
            dir.join("pyproject.toml"),
            "[build-system]\nrequires = [\"setuptools\"]\n\n[project]\nname = \"calcx\"\nversion = \"0.1.0\"\ndependencies = []\n\n[tool.pytest.ini_options]\ntestpaths = [\"tests\"]\n",
        )
        .unwrap();
        assert_eq!(python_stamp(&dir), stamp_before, "cosmetic/stdlib pyproject.toml must keep stamp stable");
        assert!(!project_has_external_deps(&dir));
        let steps_stdlib = python_steps(&dir, &venv);
        assert!(steps_stdlib.iter().all(|s| !s.setup), "ready venv must need zero setup steps: {steps_stdlib:?}");

        // 2. Adding `[project.scripts]` changes the stamp, does NOT emit `python -m venv` over
        //    existing `bin/python`, and installs offline-safely with `--no-build-isolation --no-deps -e .`.
        std::fs::write(
            dir.join("pyproject.toml"),
            "[project]\nname = \"calcx\"\nversion = \"0.1.0\"\ndependencies = []\n\n[project.scripts]\ncalcx = \"calcx.cli:main\"\n",
        )
        .unwrap();
        assert_ne!(python_stamp(&dir), stamp_before);
        let steps_scripts = python_steps(&dir, &venv);
        assert!(
            !steps_scripts.iter().any(|s| s.args.iter().any(|a| a == "venv")),
            "existing bin/python must never trigger `python -m venv` again: {steps_scripts:?}"
        );
        let pip_step = steps_scripts.iter().find(|s| s.setup && s.args.iter().any(|a| a == "pip")).expect("pip setup step");
        assert!(pip_step.args.iter().any(|a| a == "--no-build-isolation"), "{pip_step:?}");
        assert!(pip_step.args.iter().any(|a| a == "--no-deps"), "{pip_step:?}");
        assert!(pip_step.args.iter().any(|a| a == "-e"), "{pip_step:?}");

        // 3. Adding a real third-party dependency changes the stamp, reports external deps, and
        //    does NOT recreate `bin/python`.
        std::fs::write(
            dir.join("pyproject.toml"),
            "[project]\nname = \"calcx\"\ndependencies = [\n  \"requests>=2.31\",\n]\n",
        )
        .unwrap();
        assert!(project_has_external_deps(&dir));
        let steps_ext = python_steps(&dir, &venv);
        assert!(
            !steps_ext.iter().any(|s| s.args.iter().any(|a| a == "venv")),
            "existing bin/python must not be recreated when adding third-party deps: {steps_ext:?}"
        );
        let pip_ext = steps_ext.iter().find(|s| s.setup && s.args.iter().any(|a| a == "pip")).expect("pip setup step");
        assert!(pip_ext.args.iter().any(|a| a == "-e"), "{pip_ext:?}");
        assert!(!pip_ext.args.iter().any(|a| a == "--no-deps"), "{pip_ext:?}");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn tb18_stdlib_python_package_imports_from_other_cwd_via_absolute_pythonpath() {
        let Some(py_mm) = std::process::Command::new("python3")
            .args(["-c", "import sys; print(f'{sys.version_info.major}.{sys.version_info.minor}')"])
            .output()
            .ok()
            .filter(|o| o.status.success())
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        else {
            return;
        };

        let dir = std::env::temp_dir().join(format!("tm-tb18-abs-pypath-{}", std::process::id()));
        let other_cwd = std::env::temp_dir().join(format!("tm-tb18-abs-pypath-cwd-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&other_cwd);
        std::fs::create_dir_all(dir.join("mdtodo")).unwrap();
        std::fs::create_dir_all(dir.join("tests")).unwrap();
        std::fs::create_dir_all(&other_cwd).unwrap();

        // Stdlib-only package with NO `[project.scripts]` (the exact n10bm-mdtodo-tmhcode layout).
        std::fs::write(
            dir.join("pyproject.toml"),
            "[build-system]\nrequires = [\"setuptools\"]\n\n[project]\nname = \"mdtodo\"\nversion = \"0.1.0\"\ndependencies = []\n",
        )
        .unwrap();
        std::fs::write(dir.join("mdtodo/__init__.py"), "VERSION = '0.1.0'\n").unwrap();
        std::fs::write(dir.join("mdtodo/__main__.py"), "print('mdtodo-ok')\n").unwrap();

        // Acceptance-style test that launches `python -m mdtodo` from ANOTHER cwd (`other_cwd`).
        let test_script = format!(
            "import subprocess, sys\n\
def test_cli_from_other_cwd():\n\
\x20   res = subprocess.run([sys.executable, '-m', 'mdtodo'], cwd={:?}, capture_output=True, text=True)\n\
\x20   assert res.returncode == 0, res.stderr\n\
\x20   assert 'mdtodo-ok' in res.stdout, res.stdout\n\
if __name__ == '__main__':\n\
\x20   test_cli_from_other_cwd()\n",
            other_cwd.display().to_string()
        );
        std::fs::write(dir.join("tests/test_cli.py"), &test_script).unwrap();

        // 1. Prove the test FAILS on the old relative `PYTHONPATH="."` code path.
        let old_broken = std::process::Command::new("python3")
            .arg(dir.join("tests/test_cli.py"))
            .current_dir(&dir)
            .env("PYTHONPATH", ".")
            .output()
            .unwrap();
        assert!(!old_broken.status.success(), "relative PYTHONPATH='.' must fail from other_cwd");
        let old_stderr = String::from_utf8_lossy(&old_broken.stderr);
        assert!(old_stderr.contains("No module named mdtodo"), "expected No module named mdtodo, got: {old_stderr}");

        // 2. Build a real local venv with a lightweight offline pytest runner shim so `run_steps`
        //    executes the exact generated `Step` (including `clean_env` + `step.env`).
        let venv = dir.join(".venv-test");
        let mk = std::process::Command::new("python3")
            .args(["-m", "venv", &venv.display().to_string()])
            .status()
            .unwrap();
        if !mk.success() {
            let _ = std::fs::remove_dir_all(&dir);
            let _ = std::fs::remove_dir_all(&other_cwd);
            return;
        }
        let pytest_pkg = venv.join(format!("lib/python{py_mm}/site-packages/pytest"));
        std::fs::create_dir_all(&pytest_pkg).unwrap();
        std::fs::write(pytest_pkg.join("__init__.py"), "").unwrap();
        std::fs::write(
            pytest_pkg.join("__main__.py"),
            "import runpy, sys\nrunpy.run_path('tests/test_cli.py', run_name='__main__')\n",
        )
        .unwrap();
        std::fs::write(venv.join(".taskmaster-deps"), python_stamp(&dir)).unwrap();

        let py_steps = python_steps(&dir, &venv);
        assert!(py_steps.iter().all(|s| !s.setup), "ready venv must need zero setup steps: {py_steps:?}");
        let test_step = py_steps.iter().find(|s| s.name == "test").expect("test step");
        let pypath = test_step
            .env
            .iter()
            .find(|(k, _)| k == "PYTHONPATH")
            .map(|(_, v)| v.as_str())
            .expect("PYTHONPATH must be set");
        assert_ne!(pypath, ".", "PYTHONPATH must be absolute, never relative '.'");
        assert!(Path::new(pypath).is_absolute(), "expected absolute PYTHONPATH, got: {pypath}");
        assert_eq!(pypath, pythonpath_for_tree(&dir, None));

        // 3. Running the generated steps via `run_steps` passes the other-cwd `python -m mdtodo` test!
        let (_, failure) = run_steps(&dir, &py_steps, Duration::from_secs(20)).await;
        assert!(failure.is_none(), "expected run_steps to pass with absolute PYTHONPATH, got: {failure:?}");

        // 4. `pythonpath_for_tree` prepends `src/` for src-layout repos and preserves existing entries.
        let src_repo = dir.join("src-layout-check");
        std::fs::create_dir_all(src_repo.join("src/pkg")).unwrap();
        let combined = pythonpath_for_tree(&src_repo, Some("/opt/extra"));
        let parts: Vec<PathBuf> = std::env::split_paths(&combined).collect();
        assert_eq!(parts, vec![src_repo.join("src"), src_repo.clone(), PathBuf::from("/opt/extra")]);

        // 5. Contract mutation sanity rewrites `PYTHONPATH` from original tree to the isolated temp copy,
        //    so stubbing `mdtodo/__main__.py` is Caught rather than masked by the unmutated original tree.
        let (_, mut_env) = crate::gates::mutation_test_command(&dir, &venv, "tests/test_cli.py")
            .expect("mutation command");
        let cmd_owned = [
            venv.join(if cfg!(windows) { "Scripts/python.exe" } else { "bin/python" })
                .display()
                .to_string(),
            "tests/test_cli.py".to_string(),
        ];
        let cmd_refs: Vec<&str> = cmd_owned.iter().map(String::as_str).collect();
        let verdict = crate::gates::contract_mutation_sanity_with_env(
            &dir,
            "mdtodo/__main__.py",
            "raise SystemExit(1)\n",
            &cmd_refs,
            &mut_env,
        )
        .unwrap();
        assert_eq!(verdict, crate::gates::MutationVerdict::Caught);

        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&other_cwd);
    }

    /// Opens a real app in Chrome when `TM_BROWSER_TEST_APP` names a built Next.js app with
    /// the pages `/`, `/broken` (throws after hydration), `/noisy` (logs an error) and
    /// `/books/[id]` (404 for an unknown id). Skipped otherwise.
    #[tokio::test]
    async fn a_real_app_is_opened_and_each_page_gets_its_own_problems() {
        let Some(app) = std::env::var_os("TM_BROWSER_TEST_APP").map(PathBuf::from) else {
            eprintln!("TM_BROWSER_TEST_APP is not set; skipping");
            return;
        };
        let routes: Vec<(PageId, String)> = [("home", "/"), ("broken", "/broken"), ("noisy", "/noisy"), ("book", "/books/[id]"), ("gone", "/gone")]
            .iter()
            .map(|(p, r)| (p.to_string(), r.to_string()))
            .collect();
        let browsed = browse(&app, &routes).await.unwrap().expect("a built app and a Chrome");
        assert!(browsed.notes.is_empty(), "{:?}", browsed.notes);
        assert_eq!(browsed.screenshots.len(), 5);
        assert!(browsed.screenshots.iter().all(|(_, png)| png.starts_with(b"\x89PNG")));
        assert!(!browsed.pages.contains_key("home"), "{:?}", browsed.pages);
        assert!(!browsed.pages.contains_key("book"), "a made-up id may be missing: {:?}", browsed.pages);
        assert!(browsed.pages["broken"].contains("map"), "{:?}", browsed.pages);
        assert!(browsed.pages["noisy"].contains("cart total is NaN"), "{:?}", browsed.pages);
        assert!(browsed.pages["gone"].contains("HTTP 404"), "{:?}", browsed.pages);
        if let Some(dir) = std::env::var_os("TM_BROWSER_TEST_SHOTS") {
            for (page, png) in &browsed.screenshots {
                std::fs::write(PathBuf::from(&dir).join(format!("{page}.png")), png).unwrap();
            }
        }
        for (page, text) in &browsed.pages {
            eprintln!("{page}:\n{text}");
        }
    }

    #[test]
    fn node_projects_with_dependencies_emit_a_setup_install_step_when_uninstalled() {
        let dir = std::env::temp_dir().join(format!("tm-node-install-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("package.json"),
            r#"{"dependencies":{"react":"^18.0.0"},"scripts":{"build":"vite build","dev":"vite"}}"#,
        )
        .unwrap();
        let found = steps(&dir, &dir.join("venv"));
        if on_path("npm") {
            let names: Vec<&str> = found.iter().map(|s| s.name.as_str()).collect();
            assert_eq!(names, vec!["setup", "build"]);
            assert!(found[0].setup);
            assert!(found[0].stamp.is_some());
        }
        assert!(can_browse(&dir), "a project with a dev script is browsable");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn subresource_errors_and_failed_image_loads_are_reported() {
        let s = "S1";
        let events = vec![
            json!({ "sessionId": s, "method": "Network.requestWillBeSent", "params": { "requestId": "r1", "request": { "url": "http://127.0.0.1:4173/images/missing-horse.jpg" } } }),
            json!({ "sessionId": s, "method": "Network.responseReceived", "params": { "type": "Image", "response": { "status": 404, "url": "http://127.0.0.1:4173/images/missing-horse.jpg" } } }),
            json!({ "sessionId": s, "method": "Log.entryAdded", "params": { "entry": { "level": "error", "text": "Failed to load resource: 404", "url": "http://127.0.0.1:4173/images/missing-horse.jpg" } } }),
            json!({ "sessionId": s, "method": "Network.requestWillBeSent", "params": { "requestId": "r2", "request": { "url": "https://broken.invalid/horse.jpg" } } }),
            json!({ "sessionId": s, "method": "Network.loadingFailed", "params": { "requestId": "r2", "type": "Image", "errorText": "net::ERR_NAME_NOT_RESOLVED", "canceled": false } }),
            json!({ "sessionId": s, "method": "Network.loadingFailed", "params": { "requestId": "r3", "type": "Image", "errorText": "net::ERR_ABORTED", "canceled": true } }),
            json!({ "sessionId": s, "method": "Network.responseReceived", "params": { "type": "Image", "response": { "status": 404, "url": "http://127.0.0.1:4173/favicon.ico" } } }),
        ];
        let found = problems(&events, s, "http://127.0.0.1:4173/", false);
        assert_eq!(found.len(), 2, "duplicate Log.entryAdded, canceled loads, and favicon are excluded: {found:?}");
        assert!(found[0].contains("FAILED_RESOURCE (Image): HTTP 404") && found[0].contains("missing-horse.jpg"));
        assert!(found[1].contains("FAILED_RESOURCE (Image): net::ERR_NAME_NOT_RESOLVED") && found[1].contains("broken.invalid"));
    }

    #[tokio::test]
    async fn built_spa_detects_broken_images_blank_pages_and_passes_when_fixed() {
        if chrome().is_none() {
            eprintln!("no Chrome here; skipping");
            return;
        }
        let dir = std::env::temp_dir().join(format!("tm-spa-check-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("dist")).unwrap();
        std::fs::write(dir.join("package.json"), r#"{"scripts":{"dev":"vite","build":"vite build"}}"#).unwrap();
        // Round 1: broken image (404 -> naturalWidth=0).
        std::fs::write(
            dir.join("dist/index.html"),
            r#"<!doctype html><html><head><meta name="viewport" content="width=device-width, initial-scale=1"><style>body{font:16px system-ui}</style></head><body><h1>Horse Tinder</h1><img src="/nope.jpg" alt="Thunder"></body></html>"#,
        )
        .unwrap();
        let routes = vec![("app".to_string(), "/".to_string())];
        let browsed = browse(&dir, &routes).await.unwrap().expect("built SPA is browsed");
        let err = browsed.pages.get("app").expect("broken image fails verification");
        assert!(err.contains("BROKEN_IMAGE") && err.contains("nope.jpg"), "{err}");
        assert!(err.contains("FAILED_RESOURCE (Image): HTTP 404"), "{err}");

        // Round 2: completely blank page.
        std::fs::write(dir.join("dist/index.html"), "<!doctype html><html><body><div id=\"root\"></div></body></html>").unwrap();
        let browsed = browse(&dir, &routes).await.unwrap().expect("built SPA is browsed");
        let err = browsed.pages.get("app").expect("blank page fails verification");
        assert!(err.contains("BLANK_PAGE"), "{err}");

        // Round 3: fixed with a real valid PNG image!
        let tiny_png: &[u8] = &[
            0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44, 0x52,
            0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x02, 0x00, 0x00, 0x00, 0x90, 0x77, 0x53,
            0xDE, 0x00, 0x00, 0x00, 0x0C, 0x49, 0x44, 0x41, 0x54, 0x08, 0xD7, 0x63, 0xF8, 0xCF, 0xC0, 0x00,
            0x00, 0x03, 0x01, 0x01, 0x00, 0x18, 0xDD, 0x8D, 0xB0, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4E,
            0x44, 0xAE, 0x42, 0x60, 0x82,
        ];
        std::fs::write(dir.join("dist/horse.png"), tiny_png).unwrap();
        std::fs::write(
            dir.join("dist/index.html"),
            r#"<!doctype html><html><head><meta name="viewport" content="width=device-width, initial-scale=1"><style>body{font:16px system-ui}img{width:120px;height:120px}</style></head><body><h1>Horse Tinder</h1><img src="/horse.png" alt="Thunder"></body></html>"#,
        )
        .unwrap();
        let browsed = browse(&dir, &routes).await.unwrap().expect("built SPA is browsed");
        assert!(browsed.pages.is_empty(), "fixed SPA should pass cleanly: {:?}", browsed.pages);
        assert!(browsed.audits["app"].found.is_empty(), "{:?}", browsed.audits["app"].found);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn crashing_dev_server_fails_page_verification_instead_of_skipping() {
        if chrome().is_none() {
            eprintln!("no Chrome here; skipping");
            return;
        }
        let dir = std::env::temp_dir().join(format!("tm-crash-dev-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("package.json"), r#"{"scripts":{"dev":"echo 'SyntaxError: broken config' >&2; exit 1"}}"#).unwrap();
        let routes = vec![("app".to_string(), "/".to_string())];
        let browsed = browse(&dir, &routes).await.unwrap().expect("dev app is attempted");
        let err = browsed.pages.get("app").expect("crashing server must fail verification");
        assert!(err.contains("APP_START_FAILED") && err.contains("SyntaxError: broken config"), "{err}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn zero_dep_node_test_scripts_and_standalone_node_tests_run_without_node_modules() {
        let dir = std::env::temp_dir().join(format!("tm-node-zero-dep-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("tests")).unwrap();
        std::fs::write(dir.join("tests/app.test.mjs"), "import test from 'node:test'; test('ok', () => {});\n").unwrap();
        let venv = dir.join("venv");

        // Standalone node test file without package.json.
        assert!(has_tests(&dir));
        if on_path("node") {
            let found = steps(&dir, &venv);
            assert_eq!(found.len(), 1);
            assert_eq!(found[0].program, "node");
            assert_eq!(found[0].args, vec!["--test", "tests/app.test.mjs"]);
        }

        // Zero-dependency package.json invoking node --test (no node_modules needed).
        std::fs::write(
            dir.join("package.json"),
            r#"{"name":"app","type":"module","scripts":{"test":"node --test tests/app.test.mjs"}}"#,
        )
        .unwrap();
        assert!(has_tests(&dir));
        if on_path("npm") && on_path("node") {
            assert_eq!(missing_runner(&dir), None);
            let found = steps(&dir, &venv);
            assert_eq!(found.iter().map(|s| s.line()).collect::<Vec<_>>(), vec!["npm run test"]);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn resolve_static_routes_maps_multipage_html_files() {
        let dir = std::env::temp_dir().join(format!("tm-static-routes-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("app/sub")).unwrap();
        std::fs::write(dir.join("app/index.html"), "<html><body>home</body></html>").unwrap();
        std::fs::write(dir.join("app/history.html"), "<html><body>history</body></html>").unwrap();
        std::fs::write(dir.join("app/sub/index.html"), "<html><body>sub</body></html>").unwrap();

        let routes = vec![
            ("home".into(), "/".into()),
            ("history".into(), "/history".into()),
            ("sub".into(), "/sub".into()),
            ("missing".into(), "/missing".into()),
        ];
        let resolved = resolve_static_routes(&dir, "app/index.html", &routes);
        assert_eq!(
            resolved,
            vec![
                ("home".into(), "/app/index.html".into()),
                ("history".into(), "/app/history.html".into()),
                ("sub".into(), "/app/sub/index.html".into()),
                ("missing".into(), "/missing".into()),
            ]
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn e2e_steps_detects_playwright_config_and_targets() {
        let dir = std::env::temp_dir().join(format!("tm-e2e-steps-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("web/node_modules/@playwright/test")).unwrap();
        std::fs::create_dir_all(dir.join("web/node_modules/.bin")).unwrap();
        std::fs::write(dir.join("web/node_modules/.bin/playwright"), "").unwrap();
        std::fs::write(dir.join("web/playwright.config.ts"), "export default {};").unwrap();
        std::fs::write(
            dir.join("web/package.json"),
            r#"{"name":"web","scripts":{"e2e":"playwright test"}}"#,
        )
        .unwrap();

        assert!(has_playwright(&dir));
        let targeted = e2e_steps(&dir, &["e2e/login.spec.ts".into()]);
        assert_eq!(targeted.len(), 1);
        assert!(targeted[0].line().contains("e2e/login.spec.ts"), "{}", targeted[0].line());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn shared_venv_cache_links_across_runs_without_rebuilding() {
        let base = std::env::temp_dir().join(format!("tm-venv-cache-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let tree = base.join("repo");
        let cache = base.join("cache");
        std::fs::create_dir_all(&tree).unwrap();
        std::fs::write(tree.join("pyproject.toml"), "[project]\nname = \"demo\"\nversion = \"0.1.0\"\n").unwrap();

        let stamp = python_stamp(&tree);
        let prewarmed = cache.join(format!("py-{stamp}"));
        let bin_dir = prewarmed.join(if cfg!(windows) { "Scripts" } else { "bin" });
        std::fs::create_dir_all(&bin_dir).unwrap();
        let py_bin = bin_dir.join(if cfg!(windows) { "python.exe" } else { "python" });
        // Minimal fake python binary inside prewarmed cache so venv_has_pytest succeeds offline.
        std::fs::write(&py_bin, "#!/bin/sh\nif [ \"$2\" = \"-m\" ] || [ \"$1\" = \"-s\" ]; then exit 0; fi\nexit 0\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            std::fs::set_permissions(&py_bin, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        std::fs::write(prewarmed.join(".taskmaster-deps"), &stamp).unwrap();

        let run_venv = base.join("runs/r1/venv");
        let facts = prepare_env_with_cache(&tree, &run_venv, &tree, true, Duration::from_secs(5), Some(&cache))
            .await
            .expect("expected env facts from shared cache");
        assert!(facts.venv.as_deref().is_some_and(|v| v.contains(&format!("py-{stamp}"))));
        #[cfg(unix)]
        {
            let target = std::fs::read_link(&run_venv).expect("expected run venv symlink to shared cache");
            assert_eq!(target, prewarmed);
        }

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn steps_for_changes_scopes_by_directory_and_skips_missing_node_modules() {
        let base = std::env::temp_dir().join(format!("tm-steps-scope-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(base.join("crates/tm-daemon/src")).unwrap();
        std::fs::create_dir_all(base.join("crates/tm-core/src")).unwrap();
        std::fs::create_dir_all(base.join("web/src")).unwrap();
        std::fs::create_dir_all(base.join("mobile/tests")).unwrap();
        std::fs::create_dir_all(base.join("sdk/tests")).unwrap();
        std::fs::write(base.join("Cargo.toml"), "[workspace]\nmembers = [\"crates/*\"]\n").unwrap();
        std::fs::write(
            base.join("crates/tm-daemon/Cargo.toml"),
            "[package]\nname = \"tm-daemon\"\nversion = \"0.1.0\"\n",
        )
        .unwrap();
        std::fs::write(
            base.join("crates/tm-core/Cargo.toml"),
            "[package]\nname = \"tm-core\"\nversion = \"0.1.0\"\n",
        )
        .unwrap();
        std::fs::write(
            base.join("web/package.json"),
            r#"{"name":"web","scripts":{"typecheck":"tsc -b","build":"vite build"},"dependencies":{"react":"19.0.0"}}"#,
        )
        .unwrap();
        std::fs::write(base.join("mobile/tests/a.test.mjs"), "import test from 'node:test';\n").unwrap();
        std::fs::write(base.join("sdk/tests/b.test.mjs"), "import test from 'node:test';\n").unwrap();

        let venv = base.join("venv");

        // 1. Web edit without web/node_modules skips cleanly with reason and does not run cargo or node --test.
        let web_only = steps_for_changes(&base, &venv, Some(&["web/src/botJob.ts".into()]), false);
        assert_eq!(web_only.len(), 1);
        assert_eq!(web_only[0].line(), "npm run typecheck --prefix web");
        assert_eq!(web_only[0].skip_reason.as_deref(), Some("web/node_modules is missing"));

        // With web/node_modules present, web typecheck is runnable cleanly.
        std::fs::create_dir_all(base.join("web/node_modules")).unwrap();
        let web_ready = steps_for_changes(&base, &venv, Some(&["web/src/botJob.ts".into()]), false);
        assert_eq!(web_ready.len(), 1);
        assert_eq!(web_ready[0].skip_reason, None);

        // 2. Single crate edit scopes cargo test with -p <crate>.
        if on_path("cargo") {
            let crate_only = steps_for_changes(
                &base,
                &venv,
                Some(&["crates/tm-daemon/src/cli.rs".into()]),
                true,
            );
            assert_eq!(crate_only.iter().map(Step::line).collect::<Vec<_>>(), vec!["cargo test -p tm-daemon --quiet"]);
        }

        // 3. Mobile edit picks mobile's node --test file and skips sdk's.
        if on_path("node") {
            let mobile_only = steps_for_changes(&base, &venv, Some(&["mobile/index.js".into()]), true);
            assert_eq!(
                mobile_only.iter().map(Step::line).collect::<Vec<_>>(),
                vec!["node --test mobile/tests/a.test.mjs"]
            );
        }

        // 4. Multi-area edit covers both touched areas.
        let mut multi = steps_for_changes(
            &base,
            &venv,
            Some(&["web/src/botJob.ts".into(), "crates/tm-core/src/lib.rs".into()]),
            false,
        );
        attach_cargo_target_dir(&mut multi, &base.join("shared-target"));
        let lines: Vec<String> = multi.iter().map(Step::line).collect();
        assert!(lines.contains(&"npm run typecheck --prefix web".to_string()), "{lines:?}");
        if on_path("cargo") {
            assert!(lines.contains(&"cargo test -p tm-core --quiet".to_string()), "{lines:?}");
            let cargo_step = multi.iter().find(|s| s.program == "cargo").unwrap();
            assert!(cargo_step.env.iter().any(|(k, v)| k == "CARGO_TARGET_DIR" && v.ends_with("shared-target")));
        }

        // 5. Root Cargo.lock runs full cargo test without -p.
        if on_path("cargo") {
            let lock = steps_for_changes(&base, &venv, Some(&["Cargo.lock".into()]), true);
            assert_eq!(lock.iter().map(Step::line).collect::<Vec<_>>(), vec!["cargo test --quiet"]);
        }

        let _ = std::fs::remove_dir_all(&base);
    }

    #[tokio::test]
    async fn run_steps_separates_skip_and_timeout_from_failure() {
        let base = std::env::temp_dir().join(format!("tm-run-steps-timeout-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();

        let skip_step = Step {
            name: "typecheck".into(),
            program: "npm".into(),
            args: vec!["run".into(), "typecheck".into()],
            skip_reason: Some("web/node_modules is missing".into()),
            ..Default::default()
        };
        let (timings, failure) = run_steps(&base, &[skip_step], Duration::from_secs(5)).await;
        assert!(failure.is_none());
        assert_eq!(timings[0].status, "skipped");
        assert_eq!(timings[0].reason.as_deref(), Some("web/node_modules is missing"));

        let slow_step = Step::new("test", "sh", &["-c", "sleep 2"]);
        let (timings, failure) = run_steps(&base, &[slow_step], Duration::from_millis(80)).await;
        assert_eq!(timings[0].status, "timeout");
        let failure = failure.expect("expected timeout failure record");
        assert!(failure.timed_out);

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn includes_lint_and_typecheck_scripts_and_subdir_cargo() {
        let base = std::env::temp_dir().join(format!("tm-steps-lint-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(base.join("backend/src")).unwrap();
        std::fs::create_dir_all(base.join("web/src")).unwrap();
        std::fs::create_dir_all(base.join("web/node_modules")).unwrap();
        std::fs::write(
            base.join("web/package.json"),
            r#"{"name":"web","scripts":{"lint":"oxlint","typecheck":"tsc -b","test":"vitest"}}"#,
        )
        .unwrap();
        std::fs::write(
            base.join("backend/Cargo.toml"),
            "[package]\nname = \"backend\"\nversion = \"0.1.0\"\n",
        )
        .unwrap();

        let venv = base.join("venv");
        let web_steps = steps_for_changes(&base, &venv, Some(&["web/src/a.ts".into()]), false);
        let web_lines: Vec<String> = web_steps.iter().map(Step::line).collect();
        assert!(web_lines.contains(&"npm run lint --prefix web".to_string()), "{web_lines:?}");
        assert!(web_lines.contains(&"npm run typecheck --prefix web".to_string()), "{web_lines:?}");
        assert!(web_lines.contains(&"npm run test --prefix web".to_string()), "{web_lines:?}");

        if on_path("cargo") {
            let rust_steps = steps_for_changes(&base, &venv, Some(&["backend/src/lib.rs".into()]), true);
            let rust_lines: Vec<String> = rust_steps.iter().map(Step::line).collect();
            assert_eq!(rust_lines, vec!["cargo test --manifest-path backend/Cargo.toml --quiet"]);
        }

        let _ = std::fs::remove_dir_all(&base);
    }

    #[tokio::test]
    async fn failing_setup_step_captures_capped_stderr_reason_in_timing_and_report() {
        let base = std::env::temp_dir().join(format!("tm-run-steps-setup-reason-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();

        let long_err = "x".repeat(260);
        let setup_cmd = format!("echo 'out line'; echo 'first err' >&2; echo '{long_err}' >&2; exit 2");
        let setup_step = Step {
            name: "setup".into(),
            program: "sh".into(),
            args: vec!["-c".into(), setup_cmd],
            setup: true,
            ..Default::default()
        };
        let test_step = Step::new("test", "sh", &["-c", "echo ok"]);
        let (timings, failure) = run_steps(&base, &[setup_step, test_step], Duration::from_secs(5)).await;
        assert!(failure.is_none(), "subsequent passing test step must still succeed");
        assert_eq!(timings.len(), 2);
        assert_eq!(timings[0].name, "setup");
        assert_eq!(timings[0].status, "failed");
        let reason = timings[0].reason.as_deref().expect("expected setup failure reason");
        assert_eq!(reason.chars().count(), 200);
        assert!(reason.chars().all(|c| c == 'x'));

        let short_setup = Step {
            name: "setup".into(),
            program: "sh".into(),
            args: vec!["-c".into(), "echo 'pip conflict on pkg-a' >&2; exit 1".into()],
            setup: true,
            ..Default::default()
        };
        let (short_timings, _) = run_steps(&base, &[short_setup, Step::new("test", "sh", &["-c", "true"])], Duration::from_secs(5)).await;
        let summary = crate::checks::report(&short_timings);
        assert!(summary.contains("failed (pip conflict on pkg-a)"), "unexpected report: {summary}");

        let _ = std::fs::remove_dir_all(&base);
    }
}

//! Installing, updating and signing in to each harness CLI, and the runtimes projects need.
//!
//! Every command here is a constant. Nothing a person types becomes part of one: the
//! daemon picks a [`Step`] list by provider id and action, and the only free text it passes
//! on is what a person types into a running sign-in screen.

use std::collections::HashMap;
use std::future::Future;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use serde::Serialize;
use serde_json::Value;

use crate::providers::{Provider, spec};
use crate::sandbox::resolve_binary;

const PROBE_TIMEOUT: Duration = Duration::from_secs(2);
const STATUS_FRESH: Duration = Duration::from_secs(60);
const STATUS_KEEP: Duration = Duration::from_secs(30 * 60);
const RUNTIME_FRESH: Duration = Duration::from_secs(300);
const RUNTIME_KEEP: Duration = Duration::from_secs(30 * 60);

/// What a person can ask Taskmaster to do for a provider or a runtime.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    Install,
    Update,
    Login,
}

impl Action {
    pub fn parse(name: &str) -> Option<Action> {
        Some(match name {
            "install" => Action::Install,
            "update" => Action::Update,
            "login" => Action::Login,
            _ => return None,
        })
    }

    pub fn name(self) -> &'static str {
        match self {
            Action::Install => "install",
            Action::Update => "update",
            Action::Login => "login",
        }
    }
}

/// One program the daemon runs for a job.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Step {
    /// What the job shows while this step runs.
    pub label: String,
    pub program: String,
    pub args: Vec<String>,
    /// Run on a terminal, so a sign-in screen draws and reads keys. Output is the same.
    pub terminal: bool,
}

impl Step {
    fn script(label: &str, script: &str) -> Step {
        if cfg!(windows) {
            let shell = resolve_binary("pwsh")
                .or_else(|_| resolve_binary("powershell.exe"))
                .map(|p| p.display().to_string())
                .unwrap_or_else(|_| "powershell.exe".to_string());
            Step {
                label: label.into(),
                program: shell,
                args: vec![
                    "-NoProfile".into(),
                    "-NonInteractive".into(),
                    "-ExecutionPolicy".into(),
                    "Bypass".into(),
                    "-Command".into(),
                    script.into(),
                ],
                terminal: false,
            }
        } else {
            Step { label: label.into(), program: "/bin/sh".into(), args: vec!["-c".into(), script.into()], terminal: false }
        }
    }

    fn cli(label: &str, binary: &str, args: &[&str], terminal: bool) -> Step {
        let program = resolve_binary(binary).map(|p| p.display().to_string()).unwrap_or_else(|_| binary.to_string());
        Step { label: label.into(), program, args: args.iter().map(|a| a.to_string()).collect(), terminal }
    }

    pub fn command_line(&self) -> String {
        if self.program == "/bin/sh" && self.args.first().map(String::as_str) == Some("-c") {
            return self.args.get(1).cloned().unwrap_or_default();
        }
        let lower_prog = self.program.rsplit(['/', '\\']).next().unwrap_or("").to_ascii_lowercase();
        if matches!(lower_prog.as_str(), "pwsh" | "pwsh.exe" | "powershell" | "powershell.exe")
            && let Some(pos) = self.args.iter().position(|a| a.eq_ignore_ascii_case("-Command"))
            && let Some(script) = self.args.get(pos + 1)
        {
            return script.clone();
        }
        let name = std::path::Path::new(&self.program).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        std::iter::once(name).chain(self.args.iter().cloned()).collect::<Vec<_>>().join(" ")
    }
}

/// A language runtime that project builds, checks, skills and MCP servers start.
pub struct Runtime {
    pub id: &'static str,
    pub name: &'static str,
    pub binary: &'static str,
    pub version_args: &'static [&'static str],
    pub install: &'static str,
    pub install_win: &'static str,
    /// What it is for, in one line.
    pub used_for: &'static str,
}

impl Runtime {
    pub fn install_for_platform(&self) -> &'static str {
        if cfg!(windows) { self.install_win } else { self.install }
    }
}

/// Node from nodejs.org: the current LTS line's tarball for this machine, checked against
/// the release's published SHA-256 sums, unpacked under the user's data directory, and
/// linked into `~/.local/bin`.
const NODE_INSTALL: &str = r#"set -eu
case "$(uname -s)" in Linux) os=linux ;; Darwin) os=darwin ;; *) echo "unsupported system $(uname -s)"; exit 1 ;; esac
case "$(uname -m)" in x86_64|amd64) arch=x64 ;; aarch64|arm64) arch=arm64 ;; *) echo "unsupported machine $(uname -m)"; exit 1 ;; esac
base=https://nodejs.org/dist/latest-v24.x
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
curl -fsSL "$base/SHASUMS256.txt" -o "$tmp/sums"
file=$(grep -o "node-v[0-9.]*-$os-$arch.tar.gz" "$tmp/sums" | head -n 1)
[ -n "$file" ] || { echo "no Node build for $os-$arch"; exit 1; }
echo "downloading $file"
curl -fL --progress-bar "$base/$file" -o "$tmp/$file"
want=$(grep " $file\$" "$tmp/sums" | cut -d ' ' -f 1)
if command -v sha256sum >/dev/null; then have=$(sha256sum "$tmp/$file" | cut -d ' ' -f 1); else have=$(shasum -a 256 "$tmp/$file" | cut -d ' ' -f 1); fi
[ "$want" = "$have" ] || { echo "checksum mismatch for $file"; exit 1; }
echo "checksum ok"
dest="${XDG_DATA_HOME:-$HOME/.local/share}/taskmaster/runtimes/node"
rm -rf "$dest" && mkdir -p "$dest" "$HOME/.local/bin"
tar -xzf "$tmp/$file" -C "$dest" --strip-components 1
for bin in node npm npx corepack; do ln -sf "$dest/bin/$bin" "$HOME/.local/bin/$bin"; done
"$dest/bin/node" --version"#;

const NODE_INSTALL_WIN: &str = r#"$ErrorActionPreference = 'Stop'
$arch = if ($env:PROCESSOR_ARCHITECTURE -eq 'ARM64') { 'arm64' } else { 'x64' }
$base = 'https://nodejs.org/dist/latest-v24.x'
$tmp = Join-Path $env:TEMP ("tm-node-" + [System.Guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $tmp -Force | Out-Null
try {
    $sumsPath = Join-Path $tmp 'SHASUMS256.txt'
    Invoke-WebRequest -UseBasicParsing -Uri "$base/SHASUMS256.txt" -OutFile $sumsPath
    $match = Select-String -Path $sumsPath -Pattern "node-v[0-9.]+-win-$arch\.zip" | Select-Object -First 1
    if (-not $match) { throw "no Node build for win-$arch" }
    $parts = ($match.Line.Trim() -split '\s+')
    $want = $parts[0].ToLowerInvariant()
    $file = $parts[1]
    Write-Output "downloading $file"
    $zipPath = Join-Path $tmp $file
    Invoke-WebRequest -UseBasicParsing -Uri "$base/$file" -OutFile $zipPath
    $have = (Get-FileHash -Path $zipPath -Algorithm SHA256).Hash.ToLowerInvariant()
    if ($want -ne $have) { throw "checksum mismatch for $file" }
    Write-Output "checksum ok"
    $extractDir = Join-Path $tmp 'extract'
    Expand-Archive -Path $zipPath -DestinationPath $extractDir -Force
    $inner = Get-ChildItem -Path $extractDir -Directory | Select-Object -First 1
    $dest = Join-Path $env:LOCALAPPDATA 'taskmaster\runtimes\node'
    if (Test-Path $dest) { Remove-Item -Recurse -Force $dest }
    New-Item -ItemType Directory -Path (Split-Path $dest -Parent) -Force | Out-Null
    Move-Item -Path $inner.FullName -Destination $dest
    $userPath = [Environment]::GetEnvironmentVariable('Path', 'User')
    if (-not $userPath -or ($userPath -split ';' | Where-Object { $_ -ieq $dest }).Count -eq 0) {
        $nextPath = if ([string]::IsNullOrWhiteSpace($userPath)) { $dest } else { "$userPath;$dest" }
        [Environment]::SetEnvironmentVariable('Path', $nextPath, 'User')
    }
    & (Join-Path $dest 'node.exe') --version
} finally {
    Remove-Item -Recurse -Force $tmp -ErrorAction SilentlyContinue
}"#;

const PYTHON_INSTALL_WIN: &str = r#"$ErrorActionPreference = 'Stop'
if (-not (Get-Command uv -ErrorAction SilentlyContinue)) {
    irm https://astral.sh/uv/install.ps1 | iex
}
$uv = (Get-Command uv -ErrorAction SilentlyContinue | Select-Object -ExpandProperty Source -First 1)
if (-not $uv) { $uv = Join-Path $env:USERPROFILE '.local\bin\uv.exe' }
& $uv python install --default"#;

const OLLAMA_START_UNIX: &str = r#"set -eu
if curl -fsS --max-time 2 http://127.0.0.1:11434/api/version >/dev/null 2>&1; then
  echo "Ollama is already running."
  exit 0
fi
echo "Starting Ollama server..."
nohup ollama serve >/dev/null 2>&1 </dev/null &
i=0
while [ "$i" -lt 40 ]; do
  if curl -fsS --max-time 2 http://127.0.0.1:11434/api/version >/dev/null 2>&1; then
    echo "Ollama is ready."
    exit 0
  fi
  sleep 0.5
  i=$((i + 1))
done
echo "Ollama did not answer on http://127.0.0.1:11434 within 20s"
exit 1"#;

const OLLAMA_INSTALL_UNIX: &str = r#"set -eu
os=$(uname -s)
case "$(uname -m)" in x86_64|amd64) arch=amd64 ;; aarch64|arm64) arch=arm64 ;; *) echo "unsupported machine $(uname -m)"; exit 1 ;; esac
mkdir -p "$HOME/.local/bin"
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
if [ "$os" = "Linux" ]; then
  dest="${XDG_DATA_HOME:-$HOME/.local/share}/taskmaster/runtimes/ollama"
  rm -rf "$dest" && mkdir -p "$dest"
  if command -v zstd >/dev/null 2>&1; then
    echo "Downloading Ollama for linux-$arch (.tar.zst)..."
    curl -fL --progress-bar "https://ollama.com/download/ollama-linux-$arch.tar.zst" -o "$tmp/ollama.tar.zst"
    zstd -dc "$tmp/ollama.tar.zst" | tar -xf - -C "$dest"
  else
    echo "Downloading Ollama for linux-$arch (.tgz)..."
    curl -fL --progress-bar "https://ollama.com/download/ollama-linux-$arch.tgz" -o "$tmp/ollama.tgz"
    tar -xzf "$tmp/ollama.tgz" -C "$dest"
  fi
  if [ -x "$dest/bin/ollama" ]; then
    ln -sf "$dest/bin/ollama" "$HOME/.local/bin/ollama"
  elif [ -x "$dest/ollama" ]; then
    ln -sf "$dest/ollama" "$HOME/.local/bin/ollama"
  else
    echo "ollama binary not found in archive"
    exit 1
  fi
elif [ "$os" = "Darwin" ]; then
  echo "Downloading Ollama for macOS..."
  curl -fL --progress-bar "https://ollama.com/download/Ollama-darwin.zip" -o "$tmp/Ollama-darwin.zip"
  mkdir -p "$HOME/Applications"
  rm -rf "$HOME/Applications/Ollama.app"
  if command -v ditto >/dev/null 2>&1; then
    ditto -xk "$tmp/Ollama-darwin.zip" "$HOME/Applications"
  else
    unzip -oq "$tmp/Ollama-darwin.zip" -d "$HOME/Applications"
  fi
  ln -sf "$HOME/Applications/Ollama.app/Contents/Resources/ollama" "$HOME/.local/bin/ollama"
  open -gj "$HOME/Applications/Ollama.app" >/dev/null 2>&1 || true
else
  echo "unsupported system $os"
  exit 1
fi
if ! curl -fsS --max-time 2 http://127.0.0.1:11434/api/version >/dev/null 2>&1; then
  echo "Starting Ollama server..."
  nohup "$HOME/.local/bin/ollama" serve >/dev/null 2>&1 </dev/null &
fi
i=0
while [ "$i" -lt 40 ]; do
  if curl -fsS --max-time 2 http://127.0.0.1:11434/api/version >/dev/null 2>&1; then
    echo "Ollama is ready."
    exit 0
  fi
  sleep 0.5
  i=$((i + 1))
done
echo "Ollama did not answer on http://127.0.0.1:11434 within 20s"
exit 1"#;

const OLLAMA_START_WIN: &str = r#"$ErrorActionPreference = 'Stop'
try {
    Invoke-WebRequest -UseBasicParsing -Uri 'http://127.0.0.1:11434/api/version' -TimeoutSec 2 | Out-Null
    Write-Output 'Ollama is already running.'
    exit 0
} catch {}
$exe = (Get-Command ollama.exe -ErrorAction SilentlyContinue | Select-Object -ExpandProperty Source -First 1)
if (-not $exe) { $exe = Join-Path $env:LOCALAPPDATA 'Programs\Ollama\ollama.exe' }
Write-Output 'Starting Ollama server...'
Start-Process -FilePath $exe -ArgumentList 'serve' -WindowStyle Hidden
for ($i = 0; $i -lt 40; $i++) {
    Start-Sleep -Milliseconds 500
    try {
        Invoke-WebRequest -UseBasicParsing -Uri 'http://127.0.0.1:11434/api/version' -TimeoutSec 2 | Out-Null
        Write-Output 'Ollama is ready.'
        exit 0
    } catch {}
}
throw 'Ollama did not answer on http://127.0.0.1:11434 within 20s'"#;

const OLLAMA_INSTALL_WIN: &str = r#"$ErrorActionPreference = 'Stop'
$exe = Join-Path $env:TEMP 'OllamaSetup.exe'
Write-Output 'Downloading Ollama installer...'
Invoke-WebRequest -UseBasicParsing -Uri 'https://ollama.com/download/OllamaSetup.exe' -OutFile $exe
try {
    Write-Output 'Installing Ollama...'
    Start-Process -Wait -FilePath $exe -ArgumentList '/SP-','/VERYSILENT','/NORESTART'
} finally {
    Remove-Item -Force $exe -ErrorAction SilentlyContinue
}
$ready = $false
try {
    Invoke-WebRequest -UseBasicParsing -Uri 'http://127.0.0.1:11434/api/version' -TimeoutSec 2 | Out-Null
    $ready = $true
} catch {}
if (-not $ready) {
    $bin = Join-Path $env:LOCALAPPDATA 'Programs\Ollama\ollama.exe'
    if (-not (Test-Path $bin)) {
        $bin = (Get-Command ollama.exe -ErrorAction SilentlyContinue | Select-Object -ExpandProperty Source -First 1)
    }
    if ($bin) {
        Write-Output 'Starting Ollama server...'
        Start-Process -FilePath $bin -ArgumentList 'serve' -WindowStyle Hidden
    }
    for ($i = 0; $i -lt 40; $i++) {
        Start-Sleep -Milliseconds 500
        try {
            Invoke-WebRequest -UseBasicParsing -Uri 'http://127.0.0.1:11434/api/version' -TimeoutSec 2 | Out-Null
            $ready = $true
            break
        } catch {}
    }
}
if (-not $ready) { throw 'Ollama did not answer on http://127.0.0.1:11434 within 20s' }
Write-Output 'Ollama is ready.'"#;

pub const RUNTIMES: [Runtime; 3] = [
    Runtime {
        id: "node",
        name: "Node.js",
        binary: "node",
        version_args: &["--version"],
        install: NODE_INSTALL,
        install_win: NODE_INSTALL_WIN,
        used_for: "JavaScript builds, dev servers, npx MCP servers",
    },
    Runtime {
        id: "bun",
        name: "Bun",
        binary: "bun",
        version_args: &["--version"],
        install: "curl -fsSL https://bun.sh/install | bash",
        install_win: "irm https://bun.sh/install.ps1 | iex",
        used_for: "Bun projects and skills that call bun",
    },
    Runtime {
        id: "python",
        name: "Python",
        binary: "python3",
        version_args: &["--version"],
        install: "set -eu\ncommand -v uv >/dev/null || curl -LsSf https://astral.sh/uv/install.sh | sh\n\"$(command -v uv || echo \"$HOME/.local/bin/uv\")\" python install --default",
        install_win: PYTHON_INSTALL_WIN,
        used_for: "Python projects, ruff, skills with Python scripts",
    },
];

pub fn runtime(id: &str) -> Option<&'static Runtime> {
    RUNTIMES.iter().find(|r| r.id == id)
}

/// Whether Taskmaster can install or start this provider in one click.
pub fn can_install_provider(id: &str) -> bool {
    matches!(id, "claude" | "agy" | "grok" | "codex" | "opencode" | "ollama")
}

/// The steps that carry out `action` for the provider `id`. `None` for an unknown
/// provider, or an action that does not apply in this state (updating what is missing).
pub fn provider_steps(id: &str, action: Action) -> Option<Vec<Step>> {
    if id == "ollama" {
        return match action {
            Action::Install => {
                let (label, script) = if resolve_binary("ollama").is_ok() {
                    ("Starting Ollama", if cfg!(windows) { OLLAMA_START_WIN } else { OLLAMA_START_UNIX })
                } else {
                    ("Installing Ollama", if cfg!(windows) { OLLAMA_INSTALL_WIN } else { OLLAMA_INSTALL_UNIX })
                };
                Some(vec![
                    Step::script(label, script),
                    Step::cli("Checking the install", "ollama", &["--version"], false),
                ])
            }
            Action::Update => {
                let script = if cfg!(windows) { OLLAMA_INSTALL_WIN } else { OLLAMA_INSTALL_UNIX };
                Some(vec![
                    Step::script("Updating Ollama", script),
                    Step::cli("Checking the install", "ollama", &["--version"], false),
                ])
            }
            Action::Login => None,
        };
    }
    let spec = spec(id)?;
    let installed = resolve_binary(spec.binary).is_ok();
    Some(match action {
        Action::Install => {
            let mut steps: Vec<Step> = spec
                .needs_for_platform()
                .iter()
                .filter_map(|need| runtime(need))
                .filter(|rt| resolve_binary(rt.binary).is_err())
                .map(|rt| Step::script(&format!("Installing {}", rt.name), rt.install_for_platform()))
                .collect();
            steps.push(Step::script(&format!("Installing {}", spec.name), spec.install_for_platform()));
            steps.push(Step::cli("Checking the install", spec.binary, spec.version, false));
            steps
        }
        Action::Update if installed => {
            vec![Step::cli(&format!("Updating {}", spec.name), spec.binary, spec.update, true), Step::cli("Checking the version", spec.binary, spec.version, false)]
        }
        Action::Login if installed => vec![Step::cli(&format!("Signing in to {}", spec.name), spec.binary, spec.login_args, true)],
        Action::Update | Action::Login => return None,
    })
}

/// The steps that install a runtime. `None` for an unknown one.
pub fn runtime_steps(id: &str) -> Option<Vec<Step>> {
    let rt = runtime(id)?;
    Some(vec![Step::script(&format!("Installing {}", rt.name), rt.install_for_platform()), Step::cli("Checking the install", rt.binary, rt.version_args, false)])
}

/// The current user's home directory on Linux, macOS, and Windows.
pub fn home_dir() -> Option<PathBuf> {
    if let Some(home) = std::env::var_os("HOME").filter(|v| !v.is_empty()) {
        return Some(PathBuf::from(home));
    }
    if let Some(profile) = std::env::var_os("USERPROFILE").filter(|v| !v.is_empty()) {
        return Some(PathBuf::from(profile));
    }
    let drive = std::env::var_os("HOMEDRIVE").filter(|v| !v.is_empty())?;
    let path = std::env::var_os("HOMEPATH").filter(|v| !v.is_empty())?;
    let mut full = drive;
    full.push(path);
    Some(PathBuf::from(full))
}

/// Where installers put programs. A job runs with these in front of `PATH`, so a step can
/// use what an earlier one installed.
pub fn install_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if cfg!(windows) {
        if let Some(home) = home_dir() {
            for parts in [
                [".local", "bin"],
                [".claude", "bin"],
                [".codex", "bin"],
                [".grok", "bin"],
                [".opencode", "bin"],
                [".bun", "bin"],
                [".cargo", "bin"],
            ] {
                dirs.push(home.join(parts[0]).join(parts[1]));
            }
        }
        if let Some(local) = std::env::var_os("LOCALAPPDATA").filter(|v| !v.is_empty()).map(PathBuf::from) {
            dirs.push(local.join("agy").join("bin"));
            dirs.push(local.join("Programs").join("Ollama"));
            dirs.push(local.join("Programs").join("nodejs"));
            dirs.push(local.join("taskmaster").join("runtimes").join("node"));
        }
        if let Some(roaming) = std::env::var_os("APPDATA").filter(|v| !v.is_empty()).map(PathBuf::from) {
            dirs.push(roaming.join("npm"));
        }
    } else {
        if let Some(home) = home_dir() {
            for parts in [
                [".local", "bin"],
                [".claude", "bin"],
                [".bun", "bin"],
                [".opencode", "bin"],
                [".grok", "bin"],
                [".codex", "bin"],
                [".npm-global", "bin"],
                [".cargo", "bin"],
            ] {
                dirs.push(home.join(parts[0]).join(parts[1]));
            }
            let xdg_data = std::env::var_os("XDG_DATA_HOME")
                .filter(|v| !v.is_empty())
                .map(PathBuf::from)
                .unwrap_or_else(|| home.join(".local").join("share"));
            dirs.push(xdg_data.join("taskmaster").join("runtimes").join("ollama").join("bin"));
            dirs.push(home.join("Applications").join("Ollama.app").join("Contents").join("Resources"));
        }
        dirs.push(PathBuf::from("/Applications/Ollama.app/Contents/Resources"));
        dirs.push(PathBuf::from("/opt/homebrew/bin"));
        dirs.push(PathBuf::from("/usr/local/bin"));
    }
    dirs
}

/// `PATH` for a job: the install directories, then the daemon's own.
pub fn job_path() -> std::ffi::OsString {
    let current = std::env::var_os("PATH").unwrap_or_default();
    let dirs = install_dirs().into_iter().chain(std::env::split_paths(&current));
    std::env::join_paths(dirs).unwrap_or(current)
}

/// One provider's install, version, sign-in and update state.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct ProviderStatus {
    pub id: String,
    pub name: String,
    pub installed: bool,
    pub can_install: bool,
    pub path: Option<String>,
    pub version: Option<String>,
    /// `None` when the CLI cannot say without starting a session.
    pub signed_in: Option<bool>,
    pub account: Option<String>,
    pub latest: Option<String>,
    pub update_available: Option<bool>,
    /// Runtimes its installer needs that are missing.
    pub missing_runtimes: Vec<String>,
    /// What could not be read, one line each.
    pub notes: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct RuntimeStatus {
    pub id: String,
    pub name: String,
    pub installed: bool,
    pub version: Option<String>,
    pub used_for: String,
}

struct RuntimeCacheSlot {
    at: Instant,
    runtimes: Vec<RuntimeStatus>,
    refreshing: bool,
}

struct RuntimeCacheState {
    slot: Option<RuntimeCacheSlot>,
    generation: u64,
}

fn runtime_cache() -> &'static Mutex<RuntimeCacheState> {
    static CACHE: OnceLock<Mutex<RuntimeCacheState>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(RuntimeCacheState { slot: None, generation: 0 }))
}

/// Drop the cached runtime versions, after a runtime install starts or finishes.
pub fn forget_runtime_statuses() {
    let mut guard = runtime_cache().lock().unwrap();
    guard.generation = guard.generation.wrapping_add(1);
    guard.slot = None;
}

async fn probe_runtime_statuses() -> Vec<RuntimeStatus> {
    async fn one(rt: &Runtime) -> RuntimeStatus {
        let found = resolve_binary(rt.binary).ok();
        let version = match &found {
            Some(path) => probe(&path.display().to_string(), rt.version_args).await.ok().and_then(|text| parse_version(&text)),
            None => None,
        };
        RuntimeStatus { id: rt.id.into(), name: rt.name.into(), installed: found.is_some(), version, used_for: rt.used_for.into() }
    }
    let (a, b, c) = tokio::join!(one(&RUNTIMES[0]), one(&RUNTIMES[1]), one(&RUNTIMES[2]));
    vec![a, b, c]
}

pub async fn runtime_statuses() -> Vec<RuntimeStatus> {
    runtime_statuses_opt(false).await
}

pub async fn runtime_statuses_fresh() -> Vec<RuntimeStatus> {
    runtime_statuses_opt(true).await
}

async fn runtime_statuses_opt(fresh: bool) -> Vec<RuntimeStatus> {
    let (cached, my_gen) = {
        let mut guard = runtime_cache().lock().unwrap();
        let epoch = guard.generation;
        if fresh {
            (None, epoch)
        } else {
            match guard.slot.as_mut() {
                Some(slot) if slot.at.elapsed() < RUNTIME_FRESH => return slot.runtimes.clone(),
                Some(slot) if slot.at.elapsed() < RUNTIME_KEEP => {
                    let start = !slot.refreshing;
                    slot.refreshing = true;
                    (Some((slot.runtimes.clone(), start)), epoch)
                }
                _ => (None, epoch),
            }
        }
    };
    if let Some((stale, start)) = cached {
        if start {
            tokio::spawn(async move {
                let fresh_vals = probe_runtime_statuses().await;
                let mut guard = runtime_cache().lock().unwrap();
                if guard.generation == my_gen {
                    guard.slot = Some(RuntimeCacheSlot {
                        at: Instant::now(),
                        runtimes: fresh_vals,
                        refreshing: false,
                    });
                }
            });
        }
        return stale;
    }
    let fresh_vals = probe_runtime_statuses().await;
    let mut guard = runtime_cache().lock().unwrap();
    if guard.generation == my_gen {
        guard.slot = Some(RuntimeCacheSlot {
            at: Instant::now(),
            runtimes: fresh_vals.clone(),
            refreshing: false,
        });
    }
    fresh_vals
}

struct StatusSlot {
    at: Instant,
    status: ProviderStatus,
    refreshing: bool,
}

#[derive(Default)]
struct StatusCacheInner {
    slots: HashMap<String, StatusSlot>,
    generations: HashMap<String, u64>,
}

/// Per-engine status cache: serves fresh entries in O(1), serves stale entries immediately
/// while refreshing in the background, preserves last known sign-in on probe timeout, and
/// uses per-key generations so `forget()` cancels any in-flight write-back.
#[derive(Clone, Default)]
pub struct StatusCache {
    inner: Arc<Mutex<StatusCacheInner>>,
}

fn preserve_known_sign_in(prev: Option<&ProviderStatus>, next: &mut ProviderStatus) {
    if next.installed
        && next.signed_in.is_none()
        && let Some(old) = prev
        && old.installed
        && old.signed_in.is_some()
    {
        next.signed_in = old.signed_in;
        if next.account.is_none() {
            next.account = old.account.clone();
        }
    }
}

impl StatusCache {
    /// Get one provider's status, serving a cached or stale entry immediately and refreshing
    /// stale entries behind the reply using `fetch`. When `bypass_cache` is true, always probes
    /// now while still preserving last known sign-in on a timed-out probe.
    pub async fn get_with<F, Fut>(&self, id: &str, fetch: F) -> ProviderStatus
    where
        F: Fn(String) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = ProviderStatus> + Send + 'static,
    {
        self.get_with_opt(id, false, fetch).await
    }

    pub async fn get_fresh_with<F, Fut>(&self, id: &str, fetch: F) -> ProviderStatus
    where
        F: Fn(String) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = ProviderStatus> + Send + 'static,
    {
        self.get_with_opt(id, true, fetch).await
    }

    async fn get_with_opt<F, Fut>(&self, id: &str, bypass_cache: bool, fetch: F) -> ProviderStatus
    where
        F: Fn(String) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = ProviderStatus> + Send + 'static,
    {
        let (cached, my_gen) = {
            let mut inner = self.inner.lock().unwrap();
            let epoch = *inner.generations.get(id).unwrap_or(&0);
            if bypass_cache {
                (None, epoch)
            } else {
                match inner.slots.get_mut(id) {
                    Some(slot) if slot.at.elapsed() < STATUS_FRESH => return slot.status.clone(),
                    Some(slot) if slot.at.elapsed() < STATUS_KEEP => {
                        let start = !slot.refreshing;
                        slot.refreshing = true;
                        (Some((slot.status.clone(), start)), epoch)
                    }
                    _ => (None, epoch),
                }
            }
        };
        if let Some((stale, start)) = cached {
            if start {
                let me = self.clone();
                let key = id.to_string();
                tokio::spawn(async move {
                    let mut fresh = fetch(key.clone()).await;
                    let mut inner = me.inner.lock().unwrap();
                    let cur_gen = *inner.generations.get(&key).unwrap_or(&0);
                    if cur_gen == my_gen {
                        let prev = inner.slots.get(&key).map(|s| &s.status);
                        preserve_known_sign_in(prev, &mut fresh);
                        inner.slots.insert(
                            key,
                            StatusSlot { at: Instant::now(), status: fresh, refreshing: false },
                        );
                    }
                });
            }
            return stale;
        }
        let mut fresh = fetch(id.to_string()).await;
        let mut inner = self.inner.lock().unwrap();
        let cur_gen = *inner.generations.get(id).unwrap_or(&0);
        if cur_gen == my_gen {
            let prev = inner.slots.get(id).map(|s| &s.status);
            preserve_known_sign_in(prev, &mut fresh);
            inner.slots.insert(
                id.to_string(),
                StatusSlot { at: Instant::now(), status: fresh.clone(), refreshing: false },
            );
        }
        fresh
    }

    pub fn forget(&self, id: &str) {
        let mut inner = self.inner.lock().unwrap();
        let entry = inner.generations.entry(id.to_string()).or_insert(0);
        *entry = entry.wrapping_add(1);
        inner.slots.remove(id);
    }

    #[cfg(test)]
    fn put(&self, status: ProviderStatus, age: Duration) {
        let at = Instant::now().checked_sub(age).unwrap_or_else(Instant::now);
        self.inner
            .lock()
            .unwrap()
            .slots
            .insert(status.id.clone(), StatusSlot { at, status, refreshing: false });
    }
}

fn global_status_cache() -> &'static StatusCache {
    static CACHE: OnceLock<StatusCache> = OnceLock::new();
    CACHE.get_or_init(StatusCache::default)
}

/// Drop cached status (and latest version) for one provider after install, update, sign-in, or key change.
pub fn forget_provider_status(id: &str) {
    let canonical = crate::canonical_name(id);
    global_status_cache().forget(id);
    global_status_cache().forget(canonical);
    latest_cache().lock().unwrap().remove(canonical);
}

pub async fn cached_provider_status(id: &str) -> ProviderStatus {
    global_status_cache()
        .get_with(id, |key| async move { provider_status(&key).await })
        .await
}

pub async fn fresh_provider_status(id: &str) -> ProviderStatus {
    global_status_cache()
        .get_fresh_with(id, |key| async move { provider_status(&key).await })
        .await
}

pub async fn provider_statuses() -> Vec<ProviderStatus> {
    let ids = crate::HARNESSES;
    let local = crate::LOCAL_PROVIDERS;
    // Frequency x cardinality: 1 /api/setup call x 9 engines; O(1) warm cache hit, 2s cold cap.
    let (a, b, c, d, e, f, l0, l1, l2) = tokio::join!(
        cached_provider_status(ids[0]),
        cached_provider_status(ids[1]),
        cached_provider_status(ids[2]),
        cached_provider_status(ids[3]),
        cached_provider_status(ids[4]),
        cached_provider_status(ids[5]),
        cached_provider_status(local[0]),
        cached_provider_status(local[1]),
        cached_provider_status(local[2]),
    );
    vec![a, b, c, d, e, f, l0, l1, l2]
}

/// Bypass the status cache and probe every engine now (used by "Check again").
pub async fn provider_statuses_fresh() -> Vec<ProviderStatus> {
    let ids = crate::HARNESSES;
    let local = crate::LOCAL_PROVIDERS;
    let (a, b, c, d, e, f, l0, l1, l2) = tokio::join!(
        fresh_provider_status(ids[0]),
        fresh_provider_status(ids[1]),
        fresh_provider_status(ids[2]),
        fresh_provider_status(ids[3]),
        fresh_provider_status(ids[4]),
        fresh_provider_status(ids[5]),
        fresh_provider_status(local[0]),
        fresh_provider_status(local[1]),
        fresh_provider_status(local[2]),
    );
    vec![a, b, c, d, e, f, l0, l1, l2]
}

async fn local_server_status(id: &str) -> ProviderStatus {
    let profile = crate::native_agent::all_profiles()
        .into_iter()
        .find(|p| p.id == id);
    let (name, base_url) = match profile {
        Some(p) => (p.name, p.base_url),
        None => (id.to_string(), String::new()),
    };
    let mut status = ProviderStatus {
        id: id.into(),
        name,
        can_install: can_install_provider(id),
        ..Default::default()
    };
    if base_url.is_empty() {
        return status;
    }
    let id_owned = id.to_string();
    let base_owned = base_url.clone();
    let probed = tokio::task::spawn_blocking(move || probe_local_server(&id_owned, &base_owned))
        .await
        .ok()
        .flatten();
    if let Some((version, display_base)) = probed {
        status.installed = true;
        status.version = Some(version);
        status.signed_in = Some(true);
        status.account = Some(format!("Local ({display_base})"));
    }
    status
}

/// Fast local HTTP probe (300ms connect, 1.5s read) returning `(version, display_url)` when
/// a real LLM server answers with the expected JSON shape (never an arbitrary HTML 200).
fn probe_local_server(id: &str, base_url: &str) -> Option<(String, String)> {
    let agent = ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_millis(300))
        .timeout(Duration::from_millis(1500))
        .build();
    let trimmed = base_url.trim_end_matches('/');
    if id == "ollama" {
        let root = trimmed.strip_suffix("/v1").unwrap_or(trimmed);
        if let Ok(resp) = agent.get(&format!("{root}/api/version")).call()
            && let Ok(val) = resp.into_json::<Value>()
            && let Some(ver) = val.get("version").and_then(Value::as_str).filter(|s| !s.trim().is_empty())
        {
            return Some((ver.to_string(), root.to_string()));
        }
        if let Ok(resp) = agent.get(&format!("{root}/api/tags")).call()
            && let Ok(val) = resp.into_json::<Value>()
            && val.get("models").and_then(Value::as_array).is_some()
        {
            return Some(("local".into(), root.to_string()));
        }
        return None;
    }
    if let Ok(resp) = agent.get(&format!("{trimmed}/models")).call()
        && let Ok(val) = resp.into_json::<Value>()
        && val.get("data").and_then(Value::as_array).is_some()
    {
        return Some(("local".into(), trimmed.to_string()));
    }
    None
}

pub async fn provider_status(id: &str) -> ProviderStatus {
    if crate::is_local_provider(id) {
        return local_server_status(id).await;
    }
    let Some(spec) = spec(id) else {
        return ProviderStatus { id: id.into(), name: id.into(), notes: vec![format!("unknown harness `{id}`")], ..Default::default() };
    };
    let mut status = ProviderStatus {
        id: spec.id.into(),
        name: spec.name.into(),
        can_install: can_install_provider(spec.id),
        ..Default::default()
    };
    if spec.id == "openrouter" {
        let has_key = crate::openrouter::has_api_key();
        status.installed = true;
        status.version = Some("api".into());
        status.signed_in = Some(has_key);
        status.account = has_key.then(|| "API key configured".into());
        return status;
    }
    status.missing_runtimes = spec
        .needs_for_platform()
        .iter()
        .filter_map(|n| runtime(n))
        .filter(|rt| resolve_binary(rt.binary).is_err())
        .map(|rt| rt.id.to_string())
        .collect();
    let Ok(path) = resolve_binary(spec.binary) else { return status };
    let program = path.display().to_string();
    status.installed = true;
    status.path = Some(program.clone());
    let (version, auth, latest) = tokio::join!(probe(&program, spec.version), auth_status(spec, &program), latest_version(spec, &program));
    match version {
        Ok(text) => status.version = parse_version(&text),
        Err(err) => status.notes.push(format!("version: {err}")),
    }
    match auth {
        Ok(auth) => {
            status.signed_in = auth.signed_in;
            status.account = auth.account;
        }
        Err(err) => status.notes.push(format!("sign-in: {err}")),
    }
    match latest {
        Ok(latest) => status.latest = latest,
        Err(err) => status.notes.push(format!("latest version: {err}")),
    }
    if let (Some(have), Some(latest)) = (&status.version, &status.latest) {
        status.update_available = Some(newer(latest, have));
    }
    status
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Auth {
    pub signed_in: Option<bool>,
    pub account: Option<String>,
}

/// How each CLI says whether it is signed in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuthProbe {
    /// `claude auth status`: JSON with `loggedIn` and `email`.
    ClaudeJson,
    /// `codex login status`: `Logged in using ...` or `Not logged in`.
    CodexText,
    /// `grok models` opens with `You are logged in with <site>.`
    GrokModels,
    /// `opencode auth list`: one line per stored credential.
    OpencodeList,
    /// `agy models` lists models only for a signed-in user.
    ListsModels,
    /// OpenRouter uses an API key (`OPENROUTER_API_KEY` or `~/.taskmaster/openrouter.key`).
    OpenRouterKey,
}

async fn auth_status(spec: &Provider, program: &str) -> anyhow::Result<Auth> {
    if spec.auth == AuthProbe::OpenRouterKey {
        let base = crate::openrouter::load_base_url();
        let is_local = crate::openrouter::is_local_endpoint(&base);
        let has_key = crate::openrouter::has_api_key();
        return Ok(Auth {
            signed_in: Some(has_key),
            account: has_key.then(|| if is_local { format!("Local ({base})") } else { "API key configured".into() }),
        });
    }
    let text = probe_any(program, spec.status).await;
    Ok(match spec.auth {
        AuthProbe::ClaudeJson => parse_claude_auth(&text?),
        AuthProbe::CodexText => parse_codex_auth(&text?),
        AuthProbe::GrokModels => parse_grok_auth(&text?),
        AuthProbe::OpencodeList => parse_opencode_auth(&text?),
        AuthProbe::ListsModels => match text {
            Ok(text) if text.lines().any(|l| l.contains('\t')) => Auth { signed_in: Some(true), account: None },
            Ok(_) => Auth { signed_in: Some(false), account: None },
            // A timed-out or failed probe is "status not known", never "signed out".
            Err(err) => return Err(err),
        },
        AuthProbe::OpenRouterKey => unreachable!(),
    })
}

pub fn parse_claude_auth(text: &str) -> Auth {
    let Some(value) = json_in(text) else { return Auth::default() };
    let signed_in = value.get("loggedIn").and_then(Value::as_bool);
    let account = value
        .get("email")
        .and_then(Value::as_str)
        .map(str::to_string)
        .or_else(|| value.get("orgName").and_then(Value::as_str).map(str::to_string))
        .filter(|_| signed_in == Some(true));
    let plan = value.get("subscriptionType").and_then(Value::as_str);
    let account = match (account, plan) {
        (Some(who), Some(plan)) => Some(format!("{who} ({plan})")),
        (who, _) => who,
    };
    Auth { signed_in, account }
}

pub fn parse_codex_auth(text: &str) -> Auth {
    let line = text.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("");
    let lower = line.to_ascii_lowercase();
    if lower.starts_with("not logged in") {
        return Auth { signed_in: Some(false), account: None };
    }
    if let Some(how) = line.strip_prefix("Logged in using ") {
        return Auth { signed_in: Some(true), account: Some(how.trim().to_string()) };
    }
    if lower.starts_with("logged in") {
        return Auth { signed_in: Some(true), account: None };
    }
    Auth::default()
}

pub fn parse_grok_auth(text: &str) -> Auth {
    for line in text.lines().map(str::trim) {
        if let Some(rest) = line.strip_prefix("You are logged in with ") {
            return Auth { signed_in: Some(true), account: Some(rest.trim_end_matches('.').to_string()) };
        }
        let lower = line.to_ascii_lowercase();
        if lower.contains("not logged in") || lower.contains("grok login") {
            return Auth { signed_in: Some(false), account: None };
        }
    }
    Auth::default()
}

/// `opencode auth list`: a header, then a line per stored credential such as
/// `●  Anthropic oauth`, and a count line.
pub fn parse_opencode_auth(text: &str) -> Auth {
    let lower = text.to_ascii_lowercase();
    if lower.contains("no authenticated") || lower.contains("no credentials") || lower.contains(" 0 credentials") {
        return Auth { signed_in: Some(false), account: None };
    }
    let mut names = Vec::new();
    for line in text.lines() {
        let line = line.trim().trim_start_matches(['┌', '│', '└', '●', '○', '◇', '◆', '*', '-']).trim();
        let lower = line.to_ascii_lowercase();
        if line.is_empty() || lower.starts_with("credentials") || lower.contains("environment") || lower.ends_with("credentials") || lower.contains("~/") {
            continue;
        }
        if let Some(name) = line.split_whitespace().next()
            && name.chars().next().is_some_and(|c| c.is_ascii_uppercase())
        {
            names.push(name.to_string());
        }
    }
    if names.is_empty() {
        return Auth { signed_in: Some(false), account: None };
    }
    names.dedup();
    Auth { signed_in: Some(true), account: Some(names.join(", ")) }
}

/// Where the newest published version is read from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Latest {
    Npm(&'static str),
    /// `grok update --check --json`.
    GrokCheck,
    Unknown,
}

const LATEST_TTL: Duration = Duration::from_secs(600);

/// The newest version of each provider, and when it was read.
type LatestCache = std::sync::Mutex<std::collections::HashMap<&'static str, (std::time::Instant, Option<String>)>>;

fn latest_cache() -> &'static LatestCache {
    static CACHE: std::sync::OnceLock<LatestCache> = std::sync::OnceLock::new();
    CACHE.get_or_init(Default::default)
}

/// Forget the cached newest versions, after an update.
pub fn forget_latest() {
    latest_cache().lock().unwrap().clear();
}

async fn latest_version(spec: &Provider, program: &str) -> anyhow::Result<Option<String>> {
    if let Some((at, value)) = latest_cache().lock().unwrap().get(spec.id)
        && at.elapsed() < LATEST_TTL
    {
        return Ok(value.clone());
    }
    let value = match spec.latest {
        Latest::Npm(package) => {
            let url = format!("https://registry.npmjs.org/{package}/latest");
            let text = tokio::task::spawn_blocking(move || {
                let agent = ureq::AgentBuilder::new()
                    .timeout_connect(Duration::from_secs(2))
                    .timeout(Duration::from_secs(2))
                    .build();
                let resp = agent.get(&url).call().map_err(|err| anyhow::anyhow!("{err}"))?;
                resp.into_string().map_err(|err| anyhow::anyhow!("{err}"))
            })
            .await
            .map_err(|err| anyhow::anyhow!("{err}"))??;
            json_in(&text).and_then(|v| v.get("version").and_then(Value::as_str).map(str::to_string))
        }
        Latest::GrokCheck => {
            let text = probe(program, &["update", "--check", "--json"]).await?;
            json_in(&text).and_then(|v| v.get("latestVersion").and_then(Value::as_str).map(str::to_string))
        }
        Latest::Unknown => None,
    };
    latest_cache().lock().unwrap().insert(spec.id, (std::time::Instant::now(), value.clone()));
    Ok(value)
}

/// The first `x.y.z` in a version line: `2.1.325 (Claude Code)`, `codex-cli 0.169.0`, `v24.11.0`.
pub fn parse_version(text: &str) -> Option<String> {
    for word in text.split(|c: char| c.is_whitespace() || c == '(' || c == ')' || c == ',') {
        let word = word.trim_start_matches('v');
        let core: String = word.chars().take_while(|c| c.is_ascii_digit() || *c == '.').collect();
        if core.split('.').filter(|p| !p.is_empty()).count() >= 2 && core.chars().next().is_some_and(|c| c.is_ascii_digit()) {
            return Some(core.trim_end_matches('.').to_string());
        }
    }
    None
}

/// Whether `latest` is a later dotted version than `have`.
pub fn newer(latest: &str, have: &str) -> bool {
    let parts = |v: &str| -> Vec<u64> { v.split(['.', '-', '+']).map_while(|p| p.parse().ok()).collect() };
    let (a, b) = (parts(latest), parts(have));
    for i in 0..a.len().max(b.len()) {
        let (x, y) = (a.get(i).copied().unwrap_or(0), b.get(i).copied().unwrap_or(0));
        if x != y {
            return x > y;
        }
    }
    false
}

fn json_in(text: &str) -> Option<Value> {
    let text = text.trim();
    serde_json::from_str(text).ok().or_else(|| {
        let (start, end) = (text.find('{')?, text.rfind('}')?);
        serde_json::from_str(&text[start..=end]).ok()
    })
}

/// Run a short read-only command and return its output when it succeeds.
async fn probe(program: &str, args: &[&str]) -> anyhow::Result<String> {
    let text = run_probe(program, args).await?;
    match text {
        (true, out) => Ok(out),
        (false, out) => anyhow::bail!("{}", out.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("it failed").chars().take(160).collect::<String>()),
    }
}

/// Like [`probe`], but a failing command's output is still returned: `codex login status`
/// exits 1 when signed out.
async fn probe_any(program: &str, args: &[&str]) -> anyhow::Result<String> {
    Ok(run_probe(program, args).await?.1)
}

async fn run_probe(program: &str, args: &[&str]) -> anyhow::Result<(bool, String)> {
    let mut cmd = tokio::process::Command::new(program);
    cmd.args(args).env("PATH", job_path()).env("NO_COLOR", "1").stdin(std::process::Stdio::null()).kill_on_drop(true);
    let output = tokio::time::timeout(PROBE_TIMEOUT, cmd.output())
        .await
        .map_err(|_| anyhow::anyhow!("{program} took longer than {}s", PROBE_TIMEOUT.as_secs()))??;
    let mut text = String::from_utf8_lossy(&output.stdout).into_owned();
    text.push_str(&String::from_utf8_lossy(&output.stderr));
    Ok((output.status.success(), text))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_are_read_from_each_cli_s_own_line() {
        assert_eq!(parse_version("2.1.325 (Claude Code)").as_deref(), Some("2.1.325"));
        assert_eq!(parse_version("codex-cli 0.169.0").as_deref(), Some("0.169.0"));
        assert_eq!(parse_version("grok 1.0.77 (50ca579fa996) [stable]").as_deref(), Some("1.0.77"));
        assert_eq!(parse_version("v24.11.0\n").as_deref(), Some("24.11.0"));
        assert_eq!(parse_version("Python 3.12.3").as_deref(), Some("3.12.3"));
        assert_eq!(parse_version("no version here"), None);
    }

    #[test]
    fn a_later_version_is_an_update() {
        assert!(newer("1.0.88", "1.0.77"));
        assert!(newer("2.0.0", "1.99.99"));
        assert!(newer("1.10.0", "1.9.0"));
        assert!(!newer("1.0.77", "1.0.77"));
        assert!(!newer("1.0.7", "1.0.77"));
    }

    #[test]
    fn claude_names_the_signed_in_account_and_plan() {
        let auth = parse_claude_auth(r#"{"loggedIn": true, "email": "someone@example.com", "subscriptionType": "pro"}"#);
        assert_eq!(auth, Auth { signed_in: Some(true), account: Some("someone@example.com (pro)".into()) });
        let out = parse_claude_auth(r#"{"loggedIn": false, "email": "old@example.com"}"#);
        assert_eq!(out, Auth { signed_in: Some(false), account: None });
        assert_eq!(parse_claude_auth("Not JSON"), Auth::default());
    }

    #[test]
    fn codex_grok_and_opencode_say_it_in_text() {
        assert_eq!(parse_codex_auth("Logged in using ChatGPT\n"), Auth { signed_in: Some(true), account: Some("ChatGPT".into()) });
        assert_eq!(parse_codex_auth("Not logged in\n"), Auth { signed_in: Some(false), account: None });
        assert_eq!(
            parse_grok_auth("You are logged in with grok.com.\nDefault model: x\n"),
            Auth { signed_in: Some(true), account: Some("grok.com".into()) }
        );
        assert_eq!(parse_grok_auth("Error: not logged in. Run `grok login`."), Auth { signed_in: Some(false), account: None });
        let listed = "┌  Credentials ~/.local/share/opencode/auth.json\n│\n●  Anthropic oauth\n│\n●  OpenAI api\n│\n└  2 credentials\n";
        assert_eq!(parse_opencode_auth(listed), Auth { signed_in: Some(true), account: Some("Anthropic, OpenAI".into()) });
        assert_eq!(parse_opencode_auth("┌  Credentials ~/.local/share/opencode/auth.json\n│\n└  0 credentials\n").signed_in, Some(false));
        assert_eq!(parse_opencode_auth("No authenticated integrations\n"), Auth { signed_in: Some(false), account: None });
    }

    #[test]
    fn every_provider_has_steps_for_each_action_and_nothing_else_runs() {
        for id in crate::HARNESSES {
            let install = provider_steps(id, Action::Install).unwrap();
            assert!(install.iter().any(|s| s.label.starts_with("Installing")), "{id}");
            assert_eq!(install.last().unwrap().label, "Checking the install");
        }
        assert!(provider_steps("rm -rf /", Action::Install).is_none());
        assert!(Action::parse("exec").is_none());
        assert!(runtime_steps("perl").is_none());
        for rt in &RUNTIMES {
            assert_eq!(runtime_steps(rt.id).unwrap().len(), 2);
        }
    }

    #[test]
    fn node_is_checked_against_its_published_sums() {
        assert!(NODE_INSTALL.contains("SHASUMS256.txt"));
        assert!(NODE_INSTALL.contains("checksum mismatch"));
        assert!(NODE_INSTALL_WIN.contains("SHASUMS256.txt"));
        assert!(NODE_INSTALL_WIN.contains("Get-FileHash"));
    }

    #[test]
    fn a_step_shows_the_command_a_person_would_type() {
        let step = Step::script("x", "curl -fsSL https://example.com | bash");
        assert_eq!(step.command_line(), "curl -fsSL https://example.com | bash");
        let ps = Step {
            label: "x".into(),
            program: r"C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe".into(),
            args: vec![
                "-NoProfile".into(),
                "-NonInteractive".into(),
                "-ExecutionPolicy".into(),
                "Bypass".into(),
                "-Command".into(),
                "irm https://claude.ai/install.ps1 | iex".into(),
            ],
            terminal: false,
        };
        assert_eq!(ps.command_line(), "irm https://claude.ai/install.ps1 | iex");
        let step = Step { label: "x".into(), program: "/home/u/.local/bin/codex".into(), args: vec!["login".into(), "--device-auth".into()], terminal: true };
        assert_eq!(step.command_line(), "codex login --device-auth");
    }

    #[test]
    fn ollama_and_cross_platform_installers_are_configured() {
        let steps = provider_steps("ollama", Action::Install).unwrap();
        assert_eq!(steps.len(), 2);
        assert_eq!(steps.last().unwrap().label, "Checking the install");

        for id in ["claude", "agy", "grok", "codex", "opencode", "ollama"] {
            assert!(can_install_provider(id), "{id} should be one-click installable");
        }
        for id in ["openrouter", "lmstudio", "vllm"] {
            assert!(!can_install_provider(id), "{id} should not be one-click installable");
        }

        for id in crate::HARNESSES {
            let p = spec(id).unwrap();
            assert!(!p.install.is_empty(), "{id} unix install");
            assert!(!p.install_win.is_empty(), "{id} windows install");
        }
    }

    #[tokio::test]
    async fn status_cache_serves_stale_immediately_and_refreshes_in_background() {
        let cache = StatusCache::default();
        let stale = ProviderStatus {
            id: "slow".into(),
            name: "Slow".into(),
            installed: true,
            signed_in: Some(true),
            account: Some("old".into()),
            ..Default::default()
        };
        cache.put(stale, STATUS_FRESH + Duration::from_secs(5));

        let started = Instant::now();
        let got = cache
            .get_with("slow", |id| async move {
                tokio::time::sleep(Duration::from_millis(80)).await;
                ProviderStatus {
                    id,
                    name: "Slow".into(),
                    installed: true,
                    signed_in: Some(true),
                    account: Some("refreshed".into()),
                    ..Default::default()
                }
            })
            .await;
        assert!(started.elapsed() < Duration::from_millis(50), "stale entry must return immediately");
        assert_eq!(got.account.as_deref(), Some("old"));

        tokio::time::sleep(Duration::from_millis(140)).await;
        let updated = cache
            .get_with("slow", |_| async { panic!("fresh cache must not re-probe") })
            .await;
        assert_eq!(updated.account.as_deref(), Some("refreshed"));

        cache.forget("slow");
        let after_forget = cache
            .get_with("slow", |id| async move {
                ProviderStatus { id, name: "Slow".into(), installed: true, signed_in: None, ..Default::default() }
            })
            .await;
        assert_eq!(after_forget.signed_in, None);
    }

    #[tokio::test]
    async fn timed_out_auth_probe_is_unknown_never_signed_out() {
        // `agy` uses `AuthProbe::ListsModels`, which previously returned `Some(false)` on Err.
        let agy_spec = spec("agy").unwrap();
        let err = auth_status(agy_spec, "/nonexistent-binary-that-fails-to-run").await;
        assert!(err.is_err(), "a failed/timed-out probe must return Err so signed_in stays None");
    }

    #[tokio::test]
    async fn forget_during_inflight_refresh_drops_stale_writeback() {
        let cache = StatusCache::default();
        cache.put(
            ProviderStatus {
                id: "claude".into(),
                name: "Claude Code".into(),
                installed: true,
                signed_in: Some(false),
                ..Default::default()
            },
            STATUS_FRESH + Duration::from_secs(5),
        );
        // Trigger background refresh that will resolve with stale "signed out" after 80ms.
        let _ = cache
            .get_with("claude", |id| async move {
                tokio::time::sleep(Duration::from_millis(80)).await;
                ProviderStatus {
                    id,
                    name: "Claude Code".into(),
                    installed: true,
                    signed_in: Some(false),
                    ..Default::default()
                }
            })
            .await;
        // Before the refresh finishes, sign-in completes and forgets the cache.
        tokio::time::sleep(Duration::from_millis(20)).await;
        cache.forget("claude");
        // Wait for the superseded refresh to finish.
        tokio::time::sleep(Duration::from_millis(100)).await;
        // Next lookup must probe fresh (not return the stale signed-out write-back).
        let got = cache
            .get_with("claude", |id| async move {
                ProviderStatus {
                    id,
                    name: "Claude Code".into(),
                    installed: true,
                    signed_in: Some(true),
                    account: Some("alice@example.com".into()),
                    ..Default::default()
                }
            })
            .await;
        assert_eq!(got.signed_in, Some(true));
        assert_eq!(got.account.as_deref(), Some("alice@example.com"));
    }

    #[tokio::test]
    async fn timed_out_refresh_preserves_last_known_sign_in_state() {
        let cache = StatusCache::default();
        cache.put(
            ProviderStatus {
                id: "grok".into(),
                name: "Grok Build".into(),
                installed: true,
                signed_in: Some(true),
                account: Some("grok.com".into()),
                ..Default::default()
            },
            STATUS_FRESH + Duration::from_secs(5),
        );
        // Fresh probe times out and reports signed_in: None.
        let got = cache
            .get_fresh_with("grok", |id| async move {
                ProviderStatus {
                    id,
                    name: "Grok Build".into(),
                    installed: true,
                    signed_in: None,
                    notes: vec!["sign-in: grok took longer than 2s".into()],
                    ..Default::default()
                }
            })
            .await;
        assert_eq!(got.signed_in, Some(true), "timed-out probe must keep last known sign-in");
        assert_eq!(got.account.as_deref(), Some("grok.com"));
    }

    #[test]
    fn probe_local_server_rejects_html_dev_server_200() {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let handle = std::thread::spawn(move || {
            if let Ok((mut stream, _)) = listener.accept() {
                let mut buf = [0u8; 512];
                let _ = stream.read(&mut buf);
                let resp = "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: 25\r\n\r\n<html><body>App</body></html>";
                let _ = stream.write_all(resp.as_bytes());
            }
        });
        let url = format!("http://{addr}/v1");
        assert!(probe_local_server("vllm", &url).is_none(), "HTML 200 on /models must not be treated as a local LLM server");
        let _ = handle.join();
    }
}

#!/usr/bin/env bash
# Provision an always-on Oracle Cloud Always-Free ARM64 VM (VM.Standard.A1.Flex, 4 OCPU / 24 GB RAM)
# — or any Ubuntu 22.04/24.04 ARM64/x86_64 VPS — as a private 24/7 Taskmaster daemon host
# reachable from your laptop and the Taskmaster React Native mobile app via Tailscale.
#
# Usage:
#   curl -fsSL https://raw.githubusercontent.com/narensen/Taskmaster/main/deploy/oracle-arm/setup-oracle-vm.sh | bash
#   curl -fsSL https://raw.githubusercontent.com/narensen/Taskmaster/main/deploy/oracle-arm/setup-oracle-vm.sh | bash -s -- --preflight
#   ./setup-oracle-vm.sh --preflight    # safe: checks only, changes nothing
#
# Optional env vars:
#   TASKMASTER_REPO        GitHub repo (default: narensen/Taskmaster)
#   TASKMASTER_VERSION     Release tag or "source" to compile from main (default: latest)
#   TASKMASTER_WORKSPACE   Workspace root folder (default: $HOME/Taskmaster)
#   TASKMASTER_PORT        Daemon port on the Tailscale interface (default: 8737)
#   TAILSCALE_AUTHKEY      Optional Tailscale auth key for unattended login (never printed)
#   TASKMASTER_DEFER_TAILSCALE  Set to 1 to install without interactive Tailscale login
#                          (used by cloud-init; run `sudo tailscale up --ssh` afterwards)
set -euo pipefail

DEFAULT_PORT=8737
REPO="${TASKMASTER_REPO:-narensen/Taskmaster}"
VERSION="${TASKMASTER_VERSION:-latest}"
HOME="${HOME:-}"
USER="${USER:-$(id -un 2>/dev/null || true)}"
WORKSPACE="${TASKMASTER_WORKSPACE:-${HOME:+$HOME/Taskmaster}}"
PORT="${TASKMASTER_PORT:-$DEFAULT_PORT}"
AUTHKEY="${TAILSCALE_AUTHKEY:-}"
# Keep the key out of the environment of every child process (curl | sh installers,
# git, npm, cargo); it is only handed to `tailscale up` at the login step.
unset TAILSCALE_AUTHKEY

PREFLIGHT=0
DEFER_TAILSCALE="${TASKMASTER_DEFER_TAILSCALE:-0}"
FAILS=0
WARNS=0
TAILSCALE_STATE=missing
TAILSCALE_IP=""
TAILSCALE_INVALID=""

usage() {
  cat <<'EOF'
Usage: setup-oracle-vm.sh [--preflight|--check] [--help]

Provisions this Ubuntu ARM64/x86_64 host as a private Tailscale-only Taskmaster
daemon. By default it installs packages, Tailscale, Taskmaster, UFW rules and a
systemd user service.

  --preflight, --check   Read-only checks: validates inputs and the host, then exits.
                         Does not call sudo, apt-get, curl, ufw, systemctl, or write files.
  -h, --help             Show this help.

Environment: TASKMASTER_REPO, TASKMASTER_VERSION, TASKMASTER_WORKSPACE,
TASKMASTER_PORT (default 8737), TAILSCALE_AUTHKEY, TASKMASTER_DEFER_TAILSCALE=1.
EOF
}

while [ "$#" -gt 0 ]; do
  case "$1" in
    --preflight|--check)
      PREFLIGHT=1
      ;;
    -h|--help)
      usage
      exit 0
      ;;
    --)
      shift
      break
      ;;
    *)
      echo "setup-oracle-vm.sh: unknown argument: $1" >&2
      usage >&2
      exit 2
      ;;
  esac
  shift
done

is_truthy() {
  case "${1:-0}" in
    1|true|TRUE|yes|YES|on|ON) return 0 ;;
    0|false|FALSE|no|NO|off|OFF|"") return 1 ;;
    *) return 2 ;;
  esac
}

check_ok() {
  printf '  [ok]   %s\n' "$*"
}

check_warn() {
  printf '  [warn] %s\n' "$*"
  WARNS=$((WARNS + 1))
}

check_fail() {
  printf '  [fail] %s\n' "$*" >&2
  FAILS=$((FAILS + 1))
}

# Tailscale addresses are always IPv4 CGNAT space 100.64.0.0/10.
is_tailscale_ipv4() {
  local ip=$1 a b c d
  [[ $ip =~ ^([0-9]{1,3})\.([0-9]{1,3})\.([0-9]{1,3})\.([0-9]{1,3})$ ]] || return 1
  a=$((10#${BASH_REMATCH[1]}))
  b=$((10#${BASH_REMATCH[2]}))
  c=$((10#${BASH_REMATCH[3]}))
  d=$((10#${BASH_REMATCH[4]}))
  ((a == 100 && b >= 64 && b <= 127 && c <= 255 && d <= 255))
}

detect_tailscale() {
  local out status first
  TAILSCALE_STATE=missing
  TAILSCALE_IP=""
  TAILSCALE_INVALID=""
  if ! command -v tailscale >/dev/null 2>&1; then
    return 0
  fi
  set +e
  out="$(tailscale ip -4 2>/dev/null)"
  status=$?
  set -e
  first=${out%%$'\n'*}
  first=${first//$'\r'/}
  first="${first#"${first%%[![:space:]]*}"}"
  first="${first%"${first##*[![:space:]]}"}"
  if [ -n "$first" ]; then
    if is_tailscale_ipv4 "$first"; then
      TAILSCALE_STATE=valid
      TAILSCALE_IP=$first
    else
      TAILSCALE_STATE=invalid
      TAILSCALE_INVALID=$(printf '%s' "$first" | tr -cd '[:print:]' | cut -c1-64)
    fi
  elif [ "$status" -eq 0 ]; then
    TAILSCALE_STATE=disconnected
  else
    TAILSCALE_STATE=disconnected
  fi
}

validate_config() {
  # Port: unprivileged daemon, so reject privileged and out-of-range values.
  if [[ $PORT =~ ^[1-9][0-9]{3,4}$ ]] && ((PORT >= 1024 && PORT <= 65535)); then
    check_ok "Port: $PORT"
  else
    check_fail "TASKMASTER_PORT must be an integer from 1024 to 65535 (got '$PORT')"
  fi

  if [[ $REPO =~ ^[A-Za-z0-9][A-Za-z0-9_.-]*/[A-Za-z0-9][A-Za-z0-9_.-]*$ && $REPO != *..* ]]; then
    check_ok "Repository: $REPO"
  else
    check_fail "TASKMASTER_REPO must be a GitHub owner/repo pair (got '$REPO')"
  fi

  if [ "$VERSION" = latest ] || [ "$VERSION" = source ] || [[ $VERSION =~ ^[A-Za-z0-9][A-Za-z0-9._+-]*$ ]]; then
    check_ok "Taskmaster version: $VERSION"
  else
    check_fail "TASKMASTER_VERSION must be 'latest', 'source', or a release tag (got '$VERSION')"
  fi

  if [ -z "$WORKSPACE" ] || [[ $WORKSPACE != /* ]]; then
    check_fail "TASKMASTER_WORKSPACE must be an absolute path (got '${WORKSPACE:-<empty>}')"
  elif [[ $WORKSPACE == *$'\n'* || $WORKSPACE == *$'\r'* || $WORKSPACE == *'%'* || $WORKSPACE == *'$'* || $WORKSPACE == *'`'* || $WORKSPACE == *'\\'* || $WORKSPACE == *'"'* || $WORKSPACE == *"'"* ]]; then
    check_fail "TASKMASTER_WORKSPACE contains characters that are unsafe in a systemd unit"
  elif [ -e "$WORKSPACE" ] && [ ! -d "$WORKSPACE" ]; then
    check_fail "TASKMASTER_WORKSPACE exists and is not a directory: $WORKSPACE"
  else
    check_ok "Workspace: $WORKSPACE"
  fi

  if [ -z "$HOME" ] || [[ $HOME != /* ]]; then
    check_fail "HOME must be an absolute path"
  fi
  if [ -z "$USER" ]; then
    check_fail "USER must be set"
  fi

  if [ -n "$AUTHKEY" ]; then
    if [[ $AUTHKEY =~ [[:space:]] || $AUTHKEY == *$'\n'* || $AUTHKEY == *$'\r'* ]]; then
      check_fail "TAILSCALE_AUTHKEY contains whitespace or a line break"
    else
      check_ok "TAILSCALE_AUTHKEY is set (value not shown)"
    fi
  fi

  local defer_status=0
  is_truthy "$DEFER_TAILSCALE" || defer_status=$?
  if [ "$defer_status" -gt 1 ]; then
    check_fail "TASKMASTER_DEFER_TAILSCALE must be 0 or 1"
  else
    if is_truthy "$DEFER_TAILSCALE"; then DEFER_TAILSCALE=1; else DEFER_TAILSCALE=0; fi
    check_ok "Defer interactive Tailscale login: $DEFER_TAILSCALE"
  fi
}

validate_host() {
  local os arch
  os="$(uname -s 2>/dev/null || true)"
  if [ "$os" = Linux ]; then
    check_ok "OS: Linux"
  else
    check_fail "This script supports Linux (found '${os:-unknown}')"
  fi

  arch="$(uname -m 2>/dev/null || true)"
  case "$arch" in
    x86_64|amd64|aarch64|arm64) check_ok "Architecture: $arch" ;;
    *) check_fail "Unsupported architecture: '${arch:-unknown}' (expected x86_64 or aarch64)" ;;
  esac

  if [ -r /etc/os-release ]; then
    # shellcheck disable=SC1091
    ( . /etc/os-release; printf '%s %s\n' "${ID:-}" "${ID_LIKE:-}" ) | grep -Eqi '(^| )(ubuntu|debian|debian-like)' \
      && check_ok "Distribution: Ubuntu/Debian family" \
      || check_warn "Non-Debian distribution detected; the package step assumes apt-get and Ubuntu 22.04/24.04"
  else
    check_warn "/etc/os-release is missing; the package step assumes Ubuntu/Debian"
  fi

  if command -v apt-get >/dev/null 2>&1; then
    check_ok "apt-get available"
  else
    check_fail "apt-get is required"
  fi

  if [ "$(id -u)" -eq 0 ]; then
    check_warn "Running as root installs a root-owned user service; prefer the normal sudo-capable ubuntu user"
  elif command -v sudo >/dev/null 2>&1; then
    check_ok "sudo available"
  else
    check_fail "sudo is required to provision the VM"
  fi

  if command -v systemctl >/dev/null 2>&1; then
    check_ok "systemctl available"
  else
    check_fail "systemd (systemctl) is required for the user service"
  fi

  if command -v git >/dev/null 2>&1; then
    check_ok "git available"
  else
    check_warn "git is not installed yet; the setup step installs it"
  fi

  if [ -e /proc/sys/kernel/apparmor_restrict_unprivileged_userns ] \
    && [ "$(cat /proc/sys/kernel/apparmor_restrict_unprivileged_userns 2>/dev/null || true)" = 1 ] \
    && [ ! -f /etc/apparmor.d/bwrap ]; then
    check_warn "AppArmor restricts unprivileged user namespaces; setup will install the bwrap profile"
  fi
}

validate_tailscale() {
  detect_tailscale
  case "$TAILSCALE_STATE" in
    valid)
      if [ "$PORT" = "$DEFAULT_PORT" ]; then
        check_ok "Tailscale: $TAILSCALE_IP (service uses --tailscale, port $PORT)"
      else
        check_ok "Tailscale: $TAILSCALE_IP (service binds $TAILSCALE_IP:$PORT)"
      fi
      ;;
    invalid)
      check_fail "tailscale ip -4 returned '$TAILSCALE_INVALID', which is not a 100.64.0.0/10 address; refusing to bind loopback or a public interface"
      ;;
    disconnected)
      if [ -n "$AUTHKEY" ]; then
        check_ok "Tailscale is installed but not connected; setup will sign in with TAILSCALE_AUTHKEY"
      elif is_truthy "$DEFER_TAILSCALE"; then
        if [ "$PORT" != "$DEFAULT_PORT" ]; then
          check_fail "A custom port with deferred Tailscale login requires an existing tailnet IPv4 address"
        else
          check_warn "Tailscale is not connected; setup will install the service but leave it stopped until you run 'sudo tailscale up --ssh' and 'systemctl --user restart taskmaster'"
        fi
      else
        check_warn "Tailscale is not connected; setup will run 'sudo tailscale up --ssh' interactively and stops if no tailnet address appears"
      fi
      ;;
    *)
      if [ -n "$AUTHKEY" ]; then
        check_warn "Tailscale is not installed; setup will install it and sign in with TAILSCALE_AUTHKEY"
      elif is_truthy "$DEFER_TAILSCALE"; then
        if [ "$PORT" != "$DEFAULT_PORT" ]; then
          check_fail "A custom port with deferred Tailscale login requires an existing tailnet IPv4 address"
        else
          check_warn "Tailscale is not installed; setup will install it and defer login until you run 'sudo tailscale up --ssh'"
        fi
      else
        check_warn "Tailscale is not installed; setup will install it and then run 'sudo tailscale up --ssh' interactively"
      fi
      ;;
  esac
}

run_preflight() {
  FAILS=0
  WARNS=0
  echo "Taskmaster Oracle ARM VM preflight (read-only; no changes will be made)"
  validate_config
  validate_host
  validate_tailscale
  if [ "$FAILS" -gt 0 ]; then
    echo "Preflight failed: $FAILS blocker(s), $WARNS warning(s)." >&2
    return 1
  fi
  echo "Preflight passed: 0 blockers, $WARNS warning(s). No changes were made."
}

if [ "$PREFLIGHT" -eq 1 ]; then
  run_preflight
  exit $?
fi

# Run the same read-only checks before the first mutation, so bad inputs or an
# unsupported host stop here instead of halfway through provisioning.
if ! run_preflight; then
  echo "setup-oracle-vm.sh: aborted before making any changes" >&2
  exit 1
fi

echo "==> 1/6 Installing system prerequisites (git, bubblewrap, ripgrep, jq, curl, ufw, Node 22, gh)..."
sudo apt-get update -qq
sudo apt-get install -y -qq \
  ca-certificates curl git jq ripgrep bubblewrap ufw build-essential pkg-config libssl-dev \
  tar unzip

# Ubuntu 24.04 AppArmor restricts unprivileged user namespaces unless allowed for bwrap.
if [ -d /etc/apparmor.d ] && [ -f /proc/sys/kernel/apparmor_restrict_unprivileged_userns ]; then
  if [ "$(cat /proc/sys/kernel/apparmor_restrict_unprivileged_userns)" = "1" ]; then
    echo "==> Enabling AppArmor profile for bubblewrap (bwrap)..."
    sudo tee /etc/apparmor.d/bwrap >/dev/null <<'EOF'
abi <abi/4.0>,
include <tunables/global>

profile bwrap /usr/bin/bwrap flags=(unconfined) {
  userns,
  include if exists <local/bwrap>
}
EOF
    if ! sudo systemctl reload apparmor; then
      echo "warning: could not reload AppArmor; bwrap sandboxes may be unavailable until reload" >&2
    fi
  fi
fi

if ! command -v node >/dev/null || [ "$(node -v | sed 's/^v//' | cut -d. -f1)" -lt 20 ]; then
  curl -fsSL https://deb.nodesource.com/setup_22.x | sudo bash -
  sudo apt-get install -y -qq nodejs
fi

if ! command -v gh >/dev/null; then
  curl -fsSL https://cli.github.com/packages/githubcli-archive-keyring.gpg \
    | sudo dd of=/usr/share/keyrings/githubcli-archive-keyring.gpg 2>/dev/null
  sudo chmod go+r /usr/share/keyrings/githubcli-archive-keyring.gpg
  echo "deb [arch=$(dpkg --print-architecture) signed-by=/usr/share/keyrings/githubcli-archive-keyring.gpg] https://cli.github.com/packages stable main" \
    | sudo tee /etc/apt/sources.list.d/github-cli.list >/dev/null
  sudo apt-get update -qq && sudo apt-get install -y -qq gh
fi

echo "==> 2/6 Installing Tailscale (private encrypted mesh for laptop + React Native mobile)..."
if ! command -v tailscale >/dev/null; then
  curl -fsSL https://tailscale.com/install.sh | sh
fi
if [ -n "$AUTHKEY" ]; then
  echo "==> Signing Tailscale in with TAILSCALE_AUTHKEY (value not shown)..."
  printf '%s' "$AUTHKEY" | sudo tailscale up --auth-key=file:/dev/stdin --ssh
else
  detect_tailscale
  if [ "$TAILSCALE_STATE" = valid ]; then
    echo "==> Tailscale is already connected at $TAILSCALE_IP"
  elif is_truthy "$DEFER_TAILSCALE"; then
    echo "==> Tailscale login deferred by TASKMASTER_DEFER_TAILSCALE=1"
    echo "    After setup: sudo tailscale up --ssh && systemctl --user restart taskmaster"
  else
    echo "==> Signing this VM into your tailnet. Complete the login URL printed by Tailscale:"
    sudo tailscale up --ssh
  fi
fi

detect_tailscale
if [ "$TAILSCALE_STATE" = invalid ]; then
  echo "setup-oracle-vm.sh: tailscale ip -4 returned '$TAILSCALE_INVALID', which is not in 100.64.0.0/10; refusing to bind loopback or a public interface" >&2
  exit 1
fi
if [ -n "$AUTHKEY" ] || ! is_truthy "$DEFER_TAILSCALE"; then
  if [ "$TAILSCALE_STATE" != valid ]; then
    echo "setup-oracle-vm.sh: Tailscale did not provide a 100.64.0.0/10 IPv4 address; refusing to bind loopback or a public interface" >&2
    exit 1
  fi
elif [ "$PORT" != "$DEFAULT_PORT" ]; then
  if [ "$TAILSCALE_STATE" != valid ]; then
    echo "setup-oracle-vm.sh: a custom port ($PORT) with TASKMASTER_DEFER_TAILSCALE=1 needs a connected tailnet IPv4 address; log in to Tailscale first or use the default port $DEFAULT_PORT" >&2
    exit 1
  fi
fi

echo "==> 3/6 Hardening firewall (deny incoming except SSH + Tailscale tailscale0 daemon port; never expose daemon publicly)..."
sudo ufw default deny incoming >/dev/null
sudo ufw default allow outgoing >/dev/null
sudo ufw allow OpenSSH >/dev/null
sudo ufw allow in on tailscale0 to any port "$PORT" proto tcp >/dev/null
sudo ufw --force enable >/dev/null

echo "==> 4/6 Installing Taskmaster binaries (tm-daemon, tm-flow, tm-review, taskmaster, tm) + web UI..."
install_from_source() {
  if ! command -v cargo >/dev/null; then
    curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y --default-toolchain 1.93.1
    # shellcheck disable=SC1091
    . "$HOME/.cargo/env"
  fi
  src="$HOME/.local/src/taskmaster"
  if [ -d "$src/.git" ]; then
    git -C "$src" pull --ff-only
  else
    mkdir -p "$(dirname "$src")"
    git clone "https://github.com/$REPO.git" "$src"
  fi
  "$src/scripts/install.sh"
}

if [ "$VERSION" = "source" ]; then
  install_from_source
else
  if ! curl -fsSL "https://raw.githubusercontent.com/$REPO/main/scripts/install-online.sh" \
    | TASKMASTER_REPO="$REPO" TASKMASTER_VERSION="$VERSION" sh; then
    echo "Prebuilt tarball unavailable for this tag/arch — falling back to building from source..."
    install_from_source
  fi
fi

export PATH="$HOME/.local/bin:$PATH"
for bin in tm-daemon taskmaster; do
  if [ ! -x "$HOME/.local/bin/$bin" ]; then
    echo "setup-oracle-vm.sh: install finished without $HOME/.local/bin/$bin" >&2
    exit 1
  fi
done
if [ ! -f "${XDG_DATA_HOME:-$HOME/.local/share}/taskmaster/web/index.html" ]; then
  echo "warning: the web UI was not installed; / will show the small built-in pairing page" >&2
fi

echo "==> 5/6 Initializing workspace & systemd user service (survives logout & reboots)..."
mkdir -p "$WORKSPACE"
if [ ! -e "$WORKSPACE/.git" ]; then
  git -C "$WORKSPACE" init -q
  git -C "$WORKSPACE" config user.name "${GIT_AUTHOR_NAME:-Taskmaster VM}"
  git -C "$WORKSPACE" config user.email "${GIT_AUTHOR_EMAIL:-vm@taskmaster.local}"
  git -C "$WORKSPACE" commit --allow-empty -qm "init workspace"
fi

if [ "$PORT" = "$DEFAULT_PORT" ]; then
  BIND_ARGS="--tailscale"
  BIND_LABEL="tailnet port $PORT (--tailscale)"
else
  if ! is_tailscale_ipv4 "$TAILSCALE_IP"; then
    echo "setup-oracle-vm.sh: no valid Tailscale IPv4 address for --bind" >&2
    exit 1
  fi
  BIND_ARGS="--bind $TAILSCALE_IP:$PORT"
  BIND_LABEL="$TAILSCALE_IP:$PORT"
fi

sudo loginctl enable-linger "$USER"
# cloud-init runs through su without an interactive login environment.
export XDG_RUNTIME_DIR="${XDG_RUNTIME_DIR:-/run/user/$(id -u)}"
svc_dir="${XDG_CONFIG_HOME:-$HOME/.config}/systemd/user"
mkdir -p "$svc_dir"
unit_file="$svc_dir/taskmaster.service"
tmp_unit="$(mktemp "${unit_file}.XXXXXX")"
trap 'rm -f "$tmp_unit"' EXIT
cat > "$tmp_unit" <<EOF
[Unit]
Description=Taskmaster orchestration daemon (Oracle ARM VM)
After=network-online.target tailscaled.service
Wants=network-online.target

[Service]
Type=simple
Environment="PATH=$HOME/.local/bin:/usr/local/bin:/usr/bin:/bin"
Environment=TASKMASTER_LOG_FORMAT=json
Environment="TASKMASTER_PROJECT=$WORKSPACE"
ExecStartPre=/bin/sh -c 'mkdir -p "$WORKSPACE"; [ -e "$WORKSPACE/.git" ] || git -C "$WORKSPACE" init -q'
ExecStart="$HOME/.local/bin/tm-daemon" serve "$WORKSPACE" $BIND_ARGS --auto-resume
Restart=on-failure
RestartSec=3
ExecReload=/bin/kill -USR1 \$MAINPID
RestartForceExitStatus=75
KillSignal=SIGTERM
TimeoutStopSec=30

[Install]
WantedBy=default.target
EOF
chmod 644 "$tmp_unit"
mv "$tmp_unit" "$unit_file"
trap - EXIT

systemctl --user daemon-reload
SERVICE_STARTED=0
if [ "$TAILSCALE_STATE" = valid ]; then
  systemctl --user enable --now taskmaster.service
  SERVICE_STARTED=1
else
  systemctl --user enable taskmaster.service
fi

echo "==> 6/6 Service installed. Pairing and next steps..."
TS_DNS="$(tailscale status --json --self --peers=false 2>/dev/null | jq -r '.Self.DNSName // empty' | sed 's/\.$//' || true)"
echo
echo "================================================================="
if [ "$SERVICE_STARTED" -eq 1 ] && systemctl --user is-active --quiet taskmaster.service 2>/dev/null; then
  echo " Taskmaster Oracle ARM64 VM is live!"
else
  echo " Taskmaster Oracle ARM64 VM service is installed"
fi
echo " Workspace:  $WORKSPACE"
echo " Bind:       $BIND_LABEL"
if [ "$TAILSCALE_STATE" = valid ]; then
  echo " Tailscale:  http://${TS_DNS:-$TAILSCALE_IP}:${PORT}"
elif [ -n "$TS_DNS" ]; then
  echo " Tailscale:  http://${TS_DNS}:${PORT}"
fi
echo " Service:    systemctl --user status taskmaster"
echo " Logs:       journalctl --user -u taskmaster -f"
if [ "$SERVICE_STARTED" -ne 1 ]; then
  echo "-----------------------------------------------------------------"
  echo " Tailscale is not connected yet. Finish setup, then start the service:"
  echo "   sudo tailscale up --ssh"
  echo "   systemctl --user restart taskmaster"
fi
echo "-----------------------------------------------------------------"
echo " Pairing (one-time code/link; keep it private):"
echo "   journalctl --user -u taskmaster -n 30 --no-pager | grep -E 'taskmaster: (api|pair)'"
if [ "$TAILSCALE_STATE" = valid ]; then
  echo " On your laptop (same tailnet), open the printed pair link or http://${TS_DNS:-$TAILSCALE_IP}:${PORT}"
  echo " and enter the code from that log line."
else
  echo " On your laptop (same tailnet), open the printed pair link or http://${TS_DNS:-<vm-tailscale-name>}:${PORT}"
  echo " and enter the code from that log line."
fi
echo
echo " Next steps:"
echo "  1. Authenticate your coding CLIs over SSH (claude / codex / agy / grok / opencode),"
echo "     or open Providers in the app to add OpenRouter."
echo "  2. In Devices (/connect), create a one-time link/QR for another device or machine."
echo "     The Android app requires HTTPS or Supabase Cloud Relay; plain HTTP on the tailnet is blocked."
echo "     Enable Supabase Cloud Relay in Devices (/connect) for cloud phone pairing."
echo "  3. To switch between this VM and your laptop in the web app, open Devices -> Other"
echo "     machines on the laptop and paste a fresh pairing link from this VM."
echo "================================================================="

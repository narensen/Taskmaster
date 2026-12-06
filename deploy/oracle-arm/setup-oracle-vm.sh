#!/usr/bin/env bash
# Provision an always-on Oracle Cloud Always-Free ARM64 VM (VM.Standard.A1.Flex, 4 OCPU / 24 GB RAM)
# — or any Ubuntu 22.04/24.04 ARM64/x86_64 VPS — as a private 24/7 Taskmaster daemon host
# reachable from your laptop and the Taskmaster React Native mobile app via Tailscale.
#
# Usage:
#   curl -fsSL https://raw.githubusercontent.com/narensen/Taskmaster/main/deploy/oracle-arm/setup-oracle-vm.sh | bash
#
# Optional env vars:
#   TASKMASTER_REPO        GitHub repo (default: narensen/Taskmaster)
#   TASKMASTER_VERSION     Release tag or "source" to compile from main (default: latest)
#   TASKMASTER_WORKSPACE   Workspace root folder (default: $HOME/Taskmaster)
#   TASKMASTER_PORT        Daemon port on Tailscale interface (default: 47737)
#   TAILSCALE_AUTHKEY      Optional Tailscale auth key for unattended login
set -euo pipefail

REPO="${TASKMASTER_REPO:-narensen/Taskmaster}"
VERSION="${TASKMASTER_VERSION:-latest}"
WORKSPACE="${TASKMASTER_WORKSPACE:-$HOME/Taskmaster}"
PORT="${TASKMASTER_PORT:-47737}"

echo "==> 1/6 Installing system prerequisites (git, bubblewrap, ripgrep, jq, curl, ufw, Node 22, gh)..."
sudo apt-get update -qq
sudo apt-get install -y -qq \
  ca-certificates curl git jq ripgrep bubblewrap ufw build-essential pkg-config libssl-dev \
  unzip qrencode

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
    sudo systemctl reload apparmor || true
  fi
fi

if ! command -v node >/dev/null || [ "$(node -v | sed 's/^v//' | cut -d. -f1)" -lt 20 ]; then
  curl -fsSL https://deb.nodesource.com/setup_22.x | sudo -E bash -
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
if [ -n "${TAILSCALE_AUTHKEY:-}" ]; then
  sudo tailscale up --authkey="$TAILSCALE_AUTHKEY" --ssh
elif ! tailscale status >/dev/null 2>&1; then
  echo "Run 'sudo tailscale up --ssh' now to sign this Oracle VM into your tailnet:"
  sudo tailscale up --ssh || true
fi

echo "==> 3/6 Hardening firewall (allow SSH + Tailscale tailscale0 only; never expose daemon publicly)..."
sudo ufw allow OpenSSH >/dev/null || true
sudo ufw allow in on tailscale0 to any port "$PORT" proto tcp >/dev/null || true
sudo ufw --force enable >/dev/null || true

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

echo "==> 5/6 Initializing workspace & systemd user service (survives logout & reboots)..."
mkdir -p "$WORKSPACE"
if [ ! -d "$WORKSPACE/.git" ]; then
  git -C "$WORKSPACE" init -q
  git -C "$WORKSPACE" config user.name "${GIT_AUTHOR_NAME:-Taskmaster VM}"
  git -C "$WORKSPACE" config user.email "${GIT_AUTHOR_EMAIL:-vm@taskmaster.local}"
  printf '# Taskmaster Oracle VM Workspace\n' > "$WORKSPACE/README.md"
  git -C "$WORKSPACE" add README.md
  git -C "$WORKSPACE" commit -qm "init workspace"
fi

BIND_ADDR="127.0.0.1:${PORT}"
TS_IP="$(tailscale ip -4 2>/dev/null | head -n 1 || true)"
if [ -n "$TS_IP" ]; then
  BIND_ADDR="${TS_IP}:${PORT}"
fi

sudo loginctl enable-linger "$USER" || true
svc_dir="${XDG_CONFIG_HOME:-$HOME/.config}/systemd/user"
mkdir -p "$svc_dir"
cat > "$svc_dir/taskmaster.service" <<EOF
[Unit]
Description=Taskmaster orchestration daemon (Oracle ARM VM)
After=network-online.target tailscaled.service
Wants=network-online.target

[Service]
Type=simple
Environment=PATH=$HOME/.local/bin:/usr/local/bin:/usr/bin:/bin
Environment=TASKMASTER_LOG_FORMAT=json
Environment=TASKMASTER_PROJECT=$WORKSPACE
ExecStartPre=/bin/sh -c 'mkdir -p "$WORKSPACE"; [ -d "$WORKSPACE/.git" ] || git -C "$WORKSPACE" init -q'
ExecStart=$HOME/.local/bin/tm-daemon serve $WORKSPACE --bind $BIND_ADDR --auto-resume
Restart=on-failure
RestartSec=3
ExecReload=/bin/kill -USR1 \$MAINPID
RestartForceExitStatus=75
KillSignal=SIGTERM
TimeoutStopSec=30

[Install]
WantedBy=default.target
EOF

systemctl --user daemon-reload
systemctl --user enable --now taskmaster.service

echo "==> 6/6 Ready! Checking daemon banner & pairing info..."
sleep 2
TS_DNS="$(tailscale status --json --self --peers=false 2>/dev/null | jq -r '.Self.DNSName // empty' | sed 's/\.$//' || true)"
echo
echo "================================================================="
echo " Taskmaster Oracle ARM64 VM is live!"
echo " Workspace:  $WORKSPACE"
echo " Bind:       http://${BIND_ADDR}"
if [ -n "$TS_DNS" ]; then
  echo " Tailscale:  http://${TS_DNS}:${PORT}"
fi
echo " Service:    systemctl --user status taskmaster"
echo " Logs:       journalctl --user -u taskmaster -f"
echo "-----------------------------------------------------------------"
echo " Next steps:"
echo "  1. Authenticate your coding CLIs (claude / codex / agy / grok / opencode)"
echo "     or set OPENROUTER_API_KEY in ~/.taskmaster/config.json."
echo "  2. Open http://${TS_DNS:-$BIND_ADDR}:${PORT}/connect from your laptop"
echo "     or scan the QR code in the Taskmaster React Native mobile app."
echo "================================================================="

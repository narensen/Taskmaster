#!/usr/bin/env bash
# Offline shell tests for deploy/oracle-arm/setup-oracle-vm.sh.
# Every external command that could touch the host or network is replaced by a fake
# in a temporary PATH. Preflight tests also assert that no mutating command ran and
# that no files were created.
set -euo pipefail

HERE="$(cd "$(dirname "$0")" && pwd)"
ROOT="$(cd "$HERE/.." && pwd)"
SCRIPT="$ROOT/setup-oracle-vm.sh"
TMP="$(mktemp -d)"
trap 'rm -rf "$TMP"' EXIT

pass_count=0
pass() {
  echo "ok: $*"
  pass_count=$((pass_count + 1))
}
fail() {
  echo "FAIL: $*" >&2
  exit 1
}

# Create fake host commands in $1. They record invocations in $MOCK_LOG.
make_fakes() {
  local bin=$1
  mkdir -p "$bin"

  cat >"$bin/sudo" <<'EOF'
#!/bin/sh
printf 'sudo %s\n' "$*" >> "${MOCK_LOG:?}"
if [ "${1:-}" = "tee" ]; then cat >/dev/null; fi
exit 0
EOF

  cat >"$bin/apt-get" <<'EOF'
#!/bin/sh
printf 'apt-get %s\n' "$*" >> "${MOCK_LOG:?}"
exit 0
EOF

  cat >"$bin/curl" <<'EOF'
#!/bin/sh
if [ -n "${TAILSCALE_AUTHKEY:-}" ]; then
  echo "fake curl: TAILSCALE_AUTHKEY leaked into a child process environment" >&2
  exit 1
fi
printf 'curl %s\n' "$*" >> "${MOCK_LOG:?}"
case "$*" in
  *install-online.sh*)
    cat <<'STUB'
#!/bin/sh
printf 'install-online.sh ran\n' >> "${MOCK_LOG:?}"
mkdir -p "$HOME/.local/bin" "$HOME/.local/share/taskmaster/web"
printf '#!/bin/sh\nexit 0\n' > "$HOME/.local/bin/tm-daemon"
printf '#!/bin/sh\nexit 0\n' > "$HOME/.local/bin/taskmaster"
chmod +x "$HOME/.local/bin/tm-daemon" "$HOME/.local/bin/taskmaster"
printf '<!doctype html>\n' > "$HOME/.local/share/taskmaster/web/index.html"
exit 0
STUB
    ;;
  *)
    echo "fake curl: unexpected URL: $*" >&2
    exit 1
    ;;
esac
EOF

  cat >"$bin/systemctl" <<'EOF'
#!/bin/sh
printf 'systemctl %s\n' "$*" >> "${MOCK_LOG:?}"
case "$*" in
  *is-active*) exit 0 ;;
esac
exit 0
EOF

  cat >"$bin/loginctl" <<'EOF'
#!/bin/sh
printf 'loginctl %s\n' "$*" >> "${MOCK_LOG:?}"
exit 0
EOF

  cat >"$bin/ufw" <<'EOF'
#!/bin/sh
printf 'ufw %s\n' "$*" >> "${MOCK_LOG:?}"
exit 0
EOF

  cat >"$bin/node" <<'EOF'
#!/bin/sh
echo v22.0.0
EOF

  cat >"$bin/gh" <<'EOF'
#!/bin/sh
exit 0
EOF

  cat >"$bin/sleep" <<'EOF'
#!/bin/sh
exit 0
EOF

  cat >"$bin/tailscale" <<'EOF'
#!/bin/sh
printf 'tailscale %s\n' "$*" >> "${MOCK_LOG:?}"
case "${1:-}" in
  ip)
    case "${MOCK_TS_MODE:-valid}" in
      valid) printf '%s\n' "${MOCK_TS_IP:-100.64.1.2}" ;;
      invalid) printf '192.168.1.50\n' ;;
      empty) exit 0 ;;
      down) exit 1 ;;
      *) exit 1 ;;
    esac
    ;;
  status)
    case "${MOCK_TS_MODE:-valid}" in
      valid) printf '{"Self":{"DNSName":"oracle-arm.tailnet.example.ts.net."}}\n' ;;
      *) exit 1 ;;
    esac
    ;;
  *)
    exit 0
    ;;
esac
EOF

  chmod +x "$bin"/*
}

new_fakes() {
  local name=$1
  FAKE="$TMP/fake-$name"
  LOG="$TMP/log-$name"
  HOME_DIR="$TMP/home-$name"
  mkdir -p "$HOME_DIR"
  make_fakes "$FAKE"
  : >"$LOG"
}

# Run the script with a clean environment, fake commands, and a temporary HOME.
run_script() {
  local out_file=$1
  shift
  set +e
  env -i \
    PATH="$FAKE:$PATH" \
    HOME="$HOME_DIR" \
    USER=ubuntu \
    MOCK_LOG="$LOG" \
    "${EXTRA_ENV[@]}" \
    bash "$SCRIPT" "$@" >"$out_file" 2>&1
  RUN_RC=$?
  set -e
}

run_preflight() {
  local out_file=$1
  shift
  set +e
  env -i \
    PATH="$FAKE:$PATH" \
    HOME="$HOME_DIR" \
    USER=ubuntu \
    MOCK_LOG="$LOG" \
    "${EXTRA_ENV[@]}" \
    bash "$SCRIPT" --preflight >"$out_file" 2>&1
  RUN_RC=$?
  set -e
}

assert_no_mutations() {
  if grep -Eq '^(sudo|apt-get|curl|systemctl|loginctl|ufw) ' "$LOG"; then
    echo "--- command log ---" >&2
    cat "$LOG" >&2
    fail "preflight invoked a mutating command"
  fi
  if [ -n "$(find "$HOME_DIR" -mindepth 1 -print -quit)" ]; then
    fail "preflight created files under HOME"
  fi
}

# 1. Help text and documented flags.
out="$TMP/help.out"
env -i PATH="$PATH" HOME="$TMP" bash "$SCRIPT" --help >"$out" 2>&1
grep -q -- '--preflight' "$out" || fail "--help does not document --preflight"
grep -q '8737' "$out" || fail "--help does not show the 8737 default port"
pass "--help documents preflight and the default port"

# 2. Read-only preflight passes with a connected tailnet and changes nothing.
new_fakes preflight-ok
EXTRA_ENV=(MOCK_TS_MODE=valid MOCK_TS_IP=100.64.1.2)
out="$TMP/preflight-ok.out"
run_preflight "$out"
[ "$RUN_RC" -eq 0 ] || { cat "$out" >&2; fail "preflight failed for a valid host"; }
grep -q 'Preflight passed' "$out" || fail "preflight did not report success"
grep -q 'Port: 8737' "$out" || fail "preflight did not use port 8737 by default"
grep -q '100.64.1.2' "$out" || fail "preflight did not report the tailnet address"
grep -q -- '--tailscale' "$out" || fail "preflight did not report --tailscale binding"
assert_no_mutations
pass "preflight is read-only on a valid host"

# 3. Preflight rejects invalid ports, repository names, versions, and workspaces.
for bad_port in abc 0 80 70000 999999999999999999999; do
  new_fakes "port-$bad_port"
  EXTRA_ENV=(MOCK_TS_MODE=valid TASKMASTER_PORT="$bad_port")
  out="$TMP/port-$bad_port.out"
  run_preflight "$out"
  [ "$RUN_RC" -ne 0 ] || fail "preflight accepted bad port $bad_port"
  grep -q 'TASKMASTER_PORT' "$out" || fail "bad port error did not name TASKMASTER_PORT ($bad_port)"
  assert_no_mutations
done
pass "preflight rejects invalid ports"

new_fakes bad-repo
EXTRA_ENV=(MOCK_TS_MODE=valid TASKMASTER_REPO='not a repo/../x')
out="$TMP/bad-repo.out"
run_preflight "$out"
[ "$RUN_RC" -ne 0 ] || fail "preflight accepted a malformed repo"
assert_no_mutations
new_fakes bad-workspace
EXTRA_ENV=(MOCK_TS_MODE=valid TASKMASTER_WORKSPACE='relative/path')
out="$TMP/bad-workspace.out"
run_preflight "$out"
[ "$RUN_RC" -ne 0 ] || fail "preflight accepted a relative workspace"
assert_no_mutations
new_fakes bad-authkey
EXTRA_ENV=(MOCK_TS_MODE=down TAILSCALE_AUTHKEY=$'bad\nkey')
out="$TMP/bad-authkey.out"
run_preflight "$out"
[ "$RUN_RC" -ne 0 ] || fail "preflight accepted a multi-line Tailscale auth key"
assert_no_mutations
pass "preflight rejects malformed configuration"

# 4. Preflight refuses a non-tailnet IPv4 address instead of binding loopback/public.
new_fakes invalid-ip
EXTRA_ENV=(MOCK_TS_MODE=invalid)
out="$TMP/invalid-ip.out"
run_preflight "$out"
[ "$RUN_RC" -ne 0 ] || fail "preflight accepted a non-tailnet address"
grep -q '100.64.0.0/10' "$out" || fail "invalid IP error did not explain tailnet range"
assert_no_mutations
pass "preflight rejects non-tailnet Tailscale addresses"

# 5. Preflight handles disconnected/deferred states and custom ports.
new_fakes ts-down
EXTRA_ENV=(MOCK_TS_MODE=down)
out="$TMP/ts-down.out"
run_preflight "$out"
[ "$RUN_RC" -eq 0 ] || { cat "$out" >&2; fail "preflight should warn, not fail, before Tailscale login"; }
grep -q '\[warn\].*tailscale up --ssh' "$out" || fail "missing interactive login warning"
assert_no_mutations

new_fakes ts-deferred
EXTRA_ENV=(MOCK_TS_MODE=down TASKMASTER_DEFER_TAILSCALE=1)
out="$TMP/ts-deferred.out"
run_preflight "$out"
[ "$RUN_RC" -eq 0 ] || { cat "$out" >&2; fail "preflight failed in deferred mode with default port"; }
grep -q 'defer' "$out" || fail "missing deferred login warning"
assert_no_mutations

new_fakes ts-deferred-custom
EXTRA_ENV=(MOCK_TS_MODE=down TASKMASTER_DEFER_TAILSCALE=1 TASKMASTER_PORT=19000)
out="$TMP/ts-deferred-custom.out"
run_preflight "$out"
[ "$RUN_RC" -ne 0 ] || fail "deferred mode accepted custom port without a tailnet address"
assert_no_mutations

new_fakes custom-port-ok
EXTRA_ENV=(MOCK_TS_MODE=valid MOCK_TS_IP=100.64.1.2 TASKMASTER_PORT=19000)
out="$TMP/custom-port-ok.out"
run_preflight "$out"
[ "$RUN_RC" -eq 0 ] || { cat "$out" >&2; fail "preflight failed for valid custom port"; }
grep -q 'binds 100.64.1.2:19000' "$out" || fail "custom port did not bind the validated tailnet address"
assert_no_mutations
pass "preflight handles disconnected, deferred, and custom-port states"

# 6. Auth key never appears in preflight or setup output.
secret='dummy-auth-key-not-a-real-secret'
new_fakes authkey-preflight
EXTRA_ENV=(MOCK_TS_MODE=down TAILSCALE_AUTHKEY="$secret")
out="$TMP/authkey-preflight.out"
run_preflight "$out"
[ "$RUN_RC" -eq 0 ] || { cat "$out" >&2; fail "preflight failed for a disconnected host with an auth key"; }
if grep -q "$secret" "$out"; then fail "preflight printed TAILSCALE_AUTHKEY"; fi
grep -q 'value not shown' "$out" || fail "missing auth key redaction notice"
assert_no_mutations

new_fakes authkey-install
mkdir -p "$HOME_DIR/Taskmaster"
echo "existing notes" > "$HOME_DIR/Taskmaster/README.md"
EXTRA_ENV=(MOCK_TS_MODE=valid MOCK_TS_IP=100.64.1.2 TAILSCALE_AUTHKEY="$secret")
out="$TMP/authkey-install.out"
run_script "$out"
[ "$RUN_RC" -eq 0 ] || { cat "$out" >&2; fail "setup failed with an auth key"; }
if grep -q "$secret" "$out"; then fail "setup printed TAILSCALE_AUTHKEY"; fi
if grep -q "$secret" "$HOME_DIR/.config/systemd/user/taskmaster.service"; then fail "service unit contains TAILSCALE_AUTHKEY"; fi
if grep -Fq "$secret" "$LOG"; then fail "key leaked into command arguments"; fi
grep -Fq 'sudo tailscale up --auth-key=file:/dev/stdin' "$LOG" || fail "missing key input"
[ "$(cat "$HOME_DIR/Taskmaster/README.md")" = "existing notes" ] || fail "existing README overwritten"
[ -z "$(git -C "$HOME_DIR/Taskmaster" ls-files)" ] || fail "existing files committed"
pass "setup protects key arguments and preserves existing workspace files"

# 7. Setup generates a tailnet-only service with --tailscale on the default port.
new_fakes install-default
EXTRA_ENV=(MOCK_TS_MODE=valid MOCK_TS_IP=100.64.1.2)
out="$TMP/install-default.out"
run_script "$out"
[ "$RUN_RC" -eq 0 ] || { cat "$out" >&2; fail "setup failed with fake commands"; }
unit="$HOME_DIR/.config/systemd/user/taskmaster.service"
[ -f "$unit" ] || fail "setup did not write the systemd user unit"
grep -q -- '--tailscale --auto-resume' "$unit" || fail "unit does not use --tailscale --auto-resume"
grep -q 'RestartForceExitStatus=75' "$unit" || fail "unit lacks RestartForceExitStatus=75"
grep -q 'ExecReload=/bin/kill -USR1 $MAINPID' "$unit" || fail "unit lacks SIGUSR1 reload"
grep -q 'tailscaled.service' "$unit" || fail "unit does not order after tailscaled"
if grep -Eq '127\.0\.0\.1|0\.0\.0\.0|47737' "$unit"; then fail "unit contains a loopback/public/wrong-port bind"; fi
grep -q 'sudo loginctl enable-linger ubuntu' "$LOG" || fail "linger was not enabled"
grep -q 'systemctl --user enable --now taskmaster.service' "$LOG" || fail "service was not enabled and started"
grep -q 'sudo ufw default deny incoming' "$LOG" || fail "UFW default deny incoming was not applied"
grep -q 'sudo ufw allow OpenSSH' "$LOG" || fail "UFW OpenSSH rule missing"
grep -q 'sudo ufw allow in on tailscale0 to any port 8737 proto tcp' "$LOG" || fail "UFW tailscale0 port rule missing"
grep -q 'install-online.sh ran' "$LOG" || fail "release installer was not invoked"
if grep -q 'sudo tailscale up' "$LOG"; then fail "Tailscale was logged in again even though it was already connected"; fi
[ -d "$HOME_DIR/Taskmaster/.git" ] || fail "workspace was not initialized as a git repository"
pass "setup generates a tailnet-only --tailscale service by default"

# 8. Custom port binds the validated tailnet IPv4 address and firewall port.
new_fakes install-custom
EXTRA_ENV=(MOCK_TS_MODE=valid MOCK_TS_IP=100.64.1.2 TASKMASTER_PORT=19000)
out="$TMP/install-custom.out"
run_script "$out"
[ "$RUN_RC" -eq 0 ] || { cat "$out" >&2; fail "setup failed for custom port"; }
unit="$HOME_DIR/.config/systemd/user/taskmaster.service"
grep -q -- '--bind 100.64.1.2:19000 --auto-resume' "$unit" || fail "custom port did not bind the tailnet IP"
if grep -Eq '127\.0\.0\.1|0\.0\.0\.0' "$unit"; then fail "custom port unit contains a loopback/public bind"; fi
grep -q 'sudo ufw allow in on tailscale0 to any port 19000 proto tcp' "$LOG" || fail "custom UFW port rule missing"
pass "custom port binds the validated tailnet address"

# 9. Setup fails closed when Tailscale has no usable address (no loopback fallback).
new_fakes install-no-ts
EXTRA_ENV=(MOCK_TS_MODE=down)
out="$TMP/install-no-ts.out"
run_script "$out"
[ "$RUN_RC" -ne 0 ] || fail "setup succeeded without a Tailscale address"
grep -q 'refusing to bind loopback or a public interface' "$out" || fail "failure did not explain the fail-closed bind"
[ ! -e "$HOME_DIR/.config/systemd/user/taskmaster.service" ] || fail "setup wrote a service unit despite no tailnet address"
if grep -Eq '^(sudo ufw|systemctl --user|sudo loginctl)' "$LOG"; then fail "setup continued to firewall/service after Tailscale failed"; fi
if grep -Eq '127\.0\.0\.1|0\.0\.0\.0' "$out"; then fail "setup output suggested a loopback/public fallback"; fi
pass "setup fails closed without a Tailscale address"

# 10. Deferred cloud-init mode installs the service but does not block on Tailscale login.
new_fakes install-deferred
EXTRA_ENV=(MOCK_TS_MODE=down TASKMASTER_DEFER_TAILSCALE=1)
out="$TMP/install-deferred.out"
run_script "$out"
[ "$RUN_RC" -eq 0 ] || { cat "$out" >&2; fail "deferred setup failed"; }
unit="$HOME_DIR/.config/systemd/user/taskmaster.service"
grep -q -- '--tailscale --auto-resume' "$unit" || fail "deferred unit does not use --tailscale"
if grep -q 'sudo tailscale up' "$LOG"; then fail "deferred mode ran interactive tailscale up"; fi
grep -q 'systemctl --user enable taskmaster.service' "$LOG" || fail "deferred mode did not enable the service"
if grep -q 'systemctl --user enable --now taskmaster.service' "$LOG"; then fail "deferred mode started the service before Tailscale login"; fi
grep -q 'sudo tailscale up --ssh' "$out" || fail "deferred output does not tell the user to log in"
grep -q 'systemctl --user restart taskmaster' "$out" || fail "deferred output does not tell the user to restart the service"
pass "deferred setup completes without blocking on Tailscale login"

# 11. Static checks keep cloud-init non-blocking and docs on real CLI/pairing facts.
grep -q 'TASKMASTER_DEFER_TAILSCALE=1' "$ROOT/cloud-init.yaml" || fail "cloud-init does not defer Tailscale login"
if grep -q 'TAILSCALE_AUTHKEY' "$ROOT/cloud-init.yaml"; then fail "cloud-init embeds a Tailscale auth key"; fi
grep -q '8737' "$ROOT/README.md" || fail "README does not document the default 8737 port"
if grep -q '47737' "$ROOT/README.md" "$ROOT/setup-oracle-vm.sh"; then fail "stale 47737 port remains"; fi
grep -q 'Devices.*Other machines' "$ROOT/README.md" || fail "README does not point to Devices -> Other machines"
pass "cloud-init and README match the deployed CLI and pairing flow"

echo "All $pass_count offline shell tests passed."

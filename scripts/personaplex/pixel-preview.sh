#!/usr/bin/env bash
# Use the USB-connected Pixel without exposing another daemon on the LAN.
set -euo pipefail
umask 077
repo=$(cd "$(dirname "$0")/../.." && pwd)
data=${XDG_DATA_HOME:-$HOME/.local/share}/taskmaster
preview="$data/pixel-preview"
if [[ ! -x "$data/personaplex/tm-voice" ]]; then
  echo 'Run scripts/personaplex/install.sh first.' >&2
  exit 1
fi
if [[ ! -x "$repo/target/debug/tm-daemon" ]]; then
  echo 'Build tm-daemon with cargo build --locked -p tm-daemon first.' >&2
  exit 1
fi
if ! adb get-state 2>/dev/null | grep -qx device; then
  echo 'Connect one authorized Android phone with USB debugging enabled.' >&2
  exit 1
fi
mkdir -p "$preview/project" "$preview/taskmaster"
if [[ ! -d "$preview/project/.git" ]]; then git init -q "$preview/project"; fi
if [[ ! -e "$preview/taskmaster/personaplex" ]]; then
  ln -s "$data/personaplex" "$preview/taskmaster/personaplex"
fi
adb reverse --no-rebind tcp:18737 tcp:18737
trap 'adb reverse --remove tcp:18737 >/dev/null 2>&1 || true' EXIT
echo 'On the phone, pair with http://127.0.0.1:18737 and the code printed below. Keep this window open.'
HOME="$preview" XDG_CONFIG_HOME="$preview" XDG_STATE_HOME="$preview" XDG_DATA_HOME="$preview" \
  "$repo/target/debug/tm-daemon" serve "$preview/project" --bind 127.0.0.1:18737 --offline

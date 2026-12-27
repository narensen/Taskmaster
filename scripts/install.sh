#!/bin/sh
# Build Taskmaster, put its programs in a directory on your PATH, and install the desktop app for this person.
#   scripts/install.sh [dir]        default: ~/.local/bin
set -eu

dir="${1:-$HOME/.local/bin}"
cd "$(dirname "$0")/.."

command -v cargo >/dev/null || { echo "cargo is not installed: https://rustup.rs" >&2; exit 1; }
command -v git >/dev/null || { echo "git is not installed" >&2; exit 1; }
# Antigravity, Grok Build and Opencode are confined with bubblewrap.
command -v bwrap >/dev/null || echo "warning: bubblewrap (bwrap) is not installed; only the claude harness will run" >&2

cargo build --release --locked -p tm-daemon -p tm-review -p tm-flow
mkdir -p "$dir"
install -m 755 target/release/tm-daemon target/release/taskmaster target/release/tm-review target/release/tm-flow "$dir/"
ln -sf taskmaster "$dir/tm"
echo "installed taskmaster (tm), tm-daemon, tm-review and tm-flow in $dir"

# The app. `tm-daemon serve` finds it here.
web="${XDG_DATA_HOME:-$HOME/.local/share}/taskmaster/web"
if command -v npm >/dev/null; then
  (cd web && npm ci --no-audit --no-fund && npm run build)
  rm -rf "$web.new"
  mkdir -p "$(dirname "$web")"
  cp -R web/dist "$web.new"
  rm -rf "$web"
  mv "$web.new" "$web"
  echo "installed the app in $web"
  # The screens of the phone app, for whoever builds their own: scripts/android.sh makes the key.
  if [ -f "${TASKMASTER_PHONE_KEYS:-${XDG_CONFIG_HOME:-$HOME/.config}/taskmaster-phone-key}/release.p12" ]; then
    sh scripts/phone-page.sh || echo "warning: the phone app keeps its present screens" >&2
  fi
else
  echo "npm is not installed, so the app was not built; serve shows its small built-in page" >&2
fi
case "$(uname -s)" in
  Linux)
    if [ -f scripts/taskmaster.service ]; then
      svc_dir="${XDG_CONFIG_HOME:-$HOME/.config}/systemd/user"
      mkdir -p "$svc_dir"
      install -m 644 scripts/taskmaster.service "$svc_dir/taskmaster.service"
      echo "installed systemd user unit in $svc_dir/taskmaster.service"
    fi
    ;;
  Darwin)
    if [ -f scripts/com.taskmaster.daemon.plist ]; then
      plist_dir="$HOME/Library/LaunchAgents"
      mkdir -p "$plist_dir"
      install -m 644 scripts/com.taskmaster.daemon.plist "$plist_dir/com.taskmaster.daemon.plist"
      echo "installed launchd agent in $plist_dir/com.taskmaster.daemon.plist"
    fi
    ;;
esac
# The desktop app. It shows the web files in ../lib/Taskmaster beside it, and falls back to a package in /usr/lib, so
# without this an older package keeps showing its own screens.
installed_desktop=
if [ "$(uname -s)" = Linux ] && [ -f "$web/index.html" ] && command -v npx >/dev/null; then
  if pkg-config --exists webkit2gtk-4.1 2>/dev/null; then
    host="$(rustc -vV | sed -n 's/^host: //p')"
    cp target/release/tm-daemon "desktop/src-tauri/binaries/tm-daemon-$host"
    npx --yes @tauri-apps/cli@2 icon assets/icon.png -o desktop/src-tauri/icons >/dev/null
    # The window and the tray carry the picture inside the program, which is not rebuilt for a new picture alone.
    touch desktop/src-tauri/src/main.rs
    (cd desktop/src-tauri && CARGO_TARGET_DIR="$PWD/target" cargo build --release --locked --features tauri/custom-protocol)
    install -m 755 desktop/src-tauri/target/release/taskmaster-desktop "$dir/"
    full="$(cd "$dir" && pwd)"
    lib="$(dirname "$full")/lib/Taskmaster"
    mkdir -p "$lib"
    ln -sfn "$web" "$lib/web"
    data="${XDG_DATA_HOME:-$HOME/.local/share}"
    # Every size, or the desktop takes the ones left out from an older package and shows its logo.
    put_icon() {
      mkdir -p "$data/icons/hicolor/$2/apps"
      install -m 644 "$1" "$data/icons/hicolor/$2/apps/taskmaster-desktop.png"
    }
    put_icon desktop/src-tauri/icons/32x32.png 32x32
    put_icon desktop/src-tauri/icons/64x64.png 64x64
    put_icon desktop/src-tauri/icons/128x128.png 128x128
    put_icon desktop/src-tauri/icons/128x128@2x.png 256x256
    put_icon desktop/src-tauri/icons/128x128@2x.png 128x128@2
    put_icon desktop/src-tauri/icons/icon.png 512x512
    put_icon desktop/src-tauri/icons/icon.png 256x256@2
    # The launcher names the picture by its contents: a desktop keeps pictures it has seen, and a new name is never one of them.
    mkdir -p "$data/taskmaster" "$data/applications"
    icon="$data/taskmaster/logo-$(cksum < desktop/src-tauri/icons/icon.png | cut -d' ' -f1).png"
    rm -f "$data"/taskmaster/logo-*.png
    install -m 644 desktop/src-tauri/icons/icon.png "$icon"
    # The same file name as the package's entry, so this one is used in its place.
    cat > "$data/applications/Taskmaster.desktop" <<EOF
[Desktop Entry]
Type=Application
Name=Taskmaster
Comment=One master plans, cheap workers build in parallel, every page is checked before it is done.
Exec="$full/taskmaster-desktop"
Icon=$icon
StartupWMClass=taskmaster-desktop
Categories=Development;
Terminal=false
Actions=talk;

[Desktop Action talk]
Name=Talk
Exec="$full/taskmaster-desktop" --talk
EOF
    installed_desktop=1
    echo "installed the desktop app in $full/taskmaster-desktop"
  else
    echo "warning: libwebkit2gtk-4.1-dev is not installed, so the desktop app was not updated; an older one keeps its old screens" >&2
  fi
fi
case ":$PATH:" in
  *":$dir:"*) ;;
  *) echo "add $dir to your PATH to run them by name" ;;
esac
"$dir/tm-daemon" providers | grep -E '^    "(id|installed)"' | paste - - | sed 's/[",]//g; s/  */ /g'
if [ -n "$installed_desktop" ] && pgrep -x taskmaster-desk >/dev/null 2>&1; then
  echo "Taskmaster is open: quit it, also from the tray, and open it again to get this version"
fi

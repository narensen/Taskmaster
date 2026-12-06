#!/bin/sh
# One-line installer for Taskmaster Linux releases (x86_64 and ARM64 / Oracle Ampere A1):
#   curl -fsSL https://raw.githubusercontent.com/narensen/Taskmaster/main/scripts/install-online.sh | sh
#
# Optional environment variables:
#   TASKMASTER_REPO      GitHub owner/repo (default: narensen/Taskmaster)
#   TASKMASTER_VERSION   Release tag, e.g. v2.1.0 (default: latest)
#   TASKMASTER_PREFIX    Install prefix passed to install.sh (default: ~/.local/bin)
set -eu

repo="${TASKMASTER_REPO:-narensen/Taskmaster}"
version="${TASKMASTER_VERSION:-latest}"

os="$(uname -s)"
if [ "$os" != "Linux" ]; then
  echo "install-online.sh: Linux tarballs are available for x86_64 and aarch64." >&2
  echo "On macOS or Windows, download the desktop installer from https://github.com/$repo/releases" >&2
  exit 1
fi

case "$(uname -m)" in
  x86_64|amd64) arch="x86_64-linux" ;;
  aarch64|arm64) arch="aarch64-linux" ;;
  other) echo "install-online.sh: unsupported architecture: $other" >&2; exit 1 ;;
  *) echo "install-online.sh: unsupported architecture: $(uname -m)" >&2; exit 1 ;;
esac

command -v curl >/dev/null || { echo "install-online.sh: curl is required" >&2; exit 1; }
command -v tar >/dev/null || { echo "install-online.sh: tar is required" >&2; exit 1; }

if [ "$version" = "latest" ]; then
  api="https://api.github.com/repos/$repo/releases/latest"
  tag="$(curl -fsSL "$api" | sed -n 's/.*"tag_name":[[:space:]]*"\([^"]*\)".*/\1/p' | head -n 1)"
  [ -n "$tag" ] || { echo "install-online.sh: could not determine latest release for $repo" >&2; exit 1; }
else
  case "$version" in
    v*) tag="$version" ;;
    *) tag="v$version" ;;
  esac
fi

name="taskmaster-${tag}-${arch}"
base="https://github.com/$repo/releases/download/$tag"
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT

echo "Downloading $name..."
curl -fsSL "$base/${name}.tar.gz" -o "$tmp/${name}.tar.gz"
curl -fsSL "$base/${name}.tar.gz.sha256" -o "$tmp/${name}.tar.gz.sha256"

if command -v sha256sum >/dev/null; then
  (cd "$tmp" && sha256sum -c "${name}.tar.gz.sha256")
elif command -v shasum >/dev/null; then
  (cd "$tmp" && shasum -a 256 -c "${name}.tar.gz.sha256")
fi

tar -xzf "$tmp/${name}.tar.gz" -C "$tmp"
if [ -n "${TASKMASTER_PREFIX:-}" ]; then
  "$tmp/$name/install.sh" --prefix "$TASKMASTER_PREFIX" "$@"
else
  "$tmp/$name/install.sh" "$@"
fi

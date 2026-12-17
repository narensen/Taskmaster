#!/usr/bin/env bash
# Linux x86_64. Pin the executable release and the upstream model manifests.
set -euo pipefail
umask 077
here=$(cd "$(dirname "$0")" && pwd)
cache=${XDG_CACHE_HOME:-$HOME/.cache}/taskmaster
dest=${XDG_DATA_HOME:-$HOME/.local/share}/taskmaster/personaplex
src=$cache/moshi.cpp
mkdir -p "$cache" "$dest"
if [[ ! -d $src/.git ]]; then
  git clone --depth 1 --branch v0.8.0-beta https://github.com/Codes4Fun/moshi.cpp "$src"
fi
[[ $(git -C "$src" rev-parse HEAD) == f1fabbd14a506076d4d0a9755811598220ee9e13 ]] || { echo 'Unexpected moshi.cpp revision' >&2; exit 1; }
git -C "$src" diff --quiet HEAD -- include tools/Codes4Fun_personaplex-7b-v1-q4_k-GGUF.txt LICENSE

fetch() {
  local url=$1 target=$2 digest=$3
  mkdir -p "$(dirname "$target")"
  if [[ ! -f $target ]]; then
    curl -fSL --retry 3 -C - "$url" -o "$target.part"
    echo "$digest  $target.part" | sha256sum --check -
    mv "$target.part" "$target"
  else
    echo "$digest  $target" | sha256sum --check -
  fi
}
fetch https://github.com/Codes4Fun/moshi.cpp/releases/download/v0.8.0-beta/moshi-bin-linux-x64-v0.8.0-beta.tar.xz \
  "$cache/binary.tar.xz" b30d25505ef53082c1c3f0aaf5d081d2fe268a0ea8b68d2e34f5f92259a579a0
tar -xJf "$cache/binary.tar.xz" --strip-components=1 --wildcards -C "$dest" \
  '*/libggml*.so*' '*/libmoshi.so' '*/libsentencepiece.so.0' '*/LICENSE*'
cp "$src/LICENSE" "$dest/LICENSE-moshi"
# The release ships the C++ ABI but no development headers. The public Moshi
# declarations use ggml only through an opaque pointer and no SentencePiece types.
headers=$(mktemp -d)
trap 'rm -rf "$headers"' EXIT
cp -r "$src/include/moshi" "$headers/"
sed -i -e 's/^#include <ggml.h>/struct ggml_backend;/' -e '/^#include <ggml-/d' \
  -e '/^#include <sentencepiece_processor.h>/d' "$headers/moshi/moshi.h"
fetch https://downloads.xiph.org/releases/opus/opus-1.6.1.tar.gz "$cache/opus-1.6.1.tar.gz" \
  6ffcb593207be92584df15b32466ed64bbec99109f007c82205f0194572411a1
tar -xzf "$cache/opus-1.6.1.tar.gz" -C "$headers" opus-1.6.1/include
g++ -I"$headers/opus-1.6.1/include" -I"$here/../../mobile/modules/taskmaster-local-voice/android" \
  -std=c++20 -O2 -I"$headers" "$here/worker.cpp" -L"$dest" -lmoshi -l:libggml.so.0 -l:libsonic.so.0 -l:libopus.so.0 \
  -Wl,-rpath,'$ORIGIN' -o "$dest/tm-voice.new"
while read -r line; do
  case "$line" in
    https://*) url=$line ;;
    out=*) file=${line#out=} ;;
    checksum=*)
      case "$file" in
        */voices/NATF0.gguf|*/model-q4_k.gguf|*/mimi-e351c8d8-125.gguf|*/tokenizer_spm_32k_3.model) digest=${line#checksum=sha-256=} ;;
        */personaplex-config.json) digest=1b215765f6aafc6ef2592dadefcd8ad39c8b56d6eda25242be301b4af36b986a ;;
        *) continue ;;
      esac
      fetch "$url" "$dest/$file" "$digest"
      ;;
  esac
done < "$src/tools/Codes4Fun_personaplex-7b-v1-q4_k-GGUF.txt"
mv "$dest/tm-voice.new" "$dest/tm-voice"
echo "Installed $dest/tm-voice"

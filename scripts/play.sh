#!/bin/sh
# Builds the app bundle for Google Play. It uploads nothing.
#   scripts/play.sh [out.aab]       default: ~/Downloads/taskmaster-play/Taskmaster-<version>.aab
# Raise `versionCode` in mobile/app.json for every bundle you upload: Play takes each number once.
#
# This build has no updater, no calendar and no install permission (`src/play` in the voice module). It is signed with
# an upload key of its own, made once in ~/.config/taskmaster-play-key. Google keeps the key the phones check, so a
# lost upload key can be replaced in Play Console. The key of scripts/android.sh is never used here.
#
# ~/.config/taskmaster-play-key/play.env must give:   CONTACT=you@example.com
#                          and may give:              REPORT_URL=https://...   takes reports about replies
set -eu
cd "$(dirname "$0")/.."
keys="${TASKMASTER_PLAY_KEYS:-${XDG_CONFIG_HOME:-$HOME/.config}/taskmaster-play-key}"
ks="$keys/upload.p12"
pass="$keys/password"
[ -f "$keys/play.env" ] || { echo "write CONTACT=<the address shown to people> into $keys/play.env first" >&2; exit 1; }
CONTACT="" REPORT_URL=""
. "$keys/play.env"
[ -n "$CONTACT" ] || { echo "$keys/play.env has no CONTACT" >&2; exit 1; }
if [ ! -f "$ks" ]; then
  [ ! -e "$pass" ] || { echo "$pass is there but $ks is not. Look before a new key is made." >&2; exit 1; }
  (
    umask 077
    openssl rand -hex 24 > "$pass"
    keytool -genkeypair -keystore "$ks" -storetype PKCS12 -storepass:file "$pass" -alias upload \
      -keyalg RSA -keysize 4096 -sigalg SHA256withRSA -validity 18250 -dname "CN=Taskmaster upload" 2>/dev/null
  )
  echo "made an upload key in $keys. Keep a copy of that folder." >&2
fi

export ANDROID_HOME="${ANDROID_HOME:-/usr/lib/android-sdk}" EXPO_NO_TELEMETRY=1 NODE_ENV=production CI=1
export EXPO_PUBLIC_PLAY=1 EXPO_PUBLIC_CONTACT="$CONTACT" EXPO_PUBLIC_REPORT_URL="$REPORT_URL"
version="$(node -p 'require("./mobile/app.json").expo.version')"
work="${XDG_CACHE_HOME:-$HOME/.cache}/taskmaster/android"
mkdir -p "$work/mobile"
node web/cloud/embed.mjs >/dev/null
rsync -a --delete --exclude /node_modules --exclude /android --exclude /.expo --exclude .cxx mobile/ "$work/mobile/"
(
  cd "$work/mobile"
  if ! cmp -s package-lock.json node_modules/.taskmaster-lock; then
    NODE_ENV=development npm ci --legacy-peer-deps --no-audit --no-fund
    cp package-lock.json node_modules/.taskmaster-lock
  fi
  npx expo prebuild -p android --no-install --clean
  cd android
  rm -rf "${TMPDIR:-/tmp}/metro-cache"
  TM_PHONE_PAGE_BUILT=1 nice -n 10 ./gradlew bundleRelease -PreactNativeArchitectures="${ANDROID_ABIS:-arm64-v8a,armeabi-v7a,x86_64}" \
    -Pandroid.compileSdkVersion=36 -Pandroid.targetSdkVersion=36 -Pandroid.suppressUnsupportedCompileSdk=36 --max-workers=6
  ./gradlew --stop >/dev/null
)

out="${1:-$HOME/Downloads/taskmaster-play/Taskmaster-$version.aab}"
mkdir -p "$(dirname "$out")"
cp "$work/mobile/android/app/build/outputs/bundle/release/app-release.aab" "$work/play.aab"
# Gradle signs with a key for tests. That signature goes before ours is put on.
zip -q -d "$work/play.aab" 'META-INF/*.SF' 'META-INF/*.RSA' 'META-INF/MANIFEST.MF' || true
jarsigner -keystore "$ks" -storetype PKCS12 -storepass:file "$pass" -sigalg SHA256withRSA -digestalg SHA-256 "$work/play.aab" upload >/dev/null
jarsigner -verify "$work/play.aab" | grep -q "jar verified" || { echo "the bundle is not signed" >&2; exit 1; }
mv "$work/play.aab" "$out"
echo "Taskmaster $version for Google Play: $out"

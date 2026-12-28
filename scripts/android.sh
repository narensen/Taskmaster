#!/bin/sh
# Builds the Android app, signs it with your own key, and offers it to the phones paired with this computer.
#   scripts/android.sh [out.apk]        default: ~/Downloads/Taskmaster-<version>.apk
# Raise `version` and `versionCode` in mobile/app.json first, or phones have nothing newer to install.
set -eu
cd "$(dirname "$0")/.."
. scripts/phone-key.sh

export ANDROID_HOME="${ANDROID_HOME:-/usr/lib/android-sdk}" EXPO_NO_TELEMETRY=1 NODE_ENV=production CI=1
tools="$(ls -d "$ANDROID_HOME"/build-tools/*/ 2>/dev/null | sort -V | tail -1)"
[ -n "$tools" ] || { echo "the Android SDK is not in $ANDROID_HOME" >&2; exit 1; }
version="$(node -p 'require("./mobile/app.json").expo.version')"
code="$(node -p 'require("./mobile/app.json").expo.android.versionCode')"
shelf="${XDG_DATA_HOME:-$HOME/.local/share}/taskmaster/phone"
if [ -f "$shelf/app.offer.json" ]; then
  last="$(node -p 'JSON.parse(require("fs").readFileSync(process.argv[1], "utf8")).code' "$shelf/app.offer.json")"
  [ "$code" -gt "$last" ] || { echo "versionCode $code is not newer than $last, which phones may already have: raise it in mobile/app.json" >&2; exit 1; }
fi
phone_key_make

# Built in a copy, so the checkout stays clean and the next build is quick.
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
  # Metro keeps the old screens otherwise.
  rm -rf "${TMPDIR:-/tmp}/metro-cache"
  # In a build from nothing the native part looks for these before Gradle has made them.
  nice -n 10 ./gradlew generateCodegenArtifactsFromSchema --max-workers=6 -q
  TM_PHONE_PAGE_BUILT=1 nice -n 10 ./gradlew assembleRelease -PreactNativeArchitectures="${ANDROID_ABIS:-arm64-v8a}" --max-workers=6
  ./gradlew --stop >/dev/null
)

"$tools/apksigner" sign --ks "$phone_ks" --ks-key-alias taskmaster --ks-pass "file:$phone_pass" \
  --out "$work/taskmaster.apk" "$work/mobile/android/app/build/outputs/apk/release/app-release.apk"
"$tools/apksigner" verify "$work/taskmaster.apk"

mkdir -p "$shelf"
cp "$work/taskmaster.apk" "$shelf/apk.new"
rm -f "$shelf/app.offer.json"
mv "$shelf/apk.new" "$shelf/taskmaster.apk"
printf '{"code":%s,"version":"%s"}' "$code" "$version" > "$shelf/app.offer.json"
# The same screens the app carries, so a phone that just got the app fetches nothing.
PHONE_PAGE_BUILT=1 sh scripts/phone-page.sh

out="${1:-$HOME/Downloads/Taskmaster-$version.apk}"
cp "$work/taskmaster.apk" "$out"
echo "Taskmaster $version for Android: $out"

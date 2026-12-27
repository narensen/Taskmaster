#!/bin/sh
# Builds the phone app's screens, signs them, and puts them where the daemon offers them to paired phones.
#   scripts/phone-page.sh        needs the key that scripts/android.sh makes
set -eu
cd "$(dirname "$0")/.."
. scripts/phone-key.sh
[ -f "$phone_ks" ] || { echo "there is no phone key yet: run scripts/android.sh once" >&2; exit 1; }

[ -n "${PHONE_PAGE_BUILT:-}" ] || node web/cloud/embed.mjs >/dev/null
shelf="${XDG_DATA_HOME:-$HOME/.local/share}/taskmaster/phone"
mkdir -p "$shelf"
cp mobile/phone-shell.json "$shelf/page.new"
sign="$(phone_sign "$shelf/page.new")"
[ -n "$sign" ] || { echo "the phone page could not be signed" >&2; exit 1; }
node -e '
  const { readFileSync, writeFileSync } = require("node:fs");
  const [, file, sign, out] = process.argv;
  const { made, needs } = JSON.parse(readFileSync(file, "utf8"));
  writeFileSync(out, JSON.stringify({ made, needs, sign }));
' "$shelf/page.new" "$sign" "$shelf/offer.new"
# A phone that asks between these two gets a page that does not fit its signature, throws it away and asks again later.
mv "$shelf/page.new" "$shelf/page.json"
mv "$shelf/offer.new" "$shelf/page.offer.json"
echo "paired phones get the new screens the next time they are opened"

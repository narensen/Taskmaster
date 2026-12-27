#!/bin/sh
# The key that signs the phone app and its screens. Made once, kept only on this computer, never in the repository.
# Lose it and phones have to install the app by hand again. Anyone who has it can update your phones.
#   . scripts/phone-key.sh       gives $phone_keys, $phone_ks and $phone_pass
phone_keys="${TASKMASTER_PHONE_KEYS:-${XDG_CONFIG_HOME:-$HOME/.config}/taskmaster-phone-key}"
phone_ks="$phone_keys/release.p12"
phone_pass="$phone_keys/password"

phone_key_make() {
  [ -f "$phone_ks" ] && return 0
  (
    umask 077
    mkdir -p "$phone_keys"
    openssl rand -hex 24 > "$phone_pass"
    keytool -genkeypair -keystore "$phone_ks" -storetype PKCS12 -storepass:file "$phone_pass" -alias taskmaster \
      -keyalg RSA -keysize 3072 -sigalg SHA256withRSA -validity 18250 -dname "CN=Taskmaster" 2>/dev/null
  )
  echo "made the phone app's key in $phone_keys. Keep a copy of that folder somewhere safe." >&2
}

# Signs a file with it: base64, on one line.
phone_sign() {
  openssl pkcs12 -in "$phone_ks" -passin "file:$phone_pass" -nocerts -nodes 2>/dev/null | openssl pkey 2>/dev/null |
    openssl dgst -sha256 -sign /dev/stdin "$1" | base64 | tr -d '\n'
}

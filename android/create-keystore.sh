#!/usr/bin/env bash
# Create the permanent signing key for the Android APK. Run once, ever:
# an APK signed with a different key cannot upgrade an installed one.
set -euo pipefail

out="${1:?usage: create-keystore.sh <path outside the repo>/ruwa-release.p12}"
if [ -e "$out" ]; then
  echo "refusing to overwrite existing keystore: $out" >&2
  exit 1
fi

umask 077
tmp="$(mktemp "$out.XXXXXX")"
trap 'rm -f "$tmp"' EXIT

# The unencrypted key only travels through the pipe; openssl asks for the password.
openssl req -x509 -newkey rsa:4096 -nodes -sha256 -days 10950 \
  -subj "/CN=Ruwa Gateway" -keyout - -out - 2>/dev/null |
  openssl pkcs12 -export -name ruwa -out "$tmp" ${KEYSTORE_PASSOUT:+-passout "$KEYSTORE_PASSOUT"}

mv -n "$tmp" "$out"
echo "created $out"

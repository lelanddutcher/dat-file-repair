#!/bin/bash
# Downloads the two update libraries the release app ships, checks their SHA-256, and puts them
# where the Tauri overlays expect them (docs/dev/releasing.md, "Updates"):
#
#   app/src-tauri/updater/Sparkle.framework   macOS  (tauri.sparkle.conf.json)
#   app/src-tauri/updater/WinSparkle.dll      Windows x64 (tauri.winsparkle.conf.json)
#
# It also unpacks Sparkle's command-line tools (generate_keys, sign_update) into the cache, and
# prints their folder on the last line.
#
# Usage: scripts/fetch-updater.sh
#
# Environment:
#   DATFIX_UPDATER_CACHE   download cache (default: ~/Library/Caches/datfix/updater)
#
# Both libraries are MIT-licensed; their notices are in THIRD_PARTY_NOTICES.md.
set -euo pipefail

SPARKLE_VERSION=2.10.1
SPARKLE_SHA256=1a856d2a9edb8e628de88121d7be04cf0e2167f8641650b78fca00b14244cf27
WINSPARKLE_VERSION=0.9.4
WINSPARKLE_SHA256=6037df37fc263bd1650a1c4949681a9d40ffe991d01f35892a406cb5d103c976

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
CACHE="${DATFIX_UPDATER_CACHE:-$HOME/Library/Caches/datfix/updater}"
DEST="$ROOT/app/src-tauri/updater"

fetch() { # url file sha256
  local url="$1" file="$CACHE/dl/$2" sum="$3"
  mkdir -p "$CACHE/dl"
  if [ ! -f "$file" ] || [ "$(shasum -a 256 "$file" | cut -d' ' -f1)" != "$sum" ]; then
    curl -fsSL --retry 3 -o "$file.part" "$url"
    mv "$file.part" "$file"
  fi
  [ "$(shasum -a 256 "$file" | cut -d' ' -f1)" = "$sum" ] || { echo "SHA-256 mismatch: $file" >&2; exit 1; }
}

fetch "https://github.com/sparkle-project/Sparkle/releases/download/$SPARKLE_VERSION/Sparkle-$SPARKLE_VERSION.tar.xz" \
  "Sparkle-$SPARKLE_VERSION.tar.xz" "$SPARKLE_SHA256"
fetch "https://github.com/vslavik/winsparkle/releases/download/v$WINSPARKLE_VERSION/WinSparkle-$WINSPARKLE_VERSION.zip" \
  "WinSparkle-$WINSPARKLE_VERSION.zip" "$WINSPARKLE_SHA256"

SP="$CACHE/sparkle-$SPARKLE_VERSION"
if [ ! -d "$SP/Sparkle.framework" ]; then
  rm -rf "$SP.tmp" && mkdir -p "$SP.tmp"
  tar -xJf "$CACHE/dl/Sparkle-$SPARKLE_VERSION.tar.xz" -C "$SP.tmp"
  rm -rf "$SP" && mv "$SP.tmp" "$SP"
fi
WS="$CACHE/winsparkle-$WINSPARKLE_VERSION"
if [ ! -f "$WS/WinSparkle.dll" ]; then
  rm -rf "$WS.tmp" && mkdir -p "$WS.tmp"
  unzip -q "$CACHE/dl/WinSparkle-$WINSPARKLE_VERSION.zip" "WinSparkle-$WINSPARKLE_VERSION/x64/Release/WinSparkle.dll" -d "$WS.tmp"
  mv "$WS.tmp/WinSparkle-$WINSPARKLE_VERSION/x64/Release/WinSparkle.dll" "$WS.tmp/WinSparkle.dll"
  rm -rf "$WS.tmp/WinSparkle-$WINSPARKLE_VERSION" "$WS" && mv "$WS.tmp" "$WS"
fi

rm -rf "$DEST" && mkdir -p "$DEST"
# -P keeps the framework's symlinks (Versions/Current). cp and not ditto: GitHub runs this on Linux too.
cp -RP "$SP/Sparkle.framework" "$DEST/Sparkle.framework"
cp "$WS/WinSparkle.dll" "$DEST/WinSparkle.dll"
echo "Sparkle $SPARKLE_VERSION and WinSparkle $WINSPARKLE_VERSION in $DEST" >&2
echo "$SP/bin"

#!/bin/bash
# Build, sign, notarize and staple the DATfix macOS app on a Mac.
#
# Why not in GitHub Actions: signing and notarization need a Developer ID certificate and a
# notary credential, which stay on the maintainer's machine. Stapling needs no credential.
#
# Usage: scripts/release-macos.sh [out-dir]          (default out-dir: dist/)
#
# Environment:
#   APPLE_SIGNING_IDENTITY  required. The codesign identity, for example
#                           "Developer ID Application: <Name> (<TEAMID>)". The certificate must
#                           be in the login keychain.
#   DATFIX_NOTARY_PROFILE   required. A `notarytool store-credentials` keychain profile name.
#   DATFIX_UNSIGNED_APP     optional. A DATfix-unsigned.app.tar.gz from the GitHub `release`
#                           workflow. The script then signs that app instead of building one.
#   DATFIX_NOTARYTOOL       optional. A command that takes `notarytool` arguments (default:
#                           `xcrun notarytool`). Set it to a wrapper script to notarize elsewhere.
#
# Output: <out-dir>/DATfix_<v>_macos_universal.dmg and, for Sparkle updates,
# <out-dir>/DATfix_<v>_macos_universal.app.zip (the same notarized app, stapled).
#
# The app embeds Sparkle.framework (scripts/fetch-updater.sh, docs/dev/releasing.md "Updates").
# This script signs Sparkle's helpers with the same identity before it seals the app.
#
# The app bundles ffmpeg and ffprobe (docs/dev/ffmpeg-bundling.md). This script builds them with
# scripts/build-ffmpeg.sh when app/src-tauri/binaries/ has none; Tauri signs them with the same
# identity and the hardened runtime, and the checks below fail if it did not.
#
# Run from a GUI-session shell (codesign may need keychain access).
# Optional: upload to a draft release with
#   gh release upload v<version> <out-dir>/DATfix_<version>_macos_universal.dmg --clobber
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
OUT="${1:-$ROOT/dist}"
IDENTITY="${APPLE_SIGNING_IDENTITY:?set APPLE_SIGNING_IDENTITY to your Developer ID Application identity}"
PROFILE="${DATFIX_NOTARY_PROFILE:?set DATFIX_NOTARY_PROFILE to a notarytool keychain profile}"
NOTARY="${DATFIX_NOTARYTOOL:-}"
VERSION="$(sed -n 's/.*"version": *"\([^"]*\)".*/\1/p' "$ROOT/app/package.json" | head -1)"
[ -n "$VERSION" ] || { echo "could not read the version from app/package.json" >&2; exit 1; }
TARGET=universal-apple-darwin
BUNDLE="$ROOT/target/$TARGET/release/bundle"
FINAL="$OUT/DATfix_${VERSION}_macos_universal.dmg"

step() { printf '\n== %s\n' "$*"; }

APP="$BUNDLE/macos/DATfix.app"
if [ -n "${DATFIX_UNSIGNED_APP:-}" ]; then
  step "Unpack the app built on GitHub"
  rm -rf "$BUNDLE/macos"
  mkdir -p "$BUNDLE/macos"
  tar -xzf "$DATFIX_UNSIGNED_APP" -C "$BUNDLE/macos"
  [ "$(plutil -extract CFBundleShortVersionString raw "$APP/Contents/Info.plist")" = "$VERSION" ] ||
    { echo "the app from GitHub is not version $VERSION" >&2; exit 1; }
  # Sparkle comes from a fresh copy, checked against its pinned checksum, not from the archive.
  SPARKLE_BIN="$("$ROOT/scripts/fetch-updater.sh")"
  rm -rf "$APP/Contents/Frameworks/Sparkle.framework"
  ditto "$ROOT/app/src-tauri/updater/Sparkle.framework" "$APP/Contents/Frameworks/Sparkle.framework"
  # Tauri signs ffmpeg and ffprobe in a local build; here they come unsigned.
  codesign --force --timestamp --options runtime --sign "$IDENTITY" \
    "$APP/Contents/MacOS/ffmpeg" "$APP/Contents/MacOS/ffprobe"
else
  SIDECARS="$ROOT/app/src-tauri/binaries"
  if [ ! -x "$SIDECARS/ffmpeg-$TARGET" ] || [ ! -x "$SIDECARS/ffprobe-$TARGET" ]; then
    step "Build the bundled ffmpeg and ffprobe ($TARGET)"
    "$ROOT/scripts/build-ffmpeg.sh" "$TARGET"
  fi

  step "Fetch the update library (Sparkle)"
  SPARKLE_BIN="$("$ROOT/scripts/fetch-updater.sh")"

  step "Build and sign DATfix $VERSION ($IDENTITY)"
  rustup target add aarch64-apple-darwin x86_64-apple-darwin >/dev/null
  (cd "$ROOT/app" && npm ci --silent)
  # tauri.ffmpeg.conf.json adds the ffmpeg/ffprobe sidecars, tauri.sparkle.conf.json the
  # Sparkle framework. Only the .app is bundled here: Sparkle's helpers must be signed again
  # (below) before the app is sealed, so the .dmg is made afterwards from the final app.
  (cd "$ROOT/app" && APPLE_SIGNING_IDENTITY="$IDENTITY" CI=true \
    cargo tauri build --target "$TARGET" --bundles app \
      --config src-tauri/tauri.ffmpeg.conf.json --config src-tauri/tauri.sparkle.conf.json)
fi

step "Sign Sparkle's helpers and the app ($IDENTITY)"
"$ROOT/scripts/sign-sparkle.sh" "$APP" "$IDENTITY"
FW="$APP/Contents/Frameworks/Sparkle.framework"
codesign --verify --deep --strict "$APP"
SIGINFO="$(codesign -dv "$APP" 2>&1)"
[[ "$SIGINFO" == *"(runtime)"* ]] || { echo "hardened runtime missing" >&2; exit 1; }
TEAM="$(sed -n 's/^TeamIdentifier=//p' <<<"$SIGINFO")"
# Notarization rejects any executable without a Developer ID signature and the hardened runtime.
check_signed() { # path
  local info
  codesign --verify --strict "$1"
  info="$(codesign -dv "$1" 2>&1)"
  [[ "$info" == *"(runtime)"* ]] || { echo "$1: hardened runtime missing" >&2; exit 1; }
  [ "$(sed -n 's/^TeamIdentifier=//p' <<<"$info")" = "$TEAM" ] ||
    { echo "$1 is not signed by the app's team ($TEAM)" >&2; exit 1; }
}
for bin in ffmpeg ffprobe; do
  SIDE="$APP/Contents/MacOS/$bin"
  [ -x "$SIDE" ] || { echo "$bin is missing from the app" >&2; exit 1; }
  check_signed "$SIDE"
  ARCHS="$(lipo -archs "$SIDE")"
  [[ "$ARCHS" == *arm64* && "$ARCHS" == *x86_64* ]] || { echo "$bin is not universal" >&2; exit 1; }
done
for part in XPCServices/Installer.xpc XPCServices/Downloader.xpc Autoupdate Updater.app; do
  check_signed "$FW/Versions/B/$part"
done
check_signed "$FW"
plutil -extract SUPublicEDKey raw "$APP/Contents/Info.plist" >/dev/null ||
  { echo "SUPublicEDKey is missing from Info.plist" >&2; exit 1; }

step "Make the .dmg"
DMG="$BUNDLE/dmg/DATfix_${VERSION}_universal.dmg"
STAGE="$(mktemp -d -t datfix-dmg)"
ditto "$APP" "$STAGE/DATfix.app"
ln -s /Applications "$STAGE/Applications"
mkdir -p "$BUNDLE/dmg"
rm -f "$DMG"
hdiutil create -quiet -volname DATfix -srcfolder "$STAGE" -fs HFS+ -format UDZO -ov "$DMG"
rm -rf "$STAGE"
codesign --force --timestamp --sign "$IDENTITY" "$DMG"
codesign --verify "$DMG"

mkdir -p "$OUT"
cp "$DMG" "$FINAL"

if [ -n "$NOTARY" ]; then
  step "Notarize via $(basename "$NOTARY") (profile $PROFILE)"
  bash "$NOTARY" submit "$FINAL" --keychain-profile "$PROFILE" --wait --timeout 30m
else
  step "Notarize via xcrun notarytool (profile $PROFILE)"
  xcrun notarytool submit "$FINAL" --keychain-profile "$PROFILE" --wait --timeout 30m
fi

step "Staple and verify"
xcrun stapler staple "$FINAL"
DMGCHECK="$(spctl -a -vv -t open --context context:primary-signature "$FINAL" 2>&1)"; echo "$DMGCHECK"
[[ "$DMGCHECK" == *"Notarized Developer ID"* ]]
MNT="$(hdiutil attach -readonly -nobrowse "$FINAL" | awk -F'\t' '/\/Volumes\//{print $NF}')"
trap 'hdiutil detach -quiet "$MNT" 2>/dev/null || true' EXIT
APPCHECK="$(spctl -a -vv "$MNT/DATfix.app" 2>&1)"; echo "$APPCHECK"
[[ "$APPCHECK" == *"Notarized Developer ID"* ]]
hdiutil detach -quiet "$MNT"; trap - EXIT

# The update archive for Sparkle: the same app, with the notarization ticket stapled to it
# (the ticket for the .dmg covers the app inside), zipped with ditto as Sparkle documents.
step "Update archive (Sparkle)"
ZIP="$OUT/DATfix_${VERSION}_macos_universal.app.zip"
xcrun stapler staple "$APP"
# Capture first: `spctl | grep -q` fails under pipefail when grep exits before spctl is done.
APPCHECK="$(spctl -a -vv "$APP" 2>&1)"; echo "$APPCHECK"
[[ "$APPCHECK" == *"Notarized Developer ID"* ]] || { echo "the app is not notarized" >&2; exit 1; }
rm -f "$ZIP"
ditto -c -k --sequesterRsrc --keepParent "$APP" "$ZIP"

(cd "$OUT" && shasum -a 256 "$(basename "$FINAL")" "$(basename "$ZIP")")
echo "Sparkle tools: $SPARKLE_BIN"
echo "Done: $FINAL"

#!/bin/bash
# Signs the Sparkle framework inside DATfix.app with our Developer ID, then seals the app again.
# Called by scripts/release-macos.sh after `tauri build --bundles app`.
#
# Usage: scripts/sign-sparkle.sh <DATfix.app> <codesign identity>
#
# Sparkle ships ad-hoc signed helpers. Notarization needs every executable signed with a
# Developer ID, the hardened runtime and a secure timestamp, from the inside out. This is the
# order in Sparkle's documentation ("Sandboxing and code signing"); the Downloader service keeps
# its entitlements.
set -euo pipefail
APP="${1:?usage: sign-sparkle.sh <app> <identity>}"
IDENTITY="${2:?usage: sign-sparkle.sh <app> <identity>}"
FW="$APP/Contents/Frameworks/Sparkle.framework"
[ -d "$FW" ] || { echo "Sparkle.framework is missing from $APP" >&2; exit 1; }
SIGN=(codesign --force --timestamp --options runtime --sign "$IDENTITY")
"${SIGN[@]}" "$FW/Versions/B/XPCServices/Installer.xpc"
"${SIGN[@]}" --preserve-metadata=entitlements "$FW/Versions/B/XPCServices/Downloader.xpc"
"${SIGN[@]}" "$FW/Versions/B/Autoupdate"
"${SIGN[@]}" "$FW/Versions/B/Updater.app"
"${SIGN[@]}" "$FW"
"${SIGN[@]}" "$APP"
codesign --verify --deep --strict "$APP"

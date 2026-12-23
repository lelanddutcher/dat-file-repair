#!/bin/bash
# Make every DATfix release asset. With --from-github (the usual way), GitHub's `release`
# workflow builds and this Mac signs. Without it, macOS is built on this Mac and Windows on a
# Windows build host reached by ssh. The procedure is in docs/dev/releasing.md.
#
# Usage: scripts/release-local.sh [options]
#
#   --dev            Name the assets 0.0.0-dev+<short sha> (a dry run). The binaries keep the
#                    version in Cargo.toml. Without --dev the version is the one in Cargo.toml
#                    and app/package.json, which must agree.
#   --version <v>    Fail unless the app and crate versions equal <v> (a release check).
#   --from-github    Take the Windows assets, the unsigned Mac app and the Mac CLI from the
#                    `release` workflow run for this commit (a pushed v* tag starts one; with
#                    --dev, start it by hand). Waits for the run and fails unless all of it
#                    passed. Nothing is compiled here; needs --sign.
#   --skip-windows   Build only the macOS assets. The run is then incomplete and gets no
#                    SHA256SUMS.txt.
#   --sign           Sign and notarize the macOS app with scripts/release-macos.sh. Needs
#                    APPLE_SIGNING_IDENTITY and DATFIX_NOTARY_PROFILE and the maintainer's
#                    keychain; see that script.
#   --draft-release  After the build, create a draft GitHub Release for tag v<version> and
#                    upload the assets. The tag must exist on GitHub and point at HEAD. Uses no
#                    GitHub runners.
#   --out <dir>      Output root (default: dist). The assets go to <dir>/<version>/.
#
# Assets (in <out>/<version>/):
#   DATfix_<v>_macos_universal.dmg               desktop app, Apple silicon + Intel
#   DATfix_<v>_macos_universal.app.zip           the same app, for Sparkle updates
#   DATfix_<v>_windows_x64-setup.exe             desktop app installer (NSIS)
#   DATfix_<v>_windows_x64_en-US.msi             desktop app installer (MSI)
#   datfix-cli-<v>-aarch64-apple-darwin.tar.gz   CLI + README.md + LICENSE
#   datfix-cli-<v>-x86_64-apple-darwin.tar.gz
#   datfix-cli-<v>-x86_64-pc-windows-msvc.zip
#   ffmpeg-<f>.tar.xz, dav1d-<d>.tar.xz, build-ffmpeg.sh   source of the bundled LGPL ffmpeg
#   SHA256SUMS.txt
# Logs, the release notes and appcast.xml go to <out>/<version>.logs/.
#
# Updates: the app embeds Sparkle (macOS) or WinSparkle (Windows), fetched by
# scripts/fetch-updater.sh. After the build, Sparkle's sign_update signs the macOS .app.zip and
# the Windows setup .exe with the EdDSA key in the login keychain (account "datfix"), and
# scripts/appcast.py adds them to <out>/<version>.logs/appcast.xml. For a real version (not
# --dev) it also adds them to docs/appcast.xml, which you commit after the release is published.
# DATFIX_APPCAST_BASE replaces the download URL folder (a local test server).
#
# The ffmpeg sidecars are built by scripts/build-ffmpeg.sh on this Mac (the Windows ones are
# cross-built with mingw-w64) and cached by the SHA-256 of the script's code in
# $DATFIX_FFMPEG_CACHE (default: ~/Library/Caches/datfix/ffmpeg/<hash>/<target>/).
#
# Environment: see scripts/lib-local.sh (DATFIX_WIN_HOST, DATFIX_WIN_SSH_OPTS,
# DATFIX_GATE_CMD). The whole run is at background priority (taskpolicy -b).
set -euo pipefail

# shellcheck source=scripts/lib-local.sh
. "$(cd "$(dirname "$0")" && pwd)/lib-local.sh"
be_background "$0" "$@"

DEV=0 WANT_VERSION="" WINDOWS=1 GITHUB=0 SIGN=0 DRAFT=0 OUT_ROOT="$ROOT/dist"
while [ $# -gt 0 ]; do
  case "$1" in
    --dev) DEV=1 ;;
    --version) WANT_VERSION="${2:?--version needs a value}"; shift ;;
    --from-github) GITHUB=1 ;;
    --skip-windows) WINDOWS=0 ;;
    --sign) SIGN=1 ;;
    --draft-release) DRAFT=1 ;;
    --out) OUT_ROOT="${2:?--out needs a value}"; shift ;;
    -h | --help) sed -n '2,/^set -euo/p' "$0" | sed '$d; s/^# \{0,1\}//'; exit 0 ;;
    *) die "unknown option $1 (see --help)" ;;
  esac
  shift
done
[ $GITHUB = 0 ] || { [ $SIGN = 1 ] && [ $WINDOWS = 1 ]; } || die "--from-github needs --sign, and not --skip-windows"
[ $DRAFT = 0 ] || [ $DEV = 0 ] || die "--draft-release needs a real version, not --dev"
[ $DRAFT = 0 ] || [ $WINDOWS = 1 ] || die "--draft-release needs the Windows assets"

MAC_TARGET=universal-apple-darwin
WIN_TARGET=x86_64-pc-windows-msvc
MAC_CLI_TARGETS="aarch64-apple-darwin x86_64-apple-darwin"
CACHE_ROOT="${DATFIX_FFMPEG_CACHE:-$HOME/Library/Caches/datfix/ffmpeg}"
T_START=$(date +%s)
cd "$ROOT"

# ---- 1. Preflight: clean tree, versions, tools ---------------------------------------------
step "Preflight"
need git cargo jq lipo hdiutil shasum python3
[ $GITHUB = 1 ] || need rustup npm trunk x86_64-w64-mingw32-objdump
[ -z "$(git status --porcelain)" ] || { git status --short; die "the working tree is not clean; commit or stash first"; }
SHA="$(git rev-parse HEAD)"
SHORT="$(git rev-parse --short=7 HEAD)"

meta="$(cargo metadata --no-deps --format-version 1)"
crate_version() { jq -r --arg n "$1" '.packages[] | select(.name == $n) | .version' <<<"$meta"; }
BASE_VERSION="$(crate_version datfix-app)"
tauri_version="$(jq -r '.version // empty' app/src-tauri/tauri.conf.json)"
fail=0
check_version() {
  if [ "$2" != "$BASE_VERSION" ]; then echo "  $1: $2 (expected $BASE_VERSION)" >&2; fail=1; else echo "  $1: $2"; fi
}
check_version "crate datfix-app" "$BASE_VERSION"
[ -z "$tauri_version" ] || check_version "app/src-tauri/tauri.conf.json" "$tauri_version"
check_version "app/package.json" "$(jq -r .version app/package.json)"
for crate in datfix datfix-core; do check_version "crate $crate" "$(crate_version "$crate")"; done
[ $fail = 0 ] || die "the versions disagree; bump [workspace.package] in Cargo.toml and app/package.json together"
if [ -n "$WANT_VERSION" ] && [ "$WANT_VERSION" != "$BASE_VERSION" ]; then
  die "--version $WANT_VERSION, but the app and crates are $BASE_VERSION"
fi
if [ $DEV = 1 ]; then VERSION="0.0.0-dev+$SHORT"; else VERSION="$BASE_VERSION"; fi
if [ $DRAFT = 1 ]; then
  need gh
  [ "$(git rev-parse -q --verify "refs/tags/v$VERSION^{commit}" || true)" = "$SHA" ] ||
    die "tag v$VERSION must exist and point at HEAD ($SHORT) for --draft-release"
  git ls-remote --exit-code --tags origin "refs/tags/v$VERSION" >/dev/null ||
    die "tag v$VERSION is not on GitHub yet: git push origin v$VERSION"
fi
step "Update libraries (Sparkle, WinSparkle)"
SPARKLE_BIN="$(scripts/fetch-updater.sh)"
[ -x "$SPARKLE_BIN/sign_update" ] || die "Sparkle's sign_update is missing from $SPARKLE_BIN"
if [ $GITHUB = 1 ]; then
  need gh
  GH_RUN="$(gh run list --workflow release.yml --commit "$SHA" --limit 1 --json databaseId --jq '.[0].databaseId // empty')"
  [ -n "$GH_RUN" ] || die "no release workflow run for $SHORT on GitHub (push the tag, or: gh workflow run release.yml --ref <branch>)"
elif [ $WINDOWS = 1 ]; then
  win_ps "'windows host ok'" >/dev/null || die "cannot reach the Windows build host $(win_host) by ssh"
fi

OUT="$OUT_ROOT/$VERSION"
LOGS="$OUT_ROOT/$VERSION.logs"
rm -rf "$OUT" "$LOGS"
mkdir -p "$OUT" "$LOGS"
echo "DATfix $VERSION from $SHORT -> $OUT"
if [ $GITHUB = 1 ]; then echo "Built by GitHub run $GH_RUN"
elif [ $WINDOWS = 1 ]; then echo "Windows host: $(win_host)"
else echo "Windows: skipped"; fi

trap 'stop_gate_watcher; print_timings' EXIT
start_gate_watcher

# ---- 2. ffmpeg sidecars ---------------------------------------------------------------------
# The key is the hash of the script's code: comment and blank lines are left out, so a comment
# edit does not force a rebuild.
FF_HASH="$(grep -v -E '^[[:space:]]*(#|$)' scripts/build-ffmpeg.sh | shasum -a 256 | cut -d' ' -f1)"
CACHE="$CACHE_ROOT/$FF_HASH"
export FFMPEG_WORK="$CACHE_ROOT/work"

check_sidecars() { # target dir
  local t="$1" d="$2" b dlls archs
  if [ "$t" = "$WIN_TARGET" ]; then
    for b in ffmpeg ffprobe; do
      dlls="$(x86_64-w64-mingw32-objdump -p "$d/$b-$t.exe" | awk '/DLL Name/{print tolower($3)}' | tr '\n' ' ')"
      echo "  $b.exe needs: $dlls"
      if echo "$dlls" | grep -E 'libgcc|libwinpthread|libstdc|libdav1d'; then die "$b.exe needs a mingw DLL"; fi
    done
  else
    for b in ffmpeg ffprobe; do
      archs="$(lipo -archs "$d/$b-$t")"
      [[ "$archs" == *arm64* && "$archs" == *x86_64* ]] || die "$b-$t is not universal ($archs)"
      echo "  $b: $archs, $("$d/$b-$t" -hide_banner -version | head -1)"
    done
    "$d/ffmpeg-$t" -hide_banner -buildconf | grep -q -- --enable-libdav1d || die "ffmpeg has no libdav1d"
    if "$d/ffmpeg-$t" -hide_banner -buildconf | grep -E -- '--enable-(gpl|nonfree)'; then
      die "GPL or non-free component in the ffmpeg build"
    fi
  fi
}

sidecars() { # target: build into the cache unless it is there
  local t="$1" dir="$CACHE/$1"
  if [ -d "$dir" ]; then
    echo "reusing $t sidecars from the cache ($FF_HASH)"
  else
    gate_wait
    echo "building $t sidecars (log: $LOGS/ffmpeg-$t.log)"
    local tmp="$CACHE/.tmp-$t-$$"
    rm -rf "$tmp"
    scripts/build-ffmpeg.sh "$t" "$tmp" >"$LOGS/ffmpeg-$t.log" 2>&1 ||
      { tail -30 "$LOGS/ffmpeg-$t.log" >&2; die "build-ffmpeg.sh $t failed"; }
    check_sidecars "$t" "$tmp"
    mv "$tmp" "$dir"
  fi
  check_sidecars "$t" "$dir"
}

if [ $GITHUB = 0 ]; then
step "ffmpeg sidecars (cache $CACHE)"
timed "ffmpeg sidecars, macOS" - sidecars "$MAC_TARGET"
if [ $WINDOWS = 1 ]; then timed "ffmpeg sidecars, Windows" - sidecars "$WIN_TARGET"; fi
mkdir -p app/src-tauri/binaries
rm -f app/src-tauri/binaries/ff*-*
cp -p "$CACHE/$MAC_TARGET"/ff*-* app/src-tauri/binaries/
chmod 755 app/src-tauri/binaries/*

# ---- 2b. The web page (Rust interface, WebAssembly), built once for both systems ----------
step "Web page (trunk build)"
gate_wait
timed "web page (trunk build)" - build_web
fi

# ---- 3. Windows, on the build host, in the background ---------------------------------------
windows_build() {
  local t0
  t0=$(date +%s)
  win_upload_source
  win_put "$CACHE/$WIN_TARGET/ffmpeg-$WIN_TARGET.exe" "$CACHE/$WIN_TARGET/ffprobe-$WIN_TARGET.exe" \
    app/src-tauri/updater/WinSparkle.dll "$(win_host):$WIN_WORK/in/"
  echo "upload: $(( $(date +%s) - t0 ))s"
  t0=$(date +%s)
  win_run -Mode release -Sidecars "$WIN_WORK\\in" -Updater "$WIN_WORK\\in\\WinSparkle.dll" -Version "$VERSION"
  echo "remote build: $(( $(date +%s) - t0 ))s"
  t0=$(date +%s)
  local f
  for f in "DATfix_${VERSION}_windows_x64-setup.exe" "DATfix_${VERSION}_windows_x64_en-US.msi" \
    "datfix-cli-${VERSION}-$WIN_TARGET.zip"; do
    win_put "$(win_host):$WIN_WORK/out/$f" "$OUT/$f"
    chmod 644 "$OUT/$f"  # scp from Windows gives 0600 or 0700
  done
  echo "download: $(( $(date +%s) - t0 ))s"
}
WIN_PID=""
if [ $WINDOWS = 1 ] && [ $GITHUB = 0 ]; then
  step "Windows build started on $(win_host) (log: $LOGS/windows.log)"
  WIN_T0=$(date +%s)
  windows_build >"$LOGS/windows.log" 2>&1 &
  WIN_PID=$!
fi

# ---- 3b. Everything from GitHub -------------------------------------------------------------
from_github() {
  # Exits non-zero when any job failed, the installer smoke test included.
  gh run watch "$GH_RUN" --interval 30 --exit-status >/dev/null
  gh run download "$GH_RUN" -n windows-release -D "$LOGS/github"
  gh run download "$GH_RUN" -n macos-unsigned -D "$LOGS/github"
  mv "$LOGS/github/"*_windows_* "$LOGS/github/"datfix-cli-* "$OUT/"
  chmod 644 "$OUT"/*
  export DATFIX_UNSIGNED_APP="$LOGS/github/DATfix-unsigned.app.tar.gz"
}
if [ $GITHUB = 1 ]; then
  step "Wait for GitHub run $GH_RUN, then download"
  from_github
fi

# ---- 4. macOS -------------------------------------------------------------------------------
mac_app() {
  if [ $GITHUB = 0 ]; then
    gate_wait
    rustup target add aarch64-apple-darwin x86_64-apple-darwin >/dev/null
    (cd app && npm ci --no-audit --no-fund)
  fi
  if [ $SIGN = 1 ]; then
    scripts/release-macos.sh "$LOGS/signed"
    cp "$(ls "$LOGS"/signed/DATfix_*_macos_universal.dmg | head -1)" "$OUT/DATfix_${VERSION}_macos_universal.dmg"
    cp "$(ls "$LOGS"/signed/DATfix_*_macos_universal.app.zip | head -1)" "$OUT/DATfix_${VERSION}_macos_universal.app.zip"
    return
  fi
  # CI=true skips the Finder layout script in the .dmg step (it needs an automation
  # permission). The .dmg is plain but valid. scripts/setfile-shim/SetFile sets the volume
  # icon with xattr where SetFile fails on disk images (macOS 27). bundle_dmg.sh fails now and
  # then; retry.
  local attempt
  for attempt in 1 2 3; do
    (cd app && PATH="$ROOT/scripts/setfile-shim:$PATH" CI=true npx tauri build --target "$MAC_TARGET" --config src-tauri/tauri.ffmpeg.conf.json --config src-tauri/tauri.sparkle.conf.json --config src-tauri/tauri.prebuilt.conf.json) && break
    [ $attempt -lt 3 ] || die "tauri build failed 3 times"
    echo "tauri build failed (attempt $attempt of 3); retrying"
    hdiutil info | awk '/^\/dev\/disk/ && /Apple_HFS/ {print $1}' | xargs -n1 hdiutil detach -force 2>/dev/null || true
    rm -f "target/$MAC_TARGET/release/bundle/macos/"rw.*.dmg
    sleep 20
  done
  local dmgs=("target/$MAC_TARGET"/release/bundle/dmg/DATfix_*_universal.dmg)
  [ ${#dmgs[@]} = 1 ] && [ -f "${dmgs[0]}" ] || die "expected one .dmg, found: ${dmgs[*]}"
  cp "${dmgs[0]}" "$OUT/DATfix_${VERSION}_macos_universal.dmg"
  ditto -c -k --sequesterRsrc --keepParent "target/$MAC_TARGET/release/bundle/macos/DATfix.app" \
    "$OUT/DATfix_${VERSION}_macos_universal.app.zip"
}

mac_cli() {
  gate_wait
  local args=() t stage
  for t in $MAC_CLI_TARGETS; do args+=(--target "$t"); done
  cargo build --release --locked -p datfix "${args[@]}"
  for t in $MAC_CLI_TARGETS; do
    stage="$(mktemp -d -t datfix-cli)"
    cp "target/$t/release/datfix" README.md LICENSE "$stage/"
    tar -czf "$OUT/datfix-cli-${VERSION}-$t.tar.gz" -C "$stage" datfix README.md LICENSE
    rm -rf "$stage"
  done
}

step "macOS app (log: $LOGS/macos-app.log)"
timed "macOS app + dmg" "$LOGS/macos-app.log" mac_app
if [ $GITHUB = 0 ]; then
  step "macOS CLI (log: $LOGS/macos-cli.log)"
  timed "macOS CLI (2 targets)" "$LOGS/macos-cli.log" mac_cli
fi

# ---- 5. Contents checks ---------------------------------------------------------------------
# `lipo -verify_arch` with two architectures fails on recent macOS ("requires exactly one input
# file"), so compare the list instead.
is_universal() { local a; a=" $(lipo -archs "$1") "; [[ "$a" == *" arm64 "* && "$a" == *" x86_64 "* ]]; }
check_dmg() {
  local dmg="$OUT/DATfix_${VERSION}_macos_universal.dmg" mnt b
  mnt="$(mktemp -d -t datfix-dmg)"
  hdiutil attach -readonly -nobrowse -noautoopen -mountpoint "$mnt" "$dmg" >/dev/null
  local app="$mnt/DATfix.app/Contents" rc=0
  (
    for b in ffmpeg ffprobe; do
      test -x "$app/MacOS/$b" || { echo "$b is missing from the .dmg"; exit 1; }
      is_universal "$app/MacOS/$b" || { echo "$b in the .dmg is not universal"; exit 1; }
      echo "  dmg: MacOS/$b $(lipo -archs "$app/MacOS/$b")"
    done
    is_universal "$app/MacOS/datfix-app" || { echo "the app binary is not universal"; exit 1; }
    test -f "$app/Resources/THIRD_PARTY_NOTICES.md" || { echo "THIRD_PARTY_NOTICES.md is missing from the .dmg"; exit 1; }
    test -x "$app/Frameworks/Sparkle.framework/Versions/B/Sparkle" || { echo "Sparkle.framework is missing from the .dmg"; exit 1; }
    plutil -extract SUPublicEDKey raw "$app/Info.plist" >/dev/null || { echo "SUPublicEDKey is missing from Info.plist"; exit 1; }
    echo "  dmg: Frameworks/Sparkle.framework present; Info.plist has SUPublicEDKey"
    if "$app/MacOS/ffmpeg" -hide_banner -buildconf | grep -E -- '--enable-(gpl|nonfree)'; then exit 1; fi
    echo "  dmg: Resources/THIRD_PARTY_NOTICES.md present; app binary universal"
  ) || rc=$?  # every check above exits explicitly; `||` keeps the detach below running
  hdiutil detach -quiet "$mnt" || hdiutil detach -force -quiet "$mnt" || true
  rmdir "$mnt" 2>/dev/null || true
  return $rc
}
check_cli() {
  local t
  for t in $MAC_CLI_TARGETS; do
    tar -tzf "$OUT/datfix-cli-${VERSION}-$t.tar.gz" | sort | tr '\n' ' ' | grep -q '^LICENSE README.md datfix $' ||
      die "datfix-cli-${VERSION}-$t.tar.gz has the wrong contents"
  done
  echo "  CLI archives: datfix README.md LICENSE"
}
step "Check the macOS assets"
timed "macOS contents checks" - check_dmg
timed "macOS CLI archive check" - check_cli

if [ -n "$WIN_PID" ]; then
  step "Wait for the Windows build"
  if wait "$WIN_PID"; then
    printf '%-34s %6ss %s\n' "Windows (upload+build+download)" "$(( $(date +%s) - WIN_T0 ))" ok >>"$TIMINGS_FILE"
    grep -E '^(upload|remote build|download):' "$LOGS/windows.log" | sed 's/^/  /'
  else
    printf '%-34s %6ss %s\n' "Windows (upload+build+download)" "$(( $(date +%s) - WIN_T0 ))" FAILED >>"$TIMINGS_FILE"
    tail -40 "$LOGS/windows.log" >&2
    die "the Windows build failed; see $LOGS/windows.log"
  fi
  # The installer contents were checked on the Windows host (7-Zip listing of the setup .exe,
  # administrative unpack of the .msi). Show that part of the log.
  sed -n '/Check that the installers/,/Build the command-line tool/p' "$LOGS/windows.log" | grep -E 'ffmpeg|ffprobe|NOTICES|WinSparkle' | sed 's/^/  /' || true
fi
if [ $WINDOWS = 1 ]; then
  unzip -Z1 "$OUT/datfix-cli-${VERSION}-$WIN_TARGET.zip" | sort | tr '\n' ' ' | grep -q '^LICENSE README.md datfix.exe $' ||
    die "the Windows CLI zip has the wrong contents"
  echo "  Windows CLI zip: datfix.exe README.md LICENSE"
fi

# ---- 6. ffmpeg source (LGPL 2.1 section 6) --------------------------------------------------
step "ffmpeg and dav1d source"
scripts/build-ffmpeg.sh sources "$OUT" | sed 's/^/  /'

# ---- 7. Release notes, SHA256SUMS -----------------------------------------------------------
python3 -I - "$VERSION" "v$VERSION" "$LOGS/release-notes.md" <<'PY'
import sys
version, tag, out = sys.argv[1:4]
readme = open("README.md", encoding="utf-8").read()
parts = readme.split("## Supported cameras", 1)
if len(parts) != 2:
    sys.exit("README.md has no '## Supported cameras' section")
table = "\n".join(l for l in parts[1].split("\n## ", 1)[0].splitlines() if l.startswith("|"))
if not table:
    sys.exit("README.md has no Supported cameras table")
notes = open(".github/workflows/release-notes.md", encoding="utf-8").read()
notes = (notes.replace("{{VERSION}}", version).replace("{{TAG}}", tag)
              .replace("{{CAMERAS}}", "## Supported cameras\n\n" + table))
# The table's links are relative to the README; a release page needs whole addresses.
notes = notes.replace("](docs/", f"](https://github.com/lelanddutcher/dat-file-repair/blob/{tag}/docs/")
# GitHub shows every line break of a release text, so join the wrapped lines of a paragraph.
lines = []
for line in notes.splitlines():
    new_block = not line.strip() or line.lstrip().startswith(("#", "- ", "|", "<"))
    if lines and not new_block and lines[-1].strip() and not lines[-1].startswith(("#", "|", "<")):
        lines[-1] += " " + line.strip()
    else:
        lines.append(line)
open(out, "w", encoding="utf-8").write("\n".join(lines) + "\n")
PY

step "Check names and write SHA256SUMS.txt"
expected=("DATfix_${VERSION}_macos_universal.dmg"
  "DATfix_${VERSION}_macos_universal.app.zip"
  "datfix-cli-${VERSION}-aarch64-apple-darwin.tar.gz"
  "datfix-cli-${VERSION}-x86_64-apple-darwin.tar.gz")
[ $WINDOWS = 0 ] || expected+=("DATfix_${VERSION}_windows_x64-setup.exe"
  "DATfix_${VERSION}_windows_x64_en-US.msi"
  "datfix-cli-${VERSION}-$WIN_TARGET.zip")
(
  cd "$OUT"
  for f in "${expected[@]}" ffmpeg-*.tar.xz dav1d-*.tar.xz build-ffmpeg.sh; do
    [ -s "$f" ] || die "missing asset $f"
  done
  if [ $WINDOWS = 1 ]; then
    shasum -a 256 -- * | LC_ALL=C sort -k2 >SHA256SUMS.txt
    shasum -a 256 -c SHA256SUMS.txt >/dev/null
    echo "  SHA256SUMS.txt: $(wc -l <SHA256SUMS.txt | tr -d ' ') files, verified"
  else
    echo "  --skip-windows: incomplete release, no SHA256SUMS.txt"
  fi
)

# ---- 8. Update feed: sign the update archives, write the appcast entry ----------------------
if [ $WINDOWS = 1 ]; then
  step "Sign the update archives and write the appcast entry"
  MAC_ZIP="$OUT/DATfix_${VERSION}_macos_universal.app.zip"
  WIN_SETUP="$OUT/DATfix_${VERSION}_windows_x64-setup.exe"
  # sign_update reads the private key from the login keychain; it never leaves it.
  MAC_SIG="$("$SPARKLE_BIN/sign_update" --account datfix "$MAC_ZIP")" || die "sign_update failed for $MAC_ZIP"
  WIN_SIG="$("$SPARKLE_BIN/sign_update" --account datfix "$WIN_SETUP")" || die "sign_update failed for $WIN_SETUP"
  # The key in the keychain must be the one whose public half the app carries, and each
  # signature must verify with it.
  PUB="$(plutil -extract SUPublicEDKey raw app/src-tauri/Info.plist)"
  [ "$("$SPARKLE_BIN/generate_keys" --account datfix -p)" = "$PUB" ] ||
    die "the keychain key (account datfix) does not match SUPublicEDKey in app/src-tauri/Info.plist"
  for pair in "$MAC_ZIP|$MAC_SIG" "$WIN_SETUP|$WIN_SIG"; do
    f="${pair%%|*}"; s="$(sed -n 's/.*sparkle:edSignature="\([^"]*\)".*/\1/p' <<<"${pair#*|}")"
    "$SPARKLE_BIN/sign_update" --account datfix --verify "$f" "$s" >/dev/null ||
      die "the signature of $(basename "$f") does not verify"
    echo "  $(basename "$f"): signed, verified"
  done
  MIN_MACOS="$(jq -r '.bundle.macOS.minimumSystemVersion' app/src-tauri/tauri.conf.json)"
  if [ -f docs/appcast.xml ]; then cp docs/appcast.xml "$LOGS/appcast.xml"; fi
  python3 -I scripts/appcast.py "$LOGS/appcast.xml" "$VERSION" "$MIN_MACOS" \
    "$MAC_ZIP" "$MAC_SIG" "$WIN_SETUP" "$WIN_SIG" | sed 's/^/  /'
  if [ $DEV = 0 ] && [ -z "${DATFIX_APPCAST_BASE:-}" ]; then
    cp "$LOGS/appcast.xml" docs/appcast.xml
    echo "  docs/appcast.xml updated: commit it to main after the release is published"
  fi
fi

# ---- 9. Optional: draft GitHub Release ------------------------------------------------------
if [ $DRAFT = 1 ]; then
  step "Draft GitHub Release v$VERSION"
  gh release create "v$VERSION" "$OUT"/* --draft --verify-tag \
    --title "DATfix $VERSION" --notes-file "$LOGS/release-notes.md"
fi

step "Assets in $OUT"
ls -l "$OUT" | tail -n +2
printf '%-34s %6ss\n' "total" "$(( $(date +%s) - T_START ))" >>"$TIMINGS_FILE"

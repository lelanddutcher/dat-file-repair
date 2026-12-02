#!/bin/bash
# Copies the shared Leptos interface shell from a FootageFix checkout into DATfix, then applies
# DATfix's own changes to it. See docs/dev/ui-shell.md.
#
# Usage: scripts/sync-ui-shell.sh <footagefix-checkout> [<commit>]
#            Copy, patch and record the source. With <commit> (for example `main` or a SHA), the
#            files come from that commit through `git archive`, so the checkout's working tree
#            and uncommitted changes are not used (and nothing in it is changed).
#        scripts/sync-ui-shell.sh --check
#            Check that the copy was not edited since the last sync.
#
# What it copies (FootageFix path -> DATfix path):
#
#   app/ui/shell/                 -> app/ui/shell/        the shell crate (components, store,
#                                                         model, design tokens in styles/)
#   app/protocol/                 -> app/protocol/        the job contract (JobEvent, FileRow…)
#   app/ui/styles/fonts.css       -> app/ui/styles/fonts.css
#   app/ui/assets/fonts/          -> app/ui/assets/fonts/ Inter and IBM Plex Mono (SIL OFL)
#   app/ui/assets/boot-errors.js  -> app/ui/assets/boot-errors.js
#
# After the copy, "FOOTAGEFIX_DEV_" becomes "DATFIX_DEV_" (the test-hook variables), and
# app/ui/shell-datfix.patch is applied with `git apply`. The patch holds the shell's extension
# points DATfix needs until FootageFix carries them too. If the patch no longer applies, the
# sync stops: make the change by hand on the fresh copy, then write the patch again with
# `git diff -- app/ui/shell app/protocol > app/ui/shell-datfix.patch` against the plain copy.
#
# DATfix's own files are never touched: app/ui/src/ (the DATfix crate: config, card recovery),
# app/ui/styles/datfix.css, app/ui/index.html, app/ui/Cargo.toml, app/ui/Trunk.toml and
# app/ui/assets/icon.svg.
#
# The result is recorded in app/ui/SHELL_SOURCE: the FootageFix commit and a SHA-256 of the
# copied files. `--check` (run by scripts/check-local.sh) recomputes the hash, so an edit made
# in app/ui/shell or app/protocol outside this script fails the checks.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
LOCK="$ROOT/app/ui/SHELL_SOURCE"
PATCH="$ROOT/app/ui/shell-datfix.patch"
# The copied paths, relative to the DATfix root, for the hash.
COPIED=(app/ui/shell app/protocol app/ui/styles/fonts.css app/ui/assets/fonts app/ui/assets/boot-errors.js)

die() { echo "error: $*" >&2; exit 1; }

# A stable hash of the copied files: their paths and contents, build output left out.
tree_hash() {
  (cd "$ROOT" && find "${COPIED[@]}" -type f -not -path '*/target/*' -not -name '.DS_Store' |
    LC_ALL=C sort | while IFS= read -r f; do printf '%s\n' "$f"; shasum -a 256 <"$f"; done) |
    shasum -a 256 | cut -d' ' -f1
}

if [ "${1:-}" = "--check" ]; then
  [ -f "$LOCK" ] || die "app/ui/SHELL_SOURCE is missing; run scripts/sync-ui-shell.sh <footagefix-checkout>"
  want="$(sed -n 's/^hash: //p' "$LOCK")"
  got="$(tree_hash)"
  if [ "$want" != "$got" ]; then
    echo "The shared shell (app/ui/shell, app/protocol, fonts) differs from the last sync." >&2
    echo "Change it in FootageFix and sync again, or put DATfix-only changes in" >&2
    echo "app/ui/shell-datfix.patch (docs/dev/ui-shell.md)." >&2
    die "shell hash $got, expected $want"
  fi
  echo "shell copy matches app/ui/SHELL_SOURCE"
  exit 0
fi

case "${1:-}" in
  "" | -h | --help) sed -n '2,/^set -euo/p' "$0" | sed '$d; s/^# \{0,1\}//'; exit 0 ;;
esac
SRC="$(cd "$1" && pwd)"
command -v rsync >/dev/null || die "rsync is not installed"
command -v git >/dev/null || die "git is not installed"
if [ -n "${2:-}" ]; then
  src_commit="$(git -C "$SRC" rev-parse --verify -q "$2^{commit}")" || die "$2 is not a commit in $SRC"
  TMP="$(mktemp -d -t datfix-shell)"
  trap 'rm -rf "$TMP"' EXIT
  git -C "$SRC" archive "$src_commit" app/ui/shell app/ui/styles app/ui/assets app/protocol | tar -x -C "$TMP"
  SRC="$TMP"
else
  src_commit="$(git -C "$SRC" rev-parse --verify -q HEAD || echo unknown)"
  if [ -n "$(git -C "$SRC" status --porcelain -- app/ui/shell app/protocol app/ui/styles app/ui/assets 2>/dev/null)" ]; then
    echo "note: the FootageFix checkout has uncommitted changes in the shell; they are copied too"
    src_commit="$src_commit+dirty"
  fi
fi
[ -f "$SRC/app/ui/shell/Cargo.toml" ] || die "$SRC has no app/ui/shell; give the FootageFix checkout"
[ -f "$SRC/app/protocol/Cargo.toml" ] || die "$SRC has no app/protocol"

copy_dir() { mkdir -p "$ROOT/$2"; rsync -a --delete --exclude target/ --exclude .DS_Store "$SRC/$1/" "$ROOT/$2/"; }
copy_dir app/ui/shell app/ui/shell
copy_dir app/protocol app/protocol
copy_dir app/ui/assets/fonts app/ui/assets/fonts
mkdir -p "$ROOT/app/ui/styles"
cp "$SRC/app/ui/styles/fonts.css" "$ROOT/app/ui/styles/fonts.css"
cp "$SRC/app/ui/assets/boot-errors.js" "$ROOT/app/ui/assets/boot-errors.js"

# The test-hook variables carry the app's name.
(cd "$ROOT" && grep -rl 'FOOTAGEFIX_DEV_' "${COPIED[@]}" 2>/dev/null || true) | while IFS= read -r f; do
  sed -i '' -e 's/FOOTAGEFIX_DEV_/DATFIX_DEV_/g' "$ROOT/$f" 2>/dev/null || sed -i -e 's/FOOTAGEFIX_DEV_/DATFIX_DEV_/g' "$ROOT/$f"
done

if [ -s "$PATCH" ]; then
  (cd "$ROOT" && git apply --whitespace=nowarn "$PATCH") ||
    die "app/ui/shell-datfix.patch no longer applies to the new copy; see the notes at the top of this script"
fi

cat >"$LOCK" <<EOF
# Written by scripts/sync-ui-shell.sh. Do not edit by hand.
source: FootageFix $src_commit
patch: $( [ -s "$PATCH" ] && shasum -a 256 <"$PATCH" | cut -d' ' -f1 || echo none)
hash: $(tree_hash)
EOF
echo "synced the shell from FootageFix $src_commit"

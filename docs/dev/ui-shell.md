# The interface shell, shared with FootageFix

DATfix's window is a web page written in Rust. This note explains where that code comes from,
which parts DATfix owns, and how to bring in a newer copy.

## Terms

- **Leptos** is a Rust library for building web pages. The page's Rust code is compiled to
  WebAssembly (a binary format that runs in the web view) and runs inside the Tauri window.
- **Trunk** is the build tool that compiles the Leptos crate to WebAssembly and writes the page
  into `app/dist`. Tauri shows that page (`frontendDist` in `app/src-tauri/tauri.conf.json`).
- **The shell** is the app-neutral part of the interface: the title bar, the job header and
  filters, the Strips and List views, the inspector, the detail band, the one-file hero, the
  footer with Settings, and the design tokens (colours, fonts, spacing). It lives in
  `app/ui/shell`.
- **The protocol** (`app/protocol`) is the contract between the Rust back-end and the page: the
  file rows, the job view and the events. Both sides compile against the same Rust types, so a
  field cannot drift between them.
- **FootageFix** is the sibling app (a general video-repair tool). It is where the shell is
  developed. Until FootageFix is public, DATfix holds a copy of the shell, not a dependency.

## Who owns what

| Path | Owner | Changed by |
|---|---|---|
| `app/ui/shell/` | FootageFix | `scripts/sync-ui-shell.sh` only |
| `app/protocol/` | FootageFix | `scripts/sync-ui-shell.sh` only |
| `app/ui/styles/fonts.css`, `app/ui/assets/fonts/`, `app/ui/assets/boot-errors.js` | FootageFix | `scripts/sync-ui-shell.sh` only |
| `app/ui/shell-datfix.patch` | DATfix | by hand (see below) |
| `app/ui/src/` (`main.rs` config, `card.rs` card recovery, `bridge.rs`) | DATfix | by hand |
| `app/ui/styles/datfix.css`, `app/ui/index.html`, `app/ui/Cargo.toml`, `app/ui/Trunk.toml`, `app/ui/assets/icon.svg` | DATfix | by hand |
| `app/src-tauri/src/job/` | DATfix (ported from FootageFix's back-end, then adapted) | by hand |

DATfix's configuration is one `AppConfig` value in `app/ui/src/main.rs`: the name, the icon, the
noun ("recordings"), the drop card's words, camera groups on, the fallback folder's name, and
one extra screen (card recovery). The outcome set is the protocol's status list; DATfix's back-end
only ever sends Reading, Ready, Needs clip, Unsupported (not a Canon `.DAT`), Waiting, Repairing,
Recovered, Partly and Failed.

## The sync script

`scripts/sync-ui-shell.sh <footagefix-checkout> [<commit>]`:

1. Copies, from the FootageFix checkout (or from `<commit>` in it, through `git archive`, which
   leaves the checkout untouched):
   - `app/ui/shell/` to `app/ui/shell/` (the components, the store, the model and the design
     tokens in `shell/styles/`);
   - `app/protocol/` to `app/protocol/`;
   - `app/ui/styles/fonts.css`, `app/ui/assets/fonts/` and `app/ui/assets/boot-errors.js`.
2. Renames the test-hook variables from `FOOTAGEFIX_DEV_` to `DATFIX_DEV_`.
3. Applies `app/ui/shell-datfix.patch` with `git apply`.
4. Writes `app/ui/SHELL_SOURCE`: the FootageFix commit, the patch's hash and a hash of every
   copied file.

`scripts/sync-ui-shell.sh --check` recomputes that hash. `scripts/check-local.sh` runs it first,
so an edit made inside the copied paths fails the checks.

### Bringing in a newer shell

```sh
scripts/sync-ui-shell.sh ../video-file-repair main
cargo clippy --manifest-path app/ui/Cargo.toml --target wasm32-unknown-unknown --all-targets -- -D warnings
scripts/check-local.sh
```

Then run the app (below) and look at every screen. A protocol change usually needs a matching
change in `app/src-tauri/src/job/`.

### When the patch no longer applies

The patch holds the shell changes DATfix needs before FootageFix carries them. Today that is
one extension point: `AppConfig::extra` (a screen of the app's own), the `Store::extra` signal,
and the buttons that open it (on the drop card and in the title bar). The shell draws the extra
screen in place of the job while `Store::extra` is true.

If `git apply` fails after a sync:

1. Run the sync without the patch: move `app/ui/shell-datfix.patch` aside and sync again.
2. Commit that plain copy on the branch.
3. Make the DATfix changes in `app/ui/shell` by hand.
4. Write the patch again: `git diff HEAD -- app/ui/shell app/protocol > app/ui/shell-datfix.patch`.
5. Sync once more with the patch, so `SHELL_SOURCE` records it.

The better fix is upstream: when FootageFix takes the extension point, the patch shrinks to
nothing and can be deleted.

## DATfix-only screens

Card recovery (`app/ui/src/card.rs`) is DATfix's own screen. It is not in the shell, so a sync
never overwrites it. It uses the shell's public parts: the design system classes, the icons, the
store (for the theme and to close itself) and the bridge to the back-end. Its back-end commands
are in `app/src-tauri/src/commands.rs` (`list_cards`, `scan_card`, `image_card`,
`card_rescue`, …).

## Building and running

```sh
rustup target add wasm32-unknown-unknown   # once
cargo install trunk                        # once
cd app/ui && trunk build --release         # the page, into app/dist
cd app && npx tauri build --debug --no-bundle   # an app with the page built in
cd app && cargo tauri dev                  # live reload: Trunk serves the page on port 1420
```

A plain `cargo build -p datfix-app` makes an app that loads the page from the Trunk dev server,
not from `app/dist`.

The scripted runs (`DATFIX_DEV_AUTORUN`) are described in `docs/dev/rust-learnings.md`.

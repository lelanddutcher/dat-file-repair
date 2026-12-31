# Building and releasing

This note is for maintainers. It explains how DATfix release files are built, signed, tested and
published, and how the pull-request checks are run.

## Background

- **GitHub Actions** is GitHub's service that runs jobs on GitHub's own computers. DATfix has these
  jobs, called workflows, in `.github/workflows/`:
  - `rust`: the checks on each pull request (fmt, clippy, tests of the engine and the CLI).
  - `fuzz`: feeds damaged input to the engine's parsers.
  - `release`: builds every release file, unsigned, and tests the Windows installers on a clean
    machine. A pushed version tag (`v1.2.3`) starts it, or start it by hand for a dry run.
  - `ffmpeg`: builds the bundled ffmpeg. `release` calls it.
  - `update-test`: lets a published Windows version update itself to a new one.
- From 2026-11-30 to 2026-12-22 all builds ran on local machines. They moved to GitHub because the
  Windows build host is not always on. The local build still works and is described below.
- **Signing stays on the maintainer's Mac.** The Apple certificate, the notary login and the
  update-signing key never go to GitHub, and the workflows use no secrets.
- **No recording goes to GitHub.** The Windows test makes its own `.DAT` from a test picture
  (`write_smoke_clip` in the canon-dat tests).
- Two scripts run on a Mac and are started by hand:
  - `scripts/check-local.sh` runs the pull-request checks, including the app crate and the
    front end, which `rust` does not build.
  - `scripts/release-local.sh` makes the release: with `--from-github` it takes the files that
    `release` built, signs the Mac app, and writes the checksums, the update feed and the draft
    release. Without it, it builds everything on local machines.

## The machines (local builds)

| Machine | Builds | How it is reached |
|---|---|---|
| A Mac (the maintainer's build Mac) | The macOS app (`.dmg`), the macOS CLI archives, and the ffmpeg sidecars for macOS and Windows | The scripts run here |
| A Windows build host (Windows 10 or 11, x64) | The Windows setup `.exe`, the `.msi` and the Windows CLI zip | ssh from the Mac |

The Windows host is named by environment variables. Nothing in the repository names a host.

| Variable | Meaning |
|---|---|
| `DATFIX_WIN_HOST` | The ssh destination of the Windows host, for example an alias from your ssh config. |
| `DATFIX_WIN_SSH_OPTS` | Extra ssh and scp options, split on spaces, for example `-F $HOME/.ssh/build/config`. Write `$HOME`, not `~`. |
| `DATFIX_WIN_WORK` | The work folder on the Windows host, relative to the ssh user's home. Default: `datfix-build`. |
| `DATFIX_GATE_CMD` | Optional. A command that exits 0 while heavy work may run on the Mac and non-zero while the Mac is needed for something else, such as a CI gate on a shared machine. |
| `DATFIX_FFMPEG_CACHE` | Where built ffmpeg sidecars are kept. Default: `~/Library/Caches/datfix/ffmpeg`. |

### Sharing the Mac

The build Mac may also be a CI machine for other projects. The scripts are polite:

- Each script restarts itself under `taskpolicy -b` (macOS background priority). Every process
  it starts inherits that priority.
- When `DATFIX_GATE_CMD` is set, the script waits before each heavy step until the command
  exits 0. A watcher also checks the command every 60 seconds (`DATFIX_GATE_POLL`). While
  it fails, the watcher pauses the build's local processes with `SIGSTOP` and resumes them with
  `SIGCONT` afterwards. It does not pause `ssh`, `scp` or `hdiutil`. The Windows build continues
  on its own host.

### Setting up the Windows host

The host needs these programs. Install them once, unattended, from an administrator shell:

```powershell
winget install -e --id Microsoft.VisualStudio.2022.BuildTools --override "--quiet --wait --norestart --add Microsoft.VisualStudio.Workload.VCTools --add Microsoft.VisualStudio.Component.VC.Tools.x86.x64 --add Microsoft.VisualStudio.Component.Windows11SDK.26100"
winget install -e --id Rustlang.Rustup      # then: rustup default stable-msvc
winget install -e --id OpenJS.NodeJS.LTS
winget install -e --id 7zip.7zip
```

- The OpenSSH server must be on, and your key must log in without a password.
- Tauri downloads NSIS and WiX itself on the first bundle build. You do not install them.
- A build over ssh runs in session 0, which has no desktop. The build does not need one.
- Disk: the work folder grows to a few GB (compiled code is kept between runs).

## Pull-request checks: `scripts/check-local.sh`

Run it before you open or merge a pull request:

```sh
scripts/check-local.sh             # this Mac only
scripts/check-local.sh --windows   # also cargo test on the Windows host
```

On the Mac it runs, in order:

1. `scripts/sync-ui-shell.sh --check`: the shared interface shell is unchanged since its last
   sync (`docs/dev/ui-shell.md`).
2. The interface crate (`app/ui`): `cargo fmt --check`, `cargo clippy` for
   `wasm32-unknown-unknown`, `cargo test`, then `trunk build --release` into `app/dist`.
3. `cargo fmt --all --check`.
4. `cargo clippy --workspace --all-targets -- -D warnings`.
5. `cargo test --workspace`.

With `--windows`, it also copies a `git archive` of `HEAD` to the Windows host and runs
`cargo test --workspace` there, at the same time as the Mac checks. Commit first: uncommitted
changes are not in the archive.

Tests that need real recordings stay skipped unless their environment variables are set
(`AGENTS.md`, "Test media"). The script prints a time for each step at the end.

## A release: `scripts/release-local.sh`

### What it builds

The files go to `dist/<version>/` (ignored by git):

| File | What it is |
|---|---|
| `DATfix_<v>_macos_universal.dmg` | The desktop app for Apple silicon and Intel Macs |
| `DATfix_<v>_macos_universal.app.zip` | The same app, zipped: the file the Mac updater downloads |
| `DATfix_<v>_windows_x64-setup.exe` | The Windows installer (NSIS) |
| `DATfix_<v>_windows_x64_en-US.msi` | The Windows installer (MSI), for managed installs |
| `datfix-cli-<v>-aarch64-apple-darwin.tar.gz` | The CLI for Apple silicon, with `README.md` and `LICENSE` |
| `datfix-cli-<v>-x86_64-apple-darwin.tar.gz` | The CLI for Intel Macs |
| `datfix-cli-<v>-x86_64-pc-windows-msvc.zip` | The CLI for Windows |
| `ffmpeg-<f>.tar.xz`, `dav1d-<d>.tar.xz`, `build-ffmpeg.sh` | The source of the bundled ffmpeg (the LGPL source duty, `docs/dev/ffmpeg-bundling.md`) |
| `SHA256SUMS.txt` | A SHA-256 checksum of every file above |

Logs, timings, the release notes and `appcast.xml` go to `dist/<version>.logs/`.

### What it does

1. **Preflight.** The working tree must be clean. The versions in `Cargo.toml`
   (`[workspace.package]`, used by the `datfix`, `datfix-core` and `datfix-app`
   crates) and `app/package.json` must agree. With `--version <v>`, they must also equal `<v>`.
   The Windows host must answer over ssh.
2. **ffmpeg sidecars.** The app ships `ffmpeg` and `ffprobe` as Tauri sidecars. The script
   builds them with `scripts/build-ffmpeg.sh`: the macOS universal pair natively, the Windows
   pair by cross-compiling with mingw-w64 on the Mac. It caches them by the SHA-256 of the
   script's code (comment and blank lines left out) in
   `~/Library/Caches/datfix/ffmpeg/<hash>/<target>/`. A change to the code means a new hash and a
   new build; otherwise the cached copies are reused. It checks them: both macOS files hold arm64
   and x86_64, ffmpeg has dav1d and no GPL or non-free part, and the Windows `.exe` files need no
   mingw DLL.

   The code is the same as FootageFix's `build-ffmpeg.sh`, so a FootageFix build can seed the
   cache instead of a cold build (a few minutes per target): copy
   `~/Library/Caches/footagefix/ffmpeg/<its hash>/<target>/` to
   `~/Library/Caches/datfix/ffmpeg/<this hash>/<target>/`. Check first that the code is the same:
   `diff <(grep -v -E '^[[:space:]]*(#|$)' <footagefix>/scripts/build-ffmpeg.sh) <(grep -v -E '^[[:space:]]*(#|$)' scripts/build-ffmpeg.sh)`
   prints nothing. The checks above run on the copies too.
3. **Windows, in the background.** It copies a `git archive` of the commit, the Windows
   sidecars and `scripts/windows-build.ps1` to the Windows host. There, `windows-build.ps1`
   unpacks the source, runs `npx tauri build --target x86_64-pc-windows-msvc` with
   `tauri.ffmpeg.conf.json`, and checks the installers: a 7-Zip listing of the setup `.exe`
   and an administrative unpack (`msiexec /a`) of the `.msi` must each contain `ffmpeg.exe`,
   `ffprobe.exe` and `THIRD_PARTY_NOTICES.md`. It then builds the CLI and zips it. The Mac
   copies the three files back.
4. **macOS, at the same time.** `npm ci`, then `CI=true npx tauri build --target
   universal-apple-darwin --config src-tauri/tauri.ffmpeg.conf.json --config
   src-tauri/tauri.prebuilt.conf.json`. The page (`app/dist`) was built once before, with Trunk,
   and goes to the Windows host inside the source archive; `tauri.prebuilt.conf.json` skips the
   build command, because WebAssembly is the same on every system. `CI=true` skips the
   Finder layout script of the `.dmg` step, which needs an automation permission; the `.dmg`
   is plain but valid. The bundle step is retried up to three times. Then the CLI for both Mac
   architectures.
5. **Contents checks.** It mounts the `.dmg` read-only and checks that `ffmpeg`, `ffprobe` and
   the app binary are universal and that `THIRD_PARTY_NOTICES.md` is in the app's resources.
   It checks the file list of each CLI archive.
6. **ffmpeg source.** `scripts/build-ffmpeg.sh sources` copies the checked source tarballs and
   the script into the release folder.
7. **Release notes and `SHA256SUMS.txt`.** The notes are `.github/workflows/release-notes.md`
   with the README's "Supported cameras" table. Every expected file must exist and be non-empty
   before the checksums are written and verified.
8. **Update feed.** Sparkle's `sign_update` signs the `.app.zip` and the setup `.exe` with the
   private key in the login keychain, and `scripts/appcast.py` adds both to the feed (see
   "Updates" below).
9. **Optional draft release** (`--draft-release`). `gh release create v<v> --draft
   --verify-tag` uploads the files. This uses the GitHub API only, no runners.

At the end it prints a time for each part.

### Options

| Option | Effect |
|---|---|
| `--dev` | A dry run. The files are named `0.0.0-dev+<short sha>`. The binaries keep the `Cargo.toml` version (WiX refuses a non-numeric pre-release in an MSI version). |
| `--version <v>` | Fail unless the app and crates are at `<v>`. |
| `--from-github` | Take the Windows files, the unsigned Mac app and the Mac CLI from the `release` run for this commit. Waits for the run and stops if any part of it failed. Needs `--sign`. |
| `--skip-windows` | Build only the macOS files. No `SHA256SUMS.txt` is written, because the set is incomplete. |
| `--sign` | Sign and notarize the macOS app (and Sparkle inside it) with `scripts/release-macos.sh`. It needs `APPLE_SIGNING_IDENTITY`, `DATFIX_NOTARY_PROFILE` and the maintainer's login keychain, so run it from a GUI-session shell. |
| `--draft-release` | Create a draft GitHub Release and upload the files. The tag `v<v>` must exist on GitHub and point at `HEAD`. |
| `--out <dir>` | Output root instead of `dist`. |

### Updates

The app updates itself with **Sparkle 2** on macOS and **WinSparkle** on Windows. Both are
open-source update libraries that read the same feed and check each download against the same
key.

- **The feed** is `docs/appcast.xml`, an RSS file in Sparkle's "appcast" format. GitHub Pages
  serves it at `https://lelanddutcher.github.io/dat-file-repair/appcast.xml`. Each release adds
  two items, one per system (`sparkle:os="macos"` and `"windows-x64"`), because each library
  skips items for the other system. The enclosures point at the GitHub Release assets: the
  `.app.zip` on macOS, the NSIS setup `.exe` on Windows (run with `/P /R`: progress only, no
  questions, start the app after).
- **The key** is an EdDSA (ed25519) pair made for DATfix only with Sparkle's `generate_keys
  --account datfix`. The private half stays in the maintainer's login keychain (and an offline
  backup); `sign_update --account datfix` reads it there. The public half is `SUPublicEDKey` in
  `app/src-tauri/Info.plist` and `PUBLIC_ED_KEY` in `app/src-tauri/src/updater.rs`; a unit test
  checks they agree. **Never commit the private key.** If it is lost, installed apps cannot
  accept any later update.
- **The libraries** are downloaded by `scripts/fetch-updater.sh`, which pins each version and
  SHA-256, into `app/src-tauri/updater/` (ignored by git). Two config overlays add them to the
  bundle: `tauri.sparkle.conf.json` (`Sparkle.framework` in `Contents/Frameworks`) and
  `tauri.winsparkle.conf.json` (`WinSparkle.dll` beside the program). The app loads them at run
  time, so a build without them (`cargo tauri dev`) works and has no update menu.
- **macOS signing.** Sparkle's helpers (`Installer.xpc`, `Downloader.xpc`, `Autoupdate`,
  `Updater.app`) come ad-hoc signed. `scripts/sign-sparkle.sh` signs them with the Developer
  ID, the hardened runtime and a timestamp, inside out, then seals the app again.
  `release-macos.sh` therefore bundles only the `.app` with Tauri, signs Sparkle, checks every
  signature, and then makes the `.dmg` itself with `hdiutil`. After notarization it staples the
  app and zips it with `ditto` for the feed.
- **The app** (`app/src-tauri/src/updater.rs`) adds **Check for Updates…** and **Check for
  Updates Automatically** (a tick item, on by default, saved in `updater.json` in the app's
  config folder) to the DATfix menu (macOS) or a Help menu (Windows). With the tick on, the
  library checks once a day. On Windows, WinSparkle asks the app before it quits for the
  installer; the app says no while files are repairing.
- **Network.** The libraries make the app's only network requests: the feed, and the update
  file when the person installs one. The page's content security policy is unchanged
  (`connect-src` stays local): the libraries are native code, not the web view.
- **v0.1.0 has no updater.** Its users download v0.2.0 once by hand; the README and the
  release notes say so.

**Publishing order.** Pages serves `docs/appcast.xml` from `main`. Merge the new feed only after
the GitHub Release is published, or apps would find an update whose files are not downloadable
yet.

**Testing an update locally** (no real release involved):

1. Build two versions of the app with the Sparkle overlay and an inline version, for example
   `npx tauri build --bundles app --config src-tauri/tauri.sparkle.conf.json --config
   '{"version":"0.1.9-test"}'`, then `scripts/sign-sparkle.sh` on each `.app`. Do the same with
   `0.2.0-test`.
2. Zip the newer app with `ditto -c -k --sequesterRsrc --keepParent`, sign it with
   `sign_update --account datfix`, and write a feed with `DATFIX_APPCAST_BASE=http://127.0.0.1:8765
   python3 -I scripts/appcast.py …`.
3. Serve the folder (`python3 -m http.server 8765 --bind 127.0.0.1`) and start the older app with
   `DATFIX_DEV_APPCAST=http://127.0.0.1:8765/appcast.xml` (and `DATFIX_DEV_UPDATE_CHECK=1` to
   check at once). Install the update; the app must restart as the newer version.
4. On Windows, the same with two NSIS installers (`--bundles nsis`, plus
   `tauri.winsparkle.conf.json`). Install the older one with `/S`, serve the folder on the host
   itself, and start the app from the desktop session (over ssh, through a one-off scheduled task
   created with `schtasks /create … /it`). `DATFIX_DEV_UPDATE_CHECK=install` makes WinSparkle
   download and run the installer without asking. Afterwards uninstall with `uninstall.exe /S` and
   delete `HKCU\Software\DATfix` (WinSparkle's settings) and
   `%LOCALAPPDATA%\io.github.lelanddutcher.datfix` (the web view's data).

Results on 2026-12-02: both systems updated 0.1.9-test to 0.2.0-test and restarted as the new
version (macOS: Sparkle's "Install Update"; Windows: WinSparkle with `/P /R`).

Results on 2026-12-31, with the real 0.2.3 release files before publishing: the published 0.2.2 updated
itself to 0.2.3 and restarted as 0.2.3 on macOS (notarized) and on Windows (`update-test` workflow).

### To cut a release

1. Set `version` in `[workspace.package]` (`Cargo.toml`) and in `app/package.json`. Run
   `cargo build` so `Cargo.lock` follows. Merge to `main`.
2. Run `scripts/check-local.sh --windows` on `main`.
3. Write "Changes" and "Known limits" in `.github/workflows/release-notes.md`, in plain English for
   people who do not program.
4. Tag and push the tag: `git tag v<v> && git push origin v<v>`. This starts `release` on GitHub.
5. Sign, and make a draft release. The script waits for the GitHub run:

   ```sh
   export APPLE_SIGNING_IDENTITY="Developer ID Application: …" DATFIX_NOTARY_PROFILE=<profile>
   scripts/release-local.sh --version <v> --from-github --sign --draft-release
   ```

6. Check the files on a Mac ("Checking a build by hand"), and test the update from the last
   published version on both systems ("Testing an update before a release").
7. Publish the draft release on GitHub.
8. Commit the updated `docs/appcast.xml` to `main` (through a pull request). Pages then serves
   the new feed, and installed apps offer the update.
9. Run `update-test` once more with only `from` and `to`: the old app then uses the live feed.

### Testing an update before a release

- **Windows:** run the `update-test` workflow. `run_id` is the `release` run, and `signature` is the
  `sparkle:edSignature` of the setup `.exe` in the new `docs/appcast.xml`:
  `gh workflow run update-test.yml -f from=<old> -f to=<v> -f run_id=<id> -f signature=<signature>`.
- **Mac:** serve the new `.app.zip` and a feed that points at it from this Mac, and start a copy of
  the old app with `DATFIX_DEV_APPCAST` ("Testing an update locally", steps 2 and 3).

A dry run on GitHub is `gh workflow run release.yml --ref <branch>`; then
`scripts/release-local.sh --dev --from-github --sign` signs what it built. A local dry run is
`scripts/release-local.sh --dev`. The first DATfix run (2026-12-01, ffmpeg cache
seeded from FootageFix) took about 9 minutes: the macOS app 8 minutes with a cold Rust build, and
the Windows build 9 minutes at the same time, including a cold Rust build on the host.

### Sizes

The bundled ffmpeg and ffprobe add about 35 MB to the macOS app and 24 MB to the Windows install.

| File | v0.1.0 (no ffmpeg) | With ffmpeg (2026-12-01 dry run) |
|---|---|---|
| macOS `.dmg` | 7.8 MB | 22.2 MB |
| macOS `.app`, installed | about 26 MB | 59 MB (app 26.5 MB, `ffmpeg` 18.0 MB, `ffprobe` 17.6 MB) |
| Windows setup `.exe` | 2.5 MB | 9.4 MB |
| Windows `.msi` | 3.8 MB | 12.9 MB |
| Windows install folder | about 12 MB | 36 MB (app 12.0 MB, `ffmpeg.exe` 12.1 MB, `ffprobe.exe` 11.9 MB) |
| CLI archives | 0.85–0.99 MB | unchanged (the CLI ships no ffmpeg) |

### Checking a build by hand

The script checks file contents. Before you publish, also check that the app runs:

- macOS: open the `.dmg`, start the app, and repair a small sample. The steps for a repair
  with only the bundled ffmpeg are in `docs/dev/ffmpeg-bundling.md`, "Verifying".
- Windows: `scripts/windows-smoke.ps1` does this in the `release` workflow, with a made-up
  recording. To repeat it with a real one, install the setup `.exe` silently on the Windows host and repair a small sample
  with the installed app, using only its bundled ffmpeg. Since 0.2.0 the test hook takes a
  `job` (`docs/dev/rust-learnings.md`, "Dev hooks"); the 0.1 form (`dats`, `reference`,
  `outDir`) is ignored, and the app prints `{"started":true}` and then waits. The app is a GUI
  program, and a program started over ssh runs in session 0, with no desktop. The steps below
  run it in the desktop session through a one-off scheduled task, which is how 0.2.1 was
  tested. Put this in `smoke.ps1` in a scratch folder on the host, next to the
  setup `.exe` and a copy of a small sample `.DAT`:

  ```powershell
  $w = "$env:USERPROFILE\smoke"; $dir = "$env:LOCALAPPDATA\DATfix"   # NSIS installs per user
  Start-Process -Wait "$w\DATfix_<v>_windows_x64-setup.exe" -ArgumentList '/S'
  New-Item -ItemType Directory -Force "$w\out", "$w\job" | Out-Null
  Copy-Item "$w\sample.DAT" "$w\out\"                # the repair is saved next to it
  $env:Path = 'C:\Windows\System32'                     # no other ffmpeg on PATH
  $dat = ("$w\out\sample.DAT" -replace '\\','/')
  $env:DATFIX_DEV_AUTORUN = "{`"job`":{`"roots`":[`"$dat`"],`"start`":true}}"
  $env:DATFIX_DEV_JOB_DIR = "$w\job"                    # keep the run apart from a real job
  $p = Start-Process -PassThru "$dir\datfix-app.exe" -RedirectStandardOutput "$w\app-out.txt"
  while (-not (Select-String "$w\app-out.txt" '"final"' -Quiet)) { Start-Sleep 2 }
  Stop-Process -Id $p.Id
  $mp4 = (Get-ChildItem "$w\out\*.mp4").FullName
  & "$dir\ffprobe.exe" -v error -count_frames -select_streams v:0 -show_entries stream=nb_read_frames -of csv=p=0 $mp4
  & "$dir\ffmpeg.exe" -v error -i $mp4 -f null -     # prints nothing
  ```

  Start it with `schtasks /create /tn datfix-smoke /tr <a .cmd that runs powershell -File
  smoke.ps1> /sc once /st 23:59 /it /f` and `schtasks /run /tn datfix-smoke` (`/it` needs the
  user logged on to the desktop). Write the results to a log file and read it over ssh. The last
  report line must be `{"final":{"Recovered":1}}`. Then run the checks in `AGENTS.md`,
  "Verifying a repair", on the output. Afterwards run `uninstall.exe /S` and delete the task and
  the folder.

  Results for 0.2.1 (2026-12-05): a 137 MB EOS R5 25p `.DAT` with no clip beside it was repaired
  with the built-in settings in 35 s: 378 frames, no decode errors, sound and picture 5 ms apart.

## Gotchas

- The scripts run with macOS's `/bin/bash` 3.2. Keep them free of bash 4 features.
- In bash, `set -e` is ignored inside anything that runs after `if`, `||` or `&&`, even inside
  functions and subshells. `timed` in `scripts/lib-local.sh` runs each step on its own line for
  this reason; do not call it after `||`.
- Windows PowerShell 5.1 does not stop on a failed native command. `windows-build.ps1` checks
  `$LASTEXITCODE` after each one (the `Run` helper).
- An ssh session on Windows may keep the `PATH` it had before a tool was installed.
  `windows-build.ps1` adds the usual install folders itself.
- `check-local.sh --windows` and `release-local.sh` share the work folder on the Windows host.
  Do not run both at once.

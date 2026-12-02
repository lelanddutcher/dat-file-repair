# The bundled ffmpeg

This note is for maintainers. It explains why the desktop app ships its own `ffmpeg` and
`ffprobe`, how they are built, how the app finds them, and what the license asks of each
release.

## What and why

The DATfix desktop app checks every repair after it writes the file:

- `ffprobe` counts the video frames and reads each stream's length;
- `ffmpeg` decodes the file and counts decode errors;
- `datfix_core::verify::score` turns both, with the engine's report, into a score out of 1000
  (the table is at the top of `crates/datfix-core/src/verify.rs`).

These are the automatic parts of the checks in `AGENTS.md`, "Verifying a repair". Most people who
download the app have no ffmpeg installed. Without one, the checks are skipped: the repair still
works, but the score gives half marks for what it could not check and never says "Recovered".

So the desktop app carries a small ffmpeg build of its own. The maintainer approved this on
2026-12-01 (decision 3 of the new-UI scope). The command-line tool does not carry one; CLI users
install ffmpeg themselves.

The build is the same as FootageFix's (the maintainer's general video-repair app):
`scripts/build-ffmpeg.sh` has the same code, so both apps ship the same binaries. Its decoder list
is wider than DATfix needs (DATfix outputs only HEVC or H.264 with PCM or AAC sound). Keeping one
build means one set of binaries to check and one source offer.

## How it is shipped

- The app has two **sidecars**, `ffmpeg` and `ffprobe`. A sidecar is a separate program that
  Tauri copies into the app bundle (`bundle.externalBin`).
  - macOS: `DATfix.app/Contents/MacOS/ffmpeg` and `…/ffprobe`.
  - Windows: `ffmpeg.exe` and `ffprobe.exe` in the install folder.
- DATfix starts them as child processes. It does not link to any FFmpeg library. This keeps
  the MIT app and the LGPL programs apart.
- `app/src-tauri/tauri.ffmpeg.conf.json` adds the sidecars. It is a separate file because Tauri's
  build step fails when a listed sidecar is missing, and plain `cargo build`/`cargo test` must
  work without one. Pass it to every bundle build:
  `cargo tauri build --config src-tauri/tauri.ffmpeg.conf.json` (run from `app/`).
  `scripts/release-local.sh` and `scripts/release-macos.sh` do this.
- `THIRD_PARTY_NOTICES.md` ships in the app's resources. Its text is also built into the app and
  shown under **About and licenses** at the bottom of the window.

## How the binaries are built

`scripts/build-ffmpeg.sh <target>` builds them from pinned, checksummed source tarballs:

| Part | Version | Why |
|---|---|---|
| FFmpeg | 9.1 | `ffmpeg` and `ffprobe` |
| dav1d | 1.5.4 | AV1 decoding. FFmpeg's own `av1` decoder works only with hardware decoding. |

- Targets: `universal-apple-darwin` (arm64 and x86_64 built separately, then joined with
  `lipo`), `aarch64-apple-darwin`, `x86_64-apple-darwin`, `x86_64-pc-windows-msvc`. The Windows
  build uses mingw-w64, from macOS or Linux, linked with `-static` so it needs no mingw DLLs. It
  is named for the app's MSVC target because Tauri looks the sidecar up by that name.
- The output goes to `app/src-tauri/binaries/` (ignored by git), named the way Tauri expects:
  `ffmpeg-<target>[.exe]`.
- The build is **decode-only**. `--disable-everything` turns off every component. The script then
  turns on only what the checks use:
  - file and pipe input/output;
  - the MP4/MOV and MXF demuxers, and raw video and audio streams;
  - decoders for the formats DATfix repairs: H.264, HEVC, ProRes, AV1, MPEG-2, MPEG-4, MJPEG,
    DNxHD, AAC, AC-3, E-AC-3, Opus, MP3, ALAC, FLAC and PCM;
  - the `null` output, and the two encoders it needs (`wrapped_avframe`, `pcm_s16le`);
  - the JPEG encoder (`mjpeg`) and the `image2pipe` output, for the two preview frames the
    result screen shows (`ffmpeg -ss <t> -i out.mp4 -frames:v 1 -c:v mjpeg -f image2pipe -`).
    It is FFmpeg's own LGPL code and needs no library;
  - the filters ffmpeg inserts on its own (format conversion, resampling).
- `--disable-autodetect` keeps the build from picking up whatever libraries the build machine
  happens to have. That makes it repeatable.
- A neutral `--prefix=/usr/local` is used, and the binaries are copied out of the build folder.
  ffmpeg embeds its configure line, so a local prefix would leak the builder's folder names. The
  script fails if the work folder's path appears in a binary.
- The script fails unless `THIRD_PARTY_NOTICES.md` names the FFmpeg version it builds.

`scripts/release-local.sh` runs the script on the build Mac for both targets (the Windows one
with Homebrew's `mingw-w64`). It caches the result by the script's hash in
`~/Library/Caches/datfix/ffmpeg/<hash>/`, so a release rebuilds ffmpeg only after the script
changes (`docs/dev/releasing.md`). A cold build takes a few minutes per target.

Sizes (FFmpeg 9.1, dav1d 1.5.4, stripped):

| File | Size |
|---|---|
| `ffmpeg`, macOS universal (arm64 7.5 MB + x86_64 10.0 MB) | 17.5 MB |
| `ffprobe`, macOS universal | 17.1 MB |
| `ffmpeg.exe`, Windows x64 | 11.7 MB |
| `ffprobe.exe`, Windows x64 | 11.5 MB |

Each program links its own static copy of the FFmpeg libraries. DATfix sizes before and after:
see "Sizes" in `docs/dev/releasing.md`.

### Updating FFmpeg or dav1d

1. Change the version and SHA-256 at the top of `scripts/build-ffmpeg.sh`. Check the FFmpeg
   tarball's GPG signature (`.asc` on ffmpeg.org) and dav1d's published `.sha256`.
2. Update the versions, checksums and configure line in `THIRD_PARTY_NOTICES.md`.
3. Update the table above.
4. Build locally and run the checks in "Verifying" below.

### Adding a decoder

Add it to `COMPONENTS` in the script and to the configure line in `THIRD_PARTY_NOTICES.md`.
Never add a video or audio encoder beyond the preview's JPEG encoder, a GPL component
(`libx264`, `libx265`, …) or a non-free one (`libfdk_aac`).
`--enable-gpl` or `--enable-nonfree` would change the license of the whole build. The release script
fails if either appears in `ffmpeg -buildconf`.

## How DATfix finds ffmpeg

`datfix_core::ffmpeg::find_ffmpeg` (and `find_ffprobe`) use the first match:

1. The file named by `DATFIX_FFMPEG` (or `DATFIX_FFPROBE`). An empty value, or one that
   names no file, is skipped.
2. The bundled copy, in the folder the app sets with `set_bundled_dir` at start-up: the folder
   of the app's own executable.
3. The first match on `PATH`.

The CLI never sets a bundled folder, so it uses `DATFIX_FFMPEG` or `PATH`.

In the app:

- After each repair, the app decodes the new file (stage "Checking that the repaired video
  plays"). Files up to 2 GB are decoded completely. Larger files are decoded in pieces at 10, 50
  and 90 % and at the end. **Stop** ends the check and keeps the file.
- Before the decode, ffprobe counts the frames (`-count_frames`, up to 2 GB; above that the
  counts come from the file's own tables).
- The result shows the decode line (clean, the number of decode errors, or "not checked") and
  the score ("Recovered" or "Partly recovered", out of 1000). **Details** lists each part of
  the score, each track and the camera fingerprint.
- When no ffmpeg is found, the page shows a warning at the top ("The video checker is missing")
  and every result says "Not checked". The repair itself still works.

## License duties (LGPL 2.1)

The bundled ffmpeg is LGPL-2.1-or-later. Each release that contains the app must meet these
points. Most are automatic; check them before you publish a release.

| Duty | How DATfix meets it | Automatic? |
|---|---|---|
| No GPL or non-free code in the build | The configure line has neither flag; `release-local.sh` checks `-buildconf` | Yes |
| Ship ffmpeg as a separate program, so users can swap it | Sidecar executables; `DATFIX_FFMPEG` overrides them | Yes |
| Tell users the program is FFmpeg under the LGPL, with the license text | `THIRD_PARTY_NOTICES.md` in the app's resources and in **About and licenses** | Yes |
| Give the version and how it was built | Version and configure line in the notices; `ffmpeg -buildconf` | Yes |
| Make the matching source available | `release-local.sh` adds `ffmpeg-<v>.tar.xz`, `dav1d-<v>.tar.xz` and `build-ffmpeg.sh` to every release (`build-ffmpeg.sh sources`) | Yes |
| Do not forbid reverse engineering of the combination | The MIT license does not forbid it | — |
| dav1d (BSD 2-Clause): keep its copyright notice | In `THIRD_PARTY_NOTICES.md` | Yes |

The release assets are the source offer. Anyone who gets the app must be able to reach them:
attach them to the GitHub Release the app is downloaded from.

## Signing (macOS)

Notarization fails if any executable in the bundle lacks a Developer ID signature with the
hardened runtime. Tauri signs the sidecars with the app's identity and the hardened runtime when
`APPLE_SIGNING_IDENTITY` is set. `scripts/release-macos.sh` then checks each sidecar:
`codesign --verify --strict`, the hardened-runtime flag, and the same Team ID as the app. ffmpeg
needs no entitlements.

## Verifying

After a bundle build:

```sh
APP=target/universal-apple-darwin/release/bundle/macos/DATfix.app
ls -l "$APP/Contents/MacOS"                       # datfix-app, ffmpeg, ffprobe
codesign --verify --deep --strict "$APP"
"$APP/Contents/MacOS/ffmpeg" -hide_banner -buildconf   # no --enable-gpl, no --enable-nonfree
```

Then run a repair with an empty `PATH`, so only the bundled copy can be found:

```sh
env -i HOME="$HOME" DATFIX_DEV_AUTORUN='{"dats":["<copy of a small .DAT>"],"reference":"builtin","outDir":"<scratch>"}' \
  "$APP/Contents/MacOS/DATfix"
```

The `DATFIX_DEV_REPORT` line must show `"checker":{"found":true,"source":"bundled",…}` and
`"decode":{"status":"clean",…}`.

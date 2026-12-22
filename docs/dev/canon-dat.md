# The shared Canon engine: `canon-dat`

This note is for people who change the engine, or who use it from another repository.

## What it is

DATfix and FootageFix (a general repair app, `lelanddutcher/video-file-repair`) both repair Canon
`.DAT` recordings. Until December 2026 each had its own copy of that code, and a fault had to be
fixed twice. The code now lives in one place: the library crate `canon-dat`, in this repository.

- DATfix uses it by path.
- FootageFix uses it as a git dependency, pinned to one commit.

A change to Canon repair is made here, once, with its tests. FootageFix gets it when its pin moves.

## What belongs in it

| In `canon-dat` | Not in it |
|---|---|
| The recovery index (`repi`), layout, frame rate, timeline (`layout`, `timeline`, `timing`) | Running ffmpeg to check a finished file (`datfix-core::ffmpeg`, `verify`; FootageFix has its own) |
| Choosing settings: clips, folders, built-in profiles, hybrids (`select`, `profile`, `hybrid`, `mapping`) | FootageFix's diagnosis, pipeline, scorer, generic scan, playability checks and general profile bank |
| The repair itself and card carving (`repair`, `carve`, `volume`, `inspect`) | FootageFix's index remux (`mp4::remux`) and AV1 parser (`codec::av1`) |
| H.264 and HEVC headers (`codec`) | Anything of the user interface |
| MP4 reading and writing, fragments included (`mp4`) | |
| Errors and their plain messages (`error`) | |

`mp4` and `codec` are general code, not Canon code. They are here because the Canon repair is built
on them, and a second copy would drift again.

## The app's name: `host`

Messages name the app, temporary files end in `.<app>-partial`, and the engine may ask for ffmpeg.
An app describes itself once at start-up with `canon_dat::host::set(Host { … })`, before any other
call. Without it the engine speaks as DATfix. `set` returns an error when it comes too late.
DATfix does this in `datfix_core::init()`.

## Changing the engine

- Keep public names stable, or change FootageFix in the same week. Its pin protects it until then.
- For Canon keyframes call `timing::canon_video_timing`. `timing::video_timing` follows the rule
  for all cameras (see "Choices" below).
- Do not write "DATfix" or "FootageFix" in the crate's messages; use `host::name()`.
  `tests/host.rs` checks this.
- Everything read from a file is untrusted. Use saturating or checked arithmetic on it.

## How the two copies were merged (2026-12-22)

Compared: DATfix at `a81bf76` plus the timecode fix (#29), and FootageFix at `3cdb49d`. The modules
`repi`, `timeline`, `fourcc`, `read_at`, `inspect`, `volume`, `codec::bits`, `mp4::bytes` and
`carve::source` were identical.

Taken from DATfix (FootageFix lacked them):

| What | Where |
|---|---|
| A short AAC recording that could be 29.97p or 30p says so, and prefers the rate Canon records | `layout` (`frame_rate_twin`, `pick_aac_rate`) |
| A clip from another mode that was "used anyway" is named as the cause, not the engine | `select` |
| Three built-in EOS R5 settings: FHD 25p, FHD 50p, 4K DCI 50p with AAC | `profiles/bank.json` |
| Lost spans, frame length, picture size and layout in the repair report | `repair` |
| Drop-frame timecode only at rates that have it (#29) | `mp4::synth`, `hybrid` |

Taken from FootageFix (DATfix lacked them):

| What | Where |
|---|---|
| Reference clips that are fragmented; metadata tracks with zero-length samples; 24- and 32-bit QuickTime PCM; mean sample length | `mp4::reference` |
| A cut index (`moov`) read as far as it goes | `mp4::atom::parse_atoms_partial` |
| Negative composition offsets in version 0 `ctts`, as Apple writes them | `mp4::tables` |
| Frames of different lengths, a picture size of its own, extra data after the payload | `mapping` (`ticks`), `mp4::writer` |
| Templates from a stream's own parameter sets | `mp4::synth` |
| Visible picture size and frame rate from H.264 and HEVC headers | `codec` |
| Clear names for MXF and MPEG-TS files given as the healthy clip | `mp4::reference` |
| Messages for a file the system will not open and a drive that does not answer; `use_anyway_clips`; `user_message_for` | `error` |
| Several fitting built-in settings are decided with the bundled ffmpeg too, not only one on `PATH` | `select`, through `Host::find_ffmpeg` |
| Neutral sample names, times, serial number and location in tests | tests |

Choices, where the copies disagreed:

1. **Keyframes.** FootageFix lists every CRA picture (a kind of keyframe) when no IDR picture (the
   main kind) follows the first frame. That is right for iPhone and Nikon. Canon alternates IDR and
   CRA and never lists a CRA that has leading pictures. An EOS R5 II sample cut after 48 frames got
   an extra keyframe from FootageFix's copy. The Canon repair now always uses Canon's rule
   (`canon_video_timing`), and FootageFix's generic repair keeps the general one (`video_timing`).
2. **Drive timeout message.** FootageFix's text promised to read the file again by itself. Only its
   app does that, so the shared text says "Wake or reconnect the drive, then try again."
3. **MXF and MPEG-TS messages** no longer name the app.
4. **`PARTIAL_SUFFIX`** is now the function `partial_suffix()`, because it carries the app's name.
   **`ISSUES_URL`** and **`LAYOUT_ISSUE_URL`** are fields of `Host`.

Fixed during the merge, in code from FootageFix: number overflows with damaged input in the
H.264/HEVC crop size, the mean sample length and the fragment offsets. A debug build would stop
with a panic; a release build would compute a wrong value.

Check: DATfix ran 24 cases before and after. 20 wrote a file, and all 20 files are byte-identical.
4 must be refused and still are, with the same message. All 24 reports are identical. The cases are
the two camera samples (EOS R3, EOS R5 Mark II) whole, cut, damaged and rotated, with a clip and
without, and synthetic files at 23.976, 25, 29.97, 59.94 and 119.88 fps.

## Moving FootageFix onto it

These steps were tried on a scratch copy of FootageFix `3cdb49d`: the engine, the command-line tool
and the app compile. If FootageFix changed any file in step 2 after `3cdb49d`, bring that change
here first: `git diff 3cdb49d..origin/main -- <the files>` in its repository.

**1. Add the dependency.** The revision below is the merge that added the crate (#33). In the root `Cargo.toml`, under `[workspace.dependencies]`:

```toml
canon-dat = { git = "https://github.com/lelanddutcher/dat-file-repair", rev = "d1acded0c7868f7c1b8616d2464191dd7c17d3b4" }
```

and `canon-dat.workspace = true` under `[dependencies]` of `footagefix-core`. Commit the changed
`Cargo.lock`. `memchr`, `libc` and `windows-sys` can go from `footagefix-core` if nothing else there
uses them (`cargo build` tells you).

**2. Delete from `footagefix-core`:**

- `src/`: `carve.rs`, `carve/`, `error.rs`, `fourcc.rs`, `hybrid.rs`, `inspect.rs`, `layout.rs`,
  `mapping.rs`, `profile.rs`, `read_at.rs`, `repair.rs`, `repi.rs`, `select.rs`, `timeline.rs`,
  `timing.rs`, `volume.rs`
- `src/codec/`: `avc.rs`, `bits.rs`, `hevc.rs` (keep `av1.rs`; `mod.rs` is replaced in step 3)
- `src/mp4/`: `atom.rs`, `bytes.rs`, `fragment.rs`, `reference.rs`, `synth.rs`, `tables.rs`,
  `writer.rs` (keep `remux.rs`; `mod.rs` is replaced in step 3)
- `profiles/bank.json` (keep `general.json`)
- `fuzz/`, and from `tests/`: `corpus.rs`, `damage.rs`, `edge_cases.rs`, `engine_v3.rs`,
  `fuzz_smoke.rs`, `reference_timing.rs`, `synthetic.rs` (two tests move, step 5). They test the
  shared engine and run here now. Keep `tests/common/`: the pipeline tests use it.

**3. Re-export the engine**, so `crate::repair`, `footagefix_core::layout` and all other paths keep
working. No other import changes.

`src/codec/mod.rs`:

```rust
//! Video codecs: H.264 and HEVC from the shared engine, AV1 here.

pub use canon_dat::codec::*;

pub mod av1;
```

`src/mp4/mod.rs`:

```rust
//! MP4 reading and writing from the shared engine, plus the index remux.

pub use canon_dat::mp4::*;

pub mod remux;
```

`src/lib.rs`, in place of the module list and the two `pub use` lines:

```rust
pub mod bank;
pub mod codec;
pub mod diagnose;
pub mod ffmpeg;
pub mod mp4;
pub mod pipeline;
pub mod playability;
pub mod scan;

// The Canon engine and the MP4 code, shared with DATfix.
pub use canon_dat::{
    Error, FourCC, Reason, Result, UserMessage, carve, error, fourcc, host, hybrid, inspect, layout,
    mapping, profile, read_at, repair, repi, select, timeline, timing, volume,
};

/// The name, links and ffmpeg lookup the shared engine uses in this app.
pub const HOST: host::Host = host::Host {
    name: "FootageFix",
    slug: "footagefix",
    issues_url: concat!(env!("CARGO_PKG_REPOSITORY"), "/issues"),
    layout_issue_url: concat!(
        env!("CARGO_PKG_REPOSITORY"),
        "/issues/new?template=unreadable-recording.yml"
    ),
    use_anyway: "…",        // the text of `USE_ANYWAY` in the deleted error.rs
    use_anyway_report: "…", // the text of `USE_ANYWAY_REPORT`
    find_ffmpeg: ffmpeg::ffmpeg_path,
};

/// Names this app to the shared engine. Every program calls it before anything else.
pub fn init() {
    host::set(HOST).expect("init() must run before the engine is used");
}
```

`ffmpeg::ffmpeg_path` returns nothing after `ffmpeg::disable()`, so private diagnosis still starts
no ffmpeg.

**4. Call `footagefix_core::init()`** as the first line of `main` in the command-line tool, and at
the app's start-up before the engine is used (next to `ffmpeg::set_bundled_dir`). If this is
forgotten, messages say "DATfix" and temporary files end in `.datfix-partial`. In the app:

| File | Old | New |
|---|---|---|
| `engine.rs` | `footagefix_core::error::LAYOUT_ISSUE_URL` | `footagefix_core::HOST.layout_issue_url` |
| `engine.rs` | `footagefix_core::error::ISSUES_URL` | `footagefix_core::HOST.issues_url` |
| `job/mod.rs` | `n.ends_with(footagefix_core::repair::PARTIAL_SUFFIX)` | `n.ends_with(&footagefix_core::repair::partial_suffix())` |

**5. Tests.** Move `the_pipeline_reports_clips_it_may_use_anyway` and `write_use_anyway_sample`
from the deleted `synthetic.rs` into a new test file. Add one test that calls
`footagefix_core::init()` and checks that `Error::NotCanon("x".into()).user_message().next_step`
contains "FootageFix".

**6. Check.** `cargo test --workspace` and clippy. Results that change on purpose: a rebuilt
23.976p timecode track is no longer drop-frame; a Canon Long-GOP file cut before its second IDR
picture lists one keyframe; the report has the extra fields listed above; three more built-in
EOS R5 settings can match. On the two camera samples and seven synthetic files the output of the
migrated tool was byte-identical to the old one.

**API gaps closed for FootageFix:** `repair::not_a_dat` is public; `TrackPlan::ticks`,
`MoovOptions::picture_size`, `writer::write_file_with_tail`, `Reference::from_parts_with`,
`mp4::fragment`, `atom::parse_atoms_partial`, the `synth` templates, `Error::use_anyway_clips` and
`Error::user_message_for` are all in the shared crate.

**Moving the pin later:** change `rev`, run `cargo update -p canon-dat`, run the tests.

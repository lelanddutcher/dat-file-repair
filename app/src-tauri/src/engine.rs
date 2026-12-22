//! The only module that talks to the repair engine (`datfix-core`).
//!
//! The engine is changing while the app is built. Every call into it lives here, and this module
//! turns the engine's types into small, app-shaped types that serialize to JSON for the web page.
//! When the engine's API changes, this file is the one to fix.
//!
//! Nothing here knows about Tauri. That keeps it testable with plain `cargo test`.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

use datfix_core::Error as CoreError;
use datfix_core::ffmpeg::{self, DecodeCheck, DecodeCoverage, Probe, ToolSource};
use datfix_core::inspect::{InspectReport, inspect_with};
use datfix_core::layout::{self, DatLayout};
use datfix_core::mp4::reference::Reference;
use datfix_core::read_at::FileSource;
use datfix_core::repair::{
    self, Checked, DateSource, Event, LostKind, Phase, RecordingHint, RefKind, ReferenceSource,
    RepairOptions, RepairReport, Rotation, SearchOptions, Verdict, check_reference_with,
    choose_profile, search_references,
};
use datfix_core::verify::{self, Grade};
use datfix_core::volume::{self, VolumeInfo};
// Re-exported so `commands.rs` can cache indexes without importing the engine itself.
pub use datfix_core::repi::DatIndex;
use serde::{Deserialize, Serialize};

/// Card recovery: scan a card image, copy recordings off it, image a card.
pub mod card;
/// Where a repaired file goes: next to the original, or a chosen folder.
pub mod output;
/// Preview frames of a repaired file.
pub mod preview;

/// How many candidate clips a folder search checks before it gives up.
const MAX_CANDIDATES: usize = 60;
/// How deep a folder search goes below the folder the user picked.
const MAX_SEARCH_DEPTH: usize = 6;
/// Folder names that mark the top of a camera card.
const CARD_MARKERS: [&str; 4] = ["DCIM", "XFVC", "PRIVATE", "CONTENTS"];
/// A temporary file nobody wrote to for this long belongs to a repair that was killed.
const STALE_AFTER: Duration = Duration::from_secs(60);

// ---------------------------------------------------------------------------------------------
// Types sent to the web page. `rename_all = "camelCase"` matches JavaScript naming.
// ---------------------------------------------------------------------------------------------

/// What the engine can do. The page hides or disables buttons for missing features.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Capabilities {
    /// Repair with a built-in profile instead of a reference clip.
    pub reference_free: bool,
}

/// Plain-words summary of one `.DAT`, shown right after the user adds it.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DatSummary {
    pub path: PathBuf,
    pub file_name: String,
    pub size_bytes: u64,
    /// For example "Canon EOS R5 Mark II", or a family guess when the model is unknown.
    pub camera: String,
    /// True when `camera` is the exact model read from the file.
    pub camera_known: bool,
    /// What the file holds, for example "video, 4 audio channels, timecode".
    pub contents: String,
    /// Complete video frames divided by the frame rate.
    pub estimated_seconds: Option<f64>,
    /// Frame rate as people write it ("119.88"), when measured.
    pub frame_rate: Option<String>,
    pub video_frames: u64,
    /// True when the last group of samples was cut off mid-write.
    pub cut_off: bool,
    /// Camera model and recording mode, for grouping files from the same camera.
    pub fingerprint: Fingerprint,
}

/// The camera and the recording mode of a file. Files with the same `key` came from the same
/// camera body in the same mode, so one healthy clip serves them all.
#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Fingerprint {
    /// The camera as people know it ("Canon EOS R5 Mark II"), when the file names it.
    pub model: Option<String>,
    /// The recording mode in plain words, for example "HEVC 119.88p, 4 channels 24-bit PCM".
    /// The resolution is included after a repair (the `.DAT` itself does not record it).
    pub mode: String,
    /// A stable grouping key: body code, layout family, codec, frame rate and sound.
    pub key: String,
}
/// Where the decoder settings for one `.DAT` come from.
#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum SettingsSource {
    /// A healthy clip whose every track fits.
    Clip,
    /// A healthy clip's video; sound or data tracks are rebuilt.
    ClipVideoOnly,
    /// DATfix's built-in camera settings.
    Builtin,
}

/// One clip a search looked at.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CandidateView {
    pub path: PathBuf,
    pub file_name: String,
    /// "fits", "videoOnly" or "skipped".
    pub verdict: &'static str,
    /// Why it was skipped, in plain words.
    pub reason: Option<String>,
    /// The technical reason.
    pub detail: Option<String>,
    /// Turned away only by a check that can be wrong: the person may use it anyway.
    pub overridable: bool,
}

/// The settings chosen for one `.DAT`, or why none fit.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReferenceMatch {
    pub ok: bool,
    pub source: SettingsSource,
    /// The clip, for `Clip` and `ClipVideoOnly` (and the clip that did not fit, when `!ok`).
    pub path: Option<PathBuf>,
    /// One plain sentence, for example "Using built-in settings for Canon EOS R5 Mark II, 4K
    /// 119.88p."
    pub summary: String,
    /// Why no clip was used, when the built-in settings were picked automatically.
    pub search_note: Option<String>,
    /// Tracks rebuilt instead of copied, one plain sentence each.
    pub rebuilt: Vec<String>,
    /// Why the clip does not fit, in plain words. Empty when `ok`.
    pub reasons: Vec<String>,
    /// Technical text for "Details".
    pub details: String,
    /// Clips checked by a search (0 for a single clip or the built-in settings).
    pub checked: usize,
    pub candidates: Vec<CandidateView>,
    /// The clip that did not fit, when only a check that can be wrong turned it away.
    pub use_anyway: Option<PathBuf>,
}

/// What a finished repair produced.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RepairOutcome {
    pub output: PathBuf,
    /// Where the settings came from, one plain sentence.
    pub settings: String,
    pub rebuilt: Vec<String>,
    pub camera: Option<String>,
    pub duration_seconds: f64,
    pub video_frames: u64,
    pub audio_tracks: usize,
    pub bytes_written: u64,
    pub notes: Vec<String>,
    /// Recording start written into the file, UTC seconds since 1970.
    pub creation_time: Option<i64>,
    /// Where that time came from, in plain words ("Recording time from the file name").
    pub date_source: String,
    /// Display rotation written into the file, degrees clockwise, when not upright.
    pub rotation_degrees: Option<u32>,
    /// Reference-clip metadata left out of the file, for "Details".
    pub withheld_metadata: Vec<String>,
    /// Stretches of the recording missing from the file: damaged gaps and the cut-off end.
    pub lost: Vec<LostSpanView>,
    /// One entry per track of the repaired file.
    pub tracks: Vec<TrackResult>,
    /// Camera model and recording mode (with the resolution).
    pub fingerprint: Fingerprint,
    /// Seconds one video frame lasts.
    pub frame_seconds: f64,
    /// The decode check of the repaired file.
    pub decode: DecodeView,
    /// How complete the repair is, out of 1000.
    pub score: ScoreView,
}

/// A stretch of the recording that is missing from the repaired file.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LostSpanView {
    /// "gap" (damaged or unreadable part inside) or "truncation" (the end was cut off).
    pub kind: &'static str,
    /// Seconds on the repaired file's timeline. A gap lies inside the file, where the picture
    /// holds and the sound is silent. A cut-off end starts at the file's end.
    pub from: f64,
    pub to: f64,
    pub frames: u64,
    /// True when the length is an estimate (a cut-off end, or a gap measured from bytes).
    pub estimated: bool,
    /// One plain sentence.
    pub message: String,
}

/// One track of the repaired file.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TrackResult {
    /// "video", "audio", "timecode" or "metadata".
    pub kind: &'static str,
    /// The sample format, for example "hvc1", "ipcm", "tmcd".
    pub codec: String,
    /// "recovered", or "trimmed" when samples past the video's end were removed.
    pub state: &'static str,
    /// Where its decoder settings came from: "clip", "builtin" or "rebuilt" (written from
    /// Canon's conventions because the clip lacks the track).
    pub settings: &'static str,
    pub seconds: f64,
    pub samples: u64,
    /// Frames the checker decoded (video only, when it ran).
    pub decoded_frames: Option<u64>,
    /// One plain sentence, when there is something to say.
    pub why: Option<String>,
}

/// The program that checks a repaired file by decoding it (ffmpeg and ffprobe).
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Checker {
    pub found: bool,
    /// "bundled" (ships with the app), "env" (`DATFIX_FFMPEG`) or "path".
    pub source: Option<ToolSource>,
    pub path: Option<PathBuf>,
    /// ffprobe, which counts the frames. Found the same way.
    pub probe_found: bool,
}

/// How the decode check of a repaired file went, ready to show.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DecodeView {
    /// "clean", "errors", "failed", "stopped" or "skipped" (no checker).
    pub status: &'static str,
    /// Lines ffmpeg reported as errors.
    pub errors: u32,
    /// One plain sentence.
    pub summary: String,
    /// ffmpeg's first error line, for "Details".
    pub first_error: Option<String>,
}

/// The score of a repaired file.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScoreView {
    /// 0 to 1000.
    pub total: u32,
    /// "recovered", "partial" or "failed".
    pub grade: Grade,
    /// "Recovered", "Partly recovered" or "Check failed".
    pub label: &'static str,
    /// One line per part: "Duration 400/400: ...".
    pub parts: Vec<verify::ScorePart>,
    pub gate_failures: Vec<String>,
}
/// Per-file choices from the page's "Advanced" section.
#[derive(Clone, Copy, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RepairChoices {
    /// 0, 90, 180 or 270 degrees clockwise. Null keeps the reference clip's orientation.
    pub rotation: Option<Rotation>,
    /// Copy the reference clip's camera metadata (thumbnail, serial numbers, dates, location).
    pub keep_reference_metadata: bool,
    /// Use the clip even though a frame-rate or recording-mode check turned it away.
    pub force_reference: bool,
}

/// A temporary file left by a repair that was killed.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PartialView {
    pub path: PathBuf,
    pub bytes: u64,
}

/// A progress update, sent to the page while a long job runs.
#[derive(Clone, Debug, Serialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum Progress {
    /// A new stage started. `label` is ready to show.
    #[serde(rename_all = "camelCase")]
    Stage { stage: Stage, label: String },
    /// Progress inside the current stage. `unit` is "bytes" or "frames". `fraction` is the
    /// whole file's progress, 0 to 1, across every stage of a repair (null outside a repair).
    #[serde(rename_all = "camelCase")]
    Step {
        stage: Stage,
        done: u64,
        total: u64,
        unit: &'static str,
        fraction: Option<f64>,
    },
    /// A clip was checked and does not fit (folder search). `reason` is plain words.
    #[serde(rename_all = "camelCase")]
    Rejected { path: PathBuf, reason: String },
    /// A non-fatal observation.
    #[serde(rename_all = "camelCase")]
    Note { message: String },
}

/// The stages of a repair, in order.
#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum Stage {
    Indexing,
    CheckingReference,
    AnalyzingVideo,
    Writing,
    /// Decoding the repaired file with ffmpeg and counting its frames with ffprobe.
    Checking,
}

/// An error the page can show as-is: a title, an explanation, and the next step.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AppError {
    /// Stable code for the page, for example "empty_dat" or "cancelled".
    pub kind: &'static str,
    pub title: String,
    pub message: String,
    pub next_step: String,
    /// Specific reasons, for example why a reference does not match.
    pub reasons: Vec<String>,
    /// Full technical text for "Copy details".
    pub details: String,
    /// A web page that helps, for example the issue form for a recording DATfix cannot read.
    pub link: Option<String>,
    /// A clip turned away only by a check that can be wrong (frame rate, recording mode). The
    /// person may use it anyway.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub use_anyway: Option<PathBuf>,
}

impl AppError {
    pub fn new(kind: &'static str, title: &str, message: String, next_step: &str) -> Self {
        AppError {
            kind,
            title: title.into(),
            details: message.clone(),
            message,
            next_step: next_step.into(),
            reasons: Vec::new(),
            link: None,
            use_anyway: None,
        }
    }

    pub fn is_cancelled(&self) -> bool {
        self.kind == "cancelled"
    }

    /// The error for a stopped job.
    pub fn cancelled() -> Self {
        AppError::new(
            "cancelled",
            "Stopped",
            "The repair was stopped. No partial file was left behind.".into(),
            "Press Repair to start again.",
        )
    }
}

pub type AppResult<T> = Result<T, AppError>;

// ---------------------------------------------------------------------------------------------
// Engine calls
// ---------------------------------------------------------------------------------------------

/// Features of the engine this build links against.
pub fn capabilities() -> Capabilities {
    Capabilities {
        reference_free: true,
    }
}

/// Tells the engine where the bundled `ffmpeg` and `ffprobe` are: the folder of the app's own
/// executable, where Tauri puts `externalBin` sidecars (`Contents/MacOS` in a macOS bundle, the
/// install folder on Windows). Call once at start-up.
pub fn use_bundled_tools() {
    datfix_core::init();
    if let Some(dir) = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(Path::to_path_buf))
    {
        ffmpeg::set_bundled_dir(dir);
    }
}

/// Which ffmpeg the decode checks use, if any.
pub fn checker() -> Checker {
    let tool = ffmpeg::find_ffmpeg();
    Checker {
        found: tool.is_some(),
        source: tool.as_ref().map(|t| t.source),
        path: tool.map(|t| t.path),
        probe_found: ffmpeg::find_ffprobe().is_some(),
    }
}

/// What the checks of a repaired file found.
pub struct CheckResult {
    pub decode: DecodeView,
    pub probe: Option<Result<Probe, String>>,
    pub score: ScoreView,
}

/// Checks a repaired file: ffprobe counts its frames and stream lengths, ffmpeg decodes it
/// (every frame up to 2 GB, else pieces at 10, 50 and 90 % and the end), and the result is
/// scored out of 1000. Stops when `cancel` is set; the file is kept either way.
pub fn check_repaired(
    report: &RepairReport,
    cancel: &AtomicBool,
    on_progress: &mut dyn FnMut(Progress),
) -> CheckResult {
    let have_tools = ffmpeg::find_ffmpeg().is_some() || ffmpeg::find_ffprobe().is_some();
    if have_tools {
        on_progress(Progress::Stage {
            stage: Stage::Checking,
            label: stage_label(None).into(),
        });
    }
    let size = report.bytes_written;
    // Counting frames decodes the video, as slow as the decode check; above 2 GB the counts
    // come from the file's own tables instead.
    let probe = ffmpeg::probe(
        &report.output,
        size <= ffmpeg::FULL_DECODE_LIMIT,
        Some(cancel),
    );
    let check = if probe
        .as_ref()
        .is_some_and(|p| matches!(p, Err(e) if e == ffmpeg::CANCELLED))
    {
        None
    } else {
        ffmpeg::decode_check_until(&report.output, report.duration_seconds, false, Some(cancel))
    };
    let probe = probe.filter(|p| !matches!(p, Err(e) if e == ffmpeg::CANCELLED));
    let s = verify::score(report, probe.as_ref(), check.as_ref());
    let score = ScoreView {
        total: s.total,
        grade: s.grade,
        label: match s.grade {
            Grade::Recovered => "Recovered",
            Grade::Partial => "Partly recovered",
            Grade::Failed => "Check failed",
        },
        parts: s.parts,
        gate_failures: s.gate_failures,
    };
    CheckResult {
        decode: decode_view(check),
        probe,
        score,
    }
}

fn decode_view(check: Option<DecodeCheck>) -> DecodeView {
    let Some(c) = check else {
        return DecodeView {
            status: "skipped",
            errors: 0,
            summary: if ffmpeg::find_ffmpeg().is_some() {
                "The check was stopped. The repaired file was kept.".into()
            } else {
                "Not checked: the video checker (ffmpeg) is missing from this install. \
                 Reinstall DATfix to check repairs."
                    .into()
            },
            first_error: None,
        };
    };
    let what = match c.coverage {
        DecodeCoverage::Full => "every frame",
        DecodeCoverage::Sampled => "samples from the start, middle and end",
        DecodeCoverage::FirstFrame => "the first frame",
    };
    let (status, summary) = if c.first_error.as_deref() == Some(ffmpeg::CANCELLED) {
        (
            "stopped",
            "The check was stopped. The repaired file was kept.".to_string(),
        )
    } else if c.open_failed {
        (
            "failed",
            "The checker could not open the repaired file.".to_string(),
        )
    } else if c.errors == 0 {
        ("clean", format!("Checked: {what} decodes without errors."))
    } else {
        (
            "errors",
            format!(
                "Checked {what}: {} decode error{}. Some frames may show damage.",
                c.errors,
                if c.errors == 1 { "" } else { "s" }
            ),
        )
    };
    DecodeView {
        status,
        errors: c.errors,
        summary,
        first_error: c.first_error,
    }
}

/// The camera and recording mode of a file, from what the `.DAT` shows and, after a repair,
/// the video size.
pub fn fingerprint(lay: Option<&DatLayout>, size: Option<(u32, u32)>) -> Fingerprint {
    let Some(lay) = lay else {
        return Fingerprint {
            model: None,
            mode: "Unknown recording mode".into(),
            key: "unknown".into(),
        };
    };
    let codec = match lay.codec.map(|c| c.0) {
        Some(c) if c == *b"hvc1" => "HEVC",
        Some(c) if c == *b"avc1" => "H.264",
        _ => "Video",
    };
    let rate = lay.rate_text();
    let sound = match lay.family {
        layout::Family::C => format!("{} channels 24-bit PCM", lay.pcm_streams),
        layout::Family::B => "16-bit PCM sound".into(),
        layout::Family::BPrime => "AAC sound".into(),
        layout::Family::A => "no sound".into(),
        layout::Family::Unknown => "unknown sound".into(),
    };
    let mut mode = Vec::new();
    if let Some((w, h)) = size {
        mode.push(layout::resolution_text(w, h));
    }
    mode.push(codec.to_string());
    if let Some(r) = &rate {
        mode.push(r.clone());
    }
    let mode = format!("{}, {sound}", mode.join(" "));
    let key = format!(
        "{}|{:?}|{}|{}|{}",
        lay.body_code.map(|c| layout::hex(&c)).unwrap_or_default(),
        lay.family,
        lay.codec.map(|c| c.to_string()).unwrap_or_default(),
        lay.frame_rate
            .map(|r| format!("{}/{}", r.timescale, r.frame_duration))
            .unwrap_or_default(),
        lay.pcm_streams,
    );
    Fingerprint {
        model: lay.camera(),
        mode,
        key,
    }
}

/// The lost spans of a repair, in plain words.
fn lost_views(report: &RepairReport) -> Vec<LostSpanView> {
    report
        .lost_spans()
        .into_iter()
        .map(|s| {
            let len = s.to - s.from;
            let (kind, message) = match s.kind {
                LostKind::Gap => (
                    "gap",
                    format!(
                        "{} lost at {}: part of the file was damaged or could not be read. The \
                         picture holds and the sound is silent for that time.",
                        seconds_text(len, s.estimated),
                        clock(s.from)
                    ),
                ),
                LostKind::Truncation => (
                    "truncation",
                    format!(
                        "The recording was cut off at {}. At least {} of the last half-second \
                         block was never written to the card.",
                        clock(s.from),
                        seconds_text(len, false)
                    ),
                ),
            };
            LostSpanView {
                kind,
                from: s.from,
                to: s.to,
                frames: s.frames,
                estimated: s.estimated,
                message,
            }
        })
        .collect()
}

/// One entry per track, with the decoded frame count for the video.
fn track_results(report: &RepairReport, probe: Option<&Probe>) -> Vec<TrackResult> {
    report
        .tracks
        .iter()
        .map(|t| {
            let kind = match &t.handler.0 {
                b"vide" => "video",
                b"soun" => "audio",
                b"tmcd" => "timecode",
                _ => "metadata",
            };
            let settings = match report.reference_kind {
                RefKind::User => "clip",
                RefKind::Hybrid if kind == "video" => "clip",
                RefKind::Hybrid => "rebuilt",
                RefKind::Profile => "builtin",
            };
            let trimmed = t.trimmed_samples > 0;
            let why = if trimmed {
                Some(format!(
                    "{} sample{} past the end of the video {} removed, so the sound stays in sync.",
                    t.trimmed_samples,
                    if t.trimmed_samples == 1 { "" } else { "s" },
                    if t.trimmed_samples == 1 {
                        "was"
                    } else {
                        "were"
                    }
                ))
            } else if settings == "rebuilt" {
                Some(
                    "The healthy clip has no matching track, so DATfix wrote its settings from \
                     Canon's conventions."
                        .into(),
                )
            } else {
                None
            };
            TrackResult {
                kind,
                codec: t.codec.to_string(),
                state: if trimmed { "trimmed" } else { "recovered" },
                settings,
                seconds: t.duration_seconds,
                samples: t.samples,
                decoded_frames: (kind == "video")
                    .then(|| probe.and_then(|p| p.video()).and_then(|v| v.frames_counted))
                    .flatten(),
                why,
            }
        })
        .collect()
}

/// "0.50 s", or "about 0.50 s" for an estimate.
fn seconds_text(s: f64, estimated: bool) -> String {
    format!("{}{s:.2} s", if estimated { "about " } else { "" })
}

/// "1:02.35" (minutes, seconds).
fn clock(s: f64) -> String {
    let m = (s / 60.0).floor();
    format!("{}:{:05.2}", m as u64, s - m * 60.0)
}

/// Whole-file progress across the stages of a repair: each stage owns a slice of 0..1.
struct FileProgress {
    checks: bool,
    last: f64,
}

impl FileProgress {
    /// Start and width of a stage's slice.
    fn slice(&self, stage: Stage) -> (f64, f64) {
        let end = if self.checks { 0.85 } else { 1.0 };
        match stage {
            Stage::Indexing => (0.0, 0.2),
            Stage::CheckingReference => (0.2, 0.05),
            Stage::AnalyzingVideo => (0.25, 0.1),
            Stage::Writing => (0.35, end - 0.35),
            Stage::Checking => (0.85, 0.15),
        }
    }

    /// Adds `fraction` to a step. Never goes backwards.
    fn apply(&mut self, mut p: Progress) -> Progress {
        if let Progress::Step {
            stage,
            done,
            total,
            ref mut fraction,
            ..
        } = p
        {
            let (start, width) = self.slice(stage);
            let inside = if total == 0 {
                0.0
            } else {
                (done as f64 / total as f64).min(1.0)
            };
            self.last = self.last.max(start + width * inside);
            *fraction = Some(self.last);
        }
        p
    }
}

/// Reads the `.DAT`'s recovery index and summarizes it. Also returns the index so later steps
/// (reference checks, the repair itself) do not have to walk a 40 GB file again.
pub fn inspect(
    dat: &Path,
    cancel: Arc<AtomicBool>,
    on_progress: &mut dyn FnMut(Progress),
) -> AppResult<(DatSummary, Arc<DatIndex>)> {
    let meta = std::fs::metadata(dat).map_err(|e| io_error(dat, "read", e))?;
    if meta.is_dir() {
        return Err(AppError::new(
            "not_a_file",
            "This is a folder",
            format!("{} is a folder, not a .DAT file.", dat.display()),
            "Drop the .DAT file itself, or drop the whole card folder.",
        ));
    }
    let opts = RepairOptions {
        cancel: Some(cancel),
        ..Default::default()
    };
    let (report, index) =
        inspect_with(dat, &opts, &mut |ev| forward(ev, on_progress)).map_err(map_error)?;
    Ok((describe(dat, &report), Arc::new(index)))
}

/// Checks one clip the person chose against an indexed `.DAT`. The clip always wins: when it
/// does not fit, the result says why and nothing else is tried. `force` uses it anyway after a
/// frame-rate or recording-mode mismatch ("Use this clip anyway").
pub fn check_reference_file(
    dat: &Path,
    index: &DatIndex,
    clip: &Path,
    force: bool,
) -> AppResult<ReferenceMatch> {
    let (src, lay) = open_with_layout(dat, index)?;
    let checked = Reference::open(clip)
        .and_then(|r| check_reference_with(&src, index, &lay, r, RefKind::User, force));
    Ok(match checked {
        Ok(c) => matched(c, None, 0, Vec::new()),
        Err(e) => {
            let m = e.user_message();
            let use_anyway = map_error_ref(&e);
            ReferenceMatch {
                ok: false,
                source: SettingsSource::Clip,
                path: Some(clip.to_path_buf()),
                summary: format!("{} doesn't match this file.", file_name(clip)),
                search_note: None,
                rebuilt: Vec::new(),
                reasons: if m.reasons.is_empty() {
                    vec![m.message]
                } else {
                    m.reasons
                },
                details: e.to_string(),
                checked: 1,
                candidates: Vec::new(),
                use_anyway,
            }
        }
    })
}

/// The clip of an [`CoreError::Incompatible`] whose every reason may be overridden.
fn map_error_ref(e: &CoreError) -> Option<PathBuf> {
    match e {
        CoreError::Incompatible { path, reasons }
            if !reasons.is_empty() && reasons.iter().all(|r| r.overridable) =>
        {
            Some(path.clone())
        }
        _ => None,
    }
}

/// Picks DATfix's built-in settings for the `.DAT`.
pub fn check_builtin(dat: &Path, index: &DatIndex) -> AppResult<ReferenceMatch> {
    let (src, lay) = open_with_layout(dat, index)?;
    let c = choose_profile(&src, index, &lay, &mut |_| {}).map_err(map_error)?;
    Ok(matched(c, None, 0, Vec::new()))
}

/// Folders to search automatically for a reference: the `.DAT`'s own folder, or the whole card
/// when the `.DAT` sits on a camera card (a folder tree with `DCIM`, `XFVC` and so on).
pub fn auto_search_dirs(dat: &Path) -> (Vec<PathBuf>, bool) {
    let Some(parent) = dat.parent() else {
        return (Vec::new(), false);
    };
    // A camera card has a DCIM (or XFVC, PRIVATE, CONTENTS) folder at its top. A plain drive
    // root does not count: searching a whole external disk would take far too long.
    for dir in parent.ancestors().take(4) {
        if has_card_marker(dir) {
            return (vec![dir.to_path_buf()], true);
        }
    }
    (vec![parent.to_path_buf()], false)
}

/// True when `dir` holds a folder named exactly `DCIM`, `XFVC`, `PRIVATE` or `CONTENTS`. The
/// names are compared exactly, by listing the folder: on a case-insensitive disk `/PRIVATE`
/// would otherwise match macOS's `/private`. The system's top folder never counts.
pub(crate) fn has_card_marker(dir: &Path) -> bool {
    if cfg!(unix) && dir.parent().is_none() {
        return false;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return false;
    };
    entries.filter_map(Result::ok).any(|e| {
        e.file_name()
            .to_str()
            .is_some_and(|n| CARD_MARKERS.contains(&n))
            && e.path().is_dir()
    })
}

/// Searches folders for a clip that fits the `.DAT`. When none fits, falls back to the
/// built-in settings and says so.
pub fn find_reference(
    dat: &Path,
    index: &DatIndex,
    dirs: &[PathBuf],
    recursive: bool,
    cancel: &AtomicBool,
    on_progress: &mut dyn FnMut(Progress),
) -> AppResult<ReferenceMatch> {
    let (src, lay) = open_with_layout(dat, index)?;
    let opts = SearchOptions {
        depth: if recursive {
            MAX_SEARCH_DEPTH as u32
        } else {
            0
        },
        max_candidates: MAX_CANDIDATES,
        cancel: Some(cancel),
    };
    let found = search_references(&src, index, &lay, dirs, &opts, &mut |ev| {
        forward(ev, on_progress)
    })
    .map_err(map_error)?;
    let candidates: Vec<CandidateView> = found.candidates.iter().map(candidate_view).collect();
    let checked = found.checked();
    if let Some(c) = found.chosen {
        return Ok(matched(c, None, checked, candidates));
    }

    // Folder names only; the full path is in the tooltip of the clip list.
    let where_ = dirs
        .iter()
        .map(|d| format!("the folder “{}”", file_name(d)))
        .collect::<Vec<_>>()
        .join(", ");
    let note = if checked == 0 {
        format!("No clips were found in {where_}.")
    } else {
        format!(
            "None of the {checked} clip{} in {where_} matches this file.",
            if checked == 1 { "" } else { "s" }
        )
    };
    match choose_profile(&src, index, &lay, &mut |_| {}) {
        Ok(c) => Ok(matched(c, Some(note), checked, candidates)),
        Err(e) => {
            let mut err = map_error(e);
            if checked > 0 {
                // The person has clips; do not ask for one (issue #7).
                err.title = "None of your clips passed DATfix's check".into();
                err.link = Some(datfix_core::host::get().issues_url.to_string());
                err.use_anyway = candidates
                    .iter()
                    .find(|c| c.overridable)
                    .map(|c| c.path.clone());
            }
            err.message = format!("{note} {}", err.message);
            err.reasons = candidates
                .iter()
                .filter_map(|c| c.reason.as_ref().map(|r| format!("{}: {r}", c.file_name)))
                .take(8)
                .collect();
            err.details = format!(
                "{}\n{}",
                err.details,
                candidates
                    .iter()
                    .map(|c| format!(
                        "{}: {}",
                        c.path.display(),
                        c.detail.as_deref().unwrap_or(c.verdict)
                    ))
                    .collect::<Vec<_>>()
                    .join("\n")
            );
            Err(err)
        }
    }
}

/// Temporary files of killed repairs in the given folders.
pub fn find_partials(dirs: &[PathBuf]) -> Vec<PartialView> {
    let mut out: Vec<PartialView> = Vec::new();
    for d in dirs {
        for p in repair::find_stale_partials(d, STALE_AFTER) {
            if !out.iter().any(|o| o.path == p.path) {
                out.push(PartialView {
                    path: p.path,
                    bytes: p.bytes,
                });
            }
        }
    }
    out
}

/// Deletes temporary files found by [`find_partials`]. Returns the bytes freed.
pub fn remove_partials(paths: &[PathBuf]) -> AppResult<u64> {
    repair::remove_partials(paths).map_err(map_error)
}

/// A free output path for a `.DAT` in `dir` (default: the `.DAT`'s folder): `<stem>_repaired.mp4`,
/// then `<stem>_repaired-2.mp4` and so on. `taken` holds paths already promised to other files
/// in the same batch. [`output::plan_output`] also checks that the folder can take the file.
pub fn suggest_output(dat: &Path, dir: Option<&Path>, taken: &[PathBuf]) -> PathBuf {
    let dir = dir
        .map(Path::to_path_buf)
        .or_else(|| dat.parent().map(Path::to_path_buf))
        .unwrap_or_default();
    output::unique_name(dat, &dir, taken)
}

/// Runs a full repair. Blocks until done; call it from a background thread.
///
/// `reference` is the clip to use, or `None` for the built-in settings. `index` is the index
/// read when the file was added, so a 40 GB file is not walked twice. `cancel` stops the job
/// within about one 8 MB block; the engine deletes its temporary file when it stops.
/// `hint` is what a memory card said about a recording copied off it
/// (`datfix_core::carve::hint_for`); `None` for ordinary files.
#[allow(clippy::too_many_arguments)]
pub fn repair(
    dat: &Path,
    reference: Option<&Path>,
    output: &Path,
    index: Option<Arc<DatIndex>>,
    choices: RepairChoices,
    hint: Option<RecordingHint>,
    cancel: Arc<AtomicBool>,
    on_progress: &mut dyn FnMut(Progress),
) -> AppResult<RepairOutcome> {
    preflight(dat, output)?;
    let stop = Arc::clone(&cancel);
    let mut whole = FileProgress {
        checks: ffmpeg::find_ffmpeg().is_some() || ffmpeg::find_ffprobe().is_some(),
        last: 0.0,
    };
    let on_progress = &mut |p: Progress| on_progress(whole.apply(p));
    let opts = RepairOptions {
        // Never replace an existing file. `suggest_output` picks a free name.
        overwrite: false,
        cancel: Some(cancel),
        index,
        rotation: choices.rotation,
        keep_reference_metadata: choices.keep_reference_metadata,
        force_reference: choices.force_reference,
        hint,
        // Skip unreadable parts of a failing card (the engine default).
        ..Default::default()
    };
    let source = match reference {
        Some(r) => ReferenceSource::File(r.to_path_buf()),
        None => ReferenceSource::Builtin,
    };
    let report = repair::repair(dat, &source, output, &opts, &mut |ev| {
        forward(ev, on_progress)
    })
    .map_err(map_error)?;
    let audio_tracks = report
        .tracks
        .iter()
        .filter(|t| t.handler.0 == *b"soun")
        .count();
    let check = check_repaired(&report, &stop, on_progress);
    on_progress(Progress::Step {
        stage: Stage::Checking,
        done: 1,
        total: 1,
        unit: "files",
        fraction: None,
    });
    let lost = lost_views(&report);
    let tracks = track_results(&report, check.probe.as_ref().and_then(|p| p.as_ref().ok()));
    let fingerprint = fingerprint(Some(&report.layout), report.video_size);
    Ok(RepairOutcome {
        lost,
        tracks,
        fingerprint,
        frame_seconds: report.frame_seconds,
        decode: check.decode,
        score: check.score,
        output: report.output,
        settings: report.settings,
        rebuilt: report.rebuilt,
        camera: report.camera,
        duration_seconds: report.duration_seconds,
        video_frames: report.video_frames,
        audio_tracks,
        bytes_written: report.bytes_written,
        notes: report.notes,
        creation_time: report.creation_time,
        date_source: date_source_text(report.date_source).into(),
        rotation_degrees: report.rotation.map(Rotation::degrees).filter(|&d| d != 0),
        withheld_metadata: report.withheld_metadata,
    })
}

/// Where the recording time came from, in plain words.
fn date_source_text(s: DateSource) -> &'static str {
    match s {
        DateSource::FileName => "Recording time from the file name",
        DateSource::CardEntry => "Recording time from the memory card's list of files",
        DateSource::Timecode => {
            "Recording time from the camera's timecode, with the date from the file's date"
        }
        DateSource::FileTime => {
            "Recording time estimated from the file's date (when it was last saved, minus its \
             length)"
        }
        DateSource::Unknown => "Recording time unknown: nothing in the file gives it",
    }
}

/// Lists `.DAT` files and `.MP4` clips in dropped paths. Folders are searched (a whole card can
/// be dropped). Returns `(dats, mp4s)`.
pub fn expand_dropped(paths: &[PathBuf]) -> (Vec<PathBuf>, Vec<PathBuf>) {
    let mut dats = Vec::new();
    let mut mp4s = Vec::new();
    for p in paths {
        if p.is_dir() {
            walk(p, MAX_SEARCH_DEPTH, &mut |f| {
                sort_file(f, &mut dats, &mut mp4s)
            });
        } else {
            sort_file(p, &mut dats, &mut mp4s);
        }
    }
    dats.sort();
    dats.dedup();
    mp4s.sort();
    mp4s.dedup();
    (dats, mp4s)
}

// ---------------------------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------------------------

fn open_dat(dat: &Path) -> AppResult<FileSource> {
    FileSource::open(dat).map_err(|e| io_error(dat, "read", e))
}

/// Opens the `.DAT` and works out its layout (camera, frame rate) from a cached index.
fn open_with_layout(dat: &Path, index: &DatIndex) -> AppResult<(FileSource, DatLayout)> {
    let src = open_dat(dat)?;
    let name = dat.file_name().and_then(|n| n.to_str()).unwrap_or("");
    let lay = layout::analyze(&src, index, name);
    Ok((src, lay))
}

/// Turns a chosen reference into the page's shape.
fn matched(
    c: Checked,
    search_note: Option<String>,
    checked: usize,
    candidates: Vec<CandidateView>,
) -> ReferenceMatch {
    let source = match c.kind {
        RefKind::User => SettingsSource::Clip,
        RefKind::Hybrid => SettingsSource::ClipVideoOnly,
        RefKind::Profile => SettingsSource::Builtin,
    };
    ReferenceMatch {
        ok: true,
        source,
        path: (source != SettingsSource::Builtin).then(|| c.reference.path.clone()),
        summary: c.summary,
        search_note,
        rebuilt: c.rebuilt,
        reasons: Vec::new(),
        details: c.notes.join("\n"),
        checked,
        candidates,
        use_anyway: None,
    }
}

fn candidate_view(c: &repair::Candidate) -> CandidateView {
    let (verdict, reason, detail, overridable) = match &c.verdict {
        Verdict::Fits => ("fits", None, None, false),
        Verdict::VideoOnly { rebuilt } => ("videoOnly", None, Some(rebuilt.join(" ")), false),
        Verdict::Skipped { reason } => (
            "skipped",
            Some(reason.user.clone()),
            Some(reason.detail.clone()),
            reason.overridable,
        ),
    };
    CandidateView {
        path: c.path.clone(),
        file_name: file_name(&c.path),
        verdict,
        reason,
        detail,
        overridable,
    }
}

/// Refuses outputs that would touch the `.DAT`, and checks for free space before a long write.
fn preflight(dat: &Path, output: &Path) -> AppResult<()> {
    let same_name = output == dat;
    let same_file = match (dat.canonicalize(), output.canonicalize()) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    };
    if same_name || same_file {
        return Err(map_error(CoreError::OutputIsInput));
    }
    // Never write onto the memory card the `.DAT` is being rescued from.
    if let (Some(a), Some(b)) = (
        dat.parent().and_then(output::card_root),
        output.parent().and_then(output::card_root),
    ) && a == b
    {
        return Err(AppError::new(
            "output_on_card",
            "Choose a folder that is not on the memory card",
            format!(
                "{} is on the memory card the .DAT file is on. DATfix never writes to the card \
                 it is rescuing.",
                output.display()
            ),
            "Choose a folder on your computer's drive in Settings.",
        ));
    }
    let dir = output.parent().unwrap_or(Path::new("."));
    if !dir.is_dir() {
        return Err(AppError::new(
            "output_folder_missing",
            "The save folder is gone",
            format!("The folder {} does not exist.", dir.display()),
            "Choose another place to save the repaired video.",
        ));
    }
    let need = std::fs::metadata(dat).map(|m| m.len()).unwrap_or(0);
    // A few MB of headroom for the new header.
    if let Ok(free) = fs4::available_space(dir)
        && free < need + 64 * 1024 * 1024
    {
        return Err(AppError::new(
            "disk_full",
            "Not enough free space",
            format!(
                "The repaired video needs about {} but {} has only {} free.",
                gb(need),
                dir.display(),
                gb(free)
            ),
            "Free up space, or choose another drive to save to.",
        ));
    }
    Ok(())
}

/// Turns an engine event into an app progress update.
fn forward(ev: &Event, on_progress: &mut dyn FnMut(Progress)) {
    let p = match ev {
        Event::Phase { phase, .. } => Progress::Stage {
            stage: stage(*phase),
            label: stage_label(Some(*phase)).into(),
        },
        Event::Progress { phase, done, total } => Progress::Step {
            stage: stage(*phase),
            done: *done,
            total: *total,
            unit: if *phase == Phase::AnalyzingVideo {
                "frames"
            } else {
                "bytes"
            },
            fraction: None,
        },
        Event::ReferenceRejected {
            path, user_reason, ..
        } => Progress::Rejected {
            path: path.clone(),
            reason: user_reason.clone(),
        },
        Event::ReferenceChosen { .. } => return,
        Event::Note { message } => Progress::Note {
            message: message.clone(),
        },
    };
    on_progress(p);
}

fn stage(p: Phase) -> Stage {
    match p {
        Phase::Indexing => Stage::Indexing,
        Phase::CheckingReference => Stage::CheckingReference,
        Phase::AnalyzingVideo => Stage::AnalyzingVideo,
        Phase::Writing => Stage::Writing,
    }
}

/// The label of a stage; `None` is the check after the repair, which the engine does not run.
fn stage_label(p: Option<Phase>) -> &'static str {
    match p {
        Some(Phase::Indexing) => "Reading the recovery index",
        Some(Phase::CheckingReference) => "Checking the reference clip",
        Some(Phase::AnalyzingVideo) => "Reading the video frames",
        Some(Phase::Writing) => "Writing the repaired video",
        None => "Checking that the repaired video plays",
    }
}

/// Describes the camera and contents in plain words (see `docs/format/canon-dat-format.md`,
/// section 4, for the family guesses used when the model is unknown).
fn describe(dat: &Path, r: &InspectReport) -> DatSummary {
    let count = |k: &[u8; 4]| r.pattern.iter().filter(|f| f.0 == *k).count();
    let has = |k: &[u8; 4]| r.types.iter().any(|t| t.kind.0 == *k);
    let lpcm = count(b"lpcm");
    let guess = if has(b"tdmt") {
        "Canon XF-HEVC S camera (such as EOS R5 Mark II or C80)"
    } else if has(b"aac ") {
        "Canon EOS camera with AAC audio (such as EOS R5, R6 or C70)"
    } else if lpcm > 0 {
        "Canon EOS camera with PCM audio (such as EOS R3, R5 or R6 Mark II)"
    } else if has(b"vide") {
        "Canon EOS camera, video without sound (such as EOS R3)"
    } else {
        "Canon camera (unknown model)"
    };

    let mut parts = Vec::new();
    if has(b"vide") {
        parts.push("video".to_string());
    }
    match lpcm {
        0 if has(b"aac ") => parts.push("sound".into()),
        0 => {}
        1 => parts.push("stereo sound".into()),
        n => parts.push(format!("{n} audio channels")),
    }
    if has(b"tmcd") {
        parts.push("timecode".into());
    }

    DatSummary {
        path: dat.to_path_buf(),
        file_name: file_name(dat),
        size_bytes: r.file_size,
        camera: r.camera.clone().unwrap_or_else(|| guess.into()),
        camera_known: r.camera.is_some(),
        contents: parts.join(", "),
        estimated_seconds: r.estimated_seconds,
        // A rate guessed from the group size alone is not shown: 12 frames per group can be
        // 23.98p, 24p or 25p.
        frame_rate: match &r.layout {
            Some(l) if !l.rate_known() => None,
            _ => r.estimated_fps.map(layout::fps_text),
        },
        video_frames: r.video_frames,
        cut_off: r.truncation.is_some(),
        fingerprint: fingerprint(r.layout.as_ref(), None),
    }
}

/// Maps an engine error to a friendly one. The words come from the engine
/// ([`CoreError::user_message`]), so the CLI and the app say the same thing; the technical
/// text goes to `details`.
pub fn map_error(e: CoreError) -> AppError {
    if matches!(e, CoreError::Cancelled) {
        return AppError::cancelled();
    }
    let m = e.user_message();
    let link = match m.kind {
        "layout_not_supported" => Some(datfix_core::host::get().layout_issue_url.to_string()),
        // Clips were given and all turned away: the check may be wrong, so offer a report.
        "unsupported" | "no_reference_found" | "incompatible_reference" | "no_profile" => {
            Some(datfix_core::host::get().issues_url.to_string())
        }
        _ => None,
    };
    let use_anyway = match &e {
        CoreError::Incompatible { path, reasons }
            if !reasons.is_empty() && reasons.iter().all(|r| r.overridable) =>
        {
            Some(path.clone())
        }
        CoreError::NoReference { tried, .. } => tried
            .iter()
            .find(|(_, r)| r.overridable)
            .map(|(p, _)| p.clone()),
        _ => None,
    };
    AppError {
        use_anyway,
        link,
        kind: m.kind,
        title: m.title,
        message: m.message,
        next_step: m.next_step,
        reasons: m.reasons,
        details: e.to_string(),
    }
}

fn io_error(path: &Path, verb: &str, source: std::io::Error) -> AppError {
    map_error(CoreError::io(
        format!("cannot {verb} {}", path.display()),
        source,
    ))
}

/// Adds `.dat` files and `.mp4` clips; skips hidden files and our own outputs.
fn sort_file(p: &Path, dats: &mut Vec<PathBuf>, mp4s: &mut Vec<PathBuf>) {
    let name = file_name(p);
    if name.starts_with('.') {
        return;
    }
    match extension(p).as_str() {
        "dat" => dats.push(p.to_path_buf()),
        "mp4" if !name.contains("_repaired") => mp4s.push(p.to_path_buf()),
        _ => {}
    }
}

/// Calls `visit` for every file under `dir`, `depth` folders deep. Skips hidden folders.
fn walk(dir: &Path, depth: usize, visit: &mut dyn FnMut(&Path)) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut entries: Vec<_> = entries.filter_map(Result::ok).map(|e| e.path()).collect();
    entries.sort();
    for p in entries {
        if p.is_dir() {
            if depth > 0 && !file_name(&p).starts_with('.') {
                walk(&p, depth - 1, visit);
            }
        } else {
            visit(&p);
        }
    }
}

fn extension(p: &Path) -> String {
    p.extension()
        .and_then(|x| x.to_str())
        .unwrap_or("")
        .to_ascii_lowercase()
}

fn file_name(p: &Path) -> String {
    p.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| p.display().to_string())
}

fn gb(bytes: u64) -> String {
    format!("{:.1} GB", bytes as f64 / 1e9)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A clip turned away only on the frame rate can be used anyway; one with another codec
    /// cannot (issue #7).
    #[test]
    fn only_overridable_rejections_offer_use_anyway() {
        use datfix_core::error::Reason;
        let clip = PathBuf::from("clip.MP4");
        let rate = CoreError::Incompatible {
            path: clip.clone(),
            reasons: vec![Reason::overridable("recorded at 25", "frame rate differs")],
        };
        let e = map_error(rate);
        assert_eq!(e.use_anyway, Some(clip.clone()));
        assert!(e.next_step.contains("use it anyway"), "{}", e.next_step);
        let codec = CoreError::Incompatible {
            path: clip,
            reasons: vec![
                Reason::overridable("recorded at 25", "frame rate differs"),
                Reason::new("H.264", "codec differs"),
            ],
        };
        assert_eq!(map_error(codec).use_anyway, None);
    }

    #[test]
    fn suggest_output_never_reuses_a_name() {
        let dir = tempfile::tempdir().unwrap();
        let dat = dir.path().join("A001.DAT");
        let first = suggest_output(&dat, None, &[]);
        assert_eq!(first, dir.path().join("A001_repaired.mp4"));
        std::fs::write(&first, b"x").unwrap();
        let second = suggest_output(&dat, None, &[]);
        assert_eq!(second, dir.path().join("A001_repaired-2.mp4"));
        let third = suggest_output(&dat, None, std::slice::from_ref(&second));
        assert_eq!(third, dir.path().join("A001_repaired-3.mp4"));
    }

    #[test]
    fn empty_dat_explains_card_recovery() {
        let dir = tempfile::tempdir().unwrap();
        let dat = dir.path().join("EMPTY.DAT");
        std::fs::write(&dat, b"").unwrap();
        let err = inspect(&dat, Arc::default(), &mut |_| {}).unwrap_err();
        assert_eq!(err.kind, "empty_dat");
        assert!(err.next_step.contains("Recover from a memory card"));
        assert!(err.next_step.contains("PhotoRec"));
        assert!(!err.details.is_empty());
    }

    #[test]
    fn expand_dropped_finds_dats_in_card_folders() {
        let dir = tempfile::tempdir().unwrap();
        let reel = dir.path().join("XFVC/REEL_0001");
        std::fs::create_dir_all(&reel).unwrap();
        std::fs::write(reel.join("A.DAT"), b"x").unwrap();
        std::fs::write(reel.join("B.MP4"), b"x").unwrap();
        std::fs::write(reel.join("._B.MP4"), b"x").unwrap();
        std::fs::write(reel.join("B_repaired.mp4"), b"x").unwrap();
        let (dats, mp4s) = expand_dropped(&[dir.path().to_path_buf()]);
        assert_eq!(dats, vec![reel.join("A.DAT")]);
        assert_eq!(mp4s, vec![reel.join("B.MP4")]);
        // A .DAT on a card is searched from the card's top folder, recursively.
        let (dirs, recursive) = auto_search_dirs(&reel.join("A.DAT"));
        assert_eq!(dirs, vec![dir.path().to_path_buf()]);
        assert!(recursive);
    }

    #[test]
    fn output_cannot_be_the_input() {
        let dir = tempfile::tempdir().unwrap();
        let dat = dir.path().join("A.DAT");
        std::fs::write(&dat, b"x").unwrap();
        let err = preflight(&dat, &dat).unwrap_err();
        assert_eq!(err.kind, "output_is_input");
    }
}

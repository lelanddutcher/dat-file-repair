//! Scoring a repaired file: hard gates, then points out of 1000. Deterministic.
//!
//! A simpler copy of FootageFix's scorer (the sibling general repair app). DATfix has one
//! repair method, so there are no candidates to rank; the score tells the person how complete
//! the repair is. The inputs are the engine's [`RepairReport`], what ffprobe saw
//! ([`ffmpeg::probe`]) and the decode check ([`ffmpeg::decode_check`]). [`score`] is pure, so
//! tests can feed it made-up numbers.
//!
//! | Points | Measure |
//! |---|---|
//! | 400 | Recorded video in the output ÷ the recording's length, lost spans included (≥ 98 % counts as full) |
//! | 200 | Video frames ffprobe counted ÷ frames the `repi` index promised |
//! | 250 | No decode errors (125 when not checked) |
//! | 100 | Every audio track within one video frame of the video |
//! | 50  | Keyframes at most 10 s apart |
//!
//! Gates (score 0): ffmpeg or ffprobe cannot open the file, the file has no video stream, or
//! the video is empty.

use serde::Serialize;

use crate::ffmpeg::{self, DecodeCheck, Probe};
use crate::repair::{LostKind, RepairReport};

/// Recovered share of the recording that counts as "everything".
const FULL_SHARE: f64 = 0.98;
/// Largest keyframe distance that still counts as sane.
const MAX_KEY_GAP_SECONDS: f64 = 10.0;
/// Decode errors at which the decode part reaches 0 points.
const ERRORS_FOR_ZERO: f64 = 20.0;

/// One line of the score.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ScorePart {
    /// `duration`, `frames`, `decode`, `sync` or `keyframes`.
    pub name: &'static str,
    pub points: u32,
    pub max: u32,
    /// One plain sentence.
    pub note: String,
}

/// The overall verdict, for the outcome label and icon.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Grade {
    /// Everything the file held is in the output and it decodes cleanly.
    Recovered,
    /// The output plays, but something is missing or damaged.
    Partial,
    /// A gate failed: the output does not open or holds no video.
    Failed,
}

/// The score of a repaired file.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Score {
    /// 0..=1000; 0 when a gate failed.
    pub total: u32,
    pub grade: Grade,
    pub gate_failures: Vec<String>,
    pub parts: Vec<ScorePart>,
    /// True when a decode check ran (ffmpeg was found and was not stopped).
    pub decoded: bool,
    /// True when ffprobe ran.
    pub probed: bool,
}

/// Scores a repair. `probe` and `decode` are `None` when the tool is missing.
pub fn score(
    report: &RepairReport,
    probe: Option<&Result<Probe, String>>,
    decode: Option<&DecodeCheck>,
) -> Score {
    let mut gates = Vec::new();
    if let Some(Err(e)) = probe {
        gates.push(format!("ffprobe cannot read the file: {e}"));
    }
    let probe = probe.and_then(|p| p.as_ref().ok());
    if let Some(p) = probe
        && p.video().is_none()
    {
        gates.push("ffprobe finds no video stream".into());
    }
    let stopped = decode.is_some_and(|d| d.first_error.as_deref() == Some(ffmpeg::CANCELLED));
    if let Some(d) = decode.filter(|_| !stopped)
        && d.open_failed
    {
        gates.push(format!(
            "ffmpeg cannot decode the file: {}",
            d.first_error.as_deref().unwrap_or("unknown error")
        ));
    }
    if report.video_frames == 0 {
        gates.push("the video track is empty".into());
    }
    if !gates.is_empty() {
        return Score {
            total: 0,
            grade: Grade::Failed,
            gate_failures: gates,
            parts: Vec::new(),
            decoded: decode.is_some() && !stopped,
            probed: probe.is_some(),
        };
    }

    let mut parts = Vec::new();
    let mut part = |name: &'static str, points: f64, max: u32, note: String| {
        parts.push(ScorePart {
            name,
            points: points.clamp(0.0, max as f64).floor() as u32,
            max,
            note,
        });
    };

    // Duration: the output's real (not held) video against the whole recording.
    let spans = report.lost_spans();
    let lost_gaps: f64 = spans
        .iter()
        .filter(|s| s.kind == LostKind::Gap)
        .map(|s| s.to - s.from)
        .sum();
    let lost_end: f64 = spans
        .iter()
        .filter(|s| s.kind == LostKind::Truncation)
        .map(|s| s.to - s.from)
        .sum();
    let recorded = (report.duration_seconds - lost_gaps).max(0.0);
    let whole = report.duration_seconds + lost_end;
    let share = if whole > 0.0 { recorded / whole } else { 0.0 };
    let full = share >= FULL_SHARE;
    part(
        "duration",
        if full { 400.0 } else { 400.0 * share },
        400,
        format!(
            "{recorded:.2} s of about {whole:.2} s recovered ({:.1} %)",
            share * 100.0
        ),
    );

    // Frames: what ffprobe decoded against what the index promised.
    let promised = report.video_frames;
    let (frames_points, frames_note, frames_full) = match probe
        .and_then(|p| p.video())
        .map(|v| (v.frames_counted, v.frames_listed))
    {
        Some((Some(n), _)) => (
            200.0 * (n.min(promised) as f64 / promised as f64),
            format!("ffprobe decoded {n} of {promised} video frames"),
            n == promised,
        ),
        Some((None, Some(n))) => (
            200.0 * (n.min(promised) as f64 / promised as f64),
            format!("the file lists {n} of {promised} video frames (not decoded)"),
            n == promised,
        ),
        _ => (
            100.0,
            "video frames not counted: ffprobe is missing".to_string(),
            false,
        ),
    };
    part("frames", frames_points, 200, frames_note);

    // Decode errors.
    let (decode_points, decode_note, clean) = match decode {
        Some(_) if stopped => (125.0, "decode check stopped".to_string(), false),
        Some(d) if d.errors == 0 => (250.0, "decodes without errors".to_string(), true),
        Some(d) => (
            250.0 * (1.0 - (d.errors as f64 / ERRORS_FOR_ZERO).min(1.0)),
            format!(
                "{} decode error{}",
                d.errors,
                if d.errors == 1 { "" } else { "s" }
            ),
            false,
        ),
        None => (125.0, "not decoded: ffmpeg is missing".to_string(), false),
    };
    part("decode", decode_points, 250, decode_note);

    // Audio in sync: each audio stream within one frame of the video.
    let tolerance = report.frame_seconds.max(0.001) + 1e-6;
    let (video_len, audio_lens): (f64, Vec<f64>) = match probe {
        Some(p) => (
            p.video()
                .and_then(|v| v.duration)
                .unwrap_or(report.duration_seconds),
            p.audio().filter_map(|a| a.duration).collect(),
        ),
        None => (
            report.duration_seconds,
            report
                .tracks
                .iter()
                .filter(|t| t.handler.0 == *b"soun")
                .map(|t| t.duration_seconds)
                .collect(),
        ),
    };
    let off: Vec<f64> = audio_lens
        .iter()
        .map(|a| (a - video_len).abs())
        .filter(|d| *d > tolerance)
        .collect();
    // The lengths above are after fitting, so they agree by construction. The raw lengths are
    // what can show a wrong frame rate.
    let raw_off = report.raw_lengths.as_ref().filter(|r| !r.agree());
    let sync_ok = off.is_empty() && raw_off.is_none();
    part(
        "sync",
        if sync_ok { 100.0 } else { 0.0 },
        100,
        if let Some(r) = raw_off {
            format!(
                "before fitting, the sound lasted {:.2} s and the picture {:.2} s: the frame rate \
                 may be wrong",
                r.audio_seconds, r.video_seconds
            )
        } else if audio_lens.is_empty() {
            "no audio track".into()
        } else if sync_ok {
            format!(
                "{} audio track{} within one frame of the video",
                audio_lens.len(),
                if audio_lens.len() == 1 { "" } else { "s" }
            )
        } else {
            format!(
                "{} audio track(s) differ from the video by up to {:.3} s",
                off.len(),
                off.iter().cloned().fold(0.0, f64::max)
            )
        },
    );

    // Keyframes.
    let key_gap = if report.all_keyframes {
        Some(report.frame_seconds)
    } else if report.keyframes > 0 {
        Some(promised as f64 / report.keyframes as f64 * report.frame_seconds)
    } else {
        None
    };
    let keys_ok = key_gap.is_some_and(|g| g <= MAX_KEY_GAP_SECONDS);
    part(
        "keyframes",
        if keys_ok { 50.0 } else { 0.0 },
        50,
        match key_gap {
            Some(g) => format!("a keyframe about every {g:.2} s"),
            None => "no keyframes found".into(),
        },
    );

    let total = parts.iter().map(|p| p.points).sum();
    let complete = full && spans.is_empty() && frames_full && clean && sync_ok && keys_ok;
    Score {
        total,
        grade: if complete {
            Grade::Recovered
        } else {
            Grade::Partial
        },
        gate_failures: Vec::new(),
        parts,
        decoded: decode.is_some() && !stopped,
        probed: probe.is_some(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ffmpeg::{DecodeCoverage, ProbeStream};
    use crate::layout::{DatLayout, Family, StartTime};
    use crate::repi::Truncation;
    use crate::timeline::TimelineGap;
    use crate::{FourCC, repair};

    fn layout() -> DatLayout {
        DatLayout {
            family: Family::C,
            frames_per_group: 60,
            frame_rate: None,
            frame_rate_source: crate::layout::RateSource::Pcm,
            frame_rate_tolerance: 0.001,
            frame_rate_twin: None,
            body_code: None,
            body: None,
            codec: None,
            long_gop: Some(true),
            has_records: false,
            pcm_streams: 4,
            pcm_frame_bytes: 3,
            shapes: Vec::new(),
            start: StartTime::default(),
        }
    }

    /// 120 frames at 120 fps (1 s), one keyframe, one audio track of 1 s.
    fn report() -> RepairReport {
        RepairReport {
            input: "A.DAT".into(),
            reference: "built-in".into(),
            reference_kind: repair::RefKind::Profile,
            synthesized: Vec::new(),
            rebuilt: Vec::new(),
            settings: String::new(),
            profile: None,
            camera: None,
            recording: String::new(),
            creation_time: None,
            creation_time_source: String::new(),
            date_source: repair::DateSource::Unknown,
            rotation: None,
            withheld_metadata: Vec::new(),
            gaps: Vec::new(),
            output: "A_repaired.mp4".into(),
            bytes_written: 1,
            duration_seconds: 1.0,
            video_frames: 120,
            keyframes: 1,
            reordered: true,
            damaged_frames: 0,
            tracks: vec![repair::TrackReport {
                track_id: 2,
                handler: FourCC::new(b"soun"),
                codec: FourCC::new(b"ipcm"),
                source: FourCC::new(b"lpcm"),
                samples: 48_000,
                duration_seconds: 1.0,
                trimmed_samples: 0,
            }],
            truncation: None,
            unreadable: Vec::new(),
            unreadable_bytes: 0,
            lost_seconds: 0.0,
            notes: Vec::new(),
            frame_seconds: 1.0 / 120.0,
            all_keyframes: false,
            video_size: Some((3840, 2160)),
            layout: layout(),
            raw_lengths: None,
        }
    }

    fn probe(frames: u64, audio_seconds: f64) -> Result<Probe, String> {
        Ok(Probe {
            streams: vec![
                ProbeStream {
                    index: 0,
                    codec_type: "video".into(),
                    duration: Some(1.0),
                    frames_counted: Some(frames),
                    ..Default::default()
                },
                ProbeStream {
                    index: 1,
                    codec_type: "audio".into(),
                    duration: Some(audio_seconds),
                    ..Default::default()
                },
            ],
            format_duration: Some(1.0),
            counted: true,
        })
    }

    fn clean() -> DecodeCheck {
        DecodeCheck {
            coverage: DecodeCoverage::Full,
            errors: 0,
            first_error: None,
            open_failed: false,
            frames: Some(120),
        }
    }

    #[test]
    fn a_complete_clean_repair_scores_1000() {
        let s = score(&report(), Some(&probe(120, 1.0)), Some(&clean()));
        assert_eq!(s.total, 1000, "{:?}", s.parts);
        assert_eq!(s.grade, Grade::Recovered);
    }

    #[test]
    fn missing_tools_give_half_marks_and_never_recovered() {
        let s = score(&report(), None, None);
        assert_eq!(s.total, 400 + 100 + 125 + 100 + 50);
        assert_eq!(s.grade, Grade::Partial);
        assert!(!s.decoded && !s.probed);
    }

    #[test]
    fn a_cut_off_end_and_a_gap_lower_the_duration_part() {
        let mut r = report();
        // 12 frames lost inside, ending at frame 60; the cut hit an audio group, so the
        // whole 60-frame video group of the last interval is lost.
        r.gaps.push(TimelineGap {
            resumes_at_frame: 60,
            lost_frames: 12,
            damaged_bytes: 1000,
            method: "timecode",
        });
        r.truncation = Some(Truncation {
            offset: 0,
            kind: Some(FourCC::new(b"lpcm")),
            dropped_samples: 5,
            missing_bytes: 10,
        });
        let spans = r.lost_spans();
        assert_eq!(spans.len(), 2);
        assert_eq!(spans[0].kind, LostKind::Gap);
        assert!((spans[0].from - 0.4).abs() < 1e-9 && (spans[0].to - 0.5).abs() < 1e-9);
        assert!(!spans[0].estimated);
        assert_eq!(spans[1].kind, LostKind::Truncation);
        assert_eq!(spans[1].frames, 60);
        assert!((spans[1].from - 1.0).abs() < 1e-9 && (spans[1].to - 1.5).abs() < 1e-9);
        let s = score(&r, Some(&probe(120, 1.0)), Some(&clean()));
        // 0.9 s of 1.5 s = 60 %.
        assert_eq!(s.parts[0].points, 240);
        assert_eq!(s.grade, Grade::Partial);
        // A cut inside the video group loses only the frames it declared.
        r.truncation.as_mut().unwrap().kind = Some(FourCC::new(b"vide"));
        assert_eq!(r.lost_spans()[1].frames, 5);
    }

    /// Sound and picture fitted to each other still lose the sync points when their raw
    /// lengths disagreed: that is how a wrong frame rate shows (issue #7).
    #[test]
    fn raw_length_mismatch_costs_the_sync_points() {
        use crate::repair::RawLengths;
        let mut r = report();
        r.raw_lengths = Some(RawLengths {
            video_seconds: 411.5,
            audio_seconds: 395.0,
            allowed_seconds: 2.6,
        });
        let s = score(&r, Some(&probe(120, 1.0)), Some(&clean()));
        let sync = s.parts.iter().find(|p| p.name == "sync").unwrap();
        assert_eq!(sync.points, 0);
        assert!(
            sync.note.contains("frame rate may be wrong"),
            "{}",
            sync.note
        );
        assert_eq!(s.grade, Grade::Partial);
        r.raw_lengths.as_mut().unwrap().audio_seconds = 410.0;
        let s = score(&r, Some(&probe(120, 1.0)), Some(&clean()));
        assert_eq!(s.total, 1000);
    }

    #[test]
    fn gates_and_errors() {
        let failed = DecodeCheck {
            open_failed: true,
            errors: 1,
            first_error: Some("Invalid data".into()),
            ..clean()
        };
        let s = score(&report(), Some(&probe(120, 1.0)), Some(&failed));
        assert_eq!((s.total, s.grade), (0, Grade::Failed));
        let s = score(&report(), Some(&Err("bad".into())), None);
        assert_eq!(s.grade, Grade::Failed);

        let errors = DecodeCheck {
            errors: 5,
            ..clean()
        };
        let s = score(&report(), Some(&probe(118, 1.2)), Some(&errors));
        let pts = |n: &str| s.parts.iter().find(|p| p.name == n).unwrap().points;
        assert_eq!(pts("decode"), 187);
        assert_eq!(pts("frames"), 196);
        assert_eq!(pts("sync"), 0);
        assert_eq!(s.grade, Grade::Partial);
    }
}

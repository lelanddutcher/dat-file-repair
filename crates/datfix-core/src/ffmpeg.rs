//! Optional checks with `ffmpeg`.
//!
//! DATfix never needs ffmpeg to repair a file. When ffmpeg is found, the desktop app decodes
//! each repaired file and counts decode errors, and [`probe`] asks ffprobe what the file holds
//! (stream lengths, decoded frame counts). [`crate::verify`] turns both into a score.
//! ffmpeg runs as a separate program; nothing links to it.
//!
//! Where ffmpeg and ffprobe come from, first match wins ([`find_ffmpeg`]):
//!
//! 1. The file named by `DATFIX_FFMPEG` (or `DATFIX_FFPROBE`).
//! 2. The bundled copy, in the folder set with [`set_bundled_dir`]. The desktop app ships its
//!    own LGPL build there (`docs/dev/ffmpeg-bundling.md`). The CLI never sets it.
//! 3. The first match on `PATH`.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use serde::Serialize;

/// Environment variable that names the `ffmpeg` program to use.
pub const FFMPEG_ENV: &str = "DATFIX_FFMPEG";
/// Environment variable that names the `ffprobe` program to use.
pub const FFPROBE_ENV: &str = "DATFIX_FFPROBE";

/// Where a tool was found.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolSource {
    /// `DATFIX_FFMPEG` or `DATFIX_FFPROBE`.
    Env,
    /// The copy that ships with the app.
    Bundled,
    /// The system `PATH`.
    Path,
}

/// A located `ffmpeg` or `ffprobe`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Tool {
    pub path: PathBuf,
    pub source: ToolSource,
}

static BUNDLED_DIR: OnceLock<PathBuf> = OnceLock::new();

/// Sets the folder that holds the bundled `ffmpeg` and `ffprobe` (the app's executable folder).
/// Call once at start-up; later calls are ignored and return `false`.
pub fn set_bundled_dir(dir: PathBuf) -> bool {
    BUNDLED_DIR.set(dir).is_ok()
}

/// The folder set with [`set_bundled_dir`], if any.
pub fn bundled_dir() -> Option<&'static Path> {
    BUNDLED_DIR.get().map(PathBuf::as_path)
}

/// `ffmpeg`, by the lookup order in the module docs.
pub fn find_ffmpeg() -> Option<Tool> {
    locate(
        "ffmpeg",
        std::env::var_os(FFMPEG_ENV),
        bundled_dir(),
        std::env::var_os("PATH"),
    )
}

/// `ffprobe`, by the lookup order in the module docs.
pub fn find_ffprobe() -> Option<Tool> {
    locate(
        "ffprobe",
        std::env::var_os(FFPROBE_ENV),
        bundled_dir(),
        std::env::var_os("PATH"),
    )
}

/// The `ffmpeg` program to run, or `None` when there is none.
pub fn ffmpeg_path() -> Option<PathBuf> {
    find_ffmpeg().map(|t| t.path)
}

/// The `ffprobe` program to run, or `None` when there is none.
pub fn ffprobe_path() -> Option<PathBuf> {
    find_ffprobe().map(|t| t.path)
}

/// The lookup order, with its inputs passed in so tests need no global state. `name` has no
/// `.exe`; it is added on Windows. An override that is empty or names no file is skipped.
fn locate(
    name: &str,
    env_override: Option<OsString>,
    bundled: Option<&Path>,
    path_var: Option<OsString>,
) -> Option<Tool> {
    let file = format!("{name}{}", std::env::consts::EXE_SUFFIX);
    let found = |path: PathBuf, source| path.is_file().then_some(Tool { path, source });
    env_override
        .filter(|v| !v.is_empty())
        .and_then(|v| found(PathBuf::from(v), ToolSource::Env))
        .or_else(|| bundled.and_then(|d| found(d.join(&file), ToolSource::Bundled)))
        .or_else(|| {
            path_var.and_then(|paths| {
                std::env::split_paths(&paths).find_map(|d| found(d.join(&file), ToolSource::Path))
            })
        })
}

/// The error text of a check stopped through its `cancel` flag.
pub const CANCELLED: &str = "cancelled";

/// Files at or below this size are decoded completely; larger files are sampled.
pub const FULL_DECODE_LIMIT: u64 = 2_000_000_000;

/// Runs `cmd` and waits at most `timeout`. Kills it on timeout.
pub fn run_with_timeout(cmd: &mut Command, timeout: Duration) -> Result<Output, String> {
    run_until(cmd, timeout, None)
}

/// Like [`run_with_timeout`], and also kills the program as soon as `cancel` is set.
pub fn run_until(
    cmd: &mut Command,
    timeout: Duration,
    cancel: Option<&AtomicBool>,
) -> Result<Output, String> {
    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("cannot run {:?}: {e}", cmd.get_program()))?;
    // Read stderr on a thread so a chatty decoder cannot fill the pipe and stall.
    let mut stderr = child.stderr.take();
    let reader = std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(s) = stderr.as_mut() {
            let _ = std::io::Read::read_to_end(s, &mut buf);
        }
        buf
    });
    let mut stdout = child.stdout.take();
    let out_reader = std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(s) = stdout.as_mut() {
            let _ = std::io::Read::read_to_end(s, &mut buf);
        }
        buf
    });
    let start = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if start.elapsed() >= timeout => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("timed out after {} s", timeout.as_secs()));
            }
            Ok(None) if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(CANCELLED.into());
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(20)),
            Err(e) => return Err(format!("cannot wait for ffmpeg: {e}")),
        }
    };
    Ok(Output {
        status,
        stdout: out_reader.join().unwrap_or_default(),
        stderr: reader.join().unwrap_or_default(),
    })
}

/// How much of a file a decode check covered.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DecodeCoverage {
    /// Every frame of every stream.
    Full,
    /// Short pieces at 10 %, 50 % and 90 % of the duration, and the last 2 seconds.
    Sampled,
    /// The first video frame only.
    FirstFrame,
}

/// Result of decoding a file with ffmpeg.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct DecodeCheck {
    pub coverage: DecodeCoverage,
    /// Lines ffmpeg printed at level `error`.
    pub errors: u32,
    /// The first error line, for the report.
    pub first_error: Option<String>,
    /// ffmpeg could not open the file at all.
    pub open_failed: bool,
    /// Video frames ffmpeg output (full decode only).
    pub frames: Option<u64>,
}

/// The last `frame=` value of `-progress` output.
fn progress_frames(out: &Output) -> Option<u64> {
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|l| l.strip_prefix("frame="))
        .filter_map(|v| v.trim().parse().ok())
        .next_back()
}

fn count_errors(out: &Output) -> (u32, Option<String>) {
    let text = String::from_utf8_lossy(&out.stderr);
    let lines: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).collect();
    (lines.len() as u32, lines.first().map(|l| l.to_string()))
}

fn ffmpeg_cmd(ffmpeg: &Path) -> Command {
    let mut c = Command::new(ffmpeg);
    c.args(["-nostdin", "-hide_banner", "-v", "error"]);
    c
}

/// Decodes the first video frame. `None` when ffmpeg is not installed.
pub fn first_frame(path: &Path) -> Option<DecodeCheck> {
    let ffmpeg = ffmpeg_path()?;
    let out = run_with_timeout(
        ffmpeg_cmd(&ffmpeg).arg("-i").arg(path).args([
            "-map",
            "0:v:0",
            "-frames:v",
            "1",
            "-f",
            "null",
            "-",
        ]),
        Duration::from_secs(20),
    );
    Some(match out {
        Ok(o) => {
            let (errors, first_error) = count_errors(&o);
            DecodeCheck {
                coverage: DecodeCoverage::FirstFrame,
                errors,
                first_error,
                open_failed: !o.status.success(),
                frames: None,
            }
        }
        Err(e) => DecodeCheck {
            coverage: DecodeCoverage::FirstFrame,
            errors: 1,
            first_error: Some(e),
            open_failed: true,
            frames: None,
        },
    })
}

/// Decodes a candidate: the whole file when it is at most [`FULL_DECODE_LIMIT`] bytes (or
/// `full` is set), else samples. `duration` is the video duration in seconds (for sampling).
/// `None` when ffmpeg is not installed.
pub fn decode_check(path: &Path, duration: f64, full: bool) -> Option<DecodeCheck> {
    decode_check_until(path, duration, full, None)
}

/// [`decode_check`] that stops when `cancel` is set. A stopped check has `open_failed` set
/// and [`CANCELLED`] as its `first_error`.
pub fn decode_check_until(
    path: &Path,
    duration: f64,
    full: bool,
    cancel: Option<&AtomicBool>,
) -> Option<DecodeCheck> {
    let c = decode_check_with(path, duration, full, true, cancel)?;
    // An audio codec this ffmpeg has no decoder for (Apple `apac`) is not damage: check the
    // video alone then.
    if c.open_failed
        && c.first_error
            .as_deref()
            .is_some_and(|e| e.contains("no decoder found"))
    {
        return decode_check_with(path, duration, full, false, cancel);
    }
    Some(c)
}

fn decode_check_with(
    path: &Path,
    duration: f64,
    full: bool,
    audio: bool,
    cancel: Option<&AtomicBool>,
) -> Option<DecodeCheck> {
    let ffmpeg = ffmpeg_path()?;
    let audio_map: &[&str] = if audio { &["-map", "0:a?"] } else { &[] };
    let size = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
    if full || size <= FULL_DECODE_LIMIT || duration <= 10.0 {
        let out = run_until(
            ffmpeg_cmd(&ffmpeg)
                .arg("-i")
                .arg(path)
                .args(["-map", "0:v?"])
                .args(audio_map)
                .args(["-nostats", "-progress", "pipe:1"])
                .args(["-f", "null", "-"]),
            Duration::from_secs(4 * 3600),
            cancel,
        );
        let frames = out.as_ref().ok().and_then(progress_frames);
        let mut c = check_from(out, DecodeCoverage::Full);
        c.frames = frames;
        return Some(c);
    }
    let mut errors = 0;
    let mut first_error = None;
    let mut open_failed = false;
    let starts = [
        duration * 0.1,
        duration * 0.5,
        duration * 0.9,
        (duration - 2.0).max(0.0),
    ];
    for start in starts {
        let out = run_until(
            ffmpeg_cmd(&ffmpeg)
                .args(["-ss", &format!("{start:.3}")])
                .arg("-i")
                .arg(path)
                .args(["-t", "2", "-map", "0:v?"])
                .args(audio_map)
                .args(["-f", "null", "-"]),
            Duration::from_secs(600),
            cancel,
        );
        let stopped = matches!(&out, Err(e) if e == CANCELLED);
        let c = check_from(out, DecodeCoverage::Sampled);
        errors += c.errors;
        open_failed |= c.open_failed;
        if first_error.is_none() || stopped {
            first_error = c.first_error;
        }
        if stopped {
            break;
        }
    }
    Some(DecodeCheck {
        coverage: DecodeCoverage::Sampled,
        errors,
        first_error,
        open_failed,
        frames: None,
    })
}

fn check_from(out: Result<Output, String>, coverage: DecodeCoverage) -> DecodeCheck {
    match out {
        Ok(o) => {
            let (errors, first_error) = count_errors(&o);
            DecodeCheck {
                coverage,
                errors,
                first_error,
                open_failed: !o.status.success() && errors > 0,
                frames: None,
            }
        }
        Err(e) => DecodeCheck {
            coverage,
            errors: 1,
            first_error: Some(e),
            open_failed: true,
            frames: None,
        },
    }
}

/// One stream as ffprobe sees it.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct ProbeStream {
    pub index: u32,
    /// `video`, `audio`, `data`...
    pub codec_type: String,
    pub codec_name: Option<String>,
    pub duration: Option<f64>,
    /// Frames ffprobe decoded and counted (`-count_frames`), when it counted them.
    pub frames_counted: Option<u64>,
    /// Frames the container lists (`nb_frames`).
    pub frames_listed: Option<u64>,
}

/// What ffprobe reports about a file.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Probe {
    pub streams: Vec<ProbeStream>,
    pub format_duration: Option<f64>,
    /// True when the frames were decoded and counted, false when only listed.
    pub counted: bool,
}

impl Probe {
    /// The first video stream.
    pub fn video(&self) -> Option<&ProbeStream> {
        self.streams.iter().find(|s| s.codec_type == "video")
    }

    /// Every audio stream.
    pub fn audio(&self) -> impl Iterator<Item = &ProbeStream> {
        self.streams.iter().filter(|s| s.codec_type == "audio")
    }
}

/// Reads stream facts with ffprobe. With `count_frames`, ffprobe decodes every frame to count
/// them (as slow as a full decode); without it, the counts come from the container. `None`
/// when there is no ffprobe; `Some(Err)` when it ran and failed.
pub fn probe(
    path: &Path,
    count_frames: bool,
    cancel: Option<&AtomicBool>,
) -> Option<Result<Probe, String>> {
    let ffprobe = ffprobe_path()?;
    let mut cmd = Command::new(ffprobe);
    cmd.args(["-hide_banner", "-v", "error"]);
    if count_frames {
        // ffprobe decodes on one core unless told otherwise (ffmpeg uses them all): 33 s against
        // 2.4 s for 199 frames of 4K 4:2:2.
        cmd.args(["-threads", "0", "-count_frames"]);
    }
    cmd.args([
        "-show_entries",
        "stream=index,codec_type,codec_name,duration,nb_frames,nb_read_frames:format=duration",
        "-of",
        "json",
    ])
    .arg(path);
    let out = match run_until(&mut cmd, Duration::from_secs(4 * 3600), cancel) {
        Ok(o) => o,
        Err(e) => return Some(Err(e)),
    };
    if !out.status.success() {
        let (_, first) = count_errors(&out);
        return Some(Err(first.unwrap_or_else(|| "ffprobe failed".into())));
    }
    Some(parse_probe(&out.stdout, count_frames))
}

/// Parses `ffprobe -of json` output. ffprobe writes numbers as strings (`"120"`, `"0.500500"`).
fn parse_probe(json: &[u8], counted: bool) -> Result<Probe, String> {
    let v: serde_json::Value =
        serde_json::from_slice(json).map_err(|e| format!("cannot read ffprobe output: {e}"))?;
    let num = |v: &serde_json::Value| -> Option<f64> {
        match v {
            serde_json::Value::String(s) => s.parse().ok(),
            serde_json::Value::Number(n) => n.as_f64(),
            _ => None,
        }
    };
    let count = |v: &serde_json::Value| num(v).filter(|n| *n >= 0.0).map(|n| n as u64);
    let streams = v["streams"]
        .as_array()
        .map(|a| {
            a.iter()
                .map(|s| ProbeStream {
                    index: s["index"].as_u64().unwrap_or(0) as u32,
                    codec_type: s["codec_type"].as_str().unwrap_or("").to_string(),
                    codec_name: s["codec_name"].as_str().map(str::to_string),
                    duration: num(&s["duration"]),
                    frames_counted: count(&s["nb_read_frames"]),
                    frames_listed: count(&s["nb_frames"]),
                })
                .collect()
        })
        .unwrap_or_default();
    Ok(Probe {
        streams,
        format_duration: num(&v["format"]["duration"]),
        counted,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Creates `dir/name` (with `.exe` on Windows) and returns its path.
    fn fake(dir: &Path, name: &str) -> PathBuf {
        std::fs::create_dir_all(dir).unwrap();
        let p = dir.join(format!("{name}{}", std::env::consts::EXE_SUFFIX));
        std::fs::write(&p, b"").unwrap();
        p
    }

    #[test]
    fn parses_ffprobe_json() {
        let json = br#"{"streams":[
            {"index":0,"codec_name":"hevc","codec_type":"video","duration":"1.126125","nb_frames":"135","nb_read_frames":"135"},
            {"index":1,"codec_name":"pcm_s24le","codec_type":"audio","duration":"1.126125","nb_frames":"54054"},
            {"index":5,"codec_type":"data","nb_frames":"N/A"}],
            "format":{"duration":"1.126125"}}"#;
        let p = parse_probe(json, true).unwrap();
        assert_eq!(p.streams.len(), 3);
        let v = p.video().unwrap();
        assert_eq!(v.frames_counted, Some(135));
        assert_eq!(v.codec_name.as_deref(), Some("hevc"));
        assert_eq!(p.audio().count(), 1);
        assert_eq!(p.streams[2].frames_listed, None);
        assert_eq!(p.format_duration, Some(1.126125));
        assert!(parse_probe(b"not json", false).is_err());
    }

    #[test]
    fn lookup_order_is_env_then_bundled_then_path() {
        let t = tempfile::tempdir().unwrap();
        let env_file = fake(&t.path().join("env"), "my-ffmpeg");
        let bundled = t.path().join("bundled");
        let bundled_file = fake(&bundled, "ffmpeg");
        let path_a = t.path().join("path-a");
        let path_b = t.path().join("path-b");
        let path_file = fake(&path_b, "ffmpeg");
        std::fs::create_dir_all(&path_a).unwrap();
        let path_var = Some(std::env::join_paths([&path_a, &path_b]).unwrap());
        let env = Some(env_file.clone().into_os_string());
        let tool = |path: &PathBuf, source| {
            Some(Tool {
                path: path.clone(),
                source,
            })
        };

        // 1. The override wins over everything.
        assert_eq!(
            locate("ffmpeg", env.clone(), Some(&bundled), path_var.clone()),
            tool(&env_file, ToolSource::Env)
        );
        // 2. Without it, the bundled copy wins over PATH.
        assert_eq!(
            locate("ffmpeg", None, Some(&bundled), path_var.clone()),
            tool(&bundled_file, ToolSource::Bundled)
        );
        // An empty override, or one that names no file, is skipped.
        assert_eq!(
            locate("ffmpeg", Some("".into()), Some(&bundled), None),
            tool(&bundled_file, ToolSource::Bundled)
        );
        let missing = Some(t.path().join("nope").into_os_string());
        assert_eq!(
            locate("ffmpeg", missing, Some(&bundled), None),
            tool(&bundled_file, ToolSource::Bundled)
        );
        // 3. Then the first PATH folder that has it (the CLI: no bundled folder).
        assert_eq!(
            locate("ffmpeg", None, None, path_var.clone()),
            tool(&path_file, ToolSource::Path)
        );
        // A bundled folder without the tool falls through to PATH.
        assert_eq!(
            locate("ffmpeg", None, Some(&path_a), path_var.clone()),
            tool(&path_file, ToolSource::Path)
        );
        // Nothing anywhere.
        assert_eq!(locate("ffprobe", None, Some(&bundled), path_var), None);
        assert_eq!(locate("ffmpeg", None, None, None), None);
    }
}

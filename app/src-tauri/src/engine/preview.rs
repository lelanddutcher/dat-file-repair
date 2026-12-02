//! Two frames from a repaired file, for the inspector and the one-file hero: one from the
//! middle and one from the last GOP (the last group of pictures, where a cut-off recording is
//! most likely to break). Made with the bundled ffmpeg, scaled to [`PREVIEW_WIDTH`] pixels and
//! sent as `data:` URLs (the page's security policy allows no other image source).
//!
//! The same code as FootageFix's (`engine/general.rs`, `previews`).

use std::path::Path;
use std::process::Command;
use std::time::Duration;

use datfix_core::ffmpeg;

/// Width of a preview frame, in pixels.
const PREVIEW_WIDTH: u32 = 640;

/// One preview frame.
#[derive(Clone, Debug)]
pub struct Preview {
    /// "Middle" or "Last GOP".
    pub label: &'static str,
    pub at_seconds: f64,
    /// A `data:image/jpeg;base64,...` URL, or `None` when the frame could not be extracted.
    pub image: Option<String>,
}

/// The middle frame and the last frame of `output`, a repaired file `seconds` long with
/// `frames` video frames.
pub fn previews(output: &Path, seconds: f64, frames: Option<u64>) -> Vec<Preview> {
    let frame = match frames {
        Some(f) if f > 0 && seconds > 0.0 => seconds / f as f64,
        _ => 1.0 / 30.0,
    };
    let clamp = |t: f64| t.clamp(0.0, (seconds - frame * 1.5).max(0.0));
    let middle = seconds / 2.0;
    let middle_tries: Vec<f64> = [0.0, 1.0, 2.0, -1.0, 3.0, -2.0]
        .iter()
        .map(|d| clamp(middle + d))
        .collect();
    // The last frame's start, then a little earlier if that frame does not come out.
    let end_tries: Vec<f64> = [frame * 1.5, 0.5, 1.5, 2.5, 4.0]
        .iter()
        .map(|d| clamp(seconds - d))
        .collect();
    let (mt, mi) = first_good_frame(output, &middle_tries);
    let (et, ei) = first_good_frame(output, &end_tries);
    vec![
        Preview {
            label: "Middle",
            at_seconds: mt,
            image: mi,
        },
        Preview {
            label: "Last GOP",
            at_seconds: et,
            image: ei,
        },
    ]
}

fn first_good_frame(path: &Path, tries: &[f64]) -> (f64, Option<String>) {
    let mut fallback: Option<(f64, String)> = None;
    let mut seen = Vec::new();
    for &t in tries {
        if seen.iter().any(|s: &f64| (s - t).abs() < 0.2) {
            continue;
        }
        seen.push(t);
        let Some(jpeg) = extract_jpeg(path, t) else {
            continue;
        };
        if !looks_blank(&jpeg) {
            return (t, Some(data_url(&jpeg)));
        }
        if fallback.is_none() {
            fallback = Some((t, data_url(&jpeg)));
        }
    }
    match fallback {
        Some((t, img)) => (t, Some(img)),
        None => (tries.first().copied().unwrap_or(0.0), None),
    }
}

/// True for a JPEG that holds (almost) nothing: a black, white or flat frame compresses to a
/// few bytes per 8×8 block. The bundled ffmpeg can only write JPEG, so the size is the signal:
/// under 0.02 bytes a pixel (about 4.6 KB at 640×360), where a real picture, even a dark one,
/// takes 10 KB or more.
fn looks_blank(jpeg: &[u8]) -> bool {
    let Some((w, h)) = jpeg_size(jpeg) else {
        return false;
    };
    let pixels = (w as f64 * h as f64).max(1.0);
    (jpeg.len() as f64) / pixels < 0.02
}

/// Width and height from a JPEG's start-of-frame marker.
fn jpeg_size(j: &[u8]) -> Option<(u32, u32)> {
    let mut i = 2;
    while i + 9 < j.len() {
        if j[i] != 0xff {
            i += 1;
            continue;
        }
        let m = j[i + 1];
        let len = u16::from_be_bytes([j[i + 2], j[i + 3]]) as usize;
        if (0xc0..=0xc3).contains(&m) {
            let h = u16::from_be_bytes([j[i + 5], j[i + 6]]) as u32;
            let w = u16::from_be_bytes([j[i + 7], j[i + 8]]) as u32;
            return Some((w, h));
        }
        i += 2 + len;
    }
    None
}

fn data_url(jpeg: &[u8]) -> String {
    format!("data:image/jpeg;base64,{}", base64(jpeg))
}

/// One frame at `at` seconds, scaled to [`PREVIEW_WIDTH`], as JPEG bytes.
fn extract_jpeg(path: &Path, at: f64) -> Option<Vec<u8>> {
    let ffmpeg = ffmpeg::ffmpeg_path()?;
    let mut cmd = Command::new(ffmpeg);
    cmd.args(["-v", "error", "-nostdin", "-ss", &format!("{at:.3}"), "-i"])
        .arg(path)
        .args([
            "-map",
            "0:v:0",
            "-frames:v",
            "1",
            "-vf",
            &format!("scale={PREVIEW_WIDTH}:-2:flags=bilinear,format=yuvj420p"),
            "-c:v",
            "mjpeg",
            "-q:v",
            "4",
            "-f",
            "image2pipe",
            "-",
        ]);
    let out = ffmpeg::run_with_timeout(&mut cmd, Duration::from_secs(30)).ok()?;
    // A JPEG starts with FF D8.
    if !out.status.success() || out.stdout.len() < 100 || out.stdout[..2] != [0xff, 0xd8] {
        return None;
    }
    Some(out.stdout)
}

fn base64(data: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut s = String::with_capacity(data.len().div_ceil(3) * 4);
    for c in data.chunks(3) {
        let n = (c[0] as u32) << 16
            | (*c.get(1).unwrap_or(&0) as u32) << 8
            | *c.get(2).unwrap_or(&0) as u32;
        s.push(T[(n >> 18) as usize & 63] as char);
        s.push(T[(n >> 12) as usize & 63] as char);
        s.push(if c.len() > 1 {
            T[(n >> 6) as usize & 63] as char
        } else {
            '='
        });
        s.push(if c.len() > 2 {
            T[n as usize & 63] as char
        } else {
            '='
        });
    }
    s
}

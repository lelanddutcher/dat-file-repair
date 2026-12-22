//! `datfix-core` is the engine of DATfix: the shared Canon engine ([`canon_dat`]), which
//! rebuilds a playable MP4 from an interrupted Canon `.DAT` recording, plus the checks DATfix
//! runs on a repaired file ([`ffmpeg`], [`verify`]).
//!
//! Every module of [`canon_dat`] is available here under its own name, for example
//! [`repair::repair`]. Programs call [`init`] once at start-up.

pub mod ffmpeg;
pub mod verify;

pub use canon_dat::{
    Error, FourCC, Reason, Result, UserMessage, carve, codec, error, fourcc, host, hybrid, inspect,
    layout, mapping, mp4, profile, read_at, repair, repi, select, timeline, timing, volume,
};

/// Connects the shared engine to DATfix: when several built-in profiles fit a recording, the
/// engine decides with the ffmpeg that [`ffmpeg::find_ffmpeg`] finds (the bundled one
/// included), not only with one on `PATH`. Call it once at start-up.
pub fn init() {
    let host = host::Host {
        find_ffmpeg: ffmpeg::ffmpeg_path,
        ..host::DATFIX
    };
    // Fails only when another app's name is in place, which DATfix never does.
    let _ = host::set(host);
}

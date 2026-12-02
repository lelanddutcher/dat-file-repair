//! Tests of the app's engine layer against real media. They are skipped unless these
//! environment variables are set (media never goes into git):
//!
//! - `DATFIX_APP_DAT`: a small `.DAT`, for example `$DATFIX_SAMPLES/r5m2_64MB.DAT`.
//! - `DATFIX_APP_REFS`: a folder that holds a healthy clip from the same camera.
//! - `DATFIX_APP_OUT`: a folder to write the repaired file into.
//! - `DATFIX_APP_BIG_DAT` (optional): a multi-GB `.DAT` with a healthy clip in its own folder,
//!   used to test that cancel stops the write and leaves no temporary file.
//!
//! When an ffmpeg and ffprobe are found (`DATFIX_FFMPEG`/`DATFIX_FFPROBE`, then `PATH`), the
//! repair test also checks the decode check, the frame count and the score.
//!
//! Run with `cargo test --release -p datfix-app -- --nocapture`.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use datfix_app_lib::engine::{self, Progress};

fn env_path(name: &str) -> Option<PathBuf> {
    std::env::var_os(name).map(PathBuf::from)
}

#[test]
fn repairs_a_sample_through_the_app_layer() {
    let (Some(dat), Some(refs), Some(out)) = (
        env_path("DATFIX_APP_DAT"),
        env_path("DATFIX_APP_REFS"),
        env_path("DATFIX_APP_OUT"),
    ) else {
        eprintln!("skipped: set DATFIX_APP_DAT, DATFIX_APP_REFS and DATFIX_APP_OUT");
        return;
    };
    std::fs::create_dir_all(&out).unwrap();
    let (summary, index) = engine::inspect(&dat, Arc::default(), &mut |_| {}).unwrap();
    eprintln!("summary: {summary:?}");
    assert!(summary.video_frames > 0);

    let found = engine::find_reference(
        &dat,
        &index,
        &[refs],
        true,
        &AtomicBool::new(false),
        &mut |_| {},
    )
    .unwrap();
    assert!(found.ok, "{found:?}");
    eprintln!("found: {} ({} clips checked)", found.summary, found.checked);

    // The built-in settings fit the same file.
    let builtin = engine::check_builtin(&dat, &index).unwrap();
    eprintln!("builtin: {}", builtin.summary);
    assert!(builtin.ok);

    let output = engine::suggest_output(&dat, Some(&out), &[]);
    let mut stages = Vec::new();
    let mut fractions = Vec::new();
    let outcome = engine::repair(
        &dat,
        found.path.as_deref(),
        &output,
        Some(index),
        engine::RepairChoices::default(),
        None,
        Arc::default(),
        &mut |p| match p {
            Progress::Stage { stage, .. } => stages.push(stage),
            Progress::Step { fraction, .. } => fractions.push(fraction.unwrap()),
            _ => {}
        },
    )
    .unwrap();
    eprintln!("outcome: {outcome:#?}");
    assert_eq!(outcome.video_frames, summary.video_frames);
    // The index read by `inspect` is reused: no second walk.
    let checker = engine::checker();
    let expected = if checker.found { 4 } else { 3 };
    assert_eq!(stages.len(), expected, "stages reported: {stages:?}");
    assert!(!stages.contains(&engine::Stage::Indexing));
    assert!(output.exists());
    // Whole-file progress only grows and ends at 1.
    assert!(fractions.windows(2).all(|w| w[0] <= w[1]), "{fractions:?}");
    assert!((fractions.last().unwrap() - 1.0).abs() < 1e-9);
    // The camera fingerprint is the same before and after, apart from the resolution.
    assert_eq!(outcome.fingerprint.key, summary.fingerprint.key);
    assert!(
        outcome
            .fingerprint
            .mode
            .ends_with(&summary.fingerprint.mode),
        "{:?} vs {:?}",
        outcome.fingerprint,
        summary.fingerprint
    );
    assert_eq!(
        outcome.tracks.iter().filter(|t| t.kind == "video").count(),
        1
    );
    // A cut-off file reports its lost end, starting where the output ends.
    if summary.cut_off {
        let end = outcome
            .lost
            .iter()
            .find(|s| s.kind == "truncation")
            .expect("lost end");
        assert!((end.from - outcome.duration_seconds).abs() < 1e-6 && end.to > end.from);
    }
    if checker.found && checker.probe_found {
        assert_eq!(outcome.decode.status, "clean", "{:?}", outcome.decode);
        let video = outcome.tracks.iter().find(|t| t.kind == "video").unwrap();
        assert_eq!(video.decoded_frames, Some(outcome.video_frames));
        assert!(outcome.score.total >= 900, "{:?}", outcome.score);
    } else {
        assert_eq!(outcome.decode.status, "skipped");
    }
}

#[test]
fn cancel_stops_a_large_repair_and_cleans_up() {
    let (Some(dat), Some(out)) = (env_path("DATFIX_APP_BIG_DAT"), env_path("DATFIX_APP_OUT"))
    else {
        eprintln!("skipped: set DATFIX_APP_BIG_DAT and DATFIX_APP_OUT");
        return;
    };
    std::fs::create_dir_all(&out).unwrap();
    let (_, index) = engine::inspect(&dat, Arc::default(), &mut |_| {}).unwrap();
    let (dirs, recursive) = engine::auto_search_dirs(&dat);
    let found = engine::find_reference(
        &dat,
        &index,
        &dirs,
        recursive,
        &AtomicBool::new(false),
        &mut |_| {},
    )
    .unwrap();
    let output = engine::suggest_output(&dat, Some(&out), &[]);

    // Cancel two seconds into the write stage.
    let cancel = Arc::new(AtomicBool::new(false));
    let mut writing_since: Option<Instant> = None;
    let flag = cancel.clone();
    let started = Instant::now();
    let err = engine::repair(
        &dat,
        found.path.as_deref(),
        &output,
        Some(index),
        engine::RepairChoices::default(),
        None,
        cancel,
        &mut |p| {
            if let Progress::Step { stage, .. } = p
                && stage == engine::Stage::Writing
            {
                let since = *writing_since.get_or_insert_with(Instant::now);
                if since.elapsed() > Duration::from_secs(2) {
                    flag.store(true, Ordering::SeqCst);
                }
            }
        },
    )
    .unwrap_err();
    eprintln!("stopped after {:?}: {}", started.elapsed(), err.kind);
    assert!(err.is_cancelled());
    assert!(!output.exists());
    let leftovers: Vec<_> = std::fs::read_dir(&out)
        .unwrap()
        .filter_map(Result::ok)
        .filter(|e| e.file_name().to_string_lossy().ends_with(".datfix-partial"))
        .collect();
    assert!(leftovers.is_empty(), "temporary file left: {leftovers:?}");
}

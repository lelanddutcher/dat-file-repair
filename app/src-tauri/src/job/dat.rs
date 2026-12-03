//! The job's calls into the `.DAT` engine (`crate::engine`): the diagnosis of one file and its
//! repair, in the shapes the job model needs.
//!
//! **Diagnosis.** The engine reads the `.DAT`'s recovery index (`repi`), which names the camera
//! and the recording mode. Then it picks the decoder settings, in this order:
//!
//! 1. the healthy clip the person chose for the file's camera group, when one is set;
//! 2. a healthy clip found next to the `.DAT` (or anywhere on the card, or in the clips copied
//!    off a card by a rescue) that fits every track;
//! 3. DATfix's built-in settings for the camera (R5 Mark II, R5, R3).
//!
//! A file none of these fit is **Needs clip**. A file the engine cannot read as a Canon `.DAT`
//! is **Unsupported**.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use datfix_core::repair::RecordingHint;

use crate::engine::{
    self, AppError, DatIndex, DatSummary, Progress, ReferenceMatch, RepairChoices, RepairOutcome,
};

/// A healthy clip the camera group has, or where to look for one.
pub enum ClipChoice<'a> {
    /// The person chose this clip for the group.
    Chosen(&'a Path),
    /// The person pressed "Use this clip anyway": use it even though a frame-rate or
    /// recording-mode check turned it away.
    Forced(&'a Path),
    /// Search these folders (a rescue's copied clips), then the built-in settings.
    Search(&'a Path),
    /// Search the `.DAT`'s folder (or its card), then the built-in settings.
    Auto,
}

/// What the diagnosis found.
pub struct Diagnosis {
    pub summary: DatSummary,
    pub index: Arc<DatIndex>,
    /// The settings to repair with, or why none fit.
    pub settings: Result<ReferenceMatch, AppError>,
}

impl Diagnosis {
    /// True when a repair can start.
    pub fn ready(&self) -> bool {
        self.settings.as_ref().is_ok_and(|m| m.ok)
    }

    /// A clip turned away only by a check that can be wrong; the person may use it anyway.
    pub fn use_anyway(&self) -> Option<PathBuf> {
        match &self.settings {
            Ok(m) if !m.ok => m.use_anyway.clone(),
            Err(e) => e.use_anyway.clone(),
            _ => None,
        }
    }

    /// The clip the repair uses; `None` for the built-in settings.
    pub fn clip(&self) -> Option<PathBuf> {
        match &self.settings {
            Ok(m) if m.ok => m.path.clone(),
            _ => None,
        }
    }
}

/// Reads one `.DAT` and picks its settings. Blocks; call it from a worker thread.
pub fn diagnose(
    path: &Path,
    clip: ClipChoice<'_>,
    cancel: Arc<AtomicBool>,
) -> Result<Diagnosis, AppError> {
    let stop = cancel.clone();
    let (summary, index) = engine::inspect(path, cancel, &mut |_| {})?;
    let settings = match clip {
        ClipChoice::Chosen(c) => engine::check_reference_file(path, &index, c, false),
        ClipChoice::Forced(c) => engine::check_reference_file(path, &index, c, true),
        ClipChoice::Search(dir) => {
            engine::find_reference(path, &index, &[dir.to_path_buf()], true, &stop, &mut |_| {})
        }
        ClipChoice::Auto => {
            let (dirs, on_card) = engine::auto_search_dirs(path);
            engine::find_reference(path, &index, &dirs, on_card, &stop, &mut |_| {})
        }
    };
    Ok(Diagnosis {
        summary,
        index,
        settings,
    })
}

/// Repairs one `.DAT` into `output`. `on_fraction` gets the whole file's progress (0 to 1) and
/// each stage's label when it starts.
#[allow(clippy::too_many_arguments)]
pub fn repair(
    path: &Path,
    clip: Option<&Path>,
    force: bool,
    output: &Path,
    index: Option<Arc<DatIndex>>,
    hint: Option<RecordingHint>,
    cancel: Arc<AtomicBool>,
    on_fraction: &mut dyn FnMut(Option<f64>, Option<&str>),
) -> Result<RepairOutcome, AppError> {
    engine::repair(
        path,
        clip,
        output,
        index,
        RepairChoices {
            force_reference: force,
            ..RepairChoices::default()
        },
        hint,
        cancel,
        &mut |p| match &p {
            Progress::Stage { label, .. } => on_fraction(None, Some(label)),
            Progress::Step { fraction, .. } => on_fraction(*fraction, None),
            _ => {}
        },
    )
}

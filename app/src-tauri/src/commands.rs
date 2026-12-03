//! The card-recovery commands the page calls, and the test hooks. The job's commands (the main
//! screen) are in `job/commands.rs`.
//!
//! Each command is a thin wrapper: it moves slow work onto a background thread, keeps a cancel
//! flag per card job and forwards progress to the page through a Tauri `Channel`. The real work
//! happens in `engine/card.rs`.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use serde::Serialize;
use tauri::ipc::Channel;
use tauri::{AppHandle, State};
use tauri_plugin_dialog::DialogExt;

use crate::engine::card::{self, CardDevice, CardProgress, CardScanView, CardSession};
use crate::engine::{AppError, AppResult, output};
use crate::job::JobHandle;

/// Shared state of the card screen, owned by Tauri and handed to every command.
#[derive(Default)]
pub struct AppState {
    /// One cancel flag per running card job, keyed by an id the page chooses.
    jobs: Mutex<HashMap<String, Arc<AtomicBool>>>,
    /// Card jobs still running. Closing the window waits for this to reach zero.
    running: Arc<AtomicUsize>,
    /// The last card scan, kept for "Rescue".
    card: Mutex<Option<Arc<CardSession>>>,
}

impl AppState {
    /// Registers a job and returns its cancel flag plus a guard that unregisters it.
    fn start_job(&self, id: &str) -> (Arc<AtomicBool>, JobGuard<'_>) {
        let flag = Arc::new(AtomicBool::new(false));
        self.jobs.lock().unwrap().insert(id.into(), flag.clone());
        self.running.fetch_add(1, Ordering::SeqCst);
        let guard = JobGuard {
            state: self,
            id: id.into(),
        };
        (flag, guard)
    }

    /// Asks every running card job to stop.
    pub fn cancel_all(&self) {
        for flag in self.jobs.lock().unwrap().values() {
            flag.store(true, Ordering::SeqCst);
        }
    }

    /// Number of card jobs still running.
    pub fn running(&self) -> usize {
        self.running.load(Ordering::SeqCst)
    }
}

/// Removes a job from the table when the command returns, even on error.
struct JobGuard<'a> {
    state: &'a AppState,
    id: String,
}

impl Drop for JobGuard<'_> {
    fn drop(&mut self) {
        self.state.jobs.lock().unwrap().remove(&self.id);
        self.state.running.fetch_sub(1, Ordering::SeqCst);
    }
}

/// Runs blocking work on Tauri's thread pool so the window stays responsive.
async fn background<T: Send + 'static>(
    work: impl FnOnce() -> AppResult<T> + Send + 'static,
) -> AppResult<T> {
    tauri::async_runtime::spawn_blocking(work)
        .await
        .unwrap_or_else(|e| {
            Err(AppError {
                kind: "internal",
                title: "Something went wrong inside DATfix".into(),
                message: "An internal error stopped the job.".into(),
                next_step: "Please use Copy details and report this as a bug.".into(),
                reasons: Vec::new(),
                details: format!("background task failed: {e}"),
                link: None,
                use_anyway: None,
            })
        })
}

/// Asks a running card job to stop. Unknown ids are ignored (the job already finished).
#[tauri::command]
pub fn cancel_job(state: State<'_, AppState>, job: String) {
    if let Some(flag) = state.jobs.lock().unwrap().get(&job) {
        flag.store(true, Ordering::SeqCst);
    }
}

// ---------------------------------------------------------------------------------------------
// Recover from a memory card
// ---------------------------------------------------------------------------------------------

/// Memory cards the computer can see now (macOS; empty elsewhere).
#[tauri::command]
pub async fn list_cards() -> AppResult<Vec<CardDevice>> {
    background(|| Ok(card::list_cards())).await
}

/// Opens "Choose a card image" and returns the choice.
#[tauri::command]
pub async fn card_choose_image(app: AppHandle) -> Result<Option<PathBuf>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        app.dialog()
            .file()
            .set_title("Choose a memory card image")
            .add_filter("Card image", &["img", "dmg", "dd", "bin", "raw", "iso"])
            .blocking_pick_file()
            .and_then(|p| p.into_path().ok())
    })
    .await
    .map_err(|e| e.to_string())
}

/// Opens "Choose a folder" with a title and returns the choice.
#[tauri::command]
pub async fn card_choose_folder(app: AppHandle, title: String) -> Result<Option<PathBuf>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        app.dialog()
            .file()
            .set_title(title)
            .blocking_pick_folder()
            .and_then(|p| p.into_path().ok())
    })
    .await
    .map_err(|e| e.to_string())
}

/// The folder rescued recordings go to unless the person picks one: `Movies/DATfix`
/// (`Videos/DATfix` on Windows), never the card.
#[tauri::command]
pub fn card_default_folder(job: State<'_, JobHandle>) -> PathBuf {
    job.fallback()
}

/// Makes a raw image of a whole card in `out_dir`. Returns the image file.
#[tauri::command]
pub async fn image_card(
    state: State<'_, AppState>,
    job: String,
    device: String,
    out_dir: PathBuf,
    progress: Channel<CardProgress>,
) -> AppResult<PathBuf> {
    refuse_card_folder(&out_dir)?;
    let (cancel, _guard) = state.start_job(&job);
    background(move || {
        card::image_card(&device, &out_dir, cancel, &mut |p| {
            let _ = progress.send(p);
        })
    })
    .await
}

/// Scans a card image or raw device for recordings. Keeps the findings for "Rescue".
#[tauri::command]
pub async fn scan_card(
    state: State<'_, AppState>,
    job: String,
    image: PathBuf,
    progress: Channel<CardProgress>,
) -> AppResult<CardScanView> {
    let (cancel, _guard) = state.start_job(&job);
    let (view, session) = background(move || {
        card::scan(&image, cancel, &mut |p| {
            let _ = progress.send(p);
        })
    })
    .await?;
    *state.card.lock().unwrap() = Some(session);
    Ok(view)
}

fn card_session(state: &AppState) -> AppResult<Arc<CardSession>> {
    state.card.lock().unwrap().clone().ok_or_else(|| {
        AppError::new(
            "scan_gone",
            "Scan the card again",
            "The results of the last scan are no longer available.".into(),
            "Scan the card again.",
        )
    })
}

/// Refuses a folder on a camera card: DATfix never writes to the card it rescues from. A
/// failing card may lose more data, and the camera may reuse the space.
fn refuse_card_folder(dir: &std::path::Path) -> AppResult<()> {
    match output::card_root(dir) {
        Some(root) => Err(AppError::new(
            "output_on_card",
            "Choose a folder that is not on a memory card",
            format!(
                "{} is on the memory card at {}. DATfix never writes to a camera card.",
                dir.display(),
                root.display()
            ),
            "Choose a folder on your computer's disk or another drive.",
        )),
        None => Ok(()),
    }
}

/// What a rescue did.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Rescued {
    /// Recordings copied off the card and added to the job.
    pub added: usize,
    /// The folder they were copied to.
    pub folder: PathBuf,
    /// One line for each recording that could not be copied.
    pub failed: Vec<String>,
}

/// Copies the chosen recordings (by card position) and the card's healthy clips into
/// `out_dir` (default: [`card_default_folder`]`/Rescued <card>`), then adds the copies to the
/// job, which reads and repairs them like dropped files. The card is only read.
#[tauri::command]
pub async fn card_rescue(
    state: State<'_, AppState>,
    jobs: State<'_, JobHandle>,
    job: String,
    offsets: Vec<u64>,
    out_dir: Option<PathBuf>,
    progress: Channel<CardProgress>,
) -> AppResult<Rescued> {
    let session = card_session(&state)?;
    let out_dir = match out_dir {
        Some(d) => d,
        None => {
            let stem = session
                .image
                .file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_else(|| "card".into());
            jobs.fallback().join(format!("Rescued {stem}"))
        }
    };
    refuse_card_folder(&out_dir)?;
    std::fs::create_dir_all(&out_dir).map_err(|e| {
        AppError::new(
            "output_folder",
            "The folder cannot be made",
            format!("Cannot make {}: {e}", out_dir.display()),
            "Choose another folder.",
        )
    })?;
    let (cancel, _guard) = state.start_job(&job);
    let dir = out_dir.clone();
    let prepared = background(move || {
        card::prepare_repair(&session, &offsets, &dir, cancel, &mut |p| {
            let _ = progress.send(p);
        })
    })
    .await?;
    let mut files = Vec::new();
    let mut failed = Vec::new();
    for r in prepared.recordings {
        match (r.dat, r.error) {
            (Some(dat), _) => files.push((dat, r.hint)),
            (None, Some(e)) => failed.push(format!("{}: {}", e.title, e.message)),
            (None, None) => {
                failed.push(format!("The recording at byte {} was not copied", r.offset))
            }
        }
    }
    let added = jobs.add_rescued(files, prepared.clips_dir);
    Ok(Rescued {
        added,
        folder: out_dir,
        failed,
    })
}

// ---------------------------------------------------------------------------------------------
// Test hooks
// ---------------------------------------------------------------------------------------------

/// Test hook: when the environment variable `DATFIX_DEV_AUTORUN` holds JSON such as
/// `{"job": {"roots": ["/x/Shoot"], "start": true}}` or `{"card": {"image": "/x/card.img"}}`,
/// the page drives itself (docs/dev/rust-learnings.md). Returns the parsed JSON, or null.
#[tauri::command]
pub fn dev_autorun() -> Option<serde_json::Value> {
    let raw = std::env::var("DATFIX_DEV_AUTORUN").ok()?;
    serde_json::from_str(&raw).ok()
}

/// Test hook: prints one line from the page to stdout as `DATFIX_DEV_REPORT <line>`, so a
/// script can follow a scripted run.
#[tauri::command]
pub fn dev_report(line: String) {
    if std::env::var_os("DATFIX_DEV_AUTORUN").is_some() {
        println!("DATFIX_DEV_REPORT {line}");
    }
}

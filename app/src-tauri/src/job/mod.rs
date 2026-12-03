//! The job model: one set of dropped files that are repaired together.
//!
//! The job lives here, in the back-end; the page keeps a copy built from events
//! (`docs/design/job-model.md`). The pieces:
//!
//! - [`Job`]: the files and their state, behind one `Mutex`. It is the source of truth.
//! - **Workers.** Folder walks run on their own threads ([`walk`]). A fixed set of diagnose
//!   workers reads each found file (about a second each). Up to [`MAX_REPAIRS`] repair workers
//!   take files from the queue; the setting "repairs at once" says how many may work. Every
//!   worker runs at low priority ([`priority`]). Workers wait on one `Condvar` and are woken
//!   when work arrives or a setting changes.
//! - **Events.** Nothing is sent from the workers. They mark rows dirty, and one emitter
//!   thread sends the dirty rows to the page at most 10 times a second (one
//!   `JobEvent::Changed`). 2,000 files finishing quickly still make 10 messages a second.
//! - **Persistence.** The same emitter thread writes the job file after a change, at most twice
//!   a second ([`persist`]). After a crash, files that were repairing go back to the queue and
//!   their partial outputs are deleted; the job opens paused.
//!
//! Like `engine`, this module never opens an input for writing. Repairs go through
//! [`dat::repair`], outputs are planned by `engine::output`.
//!
//! This is FootageFix's job model (`video-file-repair`, `app/src-tauri/src/job/`), with
//! DATfix's engine behind it: one kind of file (a Canon `.DAT`), one repair method, and the
//! files a memory-card rescue copies off a card ([`JobHandle::add_rescued`]).

pub mod commands;
pub mod dat;
mod export;
mod persist;
mod priority;
pub mod walk;

use std::collections::{BTreeMap, BTreeSet, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use datfix_core::repair::RecordingHint;
use job_protocol::{
    Attempt, ClipSlot, DetailAction, FileDetail, FileId, FileRow, JobEvent, JobView, LossKind,
    Lost, MethodPlan, Outcome, OutputMode, Phase, RepairView, ScanView, Settings, Span, Status,
    Track,
};
use serde::{Deserialize, Serialize};
use tauri::ipc::Channel;

use crate::engine::output::{self, OutputSettings};
use crate::engine::{AppError, DatIndex, RepairOutcome, SettingsSource};
use dat::{ClipChoice, Diagnosis};

/// The camera group of a file not read yet, or of one whose camera the file does not name.
pub const UNKNOWN_CAMERA: &str = "Canon camera";
/// Indexes of read `.DAT`s kept for their repair, so a 40 GB file is not walked twice.
const INDEX_CACHE: usize = 16;

/// Repair worker threads. The "repairs at once" setting (1 to this) says how many may work.
pub const MAX_REPAIRS: usize = 4;
/// How often the emitter thread looks for changes to send.
const EVENT_INTERVAL: Duration = Duration::from_millis(100);
/// The job file is written at most this often.
const SAVE_INTERVAL: Duration = Duration::from_millis(500);
/// A repairing row's progress is updated at most this often.
const PROGRESS_INTERVAL: Duration = Duration::from_millis(150);

// ---------------------------------------------------------------------------------------------
// Records
// ---------------------------------------------------------------------------------------------

/// One file of the job: its row for the page plus what the back-end needs.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileRec {
    pub row: FileRow,
    pub path: PathBuf,
    /// The file was named in a drop (not found in a folder).
    #[serde(default)]
    pub dropped: bool,
    /// Nothing can be repaired without a healthy clip.
    #[serde(default)]
    pub needs_clip: bool,
    /// The output the repair writes or wrote.
    #[serde(default)]
    pub output: Option<PathBuf>,
    #[serde(default)]
    pub output_notice: Option<String>,
    /// The healthy clip the diagnosis or repair uses; `None` for the built-in settings.
    #[serde(default)]
    pub clip: Option<PathBuf>,
    /// The recording mode ("HEVC 59.94p, 4 channels 24-bit PCM").
    #[serde(default)]
    pub mode: Option<String>,
    /// What the memory card said about a rescued recording (original name, card times).
    #[serde(default)]
    pub hint: Option<RecordingHint>,
    /// Healthy clips a rescue copied off the card, searched for this file's settings.
    #[serde(default)]
    pub refs: Option<PathBuf>,
    /// A clip turned away only by a check that can be wrong (frame rate, recording mode).
    #[serde(default)]
    pub use_anyway: Option<PathBuf>,
    /// The person pressed "Use this clip anyway": diagnose and repair with this clip, forced.
    #[serde(default)]
    pub forced_clip: Option<PathBuf>,
}

/// The repair queue's current run: from "Repair" until the queue is empty.
#[derive(Debug, Default)]
struct Run {
    total: u32,
    done: u32,
    total_bytes: u64,
    done_bytes: u64,
    /// When the queue last started or resumed; `None` while paused or idle.
    started: Option<Instant>,
    /// Time worked before the last pause.
    before: Duration,
}

impl Run {
    fn elapsed(&self) -> Duration {
        self.before + self.started.map_or(Duration::ZERO, |s| s.elapsed())
    }
}

/// The job. Every field is guarded by [`Shared::job`].
#[derive(Default)]
pub struct Job {
    files: BTreeMap<FileId, FileRec>,
    by_path: HashSet<PathBuf>,
    next_id: FileId,
    roots: Vec<PathBuf>,
    clips: BTreeMap<String, PathBuf>,
    settings: Settings,
    /// Folder walks still running.
    walkers: usize,
    /// Every walk finished.
    walked: bool,
    /// The folder the walk or the diagnosis is in, for the footer.
    current: String,
    diag_q: VecDeque<FileId>,
    repair_q: VecDeque<FileId>,
    paused: bool,
    run: Run,
    /// A repair has run in this job.
    ran: bool,
    notice: Option<String>,
    /// Rows to send in the next event.
    dirty: BTreeSet<FileId>,
    /// The job view changed.
    view_dirty: bool,
    /// The whole job must be sent (subscribe, files removed, new job).
    snapshot: bool,
    /// The job file must be written.
    save_dirty: bool,
    /// Cancel flags of files in work.
    cancels: BTreeMap<FileId, Arc<AtomicBool>>,
    /// Stops the folder walks.
    scan_cancel: Arc<AtomicBool>,
    /// Bumped by "new job"; a worker that started on the old job drops its result.
    generation: u64,
    /// A synthetic job for performance tests: never saved, never repaired.
    synthetic: bool,
}

impl Job {
    fn touch(&mut self, id: FileId) {
        self.dirty.insert(id);
        self.save_dirty = true;
    }

    fn set_status(&mut self, id: FileId, status: Status) {
        if let Some(f) = self.files.get_mut(&id) {
            f.row.status = status;
            f.row.progress = 0.0;
        }
        self.touch(id);
    }

    fn count(&self, s: Status) -> usize {
        self.files.values().filter(|f| f.row.status == s).count()
    }

    fn phase(&self) -> Phase {
        if self.files.is_empty() && self.walkers == 0 {
            return Phase::Empty;
        }
        let working = self
            .files
            .values()
            .any(|f| matches!(f.row.status, Status::Waiting | Status::Repairing));
        if working {
            return Phase::Repairing;
        }
        if self.walkers > 0 || self.files.values().any(|f| f.row.status == Status::Reading) {
            return Phase::Scanning;
        }
        if self.ran && self.count(Status::Ready) == 0 {
            Phase::Done
        } else {
            Phase::Ready
        }
    }

    fn view(&self) -> JobView {
        let mut folders = HashSet::new();
        for f in self.files.values() {
            folders.insert(f.row.folder.as_str());
        }
        let read = self
            .files
            .values()
            .filter(|f| f.row.status != Status::Reading)
            .count();
        let in_work: f64 = self
            .files
            .values()
            .filter(|f| f.row.status == Status::Repairing)
            .map(|f| f.row.size as f64 * f.row.progress as f64)
            .sum();
        let fraction = if self.run.total_bytes > 0 {
            ((self.run.done_bytes as f64 + in_work) / self.run.total_bytes as f64).clamp(0.0, 1.0)
        } else if self.run.total > 0 {
            self.run.done as f64 / self.run.total as f64
        } else {
            0.0
        };
        let elapsed = self.run.elapsed();
        let eta_seconds = (fraction > 0.02 && elapsed > Duration::from_secs(5))
            .then(|| (elapsed.as_secs_f64() * (1.0 - fraction) / fraction).round() as u64);
        // Camera groups, largest first; each with its clip, or a clip a file of the group
        // found by itself, to suggest.
        let mut cams: BTreeMap<&str, (usize, Option<&Path>)> = BTreeMap::new();
        for f in self.files.values() {
            let e = cams.entry(f.row.camera.as_str()).or_default();
            e.0 += 1;
            if e.1.is_none() {
                e.1 = f.clip.as_deref();
            }
        }
        let mut cams: Vec<_> = cams.into_iter().collect();
        cams.sort_by(|a, b| b.1.0.cmp(&a.1.0).then(a.0.cmp(b.0)));
        let clips = cams
            .into_iter()
            .map(|(cam, (_, found))| ClipSlot {
                camera: cam.to_string(),
                clip: self.clips.get(cam).map(|p| p.display().to_string()),
                suggested: found.map(|p| p.display().to_string()),
            })
            .collect();
        let reveal = match self.settings.output {
            OutputMode::Folder => self.settings.folder.clone(),
            OutputMode::NextToOriginal => self
                .files
                .values()
                .find_map(|f| f.output.as_ref())
                .map(|o| datfix_core::volume::parent_dir(o).display().to_string())
                .or_else(|| {
                    self.roots.first().map(|r| {
                        if r.is_dir() {
                            r.display().to_string()
                        } else {
                            datfix_core::volume::parent_dir(r).display().to_string()
                        }
                    })
                }),
        };
        JobView {
            phase: self.phase(),
            title: title(&self.roots),
            scan: ScanView {
                found: self.files.len() as u32,
                folders: folders.len() as u32,
                read: read as u32,
                walked: self.walkers == 0,
                current: self.current.clone(),
            },
            repair: RepairView {
                done: self.run.done,
                total: self.run.total,
                fraction,
                eta_seconds,
                elapsed_seconds: elapsed.as_secs(),
                paused: self.paused,
            },
            clips,
            notice: self.notice.clone(),
            settings: self.settings.clone(),
            reveal,
        }
    }

    fn rows(&self) -> Vec<FileRow> {
        self.files.values().map(|f| f.row.clone()).collect()
    }

    /// Adds a found or dropped file unless the job has it already. Returns its id.
    fn add_file(&mut self, path: PathBuf, folder: String, dropped: bool) -> Option<FileId> {
        if !self.by_path.insert(path.clone()) {
            return None;
        }
        // A cancelled scan left its flag set; new files must not see it.
        if self.walkers == 0 && self.scan_cancel.load(Ordering::Relaxed) {
            self.scan_cancel = Arc::new(AtomicBool::new(false));
        }
        let id = self.next_id;
        self.next_id += 1;
        let size = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| path.display().to_string());
        let camera = UNKNOWN_CAMERA.to_string();
        self.files.insert(
            id,
            FileRec {
                row: FileRow {
                    id,
                    name,
                    folder,
                    camera,
                    size,
                    seconds: None,
                    status: Status::Reading,
                    progress: 0.0,
                    note: None,
                    line: "Reading the file".into(),
                    recording: None,
                    spans: Vec::new(),
                },
                path,
                dropped,
                needs_clip: false,
                output: None,
                output_notice: None,
                clip: None,
                mode: None,
                hint: None,
                refs: None,
                use_anyway: None,
                forced_clip: None,
            },
        );
        self.diag_q.push_back(id);
        self.touch(id);
        Some(id)
    }

    /// Puts files in the repair queue, in list order, and starts a run if none is going.
    fn enqueue(&mut self, ids: &[FileId]) -> usize {
        let idle = !self
            .files
            .values()
            .any(|f| matches!(f.row.status, Status::Waiting | Status::Repairing));
        if idle {
            self.run = Run::default();
        }
        let mut ids: Vec<FileId> = ids.to_vec();
        ids.sort_by(|a, b| {
            let (fa, fb) = (&self.files[a].row, &self.files[b].row);
            (fa.folder.as_str(), fa.name.as_str()).cmp(&(fb.folder.as_str(), fb.name.as_str()))
        });
        for &id in &ids {
            let size = self.files[&id].row.size;
            self.set_status(id, Status::Waiting);
            if let Some(f) = self.files.get_mut(&id) {
                f.row.line = "Waiting to repair".into();
                // A retried file loses its old result's spans until the new one is in.
                f.row.spans.clear();
                f.row.recording = None;
                f.row.note = None;
            }
            self.repair_q.push_back(id);
            self.run.total += 1;
            self.run.total_bytes += size;
        }
        if !ids.is_empty() {
            self.ran = true;
            if !self.paused && self.run.started.is_none() {
                self.run.started = Some(Instant::now());
            }
            self.view_dirty = true;
        }
        ids.len()
    }

    /// Finishes one file of the run. `counted` is false for a file taken out of the run.
    fn finish_in_run(&mut self, id: FileId, counted: bool) {
        let size = self.files.get(&id).map_or(0, |f| f.row.size);
        if counted {
            self.run.done += 1;
            self.run.done_bytes += size;
        } else {
            self.run.total = self.run.total.saturating_sub(1);
            self.run.total_bytes = self.run.total_bytes.saturating_sub(size);
        }
        let busy = self
            .files
            .values()
            .any(|f| matches!(f.row.status, Status::Waiting | Status::Repairing));
        if !busy {
            if let Some(s) = self.run.started.take() {
                self.run.before += s.elapsed();
            }
            self.paused = false;
        }
        self.view_dirty = true;
    }
}

/// "Shoot" or "Shoot · Card 2 · +3".
fn title(roots: &[PathBuf]) -> String {
    let names: Vec<String> = roots
        .iter()
        .map(|r| {
            r.file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| r.display().to_string())
        })
        .collect();
    match names.len() {
        0 => String::new(),
        1..=2 => names.join(" · "),
        n => format!("{} · {} · +{}", names[0], names[1], n - 2),
    }
}

// ---------------------------------------------------------------------------------------------
// The shared handle
// ---------------------------------------------------------------------------------------------

struct Shared {
    job: Mutex<Job>,
    /// Wakes workers: new work, a setting change, resume, shutdown.
    work: Condvar,
    channel: Mutex<Option<Channel<JobEvent>>>,
    /// `<app data>/job`.
    dir: PathBuf,
    settings_file: PathBuf,
    /// `Movies/DATfix`: where outputs go when the original's folder cannot take them.
    fallback: PathBuf,
    /// Outputs promised to files in work, so two repairs never pick the same name.
    promised: Mutex<HashSet<PathBuf>>,
    /// Indexes of recently read `.DAT`s, newest last ([`INDEX_CACHE`]).
    indexes: Mutex<VecDeque<(PathBuf, Arc<DatIndex>)>>,
    shutdown: AtomicBool,
    /// Repairs in work.
    busy: AtomicUsize,
}

/// The job and its threads. Cheap to clone; Tauri keeps one in its state.
#[derive(Clone)]
pub struct JobHandle(Arc<Shared>);

impl JobHandle {
    /// Loads the saved job (if any) and starts the worker and emitter threads.
    pub fn start(dir: PathBuf, settings_file: PathBuf, fallback: PathBuf) -> JobHandle {
        let settings = persist::load_settings(&settings_file);
        let mut job = Job {
            settings,
            walked: true,
            ..Job::default()
        };
        let mut rewalk = Vec::new();
        if let Some(saved) = persist::load(&dir) {
            rewalk = restore(&mut job, saved);
        }
        let h = JobHandle(Arc::new(Shared {
            job: Mutex::new(job),
            work: Condvar::new(),
            channel: Mutex::new(None),
            dir,
            settings_file,
            fallback,
            promised: Mutex::new(HashSet::new()),
            indexes: Mutex::new(VecDeque::new()),
            shutdown: AtomicBool::new(false),
            busy: AtomicUsize::new(0),
        }));
        let diag = std::thread::available_parallelism()
            .map(|n| (n.get() / 2).clamp(1, 4))
            .unwrap_or(2);
        for i in 0..diag {
            let h = h.clone();
            std::thread::Builder::new()
                .name(format!("job-diagnose-{i}"))
                .spawn(move || h.diagnose_worker())
                .expect("spawn a diagnose worker");
        }
        for i in 0..MAX_REPAIRS {
            let h = h.clone();
            std::thread::Builder::new()
                .name(format!("job-repair-{i}"))
                .spawn(move || h.repair_worker(i))
                .expect("spawn a repair worker");
        }
        let e = h.clone();
        std::thread::Builder::new()
            .name("job-events".into())
            .spawn(move || e.emitter())
            .expect("spawn the event thread");
        if !rewalk.is_empty() {
            h.walk_roots(rewalk);
        }
        h
    }

    fn lock(&self) -> MutexGuard<'_, Job> {
        self.0.job.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn keep_index(&self, path: &Path, index: Arc<DatIndex>) {
        let mut c = self.0.indexes.lock().unwrap_or_else(|e| e.into_inner());
        c.retain(|(p, _)| p != path);
        if c.len() >= INDEX_CACHE {
            c.pop_front();
        }
        c.push_back((path.to_path_buf(), index));
    }

    fn take_index(&self, path: &Path) -> Option<Arc<DatIndex>> {
        let mut c = self.0.indexes.lock().unwrap_or_else(|e| e.into_inner());
        let i = c.iter().position(|(p, _)| p == path)?;
        c.remove(i).map(|(_, x)| x)
    }

    /// Where outputs go when no other folder fits; also the default for card rescues.
    pub fn fallback(&self) -> PathBuf {
        self.0.fallback.clone()
    }

    /// Sends a snapshot now and every change from then on through `ch`.
    pub fn subscribe(&self, ch: Channel<JobEvent>) {
        *self.0.channel.lock().unwrap_or_else(|e| e.into_inner()) = Some(ch);
        self.lock().snapshot = true;
    }

    // ---- ingest ------------------------------------------------------------------------------

    /// Adds dropped or chosen files and folders. Folders are walked on a new thread.
    pub fn add_paths(&self, paths: Vec<PathBuf>) {
        let mut dirs = Vec::new();
        {
            let mut j = self.lock();
            if j.synthetic {
                return;
            }
            for p in paths {
                if !j.roots.contains(&p) {
                    j.roots.push(p.clone());
                }
                if p.is_dir() {
                    dirs.push(p);
                } else if p.is_file() {
                    let folder = p
                        .parent()
                        .and_then(Path::file_name)
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_default();
                    j.add_file(p, folder, true);
                }
            }
            j.view_dirty = true;
        }
        self.0.work.notify_all();
        if !dirs.is_empty() {
            self.walk_roots(dirs);
        }
    }

    /// Adds recordings a card rescue copied off a card. `hint` is what the card said about
    /// each; `refs` is the folder of healthy clips copied from the same card.
    pub fn add_rescued(
        &self,
        files: Vec<(PathBuf, RecordingHint)>,
        refs: Option<PathBuf>,
    ) -> usize {
        let mut n = 0;
        {
            let mut j = self.lock();
            if j.synthetic {
                return 0;
            }
            for (p, hint) in files {
                let folder = p
                    .parent()
                    .and_then(Path::file_name)
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default();
                if let Some(dir) = p.parent()
                    && !j.roots.iter().any(|r| r == dir)
                {
                    j.roots.push(dir.to_path_buf());
                }
                if let Some(id) = j.add_file(p, folder, true) {
                    let f = j.files.get_mut(&id).expect("just added");
                    f.hint = Some(hint);
                    f.refs.clone_from(&refs);
                    n += 1;
                }
            }
            j.view_dirty = true;
        }
        self.0.work.notify_all();
        n
    }

    fn walk_roots(&self, dirs: Vec<PathBuf>) {
        let cancel = {
            let mut j = self.lock();
            j.walkers += 1;
            j.walked = false;
            j.view_dirty = true;
            j.save_dirty = true;
            if j.walkers == 1 {
                j.scan_cancel = Arc::new(AtomicBool::new(false));
            }
            j.scan_cancel.clone()
        };
        let h = self.clone();
        std::thread::Builder::new()
            .name("job-walk".into())
            .spawn(move || {
                priority::lower_this_thread();
                for root in dirs {
                    let stats = walk::walk(&root, &cancel, &mut |batch, current| {
                        let mut j = h.lock();
                        for f in batch {
                            j.add_file(f.path, f.folder, false);
                        }
                        j.current = current.to_string();
                        j.view_dirty = true;
                        drop(j);
                        h.0.work.notify_all();
                    });
                    eprintln!(
                        "[job] walked {}: {} entries, {} recordings, {:.2} s",
                        root.display(),
                        stats.entries,
                        stats.videos,
                        stats.elapsed.as_secs_f64()
                    );
                }
                let mut j = h.lock();
                j.walkers -= 1;
                if j.walkers == 0 {
                    j.walked = true;
                }
                j.view_dirty = true;
                j.save_dirty = true;
            })
            .expect("spawn a walk");
    }

    /// Stops the scan. Files not read yet leave the job.
    pub fn cancel_scan(&self) {
        let mut j = self.lock();
        j.scan_cancel.store(true, Ordering::Relaxed);
        let unread: Vec<FileId> = j
            .files
            .iter()
            .filter(|(_, f)| f.row.status == Status::Reading)
            .map(|(id, _)| *id)
            .collect();
        for id in unread {
            if let Some(f) = j.files.remove(&id) {
                j.by_path.remove(&f.path);
            }
        }
        j.diag_q.clear();
        j.snapshot = true;
        j.save_dirty = true;
    }

    // ---- diagnosis ---------------------------------------------------------------------------

    fn diagnose_worker(&self) {
        priority::lower_this_thread();
        loop {
            let (id, path, clip, refs, started_gen, cancel) = {
                let mut j = self.lock();
                loop {
                    if self.0.shutdown.load(Ordering::Relaxed) {
                        return;
                    }
                    if let Some(id) = j.diag_q.pop_front() {
                        if let Some(f) = j.files.get(&id) {
                            let clip = j.clips.get(&f.row.camera).cloned();
                            let r = (
                                id,
                                f.path.clone(),
                                (clip, f.forced_clip.clone()),
                                f.refs.clone(),
                                j.generation,
                                j.scan_cancel.clone(),
                            );
                            j.current = f.row.folder.clone();
                            break r;
                        }
                        continue;
                    }
                    j = self.0.work.wait(j).unwrap_or_else(|e| e.into_inner());
                }
            };
            let (clip, forced) = clip;
            let choice = match (forced.as_deref(), clip.as_deref(), refs.as_deref()) {
                (Some(c), _, _) => ClipChoice::Forced(c),
                (None, Some(c), _) => ClipChoice::Chosen(c),
                (None, None, Some(r)) => ClipChoice::Search(r),
                (None, None, None) => ClipChoice::Auto,
            };
            let mut result = dat::diagnose(&path, choice, cancel.clone());
            // The camera is known only now. If its group has a clip and the file needs one,
            // diagnose again with the clip.
            let cam = match &result {
                Ok(d) if clip.is_none() && forced.is_none() && !d.ready() => {
                    Some(camera_group(&d.summary))
                }
                _ => None,
            };
            if let Some(cam) = cam {
                let group_clip = self.lock().clips.get(&cam).cloned();
                if let Some(c) = group_clip {
                    result = dat::diagnose(&path, ClipChoice::Chosen(&c), cancel);
                }
            }
            if let Ok(d) = &result {
                self.keep_index(&path, d.index.clone());
            }
            let mut j = self.lock();
            if j.generation != started_gen {
                continue;
            }
            let Some(f) = j.files.get_mut(&id) else {
                continue;
            };
            let detail = apply_diagnosis(f, result);
            j.touch(id);
            j.view_dirty = true;
            drop(j);
            persist::save_detail(&self.0.dir, &detail);
        }
    }

    // ---- repair queue ------------------------------------------------------------------------

    /// Queues every ready file. Returns how many.
    pub fn start_repairs(&self) -> usize {
        let n = {
            let mut j = self.lock();
            if j.synthetic {
                return 0;
            }
            let ids: Vec<FileId> = j
                .files
                .iter()
                .filter(|(_, f)| f.row.status == Status::Ready)
                .map(|(id, _)| *id)
                .collect();
            j.paused = false;
            j.enqueue(&ids)
        };
        self.0.work.notify_all();
        n
    }

    /// Queues the given files again (failed, partly recovered, or any finished file).
    pub fn retry(&self, ids: &[FileId]) -> usize {
        let n = {
            let mut j = self.lock();
            let ids: Vec<FileId> = ids
                .iter()
                .copied()
                .filter(|id| {
                    j.files.get(id).is_some_and(|f| {
                        matches!(
                            f.row.status,
                            Status::Failed | Status::Partly | Status::Ready | Status::Recovered
                        )
                    })
                })
                .collect();
            j.enqueue(&ids)
        };
        self.0.work.notify_all();
        n
    }

    pub fn pause(&self) {
        let mut j = self.lock();
        j.paused = true;
        if let Some(s) = j.run.started.take() {
            j.run.before += s.elapsed();
        }
        j.view_dirty = true;
    }

    pub fn resume(&self) {
        {
            let mut j = self.lock();
            j.paused = false;
            if j.run.started.is_none() && !j.repair_q.is_empty() {
                j.run.started = Some(Instant::now());
            }
            j.notice = None;
            j.view_dirty = true;
        }
        self.0.work.notify_all();
    }

    /// Stops the queue: waiting files go back to Ready, repairs in work are cancelled.
    pub fn stop(&self) {
        let mut j = self.lock();
        let waiting: Vec<FileId> = j.repair_q.drain(..).collect();
        for id in waiting {
            if j.files
                .get(&id)
                .is_some_and(|f| f.row.status == Status::Waiting)
            {
                j.set_status(id, Status::Ready);
                if let Some(f) = j.files.get_mut(&id) {
                    f.row.line = "Ready to repair".into();
                }
                j.finish_in_run(id, false);
            }
        }
        for flag in j.cancels.values() {
            flag.store(true, Ordering::Relaxed);
        }
        j.paused = false;
        j.notice = None;
        j.view_dirty = true;
    }

    fn repair_worker(&self, index: usize) {
        priority::lower_this_thread();
        loop {
            let (id, input, clip, size, cancel, started_gen) = {
                let mut j = self.lock();
                loop {
                    if self.0.shutdown.load(Ordering::Relaxed) {
                        return;
                    }
                    let allowed =
                        index < j.settings.repairs_at_once.clamp(1, MAX_REPAIRS as u8) as usize;
                    let next = if allowed && !j.paused {
                        j.repair_q.pop_front()
                    } else {
                        None
                    };
                    if let Some(id) = next {
                        {
                            let ok = j
                                .files
                                .get(&id)
                                .is_some_and(|f| f.row.status == Status::Waiting);
                            if !ok {
                                continue;
                            }
                            let cancel = Arc::new(AtomicBool::new(false));
                            j.cancels.insert(id, cancel.clone());
                            j.set_status(id, Status::Repairing);
                            let cam_clip = {
                                let f = &j.files[&id];
                                j.clips.get(&f.row.camera).cloned()
                            };
                            let f = j.files.get_mut(&id).expect("checked above");
                            f.row.line = "Repairing".into();
                            if let Some(c) = f.forced_clip.clone() {
                                f.clip = Some(c);
                            } else if cam_clip.is_some() {
                                f.clip = cam_clip;
                            }
                            j.view_dirty = true;
                            let f = &j.files[&id];
                            break (
                                id,
                                f.path.clone(),
                                f.clip.clone(),
                                f.row.size,
                                cancel,
                                j.generation,
                            );
                        }
                    }
                    j = self.0.work.wait(j).unwrap_or_else(|e| e.into_inner());
                }
            };
            self.0.busy.fetch_add(1, Ordering::SeqCst);
            self.repair_one(id, &input, clip.as_deref(), size, cancel, started_gen);
            self.0.busy.fetch_sub(1, Ordering::SeqCst);
            self.0.work.notify_all();
        }
    }

    fn repair_one(
        &self,
        id: FileId,
        input: &Path,
        clip: Option<&Path>,
        size: u64,
        cancel: Arc<AtomicBool>,
        started_gen: u64,
    ) {
        let t0 = Instant::now();
        let mut log = vec![format!("{}  Repair started", stamp(t0))];
        let (settings, hint, force) = {
            let j = self.lock();
            let hint = j.files.get(&id).and_then(|f| f.hint.clone());
            let force =
                clip.is_some() && j.files.get(&id).and_then(|f| f.forced_clip.as_deref()) == clip;
            (j.settings.clone(), hint, force)
        };
        let out_settings = OutputSettings {
            mode: match settings.output {
                OutputMode::NextToOriginal => output::OutputMode::NextToOriginal,
                OutputMode::Folder => output::OutputMode::Folder,
            },
            folder: settings.folder.as_ref().map(PathBuf::from),
        };
        let plan = {
            let promised = self.0.promised.lock().unwrap_or_else(|e| e.into_inner());
            let taken: Vec<PathBuf> = promised.iter().cloned().collect();
            output::plan_output(input, size, &out_settings, &self.0.fallback, &taken)
        };
        let plan = match plan {
            Ok(p) => p,
            Err(e) => {
                log.push(format!("{}  {}", stamp(t0), e.title));
                self.finish(id, started_gen, Err(e), &log);
                return;
            }
        };
        self.0
            .promised
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(plan.path.clone());
        {
            let mut j = self.lock();
            if let Some(f) = j.files.get_mut(&id) {
                f.output = Some(plan.path.clone());
                f.output_notice = plan.notice.clone();
            }
            if let Some(n) = &plan.notice {
                j.notice = Some(n.clone());
            }
            j.touch(id);
            // Written soon: a crash from now on must find the output to clean up.
            j.save_dirty = true;
        }
        if let Some(n) = &plan.notice {
            log.push(format!("{}  {n}", stamp(t0)));
        }
        log.push(format!(
            "{}  Settings: {}",
            stamp(t0),
            clip.map_or_else(
                || "DATfix's built-in camera settings".to_string(),
                |c| format!("the healthy clip {}", c.display())
            )
        ));
        // Test hook: DATFIX_DEV_SLOW_MS pauses after each progress step (screenshots).
        let slow = std::env::var("DATFIX_DEV_SLOW_MS")
            .ok()
            .and_then(|v| v.parse::<u64>().ok())
            .map(Duration::from_millis);
        let mut last = Instant::now() - PROGRESS_INTERVAL;
        let mut shown = 0.0f32;
        let index = self.take_index(input);
        let result = dat::repair(
            input,
            clip,
            force,
            &plan.path,
            index,
            hint,
            cancel,
            &mut |frac, stage| {
                if let Some(label) = stage {
                    log.push(format!("{}  {label}", stamp(t0)));
                }
                if let Some(f) = frac {
                    let f = (f as f32).clamp(shown, 0.99);
                    if f > shown && last.elapsed() >= PROGRESS_INTERVAL {
                        shown = f;
                        last = Instant::now();
                        let mut j = self.lock();
                        if let Some(rec) = j.files.get_mut(&id) {
                            rec.row.progress = f;
                        }
                        j.dirty.insert(id);
                        j.view_dirty = true;
                    }
                    if let Some(d) = slow {
                        std::thread::sleep(d);
                    }
                }
            },
        );
        self.0
            .promised
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&plan.path);
        self.finish(id, started_gen, result, &log);
    }

    /// Records a repair's result.
    fn finish(
        &self,
        id: FileId,
        started_gen: u64,
        result: Result<RepairOutcome, AppError>,
        log: &[String],
    ) {
        let shutdown = self.0.shutdown.load(Ordering::Relaxed);
        let mut j = self.lock();
        j.cancels.remove(&id);
        if j.generation != started_gen || !j.files.contains_key(&id) {
            return;
        }
        let mut detail =
            persist::load_detail(&self.0.dir, id).unwrap_or_else(|| blank_detail(&j.files[&id]));
        match result {
            Err(e) if e.is_cancelled() => {
                let f = j.files.get_mut(&id).expect("checked");
                f.output = None;
                f.output_notice = None;
                if shutdown {
                    // Closing the app: the file starts again when the job is reopened.
                    f.row.status = Status::Waiting;
                    f.row.progress = 0.0;
                    f.row.line = "Waiting to repair".into();
                    j.touch(id);
                    return;
                }
                f.row.status = Status::Ready;
                f.row.progress = 0.0;
                f.row.line = "Stopped. Ready to repair".into();
                j.touch(id);
                j.finish_in_run(id, false);
                return;
            }
            Err(e) => {
                let f = j.files.get_mut(&id).expect("checked");
                f.row.status = Status::Failed;
                f.row.progress = 0.0;
                f.row.line = e.title.clone();
                f.row.note = None;
                f.output = None;
                detail.technical = e.details.clone();
                detail.outcome = Some(Outcome {
                    label: "Could not repair".into(),
                    score: None,
                    recovered_seconds: None,
                    expected_seconds: None,
                    video_frames: None,
                    lost: Vec::new(),
                    left_out: Vec::new(),
                    ends_early: None,
                    explain: Vec::new(),
                    attempts: Vec::new(),
                    summary: Vec::new(),
                    error: Some(format!("{}\n{}\n{}", e.title, e.message, e.next_step)),
                });
            }
            Ok(o) => {
                let f = j.files.get_mut(&id).expect("checked");
                apply_outcome(f, &o, &mut detail);
            }
        }
        let f = &j.files[&id];
        detail.output = f.output.as_ref().map(|p| p.display().to_string());
        detail.output_notice = f.output_notice.clone();
        detail.clip = f.clip.as_ref().map(|p| p.display().to_string());
        let mut lines = log.to_vec();
        lines.push(format!("{}  {}", stamp_end(log), f.row.line));
        detail.log.extend(lines);
        j.touch(id);
        j.finish_in_run(id, true);
        drop(j);
        persist::save_detail(&self.0.dir, &detail);
    }

    // ---- clips, settings, new job ------------------------------------------------------------

    /// Sets (or with `None`, clears) the healthy clip of a camera group, then reads the files
    /// of that group that need one again.
    pub fn set_clip(&self, camera: &str, clip: Option<PathBuf>) {
        {
            let mut j = self.lock();
            match clip {
                Some(c) => {
                    j.clips.insert(camera.to_string(), c);
                }
                None => {
                    j.clips.remove(camera);
                }
            }
            let again: Vec<FileId> = j
                .files
                .iter()
                .filter(|(_, f)| {
                    f.row.camera == camera
                        && (f.row.status == Status::NeedsClip
                            || (f.needs_clip && f.row.status == Status::Ready))
                })
                .map(|(id, _)| *id)
                .collect();
            for id in again {
                j.set_status(id, Status::Reading);
                if let Some(f) = j.files.get_mut(&id) {
                    f.row.line = "Reading the file with the clip".into();
                    // A new clip replaces one used anyway.
                    f.forced_clip = None;
                }
                j.diag_q.push_back(id);
            }
            j.view_dirty = true;
            j.save_dirty = true;
        }
        self.0.work.notify_all();
    }

    pub fn settings(&self) -> Settings {
        self.lock().settings.clone()
    }

    pub fn set_settings(&self, s: Settings) -> std::io::Result<()> {
        let s = Settings {
            repairs_at_once: s.repairs_at_once.clamp(1, MAX_REPAIRS as u8),
            ..s
        };
        {
            let mut j = self.lock();
            j.settings = s.clone();
            j.view_dirty = true;
        }
        self.0.work.notify_all();
        persist::save_settings(&self.0.settings_file, &s)
    }

    /// Starts a new, empty job. Refused while repairs run.
    pub fn clear(&self) -> bool {
        let mut j = self.lock();
        let working = j
            .files
            .values()
            .any(|f| matches!(f.row.status, Status::Waiting | Status::Repairing));
        if working {
            return false;
        }
        j.scan_cancel.store(true, Ordering::Relaxed);
        let settings = j.settings.clone();
        let generation = j.generation + 1;
        *j = Job {
            settings,
            generation,
            walked: true,
            snapshot: true,
            ..Job::default()
        };
        drop(j);
        persist::clear(&self.0.dir);
        true
    }

    // ---- inspector, export -------------------------------------------------------------------

    pub fn detail(&self, id: FileId) -> Option<FileDetail> {
        let j = self.lock();
        let f = j.files.get(&id)?;
        let mut d = persist::load_detail(&self.0.dir, id).unwrap_or_else(|| blank_detail(f));
        d.output = f.output.as_ref().map(|p| p.display().to_string());
        d.output_notice = f.output_notice.clone();
        d.copy_text = Some(copy_text(&d));
        Some(d)
    }

    /// Runs a back-end action from the inspector ([`FileDetail::actions`]). Returns false
    /// when the action does not apply to the file (any more).
    pub fn action(&self, id: FileId, action: &str) -> bool {
        let ok = {
            let mut j = self.lock();
            let Some(f) = j.files.get_mut(&id) else {
                return false;
            };
            match action {
                USE_CLIP_ANYWAY if f.use_anyway.is_some() && !f.row.status.is_outcome() => {
                    f.forced_clip = f.use_anyway.take();
                    f.row.line = "Reading the file with the clip, as asked".into();
                    j.set_status(id, Status::Reading);
                    j.diag_q.push_back(id);
                    j.view_dirty = true;
                    true
                }
                _ => false,
            }
        };
        self.0.work.notify_all();
        ok
    }

    /// The repaired file and its length, for preview frames.
    pub fn output_of(&self, id: FileId) -> Option<(PathBuf, f64, Option<u64>)> {
        let j = self.lock();
        let f = j.files.get(&id)?;
        if !f.row.status.is_outcome() {
            return None;
        }
        let out = f.output.clone()?;
        let d = persist::load_detail(&self.0.dir, id)?;
        let o = d.outcome?;
        Some((out, o.recovered_seconds?, o.video_frames))
    }

    pub fn path_of(&self, id: FileId) -> Option<PathBuf> {
        self.lock().files.get(&id).map(|f| f.path.clone())
    }

    pub fn export(&self, format: job_protocol::ExportFormat, to: &Path) -> std::io::Result<()> {
        let files: Vec<FileRec> = self.lock().files.values().cloned().collect();
        let bytes = match format {
            job_protocol::ExportFormat::Csv => export::csv(&files),
            job_protocol::ExportFormat::Json => {
                export::json(&files, &|id| persist::load_detail(&self.0.dir, id))
            }
        };
        persist::write_atomic(to, &bytes)
    }

    // ---- events and saving -------------------------------------------------------------------

    fn emitter(&self) {
        let mut last_save = Instant::now() - SAVE_INTERVAL;
        loop {
            std::thread::sleep(EVENT_INTERVAL);
            let (event, save) = {
                let mut j = self.lock();
                let event = if j.snapshot {
                    j.snapshot = false;
                    j.dirty.clear();
                    j.view_dirty = false;
                    Some(JobEvent::Snapshot {
                        job: j.view(),
                        files: j.rows(),
                    })
                } else if !j.dirty.is_empty() || j.view_dirty {
                    let ids = std::mem::take(&mut j.dirty);
                    j.view_dirty = false;
                    let files = ids
                        .iter()
                        .filter_map(|id| j.files.get(id).map(|f| f.row.clone()))
                        .collect();
                    Some(JobEvent::Changed {
                        job: j.view(),
                        files,
                    })
                } else {
                    None
                };
                let save = if j.save_dirty && !j.synthetic && last_save.elapsed() >= SAVE_INTERVAL {
                    j.save_dirty = false;
                    Some(save_bytes(&j))
                } else {
                    None
                };
                (event, save)
            };
            if let Some(ev) = event {
                let ch = self.0.channel.lock().unwrap_or_else(|e| e.into_inner());
                if let Some(ch) = ch.as_ref() {
                    let _ = ch.send(ev);
                }
            }
            if let Some(bytes) = save {
                last_save = Instant::now();
                if let Err(e) = persist::write_atomic(&persist::job_file(&self.0.dir), &bytes) {
                    eprintln!("[job] cannot save the job: {e}");
                }
            }
            if self.0.shutdown.load(Ordering::Relaxed) && self.0.busy.load(Ordering::SeqCst) == 0 {
                return;
            }
        }
    }

    /// Writes the job file now.
    pub fn flush(&self) {
        let j = self.lock();
        if j.synthetic {
            return;
        }
        let bytes = save_bytes(&j);
        drop(j);
        let _ = persist::write_atomic(&persist::job_file(&self.0.dir), &bytes);
    }

    /// Repairs in work.
    pub fn busy(&self) -> usize {
        self.0.busy.load(Ordering::SeqCst)
    }

    /// Closing the app: cancels repairs in work (they go back to the queue), stops the
    /// workers and waits up to `wait` for them, then writes the job file.
    pub fn shutdown(&self, wait: Duration) {
        self.0.shutdown.store(true, Ordering::SeqCst);
        {
            let j = self.lock();
            j.scan_cancel.store(true, Ordering::Relaxed);
            for flag in j.cancels.values() {
                flag.store(true, Ordering::Relaxed);
            }
        }
        self.0.work.notify_all();
        let deadline = Instant::now() + wait;
        while self.busy() > 0 && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(50));
        }
        self.flush();
    }

    // ---- performance test hook ---------------------------------------------------------------

    /// Test hook: replaces the job with `n` made-up files and changes them as a repair would,
    /// for measuring the page with thousands of rows. Nothing is read or written on disk.
    pub fn synthetic(&self, n: u32, rate_per_second: u32) {
        let cams = [
            "Canon EOS R5 Mark II",
            "Canon EOS R5",
            "Canon EOS R3",
            UNKNOWN_CAMERA,
        ];
        {
            let mut j = self.lock();
            let generation = j.generation + 1;
            let settings = j.settings.clone();
            *j = Job {
                settings,
                generation,
                synthetic: true,
                walked: true,
                snapshot: true,
                ran: true,
                ..Job::default()
            };
            j.roots = vec![PathBuf::from("Synthetic shoot")];
            for i in 0..n {
                let cam = cams[(i as usize * 7 / 3) % cams.len()];
                let rec = FileRec {
                    row: FileRow {
                        id: i,
                        name: format!("MVI_{i:05}.DAT"),
                        folder: format!(
                            "Synthetic shoot/card-{}/DCIM/{:03}EOSR5",
                            i % 5,
                            100 + i % 37
                        ),
                        camera: cam.to_string(),
                        size: 20_000_000 + (i as u64 * 7_919_993) % 2_000_000_000,
                        seconds: Some(5.0 + (i % 300) as f64),
                        status: Status::Waiting,
                        progress: 0.0,
                        note: None,
                        line: "Waiting to repair".into(),
                        recording: None,
                        spans: Vec::new(),
                    },
                    path: PathBuf::from(format!("/synthetic/{i}.DAT")),
                    dropped: false,
                    needs_clip: false,
                    output: None,
                    output_notice: None,
                    clip: None,
                    mode: None,
                    hint: None,
                    refs: None,
                    use_anyway: None,
                    forced_clip: None,
                };
                j.files.insert(i, rec);
            }
            j.next_id = n;
            j.run = Run {
                total: n,
                total_bytes: j.files.values().map(|f| f.row.size).sum(),
                started: Some(Instant::now()),
                ..Run::default()
            };
        }
        let h = self.clone();
        std::thread::spawn(move || {
            let step = Duration::from_secs_f64(1.0 / rate_per_second.max(1) as f64);
            for i in 0..n {
                for p in [0.3f32, 0.7] {
                    let mut j = h.lock();
                    if !j.synthetic {
                        return;
                    }
                    if let Some(f) = j.files.get_mut(&i) {
                        f.row.status = Status::Repairing;
                        f.row.progress = p;
                        f.row.line = "Repairing".into();
                    }
                    j.dirty.insert(i);
                    j.view_dirty = true;
                    drop(j);
                    std::thread::sleep(step / 3);
                }
                let mut j = h.lock();
                if !j.synthetic {
                    return;
                }
                let status = match i % 23 {
                    0 => Status::Failed,
                    1..=3 => Status::Partly,
                    _ => Status::Recovered,
                };
                if let Some(f) = j.files.get_mut(&i) {
                    f.row.status = status;
                    f.row.progress = 0.0;
                    f.row.line = status.label().into();
                    // Lost spans to draw: damage inside Partly files, a cut-off end on some
                    // Recovered ones.
                    let len = f.row.seconds.unwrap_or(10.0);
                    let at = 0.15 + (i % 11) as f64 * 0.06;
                    if status == Status::Partly {
                        let lost = len * (0.03 + (i % 7) as f64 * 0.02);
                        f.row.spans = vec![Span {
                            from: len * at,
                            to: len * at + lost,
                            kind: job_protocol::LossKind::Damaged,
                            audio_only: false,
                            held: false,
                        }];
                        f.row.seconds = Some(len - lost);
                        f.row.recording = Some(len);
                    } else if status == Status::Recovered && i % 5 == 0 {
                        let cut = 1.0 + (i % 4) as f64;
                        f.row.spans = vec![Span {
                            from: len,
                            to: len + cut,
                            kind: job_protocol::LossKind::Cutoff,
                            audio_only: false,
                            held: false,
                        }];
                        f.row.recording = Some(len + cut);
                        f.row.note = Some(format!("ends early · last {cut:.1} s never saved"));
                    }
                }
                j.dirty.insert(i);
                j.finish_in_run(i, true);
                drop(j);
                std::thread::sleep(step / 3);
            }
        });
    }
}

/// `+12.3 s` since `t0`.
fn stamp(t0: Instant) -> String {
    format!("+{:>6.1} s", t0.elapsed().as_secs_f64())
}

/// The stamp of the result line: the last log line's stamp.
fn stamp_end(log: &[String]) -> String {
    log.last()
        .and_then(|l| l.split("  ").next())
        .unwrap_or("")
        .to_string()
}

fn save_bytes(j: &Job) -> Vec<u8> {
    serde_json::to_vec(&persist::SavedRef {
        version: persist::VERSION,
        roots: &j.roots,
        walked: j.walked && j.walkers == 0,
        clips: &j.clips,
        ran: j.ran,
        next_id: j.next_id,
        files: j.files.values().collect(),
    })
    .unwrap_or_default()
}

/// Puts a saved job back. Files cut off by a crash go back to the queue; the job opens paused.
/// Returns the folders to walk again when a walk was cut off.
fn restore(job: &mut Job, saved: persist::Saved) -> Vec<PathBuf> {
    job.roots = saved.roots;
    job.clips = saved.clips;
    job.ran = saved.ran;
    job.next_id = saved.next_id;
    let mut again = Vec::new();
    let mut interrupted = 0;
    for mut f in saved.files {
        let id = f.row.id;
        f.row.progress = 0.0;
        match f.row.status {
            Status::Reading => job.diag_q.push_back(id),
            Status::Repairing | Status::Waiting => {
                if f.row.status == Status::Repairing {
                    interrupted += 1;
                    if let Some(o) = f.output.take() {
                        remove_partial_output(&o);
                    }
                    f.output_notice = None;
                }
                f.row.status = Status::Waiting;
                f.row.line = "Waiting to repair".into();
                again.push(id);
            }
            _ => {}
        }
        job.by_path.insert(f.path.clone());
        job.files.insert(id, f);
    }
    if !again.is_empty() {
        job.paused = true;
        job.enqueue(&again);
        job.notice = Some(format!(
            "DATfix closed before this job finished. {} {} will start again when you press \
             Resume{}.",
            again.len(),
            if again.len() == 1 { "file" } else { "files" },
            if interrupted > 0 {
                format!(" ({interrupted} had started; their partial files were deleted)")
            } else {
                String::new()
            }
        ));
    }
    job.snapshot = true;
    if saved.walked {
        Vec::new()
    } else {
        job.roots.iter().filter(|r| r.is_dir()).cloned().collect()
    }
}

/// Deletes what an interrupted repair left: its output (written by this job, never an
/// original) and the engine's hidden temporary file next to it (`.<name>….datfix-partial`).
fn remove_partial_output(output: &Path) {
    let Some(name) = output.file_name().map(|n| n.to_string_lossy().into_owned()) else {
        return;
    };
    if !walk::is_our_output(&name) {
        return;
    }
    let _ = std::fs::remove_file(output);
    let dir = datfix_core::volume::parent_dir(output);
    let Ok(entries) = std::fs::read_dir(&dir) else {
        return;
    };
    // The engine shortens long names, so match on the first characters only.
    let prefix = format!(".{}", name.chars().take(100).collect::<String>());
    for e in entries.flatten() {
        let n = e.file_name().to_string_lossy().into_owned();
        if n.starts_with(&prefix) && datfix_core::repair::is_partial_name(&n) {
            let _ = std::fs::remove_file(e.path());
        }
    }
}

/// The camera group: the model the `.DAT` names ("Canon EOS R5 Mark II"), else the recording
/// mode, so files from one unnamed body still group together.
pub fn camera_group(s: &crate::engine::DatSummary) -> String {
    match &s.fingerprint.model {
        Some(m) if !m.trim().is_empty() => m.trim().to_string(),
        _ if s.fingerprint.key != "unknown" => format!("Canon · {}", s.fingerprint.mode),
        _ => UNKNOWN_CAMERA.to_string(),
    }
}

/// The inspector action that repairs with a clip a check turned away.
const USE_CLIP_ANYWAY: &str = "use_clip_anyway";

/// The text of "Copy details", with the home folder and all but the last folder of every path
/// left out: people paste it into public issues.
fn copy_text(d: &FileDetail) -> String {
    let home = std::env::var("HOME")
        .or_else(|_| std::env::var("USERPROFILE"))
        .ok();
    let raw = format!("{}\n\n{}\n\n{}", d.path, d.log.join("\n"), d.technical);
    job_protocol::redact_paths(&raw, home.as_deref())
}

/// The detail of a file whose diagnosis has not been saved.
fn blank_detail(f: &FileRec) -> FileDetail {
    FileDetail {
        id: f.row.id,
        path: f.path.display().to_string(),
        headline: f.row.line.clone(),
        explanation: String::new(),
        format: "Canon .DAT recording".into(),
        tags: Vec::new(),
        tracks: Vec::new(),
        warnings: Vec::new(),
        methods: Vec::new(),
        clip: None,
        output: None,
        output_notice: None,
        outcome: None,
        log: Vec::new(),
        technical: String::new(),
        actions: Vec::new(),
        copy_text: None,
    }
}

/// "1.2 GB".
fn gb(bytes: u64) -> String {
    format!("{:.1} GB", bytes as f64 / 1e9)
}

/// Sets a file's row from its diagnosis. Returns the detail to save.
fn apply_diagnosis(f: &mut FileRec, result: Result<Diagnosis, AppError>) -> FileDetail {
    let mut detail = blank_detail(f);
    let d = match result {
        Ok(d) => d,
        Err(e) => {
            f.row.status = Status::Unsupported;
            f.row.line = e.title.clone();
            f.row.note = Some(e.message.clone());
            detail.headline = e.title;
            detail.explanation = format!("{} {}", e.message, e.next_step);
            detail.technical = e.details;
            detail.log.push(format!("Diagnosis: {}", detail.headline));
            return detail;
        }
    };
    f.use_anyway = d.use_anyway();
    let s = &d.summary;
    f.row.camera = camera_group(s);
    f.mode = Some(s.fingerprint.mode.clone());
    f.row.seconds = s.estimated_seconds;
    f.row.size = s.size_bytes;
    f.row.note = None;
    f.clip = d.clip();
    let cut = if s.cut_off {
        " The camera stopped before it finished the last half second."
    } else {
        ""
    };
    detail.headline = format!(
        "Interrupted recording from {}.",
        if s.camera_known {
            s.camera.as_str()
        } else {
            "a Canon camera"
        }
    );
    detail.explanation = format!(
        "The camera started this recording but never wrote the index that players need. The \
         recording itself is in the file: {}.{cut}",
        s.contents
    );
    detail.tags = [
        Some("Never finalized".to_string()),
        s.cut_off.then(|| "Cut off mid-write".to_string()),
        s.frame_rate.as_ref().map(|r| format!("{r} fps")),
    ]
    .into_iter()
    .flatten()
    .collect();
    detail.tracks.push(Track {
        kind: "video".into(),
        text: s.fingerprint.mode.clone(),
        state: String::new(),
    });
    detail.technical = format!(
        "{}\nsize {} ({} bytes), {} video frames, grouping key {}",
        s.path.display(),
        gb(s.size_bytes),
        s.size_bytes,
        s.video_frames,
        s.fingerprint.key
    );
    let (method, state, why) = match &d.settings {
        Ok(m) if m.ok => {
            f.needs_clip = false;
            f.row.status = Status::Ready;
            f.row.line = m.summary.clone();
            if let Some(note) = &m.search_note {
                detail.warnings.push(note.clone());
            }
            detail.warnings.extend(m.rebuilt.iter().cloned());
            let label = match m.source {
                SettingsSource::Builtin => "Built-in camera settings",
                SettingsSource::Clip => "Settings from a healthy clip",
                SettingsSource::ClipVideoOnly => "Video settings from a healthy clip",
            };
            (label, "ready", m.summary.clone())
        }
        Ok(m) => {
            f.needs_clip = true;
            f.row.status = Status::NeedsClip;
            f.row.line = m.summary.clone();
            f.row.note = m.reasons.first().cloned();
            detail.warnings.extend(m.reasons.iter().cloned());
            detail.technical = format!("{}\n{}", detail.technical, m.details);
            (
                "Settings from a healthy clip",
                "needsClip",
                m.summary.clone(),
            )
        }
        Err(e) => {
            f.needs_clip = true;
            f.row.status = Status::NeedsClip;
            // When clips were found and turned away, say that; do not ask for a clip.
            f.row.line = if e.kind == "no_reference_found" || e.use_anyway.is_some() {
                e.title.clone()
            } else {
                "Needs a healthy clip from the same camera".into()
            };
            f.row.note = Some(e.message.clone());
            detail.warnings.extend(e.reasons.iter().cloned());
            detail.technical = format!("{}\n{}", detail.technical, e.details);
            (
                "Built-in camera settings",
                "needsClip",
                format!("{} {}", e.message, e.next_step),
            )
        }
    };
    detail.methods.push(MethodPlan {
        label: method.into(),
        state: state.into(),
        why,
    });
    detail.clip = f.clip.as_ref().map(|p| p.display().to_string());
    if let Some(c) = &f.use_anyway {
        detail.actions.push(DetailAction {
            action: USE_CLIP_ANYWAY.into(),
            label: "Use this clip anyway".into(),
            hint: format!(
                "Repair with {} although DATfix's frame-rate or recording-mode check turned it \
                 away. Use it only if you know it was recorded on the same camera in the same \
                 mode. Every frame is still checked, and the result says if the sound and \
                 picture lengths disagree.",
                c.file_name()
                    .map_or_else(|| c.display().to_string(), |n| n.to_string_lossy().into())
            ),
        });
    }
    detail.log.push(format!("Diagnosis: {}", f.row.line));
    detail
}

/// Sets a file's row from a finished repair, and the outcome part of its detail.
///
/// The row's status follows FootageFix's rule: **Partly** only when recorded data inside the
/// file is lost (a damaged gap) or the decode check found errors. A recording that stopped
/// before it was saved, with everything the file holds recovered, is **Recovered** with a note
/// ("ends early · last 0.4 s never saved"). A repaired file that fails the checks (it does not
/// open, or holds no video) is **Failed**; the file is kept for a look.
fn apply_outcome(f: &mut FileRec, o: &RepairOutcome, detail: &mut FileDetail) {
    f.row.progress = 0.0;
    f.row.note = None;
    f.row.recording = None;
    f.row.spans = Vec::new();
    let gaps = o.lost.iter().any(|l| l.kind == "gap");
    let cut: f64 = o
        .lost
        .iter()
        .filter(|l| l.kind == "truncation")
        .map(|l| (l.to - l.from).max(0.0))
        .sum();
    f.row.status = match o.score.grade {
        datfix_core::verify::Grade::Failed => Status::Failed,
        _ if gaps || o.decode.errors > 0 => Status::Partly,
        _ => Status::Recovered,
    };
    f.row.seconds = Some(o.duration_seconds);
    f.row.spans = spans(o);
    let lost_picture: f64 = o
        .lost
        .iter()
        .filter(|l| l.kind == "gap")
        .map(|l| (l.to - l.from).max(0.0))
        .sum();
    f.row.line = match f.row.status {
        Status::Recovered if cut > 0.0 => "Recovered · ends early".into(),
        Status::Recovered => "Fully recovered".into(),
        Status::Partly if lost_picture > 0.0 => {
            format!("Partly recovered · {lost_picture:.1} s damaged")
        }
        Status::Partly => format!("Partly recovered · {}", o.decode.summary),
        _ => format!("Check failed: {}", o.score.gate_failures.join("; ")),
    };
    if cut > 0.0 {
        f.row.note = Some(format!("ends early · last {cut:.1} s never saved"));
    }
    let end = f
        .row
        .spans
        .iter()
        .map(|s| s.to)
        .fold(o.duration_seconds, f64::max);
    if !f.row.spans.is_empty() && end > o.duration_seconds + 1e-3 {
        f.row.recording = Some(end);
    }
    f.output = Some(o.output.clone());
    if let Some(m) = &o.fingerprint.model {
        f.row.camera = m.clone();
    }
    detail.tracks = o
        .tracks
        .iter()
        .map(|t| Track {
            kind: if t.kind == "video" || t.kind == "audio" {
                t.kind.to_string()
            } else {
                "data".to_string()
            },
            text: format!(
                "{} {}, {:.2} s{}",
                t.kind,
                t.codec,
                t.seconds,
                t.why
                    .as_ref()
                    .map(|w| format!(" · {w}"))
                    .unwrap_or_default()
            ),
            state: match f.row.status {
                Status::Failed => "lost",
                Status::Partly if t.kind == "video" && (gaps || o.decode.errors > 0) => "partly",
                Status::Partly if t.kind == "audio" && gaps => "partly",
                _ => "ok",
            }
            .into(),
        })
        .collect();
    detail.outcome = Some(Outcome {
        label: if f.row.status == Status::Failed {
            "Could not repair".into()
        } else {
            f.row.line.clone()
        },
        score: Some(o.score.total),
        recovered_seconds: Some(o.duration_seconds),
        expected_seconds: f.row.recording.or(Some(o.duration_seconds)),
        video_frames: Some(o.video_frames),
        lost: o
            .lost
            .iter()
            .map(|l| Lost {
                message: l.message.clone(),
                seconds: Some(l.to - l.from),
                from: Some(l.from),
                to: Some(l.to),
                held: l.kind == "gap",
                kind: loss_kind(l.kind),
                audio_only: false,
            })
            .collect(),
        left_out: Vec::new(),
        ends_early: (cut > 0.0).then_some(cut),
        explain: o
            .score
            .parts
            .iter()
            .map(|p| format!("{} {}/{}: {}", p.name, p.points, p.max, p.note))
            .collect(),
        attempts: vec![Attempt {
            label: if o.settings.is_empty() {
                "Rebuild the index".into()
            } else {
                o.settings.clone()
            },
            state: if f.row.status == Status::Failed {
                "failed"
            } else {
                "won"
            }
            .into(),
            score: Some(o.score.total),
            note: o.decode.summary.clone(),
        }],
        summary: [o.date_source.clone()]
            .into_iter()
            .chain(o.notes.iter().cloned())
            .chain(o.rebuilt.iter().cloned())
            .collect(),
        error: (f.row.status == Status::Failed).then(|| {
            format!(
                "The repaired file did not pass the checks\n{}\nThe file was kept. Try a healthy \
                 clip from the same camera.",
                o.score.gate_failures.join("; ")
            )
        }),
    });
    detail.technical = format!(
        "{}\noutput {} ({} bytes), {} video frames, {} audio tracks, score {} ({})\n{}",
        detail.technical,
        o.output.display(),
        o.bytes_written,
        o.video_frames,
        o.audio_tracks,
        o.score.total,
        o.score.label,
        o.withheld_metadata.join("\n")
    );
}

fn loss_kind(k: &str) -> LossKind {
    match k {
        "truncation" => LossKind::Cutoff,
        "gap" => LossKind::Damaged,
        _ => LossKind::Other,
    }
}

/// The lost spans of a repair, in recording order, for the strips.
fn spans(o: &RepairOutcome) -> Vec<Span> {
    let mut v: Vec<Span> = o
        .lost
        .iter()
        .filter(|l| l.to > l.from)
        .map(|l| Span {
            from: l.from,
            to: l.to,
            kind: loss_kind(l.kind),
            audio_only: false,
            held: l.kind == "gap",
        })
        .collect();
    v.sort_by(|a, b| a.from.total_cmp(&b.from));
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rec(id: FileId, status: Status) -> FileRec {
        FileRec {
            row: FileRow {
                id,
                name: format!("F{id}.DAT"),
                folder: "S".into(),
                camera: UNKNOWN_CAMERA.into(),
                size: 100,
                seconds: None,
                status,
                progress: 0.5,
                note: None,
                line: String::new(),
                recording: None,
                spans: Vec::new(),
            },
            path: PathBuf::from(format!("/nowhere/F{id}.DAT")),
            dropped: false,
            needs_clip: false,
            output: None,
            output_notice: None,
            clip: None,
            mode: None,
            hint: None,
            refs: None,
            use_anyway: None,
            forced_clip: None,
        }
    }

    #[test]
    fn phases_follow_the_files() {
        let mut j = Job::default();
        assert_eq!(j.phase(), Phase::Empty);
        j.files.insert(0, rec(0, Status::Reading));
        assert_eq!(j.phase(), Phase::Scanning);
        j.files.insert(0, rec(0, Status::Ready));
        assert_eq!(j.phase(), Phase::Ready);
        j.enqueue(&[0]);
        assert_eq!(j.phase(), Phase::Repairing);
        assert_eq!((j.run.total, j.run.total_bytes), (1, 100));
        j.set_status(0, Status::Recovered);
        j.finish_in_run(0, true);
        assert_eq!(j.phase(), Phase::Done);
        assert_eq!(j.view().repair.fraction, 1.0);
    }

    #[test]
    fn a_crash_puts_cut_off_repairs_back_in_the_queue() {
        let dir = tempfile::tempdir().unwrap();
        // The output an interrupted repair left, its work folder, and an unrelated file.
        let out = dir.path().join("F1_repaired.mp4");
        std::fs::write(&out, b"half").unwrap();
        let work = dir.path().join(".F1_repaired.mp4.datfix-partial");
        std::fs::write(&work, b"x").unwrap();
        let keep = dir.path().join("F1.DAT");
        std::fs::write(&keep, b"original").unwrap();

        let mut cut = rec(1, Status::Repairing);
        cut.output = Some(out.clone());
        let saved = persist::Saved {
            version: persist::VERSION,
            roots: vec![dir.path().to_path_buf()],
            walked: true,
            clips: BTreeMap::new(),
            ran: true,
            next_id: 4,
            files: vec![
                rec(0, Status::Recovered),
                cut,
                rec(2, Status::Waiting),
                rec(3, Status::Reading),
            ],
        };
        let mut j = Job::default();
        let rewalk = restore(&mut j, saved);
        assert!(rewalk.is_empty());
        assert_eq!(j.files[&1].row.status, Status::Waiting);
        assert_eq!(j.files[&1].row.progress, 0.0);
        assert_eq!(j.files[&2].row.status, Status::Waiting);
        assert_eq!(j.files[&0].row.status, Status::Recovered);
        assert_eq!(j.repair_q.iter().copied().collect::<Vec<_>>(), [1, 2]);
        assert_eq!(j.diag_q.iter().copied().collect::<Vec<_>>(), [3]);
        assert!(j.paused);
        assert_eq!(j.phase(), Phase::Repairing);
        assert!(
            j.notice
                .as_deref()
                .unwrap()
                .contains("2 files will start again")
        );
        assert!(!out.exists(), "the partial output is deleted");
        assert!(!work.exists(), "the temporary file is deleted");
        assert!(keep.exists(), "the original stays");
        assert_eq!(j.next_id, 4);
    }

    #[test]
    fn stop_returns_waiting_files_to_ready() {
        let mut j = Job::default();
        for id in 0..3 {
            j.files.insert(id, rec(id, Status::Ready));
        }
        j.enqueue(&[0, 1, 2]);
        let h = JobHandle(Arc::new(Shared {
            job: Mutex::new(j),
            work: Condvar::new(),
            channel: Mutex::new(None),
            dir: PathBuf::new(),
            settings_file: PathBuf::new(),
            fallback: PathBuf::new(),
            promised: Mutex::new(HashSet::new()),
            indexes: Mutex::new(VecDeque::new()),
            shutdown: AtomicBool::new(false),
            busy: AtomicUsize::new(0),
        }));
        h.stop();
        let j = h.lock();
        assert!(j.files.values().all(|f| f.row.status == Status::Ready));
        assert!(j.repair_q.is_empty());
        assert_eq!(j.run.total, 0);
        assert_eq!(j.phase(), Phase::Ready);
    }
}

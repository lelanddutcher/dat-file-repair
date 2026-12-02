//! Memory-card recovery: DATfix's own screen beside the shared job shell.
//!
//! A camera that loses power mid-recording can leave a `.DAT` that the card's file list no
//! longer shows: deleted by the camera, or listed with 0 bytes. The engine (`datfix scan`,
//! `engine/card.rs` in the back-end) reads the whole card or card image and finds every
//! recording by its content. This screen:
//!
//! 1. lets the person choose a card the computer sees, or a card image file;
//! 2. scans it, with progress, and draws the **card map**: a bar that stands for the card from
//!    its first byte to its last, with a mark where each recording starts. The marks are
//!    positions on the card, not sizes;
//! 3. lists what was found (Deleted, 0-byte, On card) with checkboxes;
//! 4. "Rescue N recordings" copies the chosen recordings, and the card's healthy clips for
//!    their settings, to a folder on the computer (never on the card), then adds the copies to
//!    the job, where they are repaired like dropped files.
//!
//! This module is DATfix's alone; `scripts/sync-ui-shell.sh` never touches it.

use std::cell::RefCell;
use std::collections::HashSet;

use job_shell::icons::{self, icon};
use job_shell::model::{clock, size_text, thousands};
use job_shell::store::{Store, Theme};
use job_shell::tauri;
use leptos::prelude::*;
use serde::{Deserialize, Serialize};

use crate::bridge::{self, AppErr};

/// A check mark for the checkboxes.
const CHECK: &str = r#"<path d="M3.5 8.4l3 3 6-6.8"/>"#;
/// A memory card.
const CARD: &str = r#"<path d="M4 1.8h6l2.6 2.6v9.2a.6.6 0 0 1-.6.6H4a.6.6 0 0 1-.6-.6V2.4a.6.6 0 0 1 .6-.6z"/><path d="M6 1.8v2.6M8 1.8v2.6M10 1.8v2.6"/>"#;

// ---------------------------------------------------------------------------------------------
// What the back-end sends (engine/card.rs). Only the fields this screen reads.
// ---------------------------------------------------------------------------------------------

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Device {
    name: String,
    raw_device: String,
    device: String,
    size_bytes: u64,
    file_system: String,
    looks_like_camera_card: bool,
    readable: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Recording {
    offset: u64,
    size_bytes: u64,
    camera: Option<String>,
    duration_seconds: Option<f64>,
    file_name: Option<String>,
    card_path: Option<String>,
    /// "deleted", "empty" or none (on the card's list).
    badge: Option<String>,
    pieces: usize,
    may_be_incomplete: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Scan {
    image: String,
    image_name: String,
    size_bytes: u64,
    is_device: bool,
    seconds: f64,
    file_system: Option<String>,
    recordings: Vec<Recording>,
    fragments: Vec<Recording>,
    notes: Vec<String>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
enum Progress {
    Stage {
        label: String,
    },
    Step {
        done: u64,
        total: u64,
    },
    Found {
        what: String,
        offset: u64,
        length: u64,
    },
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Rescued {
    added: usize,
    folder: String,
    failed: Vec<String>,
}

// ---------------------------------------------------------------------------------------------
// State
// ---------------------------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stage {
    Choose,
    Imaging,
    Scanning,
    Results,
    Copying,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Show {
    All,
    Deleted,
    Zero,
    OnCard,
}

impl Show {
    fn matches(self, r: &Recording) -> bool {
        match self {
            Show::All => true,
            Show::Deleted => {
                r.badge.as_deref() == Some("deleted")
                    || (r.badge.is_none() && r.card_path.is_none())
            }
            Show::Zero => r.badge.as_deref() == Some("empty"),
            Show::OnCard => r.badge.is_none() && r.card_path.is_some(),
        }
    }
}

/// The screen's state. Kept for the life of the page, so closing the screen and opening it
/// again keeps the last scan.
#[derive(Clone, Copy)]
struct CardState {
    stage: RwSignal<Stage>,
    cards: RwSignal<Vec<Device>>,
    cards_loaded: RwSignal<bool>,
    scan: RwSignal<Option<Scan>>,
    /// What was scanned last: an image path or a raw device, and its name.
    source: RwSignal<Option<(String, String)>>,
    /// Stage label, bytes done, bytes total.
    progress: RwSignal<(String, u64, u64)>,
    /// Marks found while a scan runs: (offset, length).
    live: RwSignal<Vec<(u64, u64)>>,
    checked: RwSignal<HashSet<u64>>,
    show: RwSignal<Show>,
    /// The recording under the pointer, in the list or on the map.
    hl: RwSignal<Option<u64>>,
    /// The folder rescued recordings go to; `None` is the default.
    out_dir: RwSignal<Option<String>>,
    default_dir: RwSignal<String>,
    error: RwSignal<Option<AppErr>>,
    /// The id of the running card job, for Cancel.
    job: RwSignal<Option<String>>,
    note: RwSignal<Option<String>>,
}

thread_local! {
    static STATE: RefCell<Option<CardState>> = const { RefCell::new(None) };
    static AUTORUN: RefCell<Option<CardRun>> = const { RefCell::new(None) };
}

fn state() -> CardState {
    STATE.with(|s| {
        *s.borrow_mut().get_or_insert_with(|| {
            // A root owner that is never dropped: the signals outlive the screen's view.
            let owner = Owner::new();
            let st = owner.with(|| CardState {
                stage: RwSignal::new(Stage::Choose),
                cards: RwSignal::new(Vec::new()),
                cards_loaded: RwSignal::new(false),
                scan: RwSignal::new(None),
                source: RwSignal::new(None),
                progress: RwSignal::new((String::new(), 0, 0)),
                live: RwSignal::new(Vec::new()),
                checked: RwSignal::new(HashSet::new()),
                show: RwSignal::new(Show::All),
                hl: RwSignal::new(None),
                out_dir: RwSignal::new(None),
                default_dir: RwSignal::new(String::new()),
                error: RwSignal::new(None),
                job: RwSignal::new(None),
                note: RwSignal::new(None),
            });
            std::mem::forget(owner);
            st
        })
    })
}

fn job_id(what: &str) -> String {
    let t = web_sys::window()
        .and_then(|w| w.performance())
        .map_or(0.0, |p| p.now());
    format!("card-{what}-{}", t as u64)
}

// ---------------------------------------------------------------------------------------------
// Actions
// ---------------------------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    #[test]
    fn home_becomes_tilde() {
        assert_eq!(super::tilde("/Users/ann/Movies/DATfix"), "~/Movies/DATfix");
        assert_eq!(super::tilde("C:\\Users\\ann\\Videos"), "~\\Videos");
        assert_eq!(super::tilde("/Volumes/Disk/x"), "/Volumes/Disk/x");
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ScanArgs {
    job: String,
    image: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ImageArgs {
    job: String,
    device: String,
    out_dir: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct RescueArgs {
    job: String,
    offsets: Vec<u64>,
    out_dir: Option<String>,
}

#[derive(Serialize)]
struct Title {
    title: String,
}

#[derive(Serialize)]
struct JobArg {
    job: String,
}

fn on_progress(st: CardState) -> impl Fn(Progress) + 'static {
    move |p| match p {
        Progress::Stage { label } => st.progress.set((label, 0, 0)),
        Progress::Step { done, total } => st.progress.update(|p| {
            p.1 = done;
            p.2 = total;
        }),
        Progress::Found {
            what,
            offset,
            length,
        } => {
            if what == "recording" {
                st.live.update(|l| l.push((offset, length)));
            }
        }
    }
}

fn load_cards(st: CardState) {
    leptos::task::spawn_local(async move {
        let cards: Vec<Device> = bridge::invoke("list_cards", &tauri::NoArgs {})
            .await
            .unwrap_or_default();
        st.cards.set(cards);
        st.cards_loaded.set(true);
        if let Ok(d) = bridge::invoke::<_, String>("card_default_folder", &tauri::NoArgs {}).await {
            st.default_dir.set(d);
        }
    });
}

/// Scans an image file or a raw device.
async fn scan(st: CardState, image: String, name: String) {
    st.error.set(None);
    st.note.set(None);
    st.live.set(Vec::new());
    st.progress.set(("Reading the card".into(), 0, 0));
    st.source.set(Some((image.clone(), name)));
    st.stage.set(Stage::Scanning);
    let id = job_id("scan");
    st.job.set(Some(id.clone()));
    let res: Result<Scan, AppErr> =
        bridge::invoke_streaming("scan_card", &ScanArgs { job: id, image }, on_progress(st)).await;
    st.job.set(None);
    match res {
        Ok(s) => {
            // Every recording starts checked: rescuing costs nothing on the card.
            st.checked
                .set(s.recordings.iter().map(|r| r.offset).collect());
            st.show.set(Show::All);
            st.scan.set(Some(s));
            st.stage.set(Stage::Results);
        }
        Err(e) => {
            if !e.is_cancelled() {
                st.error.set(Some(e));
            }
            st.stage.set(if st.scan.get_untracked().is_some() {
                Stage::Results
            } else {
                Stage::Choose
            });
        }
    }
}

async fn choose_image(st: CardState) {
    let picked: Option<String> = bridge::invoke("card_choose_image", &tauri::NoArgs {})
        .await
        .unwrap_or(None);
    if let Some(p) = picked {
        let name = p.rsplit(['/', '\\']).next().unwrap_or(&p).to_string();
        scan(st, p, name).await;
    }
}

/// A card the computer sees: scan it directly when it can be read, else image it first into a
/// folder the person picks, then scan the image.
async fn use_card(st: CardState, d: Device) {
    if d.readable {
        scan(st, d.raw_device.clone(), d.name.clone()).await;
        return;
    }
    let folder: Option<String> = bridge::invoke(
        "card_choose_folder",
        &Title {
            title: "Choose where to save the card image (not on the card)".into(),
        },
    )
    .await
    .unwrap_or(None);
    let Some(folder) = folder else {
        return;
    };
    st.error.set(None);
    st.progress
        .set(("Copying the whole card to an image".into(), 0, 0));
    st.stage.set(Stage::Imaging);
    let id = job_id("image");
    st.job.set(Some(id.clone()));
    let res: Result<String, AppErr> = bridge::invoke_streaming(
        "image_card",
        &ImageArgs {
            job: id,
            device: d.device.clone(),
            out_dir: folder,
        },
        on_progress(st),
    )
    .await;
    st.job.set(None);
    match res {
        Ok(img) => scan(st, img, d.name.clone()).await,
        Err(e) => {
            if !e.is_cancelled() {
                st.error.set(Some(e));
            }
            st.stage.set(Stage::Choose);
        }
    }
}

async fn choose_out_dir(st: CardState) {
    let picked: Option<String> = bridge::invoke(
        "card_choose_folder",
        &Title {
            title: "Choose where to save the rescued recordings".into(),
        },
    )
    .await
    .unwrap_or(None);
    if picked.is_some() {
        st.out_dir.set(picked);
    }
}

/// Copies the checked recordings off the card into the job. Returns how many were added.
async fn rescue(st: CardState, store: Store) -> usize {
    let Some(s) = st.scan.get_untracked() else {
        return 0;
    };
    let checked = st.checked.get_untracked();
    let offsets: Vec<u64> = s
        .recordings
        .iter()
        .map(|r| r.offset)
        .filter(|o| checked.contains(o))
        .collect();
    if offsets.is_empty() {
        return 0;
    }
    st.error.set(None);
    st.progress.set(("Copying from the card".into(), 0, 0));
    st.stage.set(Stage::Copying);
    let id = job_id("rescue");
    st.job.set(Some(id.clone()));
    let res: Result<Rescued, AppErr> = bridge::invoke_streaming(
        "card_rescue",
        &RescueArgs {
            job: id,
            offsets,
            out_dir: st.out_dir.get_untracked(),
        },
        on_progress(st),
    )
    .await;
    st.job.set(None);
    st.stage.set(Stage::Results);
    match res {
        Ok(r) => {
            let mut note = format!(
                "{} {} copied to {}. They are in the job now.",
                r.added,
                if r.added == 1 {
                    "recording was"
                } else {
                    "recordings were"
                },
                r.folder
            );
            if !r.failed.is_empty() {
                note.push_str(&format!(" Not copied: {}", r.failed.join("; ")));
            }
            st.note.set(Some(note));
            if r.added > 0 {
                store.extra.set(false);
            }
            r.added
        }
        Err(e) => {
            if !e.is_cancelled() {
                st.error.set(Some(e));
            }
            0
        }
    }
}

fn cancel(st: CardState) {
    if let Some(id) = st.job.get_untracked() {
        tauri::fire("cancel_job", JobArg { job: id });
    }
}

// ---------------------------------------------------------------------------------------------
// Views
// ---------------------------------------------------------------------------------------------

/// The badge of a recording: (CSS class, colour variable, word). A recording the card's file
/// list does not know at all counts with the deleted ones.
fn badge(r: &Recording) -> (&'static str, &'static str, &'static str) {
    match (r.badge.as_deref(), &r.card_path) {
        (Some("deleted"), _) => ("deleted", "--c-deleted", "Deleted"),
        (Some("empty"), _) => ("zero", "--c-zero", "0-byte"),
        (_, None) => ("deleted", "--c-deleted", "Not listed"),
        _ => ("oncard", "--c-oncard", "On card"),
    }
}

fn name_of(r: &Recording) -> String {
    r.file_name
        .clone()
        .unwrap_or_else(|| format!("Recording at {}", size_text(r.offset)))
}

/// A path with the home folder shown as `~` (`/Users/x/Movies` becomes `~/Movies`).
fn tilde(p: &str) -> String {
    for (sep, home) in [('/', "/Users/"), ('/', "/home/"), ('\\', "C:\\Users\\")] {
        if let Some(rest) = p.strip_prefix(home)
            && let Some(i) = rest.find(sep)
        {
            return format!("~{}", &rest[i..]);
        }
    }
    p.to_string()
}

/// "at 6.4 GB": where on the card a recording starts.
fn position(offset: u64) -> String {
    format!("at {}", size_text(offset))
}

/// The card map: the whole card from its first byte to its last, with a mark at each
/// recording's start. Marks have one width, so they read as positions, not sizes. `marks` are
/// (offset, length, class, colour).
fn card_map(
    st: CardState,
    total: u64,
    marks: Vec<(u64, u64, &'static str, &'static str)>,
) -> impl IntoView {
    let total = total.max(1) as f64;
    let ticks = (0..=4)
        .map(|i| {
            let at = total * i as f64 / 4.0;
            let label = if i == 0 {
                "0".to_string()
            } else {
                size_text(at as u64)
            };
            view! { <span>{label}</span> }
        })
        .collect_view();
    let marks = marks
        .into_iter()
        .map(|(off, len, class, color)| {
            let left = off as f64 / total * 100.0;
            view! {
                <i class=format!("f {class}") class:hl=move || st.hl.get() == Some(off)
                    title=format!("Starts {} into the card ({} long)", size_text(off), size_text(len))
                    style=format!("left:{left:.4}%;--oc:var({color})")
                    on:mouseenter=move |_| st.hl.set(Some(off))
                    on:mouseleave=move |_| st.hl.set(None)></i>
            }
        })
        .collect_view();
    view! {
        <div class="cardmap" role="img" aria-label="Where each recording sits on the card">{marks}</div>
        <div class="cardscale">{ticks}</div>
        <div class="cardcap">"Position on the card, from its first byte to its last. Each mark shows where a recording sits, not how big it is."</div>
    }
}

fn error_view(st: CardState) -> impl IntoView {
    move || {
        st.error.get().map(|e| {
            view! {
                <div class="cerr" role="alert">
                    {icon(icons::FAILED, "")}
                    <div><b>{e.title}</b><span>{format!(" {} {}", e.message, e.next_step)}</span></div>
                    <button class="btn sm" on:click=move |_| st.error.set(None)>"Dismiss"</button>
                </div>
            }
        })
    }
}

fn progress_bar(st: CardState) -> impl IntoView {
    move || {
        let (label, done, total) = st.progress.get();
        let frac = if total > 0 {
            done as f64 / total as f64
        } else {
            0.0
        };
        view! {
            <div class="prog">
                <span class="pn">{label}</span>
                <div class="pb"><i style=format!("width:{:.1}%", frac * 100.0)></i></div>
                <span class="pn">{if total > 0 { format!("{} / {}", size_text(done), size_text(total)) } else { String::new() }}</span>
            </div>
            <button class="btn" on:click=move |_| cancel(st)>{icon(icons::STOP, "")}"Cancel"</button>
        }
    }
}

/// The first screen: the cards the computer sees, and "Choose a card image".
fn choose_view(st: CardState, store: Store) -> AnyView {
    let cards = move || {
        let list = st.cards.get();
        if !st.cards_loaded.get() {
            return view! { <p class="cmuted">"Looking for memory cards…"</p> }.into_any();
        }
        if list.is_empty() {
            return view! { <p class="cmuted">"No memory card is connected. Insert the card, or choose a card image."</p> }.into_any();
        }
        list.into_iter()
            .map(|d| {
                let meta = format!(
                    "{} · {}{}",
                    size_text(d.size_bytes),
                    d.file_system,
                    if d.looks_like_camera_card { " · camera card" } else { "" }
                );
                let label = if d.readable { "Scan the card" } else { "Image, then scan…" };
                let dd = d.clone();
                view! {
                    <div class="cdev">
                        {icon(CARD, "")}
                        <div class="cdn"><b>{d.name.clone()}</b><span>{meta}</span>
                            {(!d.readable).then(|| view! { <small>"Reading a whole card needs an administrator password. DATfix copies the card to an image file first, then searches the image."</small> })}
                        </div>
                        <button class="btn pri" on:click=move |_| {
                            let d = dd.clone();
                            leptos::task::spawn_local(use_card(st, d));
                        }>{label}</button>
                    </div>
                }
            })
            .collect_view()
            .into_any()
    };
    view! {
        <div class="main cmain">
            <div class="cpick">
                <h1>"Recover from a memory card"</h1>
                <p class="tg2">"When a camera loses power while it records, the recording can vanish from the card's list of files, or show as 0 bytes. DATfix searches the whole card for it. The card is only read: rescued recordings are saved on this computer."</p>
                {error_view(st)}
                <div class="cdevs">{cards}</div>
                <div class="btns">
                    <button class="btn lg" on:click=move |_| leptos::task::spawn_local(choose_image(st))>"Choose a card image…"</button>
                    <button class="btn lg" on:click=move |_| { st.cards_loaded.set(false); load_cards(st); }>{icon(icons::RETRY, "")}"Look again"</button>
                    <button class="btn lg plain" on:click=move |_| store.extra.set(false)>"Back to repairs"</button>
                </div>
            </div>
        </div>
    }
    .into_any()
}

/// Imaging or scanning: the progress, and the map filling as recordings are found.
fn busy_view(st: CardState, imaging: bool) -> AnyView {
    let name = st
        .source
        .get_untracked()
        .map(|s| s.1)
        .unwrap_or_else(|| "the card".into());
    let total = move || st.progress.with(|p| p.2);
    view! {
        <section class="hdr chdr">
            <div class="h1"><div class="tot">
                <span class="dim">{if imaging { "Copying" } else { "Searching" }}</span>
                <span class="u">{name}</span>
                <span class="mt">{move || if imaging { String::new() } else { format!("{} recordings found so far", thousands(st.live.with(Vec::len))) }}</span>
            </div></div>
            {move || (!imaging && total() > 0).then(|| {
                let marks = st.live.get().into_iter().map(|(o, l)| (o, l, "oncard", "--c-oncard")).collect();
                card_map(st, total(), marks)
            })}
        </section>
        <div class="main cmain"><div class="cwait">{icon(icons::ACTIVE, "spin")}
            <span>{if imaging { "The card is copied to an image file first, so it is read only once." } else { "DATfix reads every byte of the card. A large card takes a few minutes." }}</span></div></div>
        <footer class="foot">{progress_bar(st)}</footer>
    }
    .into_any()
}

/// The scan's findings: the map, the filter chips, the list and "Rescue N recordings".
fn results_view(st: CardState, store: Store) -> AnyView {
    let Some(s) = st.scan.get_untracked() else {
        return view! { <div class="main"></div> }.into_any();
    };
    let total = s.size_bytes;
    let n_all = s.recordings.len();
    let count = |f: Show| s.recordings.iter().filter(|r| f.matches(r)).count();
    let (n_del, n_zero, n_on) = (count(Show::Deleted), count(Show::Zero), count(Show::OnCard));
    let marks = s
        .recordings
        .iter()
        .map(|r| {
            let (class, color, _) = badge(r);
            (r.offset, r.size_bytes, class, color)
        })
        .collect();
    let meta = {
        let mut m = Vec::new();
        if let Some(fs) = &s.file_system {
            m.push(fs.clone());
        }
        m.push(size_text(total));
        m.push(format!("searched in {}", clock(s.seconds)));
        m.join(" · ")
    };
    let chip = move |f: Show, label: &'static str, n: usize, color: &'static str| {
        view! {
            <button class="chip" class:all=f == Show::All class:on=move || st.show.get() == f
                style=format!("--oc:var({color})") on:click=move |_| st.show.set(f)>
                <i class="cdot"></i>{label}<em>{n}</em></button>
        }
    };
    let longest = s
        .recordings
        .iter()
        .filter_map(|r| r.duration_seconds)
        .fold(1.0f64, f64::max);
    let recs = s.recordings.clone();
    let rows = move || {
        let show = st.show.get();
        recs.iter()
            .filter(|r| show.matches(r))
            .map(|r| {
                let off = r.offset;
                let (_, color, word) = badge(r);
                let folder = r
                    .card_path
                    .as_deref()
                    .and_then(|p| p.rsplit_once('/').map(|(f, _)| f.to_string()))
                    .unwrap_or_else(|| "Not in the card's file list".into());
                let cam = r.camera.clone().unwrap_or_else(|| "Canon camera".into());
                let width = r
                    .duration_seconds
                    .map_or(30.0, |d| (d / longest * 100.0).clamp(6.0, 100.0));
                let dur = r
                    .duration_seconds
                    .map(|d| format!("{d:.1} s"))
                    .unwrap_or_else(|| "length unknown".into());
                let warn = r.may_be_incomplete.clone();
                let pieces = (r.pieces > 1).then(|| format!("joined from {} pieces", r.pieces));
                view! {
                    <div class="row crow" class:hl=move || st.hl.get() == Some(off)
                        style=format!("--oc:var({color})")
                        on:mouseenter=move |_| st.hl.set(Some(off))
                        on:mouseleave=move |_| st.hl.set(None)
                        on:click=move |_| st.checked.update(|c| { if !c.remove(&off) { c.insert(off); } })>
                        <span class="cb st" role="checkbox" class:on=move || st.checked.with(|c| c.contains(&off))
                            aria-checked=move || st.checked.with(|c| c.contains(&off)).to_string()>{icon(CHECK, "")}</span>
                        <div class="nm"><b>{name_of(r)}</b><span>{format!("{folder} · {cam}")}</span></div>
                        <div class="cstrip"><i style=format!("width:{width:.1}%")></i>
                            {warn.map(|w| view! { <em title=w.clone()>{icon(icons::INFO, "")}"may be incomplete"</em> })}
                            {pieces.map(|p| view! { <em>{p}</em> })}
                        </div>
                        <div class="mt"><span class="d">{dur}</span>
                            <span class="tg">{word}</span>
                            <span class="pos" title="Where the recording starts on the card">{position(off)}</span></div>
                    </div>
                }
            })
            .collect_view()
    };
    let n_checked = move || st.checked.with(HashSet::len);
    let save_place = move || {
        tilde(
            &st.out_dir
                .get()
                .unwrap_or_else(|| format!("{}/Rescued …", st.default_dir.get())),
        )
    };
    let frags = s.fragments.len();
    let notes = s.notes.clone();
    view! {
        <section class="hdr chdr">
            <div class="h1">
                <div class="tot"><span class="dim">"Found"</span><b>{thousands(n_all)}</b>
                    <span class="u">{format!("recordings on {}", s.image_name)}</span>
                    <span class="mt">{meta}</span></div>
                <div class="sp"></div>
                <div class="tools">
                    <button class="btn" on:click=move |_| { st.stage.set(Stage::Choose); st.cards_loaded.set(false); load_cards(st); }>{icon(CARD, "")}"Choose card…"</button>
                    <button class="btn" on:click=move |_| {
                        if let Some((img, name)) = st.source.get_untracked() {
                            leptos::task::spawn_local(scan(st, img, name));
                        }
                    }>{icon(icons::RETRY, "")}"Scan again"</button>
                    <button class="btn" on:click=move |_| store.extra.set(false)>"Back to repairs"</button>
                </div>
            </div>
            {card_map(st, total, marks)}
            {error_view(st)}
            {move || st.note.get().map(|n| view! { <div class="cnote">{icon(icons::FULL, "")}<span>{n}</span></div> })}
            {(!notes.is_empty() || frags > 0).then(|| view! {
                <div class="cnotes">{notes.join(" ")}{(frags > 0).then(|| format!(" {frags} pieces without a start were also found; they are not listed."))}</div>
            })}
            <div class="chips cchips">
                {chip(Show::All, "All found", n_all, "--tx3")}
                {(n_del > 0).then(|| chip(Show::Deleted, "Deleted", n_del, "--c-deleted"))}
                {(n_zero > 0).then(|| chip(Show::Zero, "0-byte", n_zero, "--c-zero"))}
                {(n_on > 0).then(|| chip(Show::OnCard, "On card", n_on, "--c-oncard"))}
            </div>
        </section>
        <div class="main"><div class="wallwrap"><div class="wall z3 cwall">
            {move || if n_all == 0 {
                view! { <div class="cempty">"No recordings were found on this card."</div> }.into_any()
            } else {
                rows().into_any()
            }}
        </div></div></div>
        <footer class="foot">
            {move || if st.stage.get() == Stage::Copying {
                progress_bar(st).into_any()
            } else {
                view! {
                    <button class="save" title="Where rescued recordings go (never the card)"
                        on:click=move |_| leptos::task::spawn_local(choose_out_dir(st))>
                        <b>"Save to"</b><span>{save_place}</span></button>
                    <div class="badge">{icon(icons::SHIELD, "")}"The card is only read"</div>
                    <div class="sp"></div>
                    <button class="btn" on:click=move |_| st.checked.set(HashSet::new())>"Clear"</button>
                    <button class="btn pri lg" disabled=move || n_checked() == 0
                        on:click=move |_| { leptos::task::spawn_local(async move { rescue(st, store).await; }); }>
                        {move || { let n = n_checked(); format!("Rescue {} recording{}", thousands(n), if n == 1 { "" } else { "s" }) }}</button>
                }.into_any()
            }}
        </footer>
    }
    .into_any()
}

/// The card screen. Shown by the shell in place of the job while `store.extra` is true.
pub fn screen() -> AnyView {
    let st = state();
    let store = expect_context::<Store>();
    if !st.cards_loaded.get_untracked() && st.stage.get_untracked() == Stage::Choose {
        load_cards(st);
    }
    if let Some(run) = AUTORUN.with(|a| a.borrow_mut().take()) {
        leptos::task::spawn_local(autorun(st, store, run));
    }
    view! {
        {move || match st.stage.get() {
            Stage::Choose => choose_view(st, store),
            Stage::Imaging => busy_view(st, true),
            Stage::Scanning => busy_view(st, false),
            Stage::Results | Stage::Copying => results_view(st, store),
        }}
    }
    .into_any()
}

// ---------------------------------------------------------------------------------------------
// Test hook
// ---------------------------------------------------------------------------------------------

/// `DATFIX_DEV_AUTORUN='{"card": {…}}'` drives this screen (docs/dev/rust-learnings.md):
/// `image` (scanned at once), `themes`, `pauseMs`, `uncheck` (how many of the found to
/// uncheck), `outDir`, `rescue` (press Rescue), `repair` (then repair the job and wait).
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct CardRun {
    image: Option<String>,
    themes: Vec<String>,
    pause_ms: Option<u32>,
    uncheck: usize,
    out_dir: Option<String>,
    rescue: bool,
    repair: bool,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Autorun {
    card: Option<CardRun>,
}

async fn sleep(ms: u32) {
    let p = js_sys::Promise::new(&mut |resolve, _| {
        if let Some(w) = web_sys::window() {
            let _ = w.set_timeout_with_callback_and_timeout_and_arguments_0(&resolve, ms as i32);
        }
    });
    let _ = wasm_bindgen_futures::JsFuture::from(p).await;
}

#[derive(Serialize)]
struct Line {
    line: String,
}

fn report(v: serde_json::Value) {
    tauri::fire(
        "dev_report",
        Line {
            line: v.to_string(),
        },
    );
}

async fn show(store: Store, run: &CardRun, screen: &str) {
    let themes: Vec<String> = if run.themes.is_empty() {
        vec![String::new()]
    } else {
        run.themes.clone()
    };
    for t in themes {
        match t.as_str() {
            "dark" => store.theme.set(Theme::Dark),
            "light" => store.theme.set(Theme::Light),
            _ => {}
        }
        sleep(1200).await;
        report(serde_json::json!({ "screen": screen, "theme": t }));
        sleep(run.pause_ms.unwrap_or(2500)).await;
    }
}

/// Called at start-up: when the autorun has a `card` part, opens the card screen.
pub fn autorun_start() {
    leptos::task::spawn_local(async move {
        let a: Option<Autorun> = tauri::invoke("dev_autorun", &tauri::NoArgs {})
            .await
            .ok()
            .flatten();
        let Some(run) = a.and_then(|a| a.card) else {
            return;
        };
        AUTORUN.with(|x| *x.borrow_mut() = Some(run));
        // The screen picks the run up when it opens; open it with the drop card's button.
        for _ in 0..100 {
            sleep(150).await;
            let btn = web_sys::window()
                .and_then(|w| w.document())
                .and_then(|d| d.query_selector("button.xtra").ok().flatten());
            if let Some(b) = btn
                && let Ok(b) = wasm_bindgen::JsCast::dyn_into::<web_sys::HtmlElement>(b)
            {
                b.click();
                return;
            }
        }
        report(serde_json::json!({ "error": "no card button" }));
    });
}

async fn autorun(st: CardState, store: Store, run: CardRun) {
    sleep(800).await;
    show(store, &run, "card-choose").await;
    let Some(img) = run.image.clone() else {
        return;
    };
    if let Some(d) = &run.out_dir {
        st.out_dir.set(Some(d.clone()));
    }
    let name = img.rsplit(['/', '\\']).next().unwrap_or(&img).to_string();
    scan(st, img, name).await;
    if let Some(e) = st.error.get_untracked() {
        report(
            serde_json::json!({ "screen": "card-error", "error": e.title, "message": e.message }),
        );
        return;
    }
    let found = st
        .scan
        .with_untracked(|s| s.as_ref().map_or(0, |s| s.recordings.len()));
    let offsets: Vec<u64> = st.scan.with_untracked(|s| {
        s.as_ref()
            .map(|s| s.recordings.iter().map(|r| r.offset).collect())
            .unwrap_or_default()
    });
    for o in offsets.iter().rev().take(run.uncheck) {
        st.checked.update(|c| {
            c.remove(o);
        });
    }
    report(
        serde_json::json!({ "found": found, "checked": st.checked.with_untracked(HashSet::len) }),
    );
    show(store, &run, "card-results").await;
    if !run.rescue {
        return;
    }
    let added = rescue(st, store).await;
    report(serde_json::json!({ "rescued": added, "note": st.note.get_untracked() }));
    if added == 0 {
        if let Some(e) = st.error.get_untracked() {
            report(
                serde_json::json!({ "screen": "card-error", "error": e.title, "message": e.message }),
            );
        }
        return;
    }
    // The job reads the copies; then the Ready screen.
    for _ in 0..1200 {
        sleep(250).await;
        if store.phase() == job_protocol::Phase::Ready {
            break;
        }
    }
    show(store, &run, "card-rescued").await;
    if !run.repair {
        return;
    }
    tauri::fire("job_start", tauri::NoArgs {});
    for _ in 0..14_400 {
        sleep(250).await;
        if store.phase() == job_protocol::Phase::Done {
            break;
        }
    }
    show(store, &run, "card-repaired").await;
    report(serde_json::json!({ "screen": "card-finished" }));
}

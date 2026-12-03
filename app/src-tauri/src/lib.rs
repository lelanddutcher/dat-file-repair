//! The DATfix desktop app.
//!
//! How the pieces fit:
//!
//! - `engine.rs` calls the repair engine (`datfix-core`) and turns its results into plain-words
//!   types. It and its child modules (`engine/card.rs` for card recovery, `engine/output.rs`
//!   for where a repaired file goes, `engine/preview.rs` for preview frames) are the only files
//!   that use `datfix-core`.
//! - `job/` holds the job model behind the main screen: the files of one drop, the walk,
//!   diagnose and repair workers, the event stream and the saved job (`job/mod.rs`). Its types
//!   are shared with the Rust interface through `app/protocol`.
//! - `commands.rs` holds the card-recovery commands and the test hooks; `job/commands.rs` the
//!   job's commands.
//! - `updater.rs` holds the update checks (Sparkle on macOS, WinSparkle on Windows).
//! - `run()` below builds the window and wires everything together.
//!
//! The interface itself is Rust too: `app/ui`, compiled to WebAssembly by Trunk
//! (docs/dev/ui-shell.md).
//!
//! The app's name lives in one place: `productName` in `tauri.conf.json`. The window title is
//! read from it at start-up.

// `AppError` carries several strings for the page, so clippy calls it "large". Errors are rare
// and end up as JSON for the UI; boxing them would only add noise.
#![allow(clippy::result_large_err)]

pub mod commands;
pub mod engine;
pub mod job;
pub mod updater;

use std::time::{Duration, Instant};

use tauri::{Manager, WindowEvent};

use commands::AppState;
use job::JobHandle;

/// Starts the app. Called from `main.rs`.
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .manage(AppState::default())
        .setup(|app| {
            // Decode checks use the ffmpeg that ships next to the app (docs/dev/ffmpeg-bundling.md).
            engine::use_bundled_tools();
            // The job: reopened from disk when the last one did not finish.
            let paths = app.path();
            let data = paths
                .app_data_dir()
                .unwrap_or_else(|_| std::env::temp_dir().join("DATfix"));
            let config = paths.app_config_dir().unwrap_or_else(|_| data.clone());
            let fallback = paths
                .video_dir()
                .or_else(|_| paths.home_dir())
                .unwrap_or_else(|_| std::env::temp_dir())
                .join(&app.package_info().name);
            // Test hook: DATFIX_DEV_JOB_DIR keeps a scripted run's job apart from the real one.
            let job_dir = std::env::var_os("DATFIX_DEV_JOB_DIR")
                .map(std::path::PathBuf::from)
                .unwrap_or_else(|| data.join("job"));
            app.manage(JobHandle::start(
                job_dir,
                config.join("settings.json"),
                fallback,
            ));
            let window = app
                .get_webview_window("main")
                .expect("tauri.conf.json defines a window labelled \"main\"");
            window.set_title(&app.package_info().name)?;
            // Update checks (Sparkle / WinSparkle), when the library is in the app.
            updater::start(app.handle())?;
            // Test hook for screenshots: DATFIX_DEV_THEME=dark or light forces the theme.
            match std::env::var("DATFIX_DEV_THEME").as_deref() {
                Ok("dark") => window.set_theme(Some(tauri::Theme::Dark))?,
                Ok("light") => window.set_theme(Some(tauri::Theme::Light))?,
                _ => {}
            }
            // Test hook: keep a script-driven window in front, so the web view keeps drawing
            // (macOS stops painting hidden windows) and screenshots show the current screen.
            if std::env::var_os("DATFIX_DEV_AUTORUN").is_some() {
                // Test hook: DATFIX_DEV_WINDOW=1024x700 sets the window size (screenshots).
                if let Some((w, h)) = std::env::var("DATFIX_DEV_WINDOW").ok().and_then(|v| {
                    let (w, h) = v.split_once('x')?;
                    Some((w.parse::<f64>().ok()?, h.parse::<f64>().ok()?))
                }) {
                    window.set_size(tauri::LogicalSize::new(w, h))?;
                }
                window.set_always_on_top(true)?;
                let _ = window.set_focus();
            }
            Ok(())
        })
        .on_window_event(|window, event| {
            // Closing the window during a repair: stop the job first, so the engine can delete
            // its temporary file, then quit. The job's repairs in work go back to the queue,
            // and the job reopens paused next time.
            if let WindowEvent::CloseRequested { api, .. } = event {
                let state = window.state::<AppState>();
                let job = window.state::<JobHandle>().inner().clone();
                if state.running() == 0 && job.busy() == 0 {
                    job.flush();
                    return;
                }
                api.prevent_close();
                state.cancel_all();
                let app = window.app_handle().clone();
                std::thread::spawn(move || {
                    job.shutdown(Duration::from_secs(15));
                    let state = app.state::<AppState>();
                    let deadline = Instant::now() + Duration::from_secs(15);
                    while state.running() > 0 && Instant::now() < deadline {
                        std::thread::sleep(Duration::from_millis(50));
                    }
                    app.exit(0);
                });
            }
        })
        .invoke_handler(tauri::generate_handler![
            commands::cancel_job,
            commands::list_cards,
            commands::card_choose_image,
            commands::card_choose_folder,
            commands::card_default_folder,
            commands::image_card,
            commands::scan_card,
            commands::card_rescue,
            commands::dev_autorun,
            commands::dev_report,
            job::commands::job_subscribe,
            job::commands::job_add_paths,
            job::commands::job_choose,
            job::commands::job_cancel_scan,
            job::commands::job_start,
            job::commands::job_pause,
            job::commands::job_resume,
            job::commands::job_stop,
            job::commands::job_retry,
            job::commands::job_action,
            job::commands::job_set_clip,
            job::commands::job_choose_clip,
            job::commands::job_clear,
            job::commands::job_export,
            job::commands::job_export_to,
            job::commands::file_detail,
            job::commands::file_previews,
            job::commands::reveal,
            job::commands::open_file,
            job::commands::settings_get,
            job::commands::settings_set,
            job::commands::settings_choose_folder,
            job::commands::dev_synthetic,
        ])
        .run(tauri::generate_context!())
        .expect("error while running the DATfix app");
}

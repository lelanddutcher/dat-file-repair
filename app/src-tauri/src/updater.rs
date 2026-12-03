//! Update checks: Sparkle 2 on macOS, WinSparkle on Windows (docs/dev/releasing.md, "Updates").
//!
//! Both libraries read the same appcast (an RSS file, `docs/appcast.xml`, served by GitHub
//! Pages) and check each download against the same EdDSA (ed25519) public key before they
//! install it. The app ships the library next to itself: `Sparkle.framework` in
//! `Contents/Frameworks`, `WinSparkle.dll` beside `datfix-app.exe`. Release builds add it with
//! `scripts/fetch-updater.sh` and the `tauri.sparkle.conf.json` / `tauri.winsparkle.conf.json`
//! overlays. A build without it (`cargo tauri dev`) simply has no update menu items.
//!
//! The library is loaded at run time (`dlopen`, `LoadLibraryW`), not linked, so a plain build
//! needs neither.
//!
//! What the person sees:
//!
//! - "Check for Updates…" (macOS: the DATfix menu; Windows: the Help menu).
//! - "Check for Updates Automatically", a tick item, on by default. When on, the library checks
//!   once a day. The choice is saved in `updater.json` in the app's config folder.
//!
//! The update check is the app's only network request.
//!
//! Test hooks: `DATFIX_DEV_APPCAST=<url>` reads another appcast (a local test server), and
//! `DATFIX_DEV_UPDATE_CHECK=1` runs "Check for Updates…" a few seconds after start. On Windows,
//! `DATFIX_DEV_UPDATE_CHECK=install` checks, downloads and installs without asking (WinSparkle's
//! `win_sparkle_check_update_with_ui_and_install`), for scripted tests on a machine with no one
//! at the keyboard.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use tauri::menu::{CheckMenuItem, Menu, MenuItem, PredefinedMenuItem};
use tauri::{AppHandle, Manager, Runtime};

/// Where the appcast lives. GitHub Pages serves `docs/` of the repository.
pub const APPCAST_URL: &str = "https://lelanddutcher.github.io/dat-file-repair/appcast.xml";
/// The EdDSA public key that signs every update (base64). macOS reads it from `Info.plist`
/// (`SUPublicEDKey`); a test checks the two agree.
pub const PUBLIC_ED_KEY: &str = "eTX9dOQFAI2ZHQwxtINxJKAU4ZDFkJe2Zrsf1h3Mz4Q=";
/// Seconds between automatic checks.
pub const CHECK_INTERVAL_S: u32 = 86_400;

const MENU_CHECK: &str = "updater.check";
const MENU_AUTO: &str = "updater.auto";

/// The saved choice.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdaterSettings {
    /// Check once a day without being asked.
    pub automatic_checks: bool,
}

impl Default for UpdaterSettings {
    fn default() -> Self {
        UpdaterSettings {
            automatic_checks: true,
        }
    }
}

impl UpdaterSettings {
    /// Reads the file; a missing or unreadable file gives the default (on).
    pub fn load(path: &Path) -> UpdaterSettings {
        std::fs::read(path)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default()
    }

    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let tmp = path.with_extension("json.tmp");
        std::fs::write(
            &tmp,
            serde_json::to_vec_pretty(self).map_err(std::io::Error::other)?,
        )?;
        std::fs::rename(tmp, path)
    }
}

/// The appcast to read: the test hook's, or the real one.
fn appcast_override() -> Option<String> {
    std::env::var("DATFIX_DEV_APPCAST")
        .ok()
        .filter(|s| !s.is_empty())
}

/// The updater, once its library is loaded. Managed as Tauri state.
pub struct Updater {
    settings_path: PathBuf,
    auto_item: CheckMenuItem<tauri::Wry>,
}

/// Loads the library, applies the saved choice, adds the menu items and starts the updater.
/// Does nothing when the library is not in the app (a development build). Call from `setup`,
/// on the main thread.
pub fn start(app: &AppHandle) -> tauri::Result<()> {
    let settings_path = app
        .path()
        .app_config_dir()
        .unwrap_or_else(|_| std::env::temp_dir().join("DATfix"))
        .join("updater.json");
    let settings = UpdaterSettings::load(&settings_path);
    let version = app.package_info().version.to_string();
    let feed = appcast_override();
    if !platform::start(app, &version, feed.as_deref(), settings.automatic_checks) {
        return Ok(());
    }

    let check = MenuItem::with_id(app, MENU_CHECK, "Check for Updates…", true, None::<&str>)?;
    let auto = CheckMenuItem::with_id(
        app,
        MENU_AUTO,
        "Check for Updates Automatically",
        true,
        settings.automatic_checks,
        None::<&str>,
    )?;
    add_menu_items(app, &check, &auto)?;
    app.manage(Updater {
        settings_path,
        auto_item: auto,
    });
    app.on_menu_event(|app, event| {
        if event.id() == MENU_CHECK {
            platform::check_now();
        } else if event.id() == MENU_AUTO {
            let up = app.state::<Updater>();
            let on = up.auto_item.is_checked().unwrap_or(true);
            platform::set_automatic(on);
            let _ = UpdaterSettings {
                automatic_checks: on,
            }
            .save(&up.settings_path);
        }
    });

    let dev_check = std::env::var("DATFIX_DEV_UPDATE_CHECK").unwrap_or_default();
    if dev_check == "1" || dev_check == "install" {
        let app = app.clone();
        let install = dev_check == "install";
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_secs(3));
            let _ = app.run_on_main_thread(move || {
                if install {
                    platform::check_and_install();
                } else {
                    platform::check_now();
                }
            });
        });
    }
    Ok(())
}

/// macOS: the two items go into the app menu, under "About DATfix", as in other Mac apps.
#[cfg(target_os = "macos")]
fn add_menu_items<R: Runtime>(
    app: &AppHandle<R>,
    check: &MenuItem<R>,
    auto: &CheckMenuItem<R>,
) -> tauri::Result<()> {
    let menu = match app.menu() {
        Some(m) => m,
        None => {
            let m = Menu::default(app)?;
            app.set_menu(m.clone())?;
            m
        }
    };
    if let Some(app_menu) = menu.items()?.first().and_then(|i| i.as_submenu().cloned()) {
        app_menu.insert(check, 1)?;
        app_menu.insert(auto, 2)?;
        app_menu.insert(&PredefinedMenuItem::separator(app)?, 3)?;
    }
    Ok(())
}

/// Windows: a small Help menu in the window's menu bar.
#[cfg(not(target_os = "macos"))]
fn add_menu_items<R: Runtime>(
    app: &AppHandle<R>,
    check: &MenuItem<R>,
    auto: &CheckMenuItem<R>,
) -> tauri::Result<()> {
    let help = tauri::menu::Submenu::with_items(
        app,
        "Help",
        true,
        &[check, auto, &PredefinedMenuItem::separator(app)?],
    )?;
    let about = MenuItem::with_id(
        app,
        "updater.about",
        format!("DATfix {}", app.package_info().version),
        false,
        None::<&str>,
    )?;
    help.append(&about)?;
    app.set_menu(Menu::with_items(app, &[&help])?)?;
    Ok(())
}

// ---- macOS: Sparkle 2 ----------------------------------------------------------------------
#[cfg(target_os = "macos")]
mod platform {
    use std::ffi::CString;
    use std::sync::atomic::{AtomicPtr, Ordering};

    use objc2::rc::Retained;
    use objc2::runtime::{AnyClass, AnyObject, Bool};
    use objc2::{msg_send, sel};
    use objc2_foundation::{NSString, NSURL};
    use tauri::AppHandle;

    /// The `SPUStandardUpdaterController`, kept for the life of the app. Touched only on the
    /// main thread.
    static CONTROLLER: AtomicPtr<AnyObject> = AtomicPtr::new(std::ptr::null_mut());

    fn controller() -> Option<&'static AnyObject> {
        // SAFETY: the pointer is either null or a controller retained in `start` and never
        // released.
        unsafe { CONTROLLER.load(Ordering::Acquire).as_ref() }
    }

    fn updater() -> Option<&'static AnyObject> {
        let c = controller()?;
        // SAFETY: `updater` is a property of SPUStandardUpdaterController returning SPUUpdater.
        let u: *mut AnyObject = unsafe { msg_send![c, updater] };
        // SAFETY: the controller owns the updater for its whole life.
        unsafe { u.as_ref() }
    }

    pub fn start(_app: &AppHandle, _version: &str, feed: Option<&str>, automatic: bool) -> bool {
        let Some(fw) = std::env::current_exe().ok().and_then(|exe| {
            Some(
                exe.parent()?
                    .parent()?
                    .join("Frameworks/Sparkle.framework/Sparkle"),
            )
        }) else {
            return false;
        };
        if !fw.exists() {
            return false;
        }
        let Ok(path) = CString::new(fw.to_string_lossy().as_bytes()) else {
            return false;
        };
        // SAFETY: dlopen of a signed framework inside our own bundle. Loading it registers its
        // Objective-C classes. The handle is never closed.
        let handle = unsafe { libc::dlopen(path.as_ptr(), libc::RTLD_NOW) };
        if handle.is_null() {
            eprintln!("updater: could not load Sparkle.framework");
            return false;
        }
        let Some(cls) = AnyClass::get(c"SPUStandardUpdaterController") else {
            return false;
        };
        let null = std::ptr::null_mut::<AnyObject>();
        // SAFETY: alloc + initWithStartingUpdater:updaterDelegate:userDriverDelegate: is the
        // controller's designated initializer; nil delegates are allowed. The +1 reference from
        // alloc/init is kept forever in CONTROLLER.
        let c: *mut AnyObject = unsafe {
            let a: *mut AnyObject = msg_send![cls, alloc];
            msg_send![a, initWithStartingUpdater: Bool::NO, updaterDelegate: null, userDriverDelegate: null]
        };
        if c.is_null() {
            return false;
        }
        CONTROLLER.store(c, Ordering::Release);
        let Some(u) = updater() else { return false };
        // SAFETY: documented SPUUpdater methods, called before the updater starts, on the main
        // thread.
        unsafe {
            match feed {
                Some(url) => {
                    let s = NSString::from_str(url);
                    if let Some(url) = NSURL::URLWithString(&s) {
                        let _: () = msg_send![u, setFeedURL: &*url];
                    }
                }
                None => {
                    // A feed left in the user defaults by an earlier test run would win over
                    // Info.plist; clear it (Sparkle 2.4+).
                    if msg_send![u, respondsToSelector: sel!(clearFeedURLFromUserDefaults)] {
                        let _: Option<Retained<AnyObject>> =
                            msg_send![u, clearFeedURLFromUserDefaults];
                    }
                }
            }
            let _: () = msg_send![u, setAutomaticallyChecksForUpdates: Bool::new(automatic)];
            let _: () = msg_send![u, setUpdateCheckInterval: super::CHECK_INTERVAL_S as f64];
            let c = &*c;
            let _: () = msg_send![c, startUpdater];
        }
        true
    }

    pub fn check_now() {
        if let Some(c) = controller() {
            let null = std::ptr::null_mut::<AnyObject>();
            // SAFETY: the menu action Sparkle documents; called on the main thread.
            unsafe {
                let _: () = msg_send![c, checkForUpdates: null];
            }
        }
    }

    /// No silent install on macOS: the same as "Check for Updates…".
    pub fn check_and_install() {
        check_now();
    }

    pub fn set_automatic(on: bool) {
        if let Some(u) = updater() {
            // SAFETY: documented SPUUpdater property; main thread.
            unsafe {
                let _: () = msg_send![u, setAutomaticallyChecksForUpdates: Bool::new(on)];
            }
        }
    }
}

// ---- Windows: WinSparkle -------------------------------------------------------------------
#[cfg(windows)]
mod platform {
    use std::ffi::{CString, c_char, c_int};
    use std::os::windows::ffi::OsStrExt;
    use std::sync::OnceLock;

    use tauri::{AppHandle, Manager};
    use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};

    type FnVoid = unsafe extern "C" fn();
    type FnStr = unsafe extern "C" fn(*const c_char);
    type FnStrInt = unsafe extern "C" fn(*const c_char) -> c_int;
    type FnInt = unsafe extern "C" fn(c_int);
    type FnWide3 = unsafe extern "C" fn(*const u16, *const u16, *const u16);
    type FnCbVoid = unsafe extern "C" fn(unsafe extern "C" fn());
    type FnCbInt = unsafe extern "C" fn(unsafe extern "C" fn() -> c_int);

    struct Api {
        check_with_ui: FnVoid,
        check_and_install: FnVoid,
        set_automatic: FnInt,
    }
    static API: OnceLock<Api> = OnceLock::new();
    static APP: OnceLock<AppHandle> = OnceLock::new();

    fn wide(s: &str) -> Vec<u16> {
        std::ffi::OsStr::new(s)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect()
    }

    /// WinSparkle asks before it closes the app for the installer: not while files are being
    /// repaired.
    unsafe extern "C" fn can_shutdown() -> c_int {
        let Some(app) = APP.get() else { return 1 };
        let busy = app.state::<crate::job::JobHandle>().busy()
            + app.state::<crate::commands::AppState>().running();
        (busy == 0) as c_int
    }

    /// WinSparkle has started the installer: save the job and quit.
    unsafe extern "C" fn shutdown() {
        if let Some(app) = APP.get() {
            app.state::<crate::job::JobHandle>().flush();
            app.exit(0);
        }
    }

    pub fn start(app: &AppHandle, version: &str, feed: Option<&str>, automatic: bool) -> bool {
        let Some(dll) = std::env::current_exe()
            .ok()
            .and_then(|e| Some(e.parent()?.join("WinSparkle.dll")))
            .filter(|p| p.exists())
        else {
            return false;
        };
        let path: Vec<u16> = dll.as_os_str().encode_wide().chain(Some(0)).collect();
        // SAFETY: loads the DLL shipped beside our own executable. Never unloaded.
        let module = unsafe { LoadLibraryW(path.as_ptr()) };
        if module.is_null() {
            eprintln!("updater: could not load WinSparkle.dll");
            return false;
        }
        macro_rules! sym {
            ($name:literal, $ty:ty) => {{
                // SAFETY: the name is NUL-terminated; the signature matches winsparkle.h
                // (__cdecl, which is the C ABI on x64).
                match unsafe { GetProcAddress(module, concat!($name, "\0").as_ptr()) } {
                    Some(f) => unsafe { std::mem::transmute::<_, $ty>(f) },
                    None => {
                        eprintln!("updater: WinSparkle.dll has no {}", $name);
                        return false;
                    }
                }
            }};
        }
        let set_appcast_url = sym!("win_sparkle_set_appcast_url", FnStr);
        let set_eddsa = sym!("win_sparkle_set_eddsa_public_key", FnStrInt);
        let set_details = sym!("win_sparkle_set_app_details", FnWide3);
        let set_automatic = sym!("win_sparkle_set_automatic_check_for_updates", FnInt);
        let set_interval = sym!("win_sparkle_set_update_check_interval", FnInt);
        let set_can_shutdown = sym!("win_sparkle_set_can_shutdown_callback", FnCbInt);
        let set_shutdown = sym!("win_sparkle_set_shutdown_request_callback", FnCbVoid);
        let init = sym!("win_sparkle_init", FnVoid);
        let check_with_ui = sym!("win_sparkle_check_update_with_ui", FnVoid);
        let check_and_install = sym!("win_sparkle_check_update_with_ui_and_install", FnVoid);

        let _ = APP.set(app.clone());
        let url = CString::new(feed.unwrap_or(super::APPCAST_URL)).unwrap_or_default();
        let key = CString::new(super::PUBLIC_ED_KEY).unwrap_or_default();
        let (company, name, ver) = (
            wide("DATfix"),
            wide(&app.package_info().name),
            wide(version),
        );
        // SAFETY: WinSparkle's documented set-up order: settings first, then init. The strings
        // outlive the calls (WinSparkle copies them).
        unsafe {
            set_appcast_url(url.as_ptr());
            if set_eddsa(key.as_ptr()) == 0 {
                eprintln!("updater: WinSparkle refused the public key");
                return false;
            }
            set_details(company.as_ptr(), name.as_ptr(), ver.as_ptr());
            set_automatic(automatic as c_int);
            set_interval(super::CHECK_INTERVAL_S as c_int);
            set_can_shutdown(can_shutdown);
            set_shutdown(shutdown);
            init();
        }
        let _ = API.set(Api {
            check_with_ui,
            check_and_install,
            set_automatic,
        });
        true
    }

    pub fn check_now() {
        if let Some(api) = API.get() {
            // SAFETY: WinSparkle is initialised; the call shows its own window.
            unsafe { (api.check_with_ui)() }
        }
    }

    pub fn check_and_install() {
        if let Some(api) = API.get() {
            // SAFETY: WinSparkle is initialised; it shows progress and runs the installer.
            unsafe { (api.check_and_install)() }
        }
    }

    pub fn set_automatic(on: bool) {
        if let Some(api) = API.get() {
            // SAFETY: WinSparkle is initialised.
            unsafe { (api.set_automatic)(on as c_int) }
        }
    }
}

// ---- Elsewhere (Linux builds of the crate): no updater -------------------------------------
#[cfg(not(any(target_os = "macos", windows)))]
mod platform {
    use tauri::AppHandle;
    pub fn start(_: &AppHandle, _: &str, _: Option<&str>, _: bool) -> bool {
        false
    }
    pub fn check_now() {}
    pub fn check_and_install() {}
    pub fn set_automatic(_: bool) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn info_plist_matches_the_constants() {
        let plist = include_str!("../Info.plist");
        assert!(plist.contains(&format!("<string>{APPCAST_URL}</string>")));
        assert!(plist.contains(&format!("<string>{PUBLIC_ED_KEY}</string>")));
        assert!(plist.contains(&format!("<integer>{CHECK_INTERVAL_S}</integer>")));
    }

    #[test]
    fn settings_default_on_and_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("sub/updater.json");
        assert!(UpdaterSettings::load(&p).automatic_checks);
        UpdaterSettings {
            automatic_checks: false,
        }
        .save(&p)
        .unwrap();
        assert!(!UpdaterSettings::load(&p).automatic_checks);
        std::fs::write(&p, b"not json").unwrap();
        assert!(UpdaterSettings::load(&p).automatic_checks);
    }
}

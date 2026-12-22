//! The app this engine runs in: its name in messages, its links, and how it finds ffmpeg.
//!
//! DATfix and FootageFix share this crate, and both show its messages to people. An app calls
//! [`set`] once at start-up, before any other call into the crate. Without it the engine
//! speaks as DATfix ([`DATFIX`]).
//!
//! ```
//! use canon_dat::host::{self, Host};
//!
//! let app = Host { name: "MyApp", slug: "myapp", ..host::DATFIX };
//! host::set(app).expect("set the host before the engine is used");
//! assert_eq!(host::partial_suffix(), ".myapp-partial");
//! ```

use std::path::PathBuf;
use std::sync::OnceLock;

/// What the engine must know about the app around it.
#[derive(Clone, Copy, Debug)]
pub struct Host {
    /// The app's name in messages: `DATfix`.
    pub name: &'static str,
    /// The command-line name: `datfix`. Also names temporary files (`.<file>.datfix-partial`).
    pub slug: &'static str,
    /// Where people report a camera that does not work yet.
    pub issues_url: &'static str,
    /// Opens a new issue with the form for unreadable recordings filled in.
    pub layout_issue_url: &'static str,
    /// Next step when only checks that can be wrong about a real clip turned one clip away:
    /// how to use it anyway in this app.
    pub use_anyway: &'static str,
    /// The same when several clips were turned away, plus a request to report the fault.
    pub use_anyway_report: &'static str,
    /// Finds the `ffmpeg` program. It is used only when more than one built-in profile fits a
    /// recording. `None` means "not installed" and is never an error.
    pub find_ffmpeg: fn() -> Option<PathBuf>,
}

/// DATfix, the default host.
pub const DATFIX: Host = Host {
    name: "DATfix",
    slug: "datfix",
    issues_url: concat!(env!("CARGO_PKG_REPOSITORY"), "/issues"),
    layout_issue_url: concat!(
        env!("CARGO_PKG_REPOSITORY"),
        "/issues/new?template=unreadable-recording.yml"
    ),
    use_anyway: "If you are sure this clip was recorded on the same camera in the same \
         mode, use it anyway (in the app: Use this clip anyway; on the command line: --use-anyway \
         with --reference). DATfix still checks every frame against the clip, and the report says \
         if the sound and picture lengths disagree.",
    use_anyway_report: "If you are sure one of these clips was recorded on the same \
         camera in the same mode, use it anyway (in the app: choose it, then Use this clip anyway; \
         on the command line: --reference with --use-anyway). DATfix still checks every frame \
         against it. Please also report this (Copy details, then a GitHub issue) so DATfix can learn \
         this mode.",
    find_ffmpeg: ffmpeg_on_path,
};

static HOST: OnceLock<Host> = OnceLock::new();

/// Names the app. Call it once, before any other call into the crate.
///
/// Setting the same app again does nothing. It fails with the app already in place when the
/// engine was used before (it then runs as [`DATFIX`]) or another app was set.
pub fn set(host: Host) -> Result<(), Host> {
    let current = HOST.get_or_init(|| host);
    if current.slug == host.slug {
        Ok(())
    } else {
        Err(*current)
    }
}

/// The app in place.
pub fn get() -> &'static Host {
    HOST.get_or_init(|| DATFIX)
}

/// The app's name in messages.
pub fn name() -> &'static str {
    get().name
}

/// Ending of the temporary file a repair writes: `.datfix-partial`.
pub fn partial_suffix() -> String {
    format!(".{}-partial", get().slug)
}

/// Finds `ffmpeg` on `PATH`.
pub fn ffmpeg_on_path() -> Option<PathBuf> {
    let name = if cfg!(windows) {
        "ffmpeg.exe"
    } else {
        "ffmpeg"
    };
    std::env::var_os("PATH").and_then(|paths| {
        std::env::split_paths(&paths)
            .map(|d| d.join(name))
            .find(|p| p.is_file())
    })
}

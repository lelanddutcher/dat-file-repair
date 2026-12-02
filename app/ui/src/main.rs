//! DATfix's interface: the shared job shell (copied from FootageFix, `shell/`) with DATfix's
//! configuration, plus DATfix's own screen, memory-card recovery ([`card`]).
//! Built by Trunk into WebAssembly (see Cargo.toml and Trunk.toml).

mod bridge;
mod card;

use job_shell::config::{AppConfig, ExtraScreen, reveal_label};

/// DATfix's settings for the shell.
fn datfix() -> AppConfig {
    let windows = reveal_label() == "Show in Explorer";
    AppConfig {
        name: "DATfix",
        icon: "icon.svg",
        noun: "recordings",
        drop_title: "Drop .DAT files or folders",
        drop_line: "Canon EOS R5 Mark II, R5 and R3. Folders are searched all the way down.",
        cameras: true,
        fallback_label: if windows {
            "Videos/DATfix"
        } else {
            "Movies/DATfix"
        },
        reveal_label: reveal_label(),
        extra: Some(ExtraScreen {
            button: "Recover from a memory card",
            short: "Card recovery",
            view: card::screen,
        }),
    }
}

fn main() {
    job_shell::mount(datfix());
    card::autorun_start();
}

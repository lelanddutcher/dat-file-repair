//! The engine under another app's name. One test: the name is set once per process.

use std::path::Path;

use canon_dat::Error;
use canon_dat::host::{self, Host};
use canon_dat::repair;

#[test]
fn another_app_sets_its_own_name() {
    let app = Host {
        name: "OtherApp",
        slug: "otherapp",
        issues_url: "https://example.org/issues",
        layout_issue_url: "https://example.org/form",
        use_anyway: "OtherApp: use it anyway.",
        use_anyway_report: "OtherApp: use it anyway and report it.",
        find_ffmpeg: || None,
    };
    host::set(app).unwrap();
    host::set(app).unwrap(); // the same app again is fine
    assert_eq!(host::set(host::DATFIX).unwrap_err().name, "OtherApp");

    // Temporary files carry the app's name, so one app never cleans up after another.
    let tmp = repair::temp_path(Path::new("/x/clip.mp4"));
    assert_eq!(tmp, Path::new("/x/.clip.mp4.otherapp-partial"));
    assert!(repair::is_partial_name(".clip.mp4.otherapp-partial"));
    assert!(!repair::is_partial_name(".clip.mp4.datfix-partial"));

    // No message names DATfix.
    let p = || std::path::PathBuf::from("a.DAT");
    let reason = |r: canon_dat::Reason| Error::Incompatible {
        path: p(),
        reasons: vec![r],
    };
    let errors = [
        Error::io(
            "cannot open a.DAT",
            std::io::ErrorKind::PermissionDenied.into(),
        ),
        Error::io("cannot write", std::io::ErrorKind::PermissionDenied.into()),
        Error::io("cannot read a.DAT", std::io::ErrorKind::TimedOut.into()),
        Error::NotADat("x".into()),
        reason(canon_dat::Reason::new("a", "b")),
        reason(canon_dat::Reason::overridable("a", "b")),
        Error::NoReference {
            dir: p(),
            tried: vec![(p(), canon_dat::Reason::overridable("a", "b"))],
        },
        Error::EmptyDat {
            path: p(),
            detail: "0 bytes".into(),
        },
        Error::NotCanon("x".into()),
        Error::Unsupported("x".into()),
        Error::NoProfile {
            summary: "s".into(),
            camera: "c".into(),
            tried: Vec::new(),
        },
        Error::AmbiguousProfile {
            summary: "s".into(),
            camera: "c".into(),
            candidates: Vec::new(),
        },
        Error::OutputExists(p()),
        Error::NotAClip {
            path: p(),
            what: "a photo".into(),
        },
        Error::NoFrames {
            path: p(),
            detail: "x".into(),
        },
        Error::OutputNotWritable {
            dir: p(),
            source: std::io::ErrorKind::NotFound.into(),
        },
        Error::LayoutNotSupported { detail: "x".into() },
    ];
    for e in errors {
        let m = e.user_message();
        let text = format!("{}\n{}\n{}", m.title, m.message, m.next_step);
        let low = format!("{e}\n{text}").to_lowercase();
        assert!(
            !low.contains("datfix") && !low.contains("dat-file-repair"),
            "{text}"
        );
        assert!(!text.contains('{') && !text.contains("  "), "{text}");
    }
}

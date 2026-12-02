//! Where a repaired file goes.
//!
//! The person chooses in Settings: **next to the original** (the default) or **in one folder**.
//! The name is always `<name>_repaired.mp4`, then `<name>_repaired-2.mp4` and so on; an
//! existing file is never replaced.
//!
//! "Next to the original" falls back to a folder, with a one-line notice, when the original's
//! folder cannot take the file:
//!
//! - it is on the camera memory card the `.DAT` is on (DATfix never writes to the card it is
//!   rescuing: a failing card may lose more data, and the camera may reuse the space);
//! - it is read-only;
//! - its drive is FAT32 (or FAT16) and the file would be 4 GiB or larger;
//! - its drive lacks the space.
//!
//! The fallback folder is the folder chosen in Settings, or `Videos/DATfix` (`Movies/DATfix`
//! on macOS) in the person's home.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::{AppError, AppResult, VolumeInfo, gb, has_card_marker, volume};

/// The person's output choice. Stored in the app's settings file.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OutputSettings {
    pub mode: OutputMode,
    /// The folder for [`OutputMode::Folder`], and the fallback for
    /// [`OutputMode::NextToOriginal`]. `None` uses the default fallback.
    pub folder: Option<PathBuf>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum OutputMode {
    #[default]
    NextToOriginal,
    Folder,
}

/// Every setting the app keeps between runs.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Settings {
    pub output: OutputSettings,
}

impl Settings {
    /// Reads the settings file. A missing or broken file gives the defaults.
    pub fn load(file: &Path) -> Settings {
        std::fs::read(file)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default()
    }

    /// Writes the settings file, through a temporary file so a crash cannot leave half of it.
    pub fn save(&self, file: &Path) -> std::io::Result<()> {
        if let Some(dir) = file.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let tmp = file.with_extension("json.tmp");
        std::fs::write(&tmp, serde_json::to_vec_pretty(self)?)?;
        std::fs::rename(&tmp, file)
    }
}

/// Why the file does not go next to the original.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Fallback {
    MemoryCard,
    ReadOnly,
    FileTooLarge,
    NoSpace,
}

/// Where one repaired file goes.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OutputPlan {
    pub path: PathBuf,
    /// Set when the file goes to the fallback folder instead of next to the original.
    pub fallback: Option<Fallback>,
    /// One plain line for the page, set with `fallback`.
    pub notice: Option<String>,
}

/// Facts about a folder that decide whether a file can go there.
#[derive(Clone, Debug, Default)]
pub struct DirFacts {
    /// The folder exists and a new file can be created in it.
    pub writable: bool,
    /// The top folder of the camera card the folder is on, if it is on one.
    pub card_root: Option<PathBuf>,
    pub volume: VolumeInfo,
}

/// Reads [`DirFacts`] from the real file system. `writable` creates and deletes a small file.
pub fn dir_facts(dir: &Path) -> DirFacts {
    DirFacts {
        writable: volume::check_writable(dir).is_ok(),
        card_root: card_root(dir),
        volume: volume::volume_info(dir),
    }
}

/// Facts read without writing anything, for a folder on a camera card.
fn card_facts(dir: &Path) -> Option<DirFacts> {
    card_root(dir).map(|root| DirFacts {
        card_root: Some(root),
        ..DirFacts::default()
    })
}

/// The top folder of the camera card that holds `dir`: a drive's top folder (a mount point)
/// with a `DCIM`, `XFVC`, `PRIVATE` or `CONTENTS` folder in it. A copy of a card's folders on
/// a hard disk does not count, because its top folder is not the top of a drive.
pub fn card_root(dir: &Path) -> Option<PathBuf> {
    dir.ancestors()
        .take(6)
        .find(|d| has_card_marker(d))
        .filter(|d| is_drive_root(d))
        .map(Path::to_path_buf)
}

/// True when `dir` is the top folder of a drive.
fn is_drive_root(dir: &Path) -> bool {
    let Some(parent) = dir.parent() else {
        return true; // `E:\` or `/`
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        match (std::fs::metadata(dir), std::fs::metadata(parent)) {
            (Ok(a), Ok(b)) => a.dev() != b.dev(),
            _ => false,
        }
    }
    #[cfg(not(unix))]
    {
        let _ = parent;
        false
    }
}

/// Plans where the repaired copy of `dat` goes. `size` is the expected output size (about the
/// `.DAT`'s size). `default_fallback` is used when the settings name no folder. `taken` holds
/// paths already promised to other files in the same batch.
pub fn plan_output(
    dat: &Path,
    size: u64,
    settings: &OutputSettings,
    default_fallback: &Path,
    taken: &[PathBuf],
) -> AppResult<OutputPlan> {
    plan_output_with(dat, size, settings, default_fallback, taken, &|d| {
        // The default fallback folder is made on first use; a chosen folder must exist.
        if d == default_fallback && settings.folder.is_none() {
            let _ = std::fs::create_dir_all(d);
        }
        // Never probe a camera card by writing to it.
        card_facts(d).unwrap_or_else(|| dir_facts(d))
    })
}

/// [`plan_output`] with the folder facts given (tests use made-up folders).
pub fn plan_output_with(
    dat: &Path,
    size: u64,
    settings: &OutputSettings,
    default_fallback: &Path,
    taken: &[PathBuf],
    facts: &dyn Fn(&Path) -> DirFacts,
) -> AppResult<OutputPlan> {
    let source_dir = dat
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let source_card = facts(source_dir).card_root;
    let fallback_dir = settings
        .folder
        .clone()
        .unwrap_or_else(|| default_fallback.to_path_buf());

    let (dir, fallback) = match settings.mode {
        OutputMode::Folder => (fallback_dir, None),
        OutputMode::NextToOriginal => {
            let f = facts(source_dir);
            match problem(&f, size) {
                None => (source_dir.to_path_buf(), None),
                Some(why) => (fallback_dir, Some(why)),
            }
        }
    };

    let f = facts(&dir);
    if let (Some(card), Some(dat_card)) = (&f.card_root, &source_card)
        && card == dat_card
    {
        return Err(AppError::new(
            "output_on_card",
            "Choose a folder that is not on the memory card",
            format!(
                "{} is on the memory card the .DAT file is on. DATfix never writes to the \
                 card it is rescuing.",
                dir.display()
            ),
            "Choose a folder on your computer's drive in Settings.",
        ));
    }
    if let Some(why) = problem(&f, size) {
        return Err(folder_error(&dir, why, size, &f.volume));
    }

    let path = unique_name(dat, &dir, taken);
    let notice = fallback.map(|why| {
        let reason = match why {
            Fallback::MemoryCard => "the original is on the memory card being rescued",
            Fallback::ReadOnly => "the original's folder is read-only",
            Fallback::FileTooLarge => "the original's drive cannot hold files of 4 GB or more",
            Fallback::NoSpace => "the original's drive does not have enough free space",
        };
        format!("Saved in {} because {reason}.", dir.display())
    });
    Ok(OutputPlan {
        path,
        fallback,
        notice,
    })
}

/// What stops a file of `size` bytes from going into a folder, if anything.
fn problem(f: &DirFacts, size: u64) -> Option<Fallback> {
    if f.card_root.is_some() {
        return Some(Fallback::MemoryCard);
    }
    if !f.writable {
        return Some(Fallback::ReadOnly);
    }
    if f.volume.max_file_size.is_some_and(|max| size > max) {
        return Some(Fallback::FileTooLarge);
    }
    if f.volume
        .free_bytes
        .is_some_and(|free| free < size.saturating_add(volume::SPACE_HEADROOM))
    {
        return Some(Fallback::NoSpace);
    }
    None
}

fn folder_error(dir: &Path, why: Fallback, size: u64, v: &VolumeInfo) -> AppError {
    let shown = dir.display();
    match why {
        Fallback::MemoryCard => AppError::new(
            "output_on_card",
            "Choose a folder that is not on a memory card",
            format!("{shown} is on a camera memory card."),
            "Choose a folder on your computer's drive in Settings.",
        ),
        Fallback::ReadOnly => AppError::new(
            "output_not_writable",
            "DATfix cannot save in that folder",
            format!("{shown} is missing or read-only."),
            "Choose another folder in Settings.",
        ),
        Fallback::FileTooLarge => AppError::new(
            "file_too_large_for_volume",
            "That drive cannot hold the repaired video",
            format!(
                "The repaired video is about {}, but {shown} is on a {} drive, which cannot hold \
                 files of 4 GB or more.",
                gb(size),
                v.fs_label()
            ),
            "Choose a folder on another drive in Settings.",
        ),
        Fallback::NoSpace => AppError::new(
            "disk_full",
            "Not enough free space",
            format!(
                "The repaired video needs about {} but {shown} has only {} free.",
                gb(size),
                gb(v.free_bytes.unwrap_or(0))
            ),
            "Free up space, or choose another folder in Settings.",
        ),
    }
}

/// `<dir>/<stem>_repaired.mp4`, then `<stem>_repaired-2.mp4` and so on: the first name that is
/// neither on disk nor in `taken`.
pub fn unique_name(dat: &Path, dir: &Path, taken: &[PathBuf]) -> PathBuf {
    let stem = dat
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("recording");
    (1..)
        .map(|n| {
            let name = if n == 1 {
                format!("{stem}_repaired.mp4")
            } else {
                format!("{stem}_repaired-{n}.mp4")
            };
            dir.join(name)
        })
        .find(|p| !p.exists() && !taken.contains(p))
        .expect("an unused name exists")
}

#[cfg(test)]
mod tests {
    use super::*;

    const GB: u64 = 1_000_000_000;

    fn ok() -> DirFacts {
        DirFacts {
            writable: true,
            card_root: None,
            volume: VolumeInfo {
                fs_name: Some("apfs".into()),
                max_file_size: None,
                free_bytes: Some(1000 * GB),
            },
        }
    }

    /// A made-up file system: `card` is a camera card, `ro` is read-only, `fat` is FAT32,
    /// `full` has 1 GB free. Everything else is fine.
    fn facts(d: &Path) -> DirFacts {
        let s = d.to_string_lossy();
        let mut f = ok();
        if s.contains("card") {
            f.card_root = Some(PathBuf::from("/card"));
        }
        if s.contains("ro") {
            f.writable = false;
        }
        if s.contains("fat") {
            f.volume.fs_name = Some("msdos".into());
            f.volume.max_file_size = Some(volume::FAT_MAX_FILE);
        }
        if s.contains("full") {
            f.volume.free_bytes = Some(GB);
        }
        f
    }

    fn plan(dat: &str, size: u64, settings: &OutputSettings) -> AppResult<OutputPlan> {
        // The folders are made up; only the name check looks at the disk.
        plan_output_with(
            Path::new(dat),
            size,
            settings,
            Path::new("/home/Movies/DATfix"),
            &[],
            &facts,
        )
    }

    #[test]
    fn names_never_collide() {
        let dir = tempfile::tempdir().unwrap();
        let dat = dir.path().join("A001.DAT");
        let first = unique_name(&dat, dir.path(), &[]);
        assert_eq!(first, dir.path().join("A001_repaired.mp4"));
        std::fs::write(&first, b"x").unwrap();
        let second = unique_name(&dat, dir.path(), &[]);
        assert_eq!(second, dir.path().join("A001_repaired-2.mp4"));
        let third = unique_name(&dat, dir.path(), std::slice::from_ref(&second));
        assert_eq!(third, dir.path().join("A001_repaired-3.mp4"));
    }

    #[test]
    fn default_is_next_to_the_original() {
        let p = plan("/disk/shoot/A.DAT", 10 * GB, &OutputSettings::default()).unwrap();
        assert_eq!(p.path, PathBuf::from("/disk/shoot/A_repaired.mp4"));
        assert_eq!((p.fallback, p.notice), (None, None));
    }

    #[test]
    fn falls_back_with_a_notice() {
        let s = OutputSettings::default();
        for (dat, size, why) in [
            ("/card/DCIM/100CANON/A.DAT", GB, Fallback::MemoryCard),
            ("/ro/A.DAT", GB, Fallback::ReadOnly),
            ("/fat/A.DAT", 5 * GB, Fallback::FileTooLarge),
            ("/full/A.DAT", 2 * GB, Fallback::NoSpace),
        ] {
            let p = plan(dat, size, &s).unwrap();
            assert_eq!(p.fallback, Some(why), "{dat}");
            assert_eq!(p.path, PathBuf::from("/home/Movies/DATfix/A_repaired.mp4"));
            assert!(
                p.notice
                    .unwrap()
                    .starts_with("Saved in /home/Movies/DATfix because")
            );
        }
        // A small file fits on FAT32.
        assert_eq!(plan("/fat/A.DAT", GB, &s).unwrap().fallback, None);
        // The chosen folder is the fallback when set.
        let chosen = OutputSettings {
            mode: OutputMode::NextToOriginal,
            folder: Some("/disk/rescued".into()),
        };
        let p = plan("/ro/A.DAT", GB, &chosen).unwrap();
        assert_eq!(p.path, PathBuf::from("/disk/rescued/A_repaired.mp4"));
    }

    #[test]
    fn folder_mode_uses_the_folder_and_refuses_bad_ones() {
        let s = |f: &str| OutputSettings {
            mode: OutputMode::Folder,
            folder: Some(f.into()),
        };
        let p = plan("/disk/A.DAT", GB, &s("/disk/out")).unwrap();
        assert_eq!(p.path, PathBuf::from("/disk/out/A_repaired.mp4"));
        assert_eq!(p.fallback, None);
        assert_eq!(
            plan("/disk/A.DAT", GB, &s("/ro/out")).unwrap_err().kind,
            "output_not_writable"
        );
        assert_eq!(
            plan("/disk/A.DAT", GB, &s("/full")).unwrap_err().kind,
            "disk_full"
        );
        // Never onto the card being rescued.
        let e = plan("/card/DCIM/A.DAT", GB, &s("/card/out")).unwrap_err();
        assert_eq!(e.kind, "output_on_card");
        // A broken fallback is an error, not a silent write to the card.
        let bad = OutputSettings {
            mode: OutputMode::NextToOriginal,
            folder: Some("/fat/out".into()),
        };
        assert_eq!(
            plan("/card/DCIM/A.DAT", 5 * GB, &bad).unwrap_err().kind,
            "file_too_large_for_volume"
        );
    }

    #[test]
    fn a_copied_card_folder_on_a_disk_is_not_a_card() {
        let dir = tempfile::tempdir().unwrap();
        let reel = dir.path().join("CardDump/DCIM/100CANON");
        std::fs::create_dir_all(&reel).unwrap();
        assert_eq!(card_root(&reel), None);
        // macOS has `/private`; on a case-insensitive disk it must not read as `PRIVATE`.
        assert_eq!(card_root(dir.path()), None);
        assert!(!has_card_marker(Path::new("/")));
        let lower = dir.path().join("lower");
        std::fs::create_dir_all(lower.join("private")).unwrap();
        assert!(!has_card_marker(&lower));
        assert!(has_card_marker(&dir.path().join("CardDump")));
    }

    #[test]
    fn settings_round_trip_and_tolerate_damage() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("cfg/settings.json");
        assert_eq!(Settings::load(&file), Settings::default());
        let s = Settings {
            output: OutputSettings {
                mode: OutputMode::Folder,
                folder: Some("/x".into()),
            },
        };
        s.save(&file).unwrap();
        assert_eq!(Settings::load(&file), s);
        std::fs::write(&file, b"{ not json").unwrap();
        assert_eq!(Settings::load(&file), Settings::default());
    }
}

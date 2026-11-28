//! Removing obsolete updater files from `updates\` after a confirmed healthy update.
//!
//! Retention policy:
//! - Only when the journal says `Done` (the last update was confirmed healthy and finished), its
//!   paths are AltHarbor's own, and no watchdog is running. Any other state (pending, failed,
//!   rolled back, interrupted, unreadable, no journal) keeps everything.
//! - The last update's recovery set stays: its database snapshot (`roalt.db.pre-<new>`) and the
//!   previous version's watchdog copy (`watchdog-<old>.exe`).
//! - Removed: only regular files directly in `updates\` named exactly `roalt.db.pre-X.Y.Z` with a
//!   version older than the last update's new version, or `watchdog-X.Y.Z.exe` older than its old
//!   version, which belong to earlier, completed updates.
//! - Also removed: downloads in `updates\staging` (`altharbor-X.Y.Z-windows-x64.exe` or its
//!   `.partial`) for the last update's new version or older, which can never be installed now.
//! - Everything else is kept: the journal, lock, log, token, a newer download in staging, other
//!   `.partial` files, anything with another name or an unparseable version, folders, links, and
//!   files newer than the last update.
//! - Boundary: only `updates\` and `updates\staging` are listed or changed. Each must be a plain
//!   folder (not a symlink or junction), checked through a handle held, without delete sharing,
//!   until cleanup ends; if either is a link or can't be checked, nothing is pruned and the reason
//!   is logged. A missing `staging` is not read at all.
//! - shortcut: listing and deleting still go by path, so an ancestor junction retargeted or a drive
//!   letter remapped (`DefineDosDevice`) after the check would redirect them. Both need code already
//!   running as this user, which could delete these files itself. Handle-relative listing and
//!   deletion (`NtCreateFile` with a root directory) would close it, if cleanup ever runs with more
//!   privilege than the user.

use std::path::Path;

use super::manifest::version_key;
use super::swap::{Journal, Phase};
use crate::error::Result;

/// What a cleanup removed and what it found but kept (file names only).
#[derive(Debug, Default, PartialEq)]
pub struct Report {
    pub removed: Vec<String>,
    pub kept: Vec<String>,
    /// Why nothing was considered (not finished, a watchdog running…), when it stopped early.
    pub skipped: Option<&'static str>,
}

/// The obsolete recovery file this name is, if any: older than the last update's set.
fn obsolete_name(name: &str, j: &Journal) -> bool {
    let older = |v: &str, than: &str| matches!((version_key(v), version_key(than)), (Some(a), Some(b)) if a < b);
    if let Some(v) = name.strip_prefix("roalt.db.pre-") {
        return older(v, &j.new_version);
    }
    if let Some(v) = name.strip_prefix("watchdog-").and_then(|r| r.strip_suffix(".exe")) {
        return older(v, &j.old_version);
    }
    false
}

/// A download in `staging` (`altharbor-X.Y.Z-windows-x64.exe`, or its `.partial`) no newer than the
/// last update's new version.
fn superseded_download(name: &str, j: &Journal) -> bool {
    let exe = name.strip_suffix(".partial").unwrap_or(name);
    let Some(v) = exe.strip_prefix("altharbor-").and_then(|r| r.strip_suffix("-windows-x64.exe")) else { return false };
    matches!((version_key(v), version_key(&j.new_version)), (Some(a), Some(b)) if a <= b)
}

/// Removes obsolete recovery files from `updates` (see the module policy). `j` is the journal read
/// from `updates\journal.json`. A file that can't be removed is reported as kept.
pub fn obsolete(updates: &Path, j: &Journal) -> Result<Report> {
    let mut r = Report::default();
    if j.phase != Phase::Done {
        r.skipped = Some("the last update hasn't finished healthy");
        return Ok(r);
    }
    if !j.paths_ok(updates) {
        r.skipped = Some("the journal names files outside AltHarbor's own places");
        return Ok(r);
    }
    if super::watchdog::running(updates) {
        r.skipped = Some("a watchdog is running");
        return Ok(r);
    }
    // Held to the end: neither folder can be renamed, removed or swapped for a link meanwhile.
    let (_root, staging) = match (held_folder(updates), held_folder(&updates.join("staging"))) {
        (Ok(Some(root)), Ok(staging)) => (root, staging),
        _ => {
            r.skipped = Some("the updates folder or its staging folder is a link or can't be checked");
            return Ok(r);
        }
    };
    let keep: Vec<_> = [&j.snapshot, &j.watchdog_exe].iter().filter_map(|p| p.file_name().map(|n| n.to_os_string())).collect();
    for entry in std::fs::read_dir(updates)? {
        let entry = entry?;
        let name = entry.file_name();
        let Some(text) = name.to_str() else { continue };
        // Not followed: a link or a folder with a matching name is never removed.
        let regular = std::fs::symlink_metadata(entry.path()).is_ok_and(|m| m.file_type().is_file());
        if !regular || keep.contains(&name) || !obsolete_name(text, j) {
            continue;
        }
        match std::fs::remove_file(entry.path()) {
            Ok(()) => r.removed.push(text.to_owned()),
            Err(_) => r.kept.push(text.to_owned()),
        }
    }
    // Downloads of the installed version or older (finished or `.partial`) can never be installed now.
    // No verified staging folder (it didn't exist): it is not read at all, even if one appears now.
    if staging.is_some()
        && let Ok(entries) = std::fs::read_dir(updates.join("staging"))
    {
        for entry in entries.flatten() {
            let name = entry.file_name();
            let Some(text) = name.to_str() else { continue };
            let regular = std::fs::symlink_metadata(entry.path()).is_ok_and(|m| m.file_type().is_file());
            if !regular || !superseded_download(text, j) {
                continue;
            }
            let shown = format!("staging/{text}");
            match std::fs::remove_file(entry.path()) {
                Ok(()) => r.removed.push(shown),
                Err(_) => r.kept.push(shown),
            }
        }
    }
    r.removed.sort();
    r.kept.sort();
    Ok(r)
}

/// `path` opened as itself, never through a link (`FILE_FLAG_OPEN_REPARSE_POINT`), and not shared
/// for delete, so while the handle is held it stays this folder. None: it doesn't exist. An error:
/// it is a link (symlink or junction), not a folder, or can't be opened.
fn held_folder(path: &Path) -> std::io::Result<Option<std::fs::File>> {
    use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
    use windows::Win32::Storage::FileSystem::{
        FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_LIST_DIRECTORY, FILE_READ_ATTRIBUTES, FILE_SHARE_READ,
        FILE_SHARE_WRITE,
    };
    let opened = std::fs::OpenOptions::new()
        .access_mode(FILE_LIST_DIRECTORY.0 | FILE_READ_ATTRIBUTES.0)
        .share_mode(FILE_SHARE_READ.0 | FILE_SHARE_WRITE.0)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS.0 | FILE_FLAG_OPEN_REPARSE_POINT.0)
        .open(path);
    let folder = match opened {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    let attrs = folder.metadata()?.file_attributes();
    if attrs & FILE_ATTRIBUTE_DIRECTORY.0 == 0 || attrs & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0 {
        return Err(std::io::Error::other("not a plain folder"));
    }
    Ok(Some(folder))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::update::channel::tests::tempfile_dir;
    use crate::update::swap::tests::setup;
    use std::fs::{OpenOptions, create_dir_all, write};
    use std::os::windows::fs::OpenOptionsExt;

    const OTHERS: &[&str] = &[
        "journal.json",
        "watchdog.lock",
        "watchdog.log",
        "update-token.bin",
        "notes.txt",
        "roalt.db.pre-backup",
        "roalt.db.pre-0.0.9.partial",
        "roalt.db.pre-0.0.9-wal",
        "watchdog-x.exe",
        "watchdog-0.0.9.exe.bak",
        "roalt.db.pre-0.3.0",
        "watchdog-0.3.0.exe",
        "roalt.db.pre-v0.0.1",
    ];

    /// In staging: a newer download (ready to install) and anything not named like a download stay.
    const STAGED_KEPT: &[&str] = &["altharbor-0.3.0-windows-x64.exe", "altharbor-0.3.0-windows-x64.exe.partial", "notes.txt", "altharbor-0.1.0-windows-x64.exe.bak"];
    /// Downloads of this version or older: superseded by the finished update.
    const STAGED_OLD: &[&str] = &["altharbor-0.1.5-windows-x64.exe", "altharbor-0.2.0-windows-x64.exe", "altharbor-0.1.9-windows-x64.exe.partial"];

    /// An updates folder after 0.1.0 -> 0.2.0 (setup's journal), with earlier sets and other files.
    fn folder(tag: &str, phase: Phase) -> (std::path::PathBuf, Journal) {
        let dir = tempfile_dir(tag);
        let (_, mut j) = setup(&dir);
        j.phase = phase;
        let u = dir.join("updates");
        for n in ["roalt.db.pre-0.2.0", "watchdog-0.1.0.exe", "roalt.db.pre-0.1.0", "roalt.db.pre-0.0.9", "watchdog-0.0.9.exe", "watchdog-0.0.8.exe"].iter().chain(OTHERS) {
            write(u.join(n), b"x").unwrap();
        }
        create_dir_all(u.join("staging")).unwrap();
        for n in STAGED_KEPT.iter().chain(STAGED_OLD) {
            write(u.join("staging").join(n), b"downloaded").unwrap();
        }
        // A folder named like an obsolete file is never removed.
        create_dir_all(u.join("roalt.db.pre-0.0.5")).unwrap();
        (dir, j)
    }

    fn names(dir: &Path) -> Vec<String> {
        let mut v: Vec<String> = std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
        v.sort();
        v
    }

    #[test]
    fn after_a_healthy_update_only_older_sets_go() {
        let (dir, j) = folder("cleanup-done", Phase::Done);
        let u = dir.join("updates");
        let r = obsolete(&u, &j).unwrap();
        assert_eq!(
            r.removed,
            vec![
                "roalt.db.pre-0.0.9",
                "roalt.db.pre-0.1.0",
                "staging/altharbor-0.1.5-windows-x64.exe",
                "staging/altharbor-0.1.9-windows-x64.exe.partial",
                "staging/altharbor-0.2.0-windows-x64.exe",
                "watchdog-0.0.8.exe",
                "watchdog-0.0.9.exe",
            ]
        );
        assert!(r.kept.is_empty() && r.skipped.is_none());
        let left = names(&u);
        for keep in ["roalt.db.pre-0.2.0", "watchdog-0.1.0.exe", "staging", "roalt.db.pre-0.0.5"].iter().chain(OTHERS) {
            assert!(left.iter().any(|n| n == keep), "{keep} kept");
        }
        let mut kept: Vec<_> = STAGED_KEPT.iter().map(|s| s.to_string()).collect();
        kept.sort();
        assert_eq!(names(&u.join("staging")), kept, "a newer download and other files in staging stay");
        // A second run changes nothing.
        assert_eq!(obsolete(&u, &j).unwrap(), Report::default());
        // The install folder and the database beside updates\ are never touched.
        assert!(j.exe.exists() && j.db.exists());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn pending_failed_or_interrupted_updates_keep_everything() {
        for phase in [Phase::Prepared, Phase::DbBackedUp, Phase::OldMoved, Phase::NewPlaced, Phase::Started, Phase::Healthy, Phase::RollingBack, Phase::RolledBack] {
            let (dir, j) = folder("cleanup-pending", phase);
            let u = dir.join("updates");
            let before = names(&u);
            let r = obsolete(&u, &j).unwrap();
            assert!(r.removed.is_empty() && r.skipped.is_some(), "{phase:?}");
            assert_eq!(names(&u), before, "{phase:?}");
            let _ = std::fs::remove_dir_all(dir);
        }
    }

    #[test]
    fn a_running_watchdog_or_foreign_paths_keep_everything() {
        let (dir, j) = folder("cleanup-watchdog", Phase::Done);
        let u = dir.join("updates");
        let before = names(&u);
        let held = OpenOptions::new().write(true).share_mode(0).open(u.join("watchdog.lock")).unwrap();
        assert_eq!(obsolete(&u, &j).unwrap().skipped, Some("a watchdog is running"));
        drop(held);
        let mut foreign = j.clone();
        foreign.snapshot = dir.join("elsewhere").join("roalt.db.pre-0.2.0");
        assert!(obsolete(&u, &foreign).unwrap().skipped.is_some());
        assert_eq!(names(&u), before);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A directory junction at `link` pointing to `target` (no admin rights needed).
    fn junction(link: &Path, target: &Path) {
        let ok = std::process::Command::new("cmd").args(["/c", "mklink", "/J"]).arg(link).arg(target).output().unwrap().status.success();
        assert!(ok, "mklink /J {} {}", link.display(), target.display());
    }

    #[test]
    fn a_redirected_staging_folder_stops_all_pruning() {
        let (dir, j) = folder("cleanup-junction-staging", Phase::Done);
        let u = dir.join("updates");
        // Somewhere else, a file named like a superseded download.
        let outside = dir.join("outside");
        create_dir_all(&outside).unwrap();
        write(outside.join("altharbor-0.1.5-windows-x64.exe"), b"not the updater's").unwrap();
        std::fs::remove_dir_all(u.join("staging")).unwrap();
        junction(&u.join("staging"), &outside);
        let before = names(&u);

        let r = obsolete(&u, &j).unwrap();
        let outside_left = names(&outside);
        let root_left = names(&u);
        std::fs::remove_dir(u.join("staging")).unwrap();
        let _ = std::fs::remove_dir_all(&dir);

        assert!(r.skipped.is_some(), "a linked staging folder is refused: {r:?}");
        assert!(r.removed.is_empty() && r.kept.is_empty(), "nothing was considered: {r:?}");
        assert_eq!(outside_left, vec!["altharbor-0.1.5-windows-x64.exe"], "the link's target is untouched");
        assert_eq!(root_left, before, "refused before any deletion: the root's obsolete files stay too");
    }

    #[test]
    fn a_missing_staging_folder_still_cleans_the_root() {
        let (dir, j) = folder("cleanup-no-staging", Phase::Done);
        let u = dir.join("updates");
        std::fs::remove_dir_all(u.join("staging")).unwrap();
        let r = obsolete(&u, &j).unwrap();
        let left = names(&u);
        let _ = std::fs::remove_dir_all(&dir);
        assert!(r.skipped.is_none(), "{r:?}");
        let gone = ["roalt.db.pre-0.0.9", "roalt.db.pre-0.1.0", "watchdog-0.0.8.exe", "watchdog-0.0.9.exe"];
        assert_eq!(r.removed, gone);
        assert!(gone.iter().all(|n| !left.iter().any(|l| l == n)), "removed from disk: {left:?}");
        for keep in ["roalt.db.pre-0.2.0", "watchdog-0.1.0.exe"].iter().chain(OTHERS) {
            assert!(left.iter().any(|n| n == keep), "{keep} kept");
        }
        assert!(!left.iter().any(|n| n == "staging"), "no staging folder was created");
    }

    #[test]
    fn a_staging_that_is_not_a_folder_stops_all_pruning() {
        let (dir, j) = folder("cleanup-staging-file", Phase::Done);
        let u = dir.join("updates");
        std::fs::remove_dir_all(u.join("staging")).unwrap();
        write(u.join("staging"), b"a file where the folder belongs").unwrap();
        let before = names(&u);
        let r = obsolete(&u, &j).unwrap();
        let after = names(&u);
        let _ = std::fs::remove_dir_all(&dir);
        assert!(r.skipped.is_some() && r.removed.is_empty() && r.kept.is_empty(), "{r:?}");
        assert_eq!(after, before, "nothing pruned");
    }

    #[test]
    fn a_redirected_updates_folder_stops_all_pruning() {
        let (dir, j) = folder("cleanup-junction-updates", Phase::Done);
        let u = dir.join("updates");
        let real = dir.join("real-updates");
        std::fs::rename(&u, &real).unwrap();
        junction(&u, &real);
        let before = (names(&real), names(&real.join("staging")));

        let r = obsolete(&u, &j).unwrap();
        let after = (names(&real), names(&real.join("staging")));
        std::fs::remove_dir(&u).unwrap();
        let _ = std::fs::remove_dir_all(&dir);

        assert!(r.skipped.is_some(), "a linked updates folder is refused: {r:?}");
        assert!(r.removed.is_empty() && r.kept.is_empty(), "nothing was considered: {r:?}");
        assert_eq!(after, before, "the link's target is untouched");
    }

    #[test]
    fn names_are_matched_exactly() {
        let (dir, j) = folder("cleanup-names", Phase::Done);
        for n in ["roalt.db.pre-0.1.0", "watchdog-0.0.9.exe"] {
            assert!(obsolete_name(n, &j), "{n}");
        }
        for n in ["roalt.db.pre-0.2.0", "watchdog-0.1.0.exe", "roalt.db.pre-0.3.0", "watchdog-0.2.0.exe", "roalt.db.pre-0.1.0.partial", "roalt.db.pre-0.1.0-wal", "roalt.db.pre-01.0.0", "Roalt.db.pre-0.1.0", "watchdog-0.0.9.EXE", "watchdog-0.0.9.exe.bak", "journal.json", "update-token.bin"] {
            assert!(!obsolete_name(n, &j), "{n}");
        }
        let _ = std::fs::remove_dir_all(dir);
    }
}

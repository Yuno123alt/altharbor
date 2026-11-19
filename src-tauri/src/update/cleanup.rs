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
//! - Everything else is kept: the journal, lock, log, token, staging (a downloaded update),
//!   `.partial` files, anything with another name or an unparseable version, folders, links, and
//!   files newer than the last update.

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
    r.removed.sort();
    r.kept.sort();
    Ok(r)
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
        write(u.join("staging").join("altharbor-0.3.0-windows-x64.exe"), b"downloaded").unwrap();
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
        assert_eq!(r.removed, vec!["roalt.db.pre-0.0.9", "roalt.db.pre-0.1.0", "watchdog-0.0.8.exe", "watchdog-0.0.9.exe"]);
        assert!(r.kept.is_empty() && r.skipped.is_none());
        let left = names(&u);
        for keep in ["roalt.db.pre-0.2.0", "watchdog-0.1.0.exe", "staging", "roalt.db.pre-0.0.5"].iter().chain(OTHERS) {
            assert!(left.iter().any(|n| n == keep), "{keep} kept");
        }
        assert!(u.join("staging").join("altharbor-0.3.0-windows-x64.exe").exists(), "a downloaded update stays");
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

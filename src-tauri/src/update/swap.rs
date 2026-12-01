//! The exe switch and its recovery, driven by a journal that is written and flushed before each
//! step, so any interruption can be undone (or, once health was confirmed, finished).
//!
//! Steps and who does them:
//! 1. `Prepared` (old app): copy of its own exe for the watchdog.
//! 2. `DbBackedUp` (old app): the database snapshot, under the hold; then it starts the watchdog
//!    and quits.
//! 3. `OldMoved` (watchdog): `altharbor.exe` → `altharbor.exe.old`.
//! 4. `NewPlaced` (watchdog): the staged file re-checked, copied beside the exe as `.new`, renamed
//!    to `altharbor.exe`.
//! 5. `Started` (watchdog): the new exe started in probation; health decides.
//! 6. `Healthy` → `Done`: `.old` deleted. Otherwise `RollingBack` → `RolledBack`.
//!
//! Recovery is decided from the journal and what is on disk, and is idempotent: running it again
//! changes nothing. Before health it always rolls back; after health it only finishes.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::fsx;
use crate::error::{AppError, Result};

pub const JOURNAL_FORMAT: &str = "altharbor-update-journal-v1";
pub const QUIT_BY_USER: &str = "quit-by-user";
const SNAPSHOT_MISSING: &str = "the database snapshot was missing or damaged, so the database was left as it was";

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
#[serde(rename_all = "kebab-case")]
pub enum Phase {
    Prepared,
    DbBackedUp,
    OldMoved,
    NewPlaced,
    Started,
    Healthy,
    Done,
    RollingBack,
    RolledBack,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Journal {
    pub format: String,
    pub run: String,
    pub phase: Phase,
    pub old_version: String,
    pub new_version: String,
    pub old_schema: i64,
    /// The installed `altharbor.exe`.
    pub exe: PathBuf,
    pub staged: PathBuf,
    pub staged_sha256: String,
    pub staged_size: u64,
    pub db: PathBuf,
    pub snapshot: PathBuf,
    pub watchdog_exe: PathBuf,
    pub old_pid: u32,
    pub new_pid: Option<u32>,
    /// Restore the snapshot when rolling back (fixed when the rollback starts).
    pub restore_db: bool,
    /// Why it rolled back, or `quit-by-user`.
    pub outcome: Option<String>,
    /// Installed as AltHarbor quit: the new version starts hidden and quits once healthy. Written
    /// only when set, so other journals stay readable by builds from before it (`deny_unknown_fields`).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub quiet: bool,
}

fn with_suffix(p: &Path, suffix: &str) -> PathBuf {
    let mut s = p.as_os_str().to_owned();
    s.push(suffix);
    PathBuf::from(s)
}

impl Journal {
    pub fn old_exe(&self) -> PathBuf {
        with_suffix(&self.exe, ".old")
    }
    pub fn new_exe(&self) -> PathBuf {
        with_suffix(&self.exe, ".new")
    }
    /// Every file the switch renames, copies or restores is where it belongs: the exe is an
    /// `altharbor.exe`, the database a `roalt.db`, and the staged file, snapshot and watchdog copy
    /// are inside `updates`. A journal naming anything else is never acted on.
    pub fn paths_ok(&self, updates: &Path) -> bool {
        let named = |p: &Path, n: &str| p.file_name().is_some_and(|f| f.eq_ignore_ascii_case(n));
        // Lexically, without `..`: the files may not exist yet, so nothing is resolved on disk.
        let plain = |p: &Path| p.is_absolute() && !p.components().any(|c| matches!(c, std::path::Component::ParentDir));
        let lower = |p: &Path| p.to_string_lossy().to_lowercase();
        let root = lower(updates);
        let inside = |p: &Path| plain(p) && lower(p).strip_prefix(&root).is_some_and(|rest| rest.starts_with(['\\', '/']) && rest.len() > 1);
        named(&self.exe, "altharbor.exe")
            && plain(&self.exe)
            && named(&self.db, "roalt.db")
            && plain(&self.db)
            && inside(&self.staged)
            && inside(&self.snapshot)
            && inside(&self.watchdog_exe)
    }

    pub fn finished(&self) -> bool {
        matches!(self.phase, Phase::Done | Phase::RolledBack)
    }
}

pub fn load(path: &Path) -> Result<Option<Journal>> {
    let bytes = match std::fs::read(path) {
        Ok(b) => b,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    let j: Journal = serde_json::from_slice(&bytes).map_err(|_| AppError::Invalid(tr!("AltHarbor's update record is damaged, so nothing was changed. Your current version keeps running.")))?;
    if j.format != JOURNAL_FORMAT {
        return Err(AppError::Invalid(tr!("AltHarbor's update record is damaged, so nothing was changed. Your current version keeps running.")));
    }
    Ok(Some(j))
}

/// Every disk operation of the switch, so tests can cut it at any one.
pub trait Fs {
    fn write_journal(&self, path: &Path, j: &Journal) -> Result<()>;
    fn rename(&self, from: &Path, to: &Path) -> Result<()>;
    fn copy(&self, from: &Path, to: &Path) -> Result<()>;
    fn remove(&self, p: &Path) -> Result<()>;
    fn exists(&self, p: &Path) -> bool;
    /// The staged file is still exactly what was verified (size, SHA-256, identity).
    fn staged_ok(&self, j: &Journal) -> Result<()>;
    /// The snapshot opens with the database's key and passes its checks.
    fn snapshot_ok(&self, snapshot: &Path, db: &Path) -> bool;
    fn restore_db(&self, snapshot: &Path, db: &Path) -> Result<()>;
}

pub struct RealFs;

impl Fs for RealFs {
    fn write_journal(&self, path: &Path, j: &Journal) -> Result<()> {
        fsx::write_through(path, &serde_json::to_vec_pretty(j).map_err(|e| AppError::Internal(e.to_string()))?)
    }
    fn rename(&self, from: &Path, to: &Path) -> Result<()> {
        fsx::rename_replace(from, to)
    }
    fn copy(&self, from: &Path, to: &Path) -> Result<()> {
        fsx::copy_flushed(from, to)
    }
    fn remove(&self, p: &Path) -> Result<()> {
        fsx::remove_if_exists(p)
    }
    fn exists(&self, p: &Path) -> bool {
        p.exists()
    }
    fn staged_ok(&self, j: &Journal) -> Result<()> {
        let bytes = std::fs::read(&j.staged)?;
        let want = super::crypto::unhex::<32>(&j.staged_sha256).ok_or(AppError::Crypto)?;
        if bytes.len() as u64 != j.staged_size || !super::crypto::ct_eq(&super::crypto::sha256(&bytes), &want) {
            return Err(AppError::Invalid(tr!("The downloaded update didn't match its signed release information. It was deleted and nothing was installed.")));
        }
        super::identity::check(&bytes, &j.new_version)
    }
    fn snapshot_ok(&self, snapshot: &Path, db: &Path) -> bool {
        crate::storage::cipher::read_key(db).and_then(|key| super::snapshot::check(snapshot, &key)).is_ok()
    }
    fn restore_db(&self, snapshot: &Path, db: &Path) -> Result<()> {
        super::snapshot::restore(snapshot, db).map(drop)
    }
}

fn set(jpath: &Path, j: &mut Journal, phase: Phase, fs: &dyn Fs) -> Result<()> {
    j.phase = phase;
    fs.write_journal(jpath, j)
}

/// Step 1 and 2, in the old app: the watchdog's exe copy, then `snapshot` (which must take the
/// database snapshot under the hold) .
pub fn prepare(jpath: &Path, j: &mut Journal, fs: &dyn Fs, snapshot: &mut dyn FnMut() -> Result<()>) -> Result<()> {
    set(jpath, j, Phase::Prepared, fs)?;
    fs.copy(&j.exe, &j.watchdog_exe)?;
    snapshot()?;
    set(jpath, j, Phase::DbBackedUp, fs)
}

/// Steps 3 and 4, in the watchdog.
pub fn switch(jpath: &Path, j: &mut Journal, fs: &dyn Fs) -> Result<()> {
    set(jpath, j, Phase::OldMoved, fs)?;
    fs.rename(&j.exe, &j.old_exe())?;
    fs.staged_ok(j)?;
    fs.copy(&j.staged, &j.new_exe())?;
    set(jpath, j, Phase::NewPlaced, fs)?;
    fs.rename(&j.new_exe(), &j.exe)
}

/// Step 6 after confirmed health: the old exe and the staged file go.
pub fn finish(jpath: &Path, j: &mut Journal, fs: &dyn Fs) -> Result<()> {
    if j.phase != Phase::Healthy && j.phase != Phase::Done {
        return Err(AppError::Internal("finish before health".into()));
    }
    set(jpath, j, Phase::Healthy, fs)?;
    fs.remove(&j.old_exe())?;
    fs.remove(&j.new_exe())?;
    fs.remove(&j.staged)?;
    set(jpath, j, Phase::Done, fs)
}

/// Back to the old version: its exe (from `.old` when the switch moved it) and, when the new one
/// may have run, the database snapshot. Never after health. Idempotent.
pub fn rollback(jpath: &Path, j: &mut Journal, fs: &dyn Fs, why: &str) -> Result<()> {
    match j.phase {
        Phase::Healthy | Phase::Done => return Err(AppError::Internal("no rollback after confirmed health".into())),
        Phase::RolledBack => return Ok(()),
        Phase::RollingBack => {}
        p => {
            j.restore_db = p >= Phase::NewPlaced;
            j.outcome.get_or_insert_with(|| why.to_owned());
            set(jpath, j, Phase::RollingBack, fs)?;
        }
    }
    if fs.exists(&j.old_exe()) {
        fs.rename(&j.old_exe(), &j.exe)?;
    }
    fs.remove(&j.new_exe())?;
    if j.restore_db {
        // Never a missing or damaged snapshot over the database: the rollback ends without it.
        if fs.exists(&j.snapshot) && fs.snapshot_ok(&j.snapshot, &j.db) {
            fs.restore_db(&j.snapshot, &j.db)?;
        } else if !j.outcome.as_deref().unwrap_or_default().contains(SNAPSHOT_MISSING) {
            // Said, not hidden: the old version may refuse a database the new one migrated.
            j.outcome = Some(format!("{}; {SNAPSHOT_MISSING}", j.outcome.as_deref().unwrap_or("rolled back")));
        }
    }
    set(jpath, j, Phase::RolledBack, fs)
}

/// What a normal start does about an unfinished switch, before anything else.
#[derive(Debug, PartialEq)]
pub enum OnStart {
    Nothing,
    /// Health was confirmed: only the clean-up is left.
    Finish,
    /// The exe was never touched (steps 1–2), so this is the old version: it undoes them itself.
    RollbackHere,
    /// The old version's watchdog copy decides (`--recover`).
    HandToWatchdog,
    /// The switch is unfinished and the watchdog copy is gone: nothing is guessed.
    WatchdogMissing,
}

pub fn on_start(j: &Journal, fs: &dyn Fs) -> OnStart {
    match j.phase {
        Phase::Done | Phase::RolledBack => OnStart::Nothing,
        Phase::Healthy => OnStart::Finish,
        Phase::Prepared | Phase::DbBackedUp => OnStart::RollbackHere,
        // A rollback of steps 1–2 that was cut off: the exe was never moved, so still this one.
        Phase::RollingBack if !j.restore_db && !fs.exists(&j.old_exe()) => OnStart::RollbackHere,
        _ if fs.exists(&j.watchdog_exe) => OnStart::HandToWatchdog,
        _ => OnStart::WatchdogMissing,
    }
}

/// What the watchdog does when started with `--recover`.
#[derive(Debug, PartialEq)]
pub enum Recover {
    Nothing,
    Finish,
    /// The new version was closed during start-up: start it again under supervision.
    Supervise,
    Rollback,
}

pub fn recover_action(j: &Journal) -> Recover {
    match j.phase {
        Phase::Done | Phase::RolledBack => Recover::Nothing,
        Phase::Healthy => Recover::Finish,
        Phase::Started if j.outcome.as_deref() == Some(QUIT_BY_USER) => Recover::Supervise,
        _ => Recover::Rollback,
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::update::channel::tests::tempfile_dir;
    use std::cell::Cell;
    use std::collections::BTreeMap;

    /// `RealFs` on fake files, cut at operation number `cut` (counting from 0): that operation and
    /// everything after it doesn't happen, as if the power went out just before it.
    pub struct CutFs {
        pub cut: Option<usize>,
        pub done: Cell<usize>,
    }

    #[derive(Debug)]
    struct Cut;

    impl CutFs {
        fn go(&self) -> Result<()> {
            let n = self.done.get();
            if self.cut.is_some_and(|c| n >= c) {
                return Err(AppError::Internal(format!("{Cut:?}")));
            }
            self.done.set(n + 1);
            Ok(())
        }
    }

    impl Fs for CutFs {
        fn write_journal(&self, path: &Path, j: &Journal) -> Result<()> {
            self.go()?;
            RealFs.write_journal(path, j)
        }
        fn rename(&self, from: &Path, to: &Path) -> Result<()> {
            self.go()?;
            RealFs.rename(from, to)
        }
        fn copy(&self, from: &Path, to: &Path) -> Result<()> {
            self.go()?;
            RealFs.copy(from, to)
        }
        fn remove(&self, p: &Path) -> Result<()> {
            self.go()?;
            RealFs.remove(p)
        }
        fn exists(&self, p: &Path) -> bool {
            p.exists()
        }
        fn staged_ok(&self, j: &Journal) -> Result<()> {
            let bytes = std::fs::read(&j.staged)?;
            if crate::update::crypto::hex(&crate::update::crypto::sha256(&bytes)) != j.staged_sha256 {
                return Err(AppError::Invalid("staged file changed".into()));
            }
            Ok(())
        }
        fn snapshot_ok(&self, snapshot: &Path, _db: &Path) -> bool {
            std::fs::read(snapshot).is_ok_and(|b| b.starts_with(b"DB "))
        }
        fn restore_db(&self, snapshot: &Path, db: &Path) -> Result<()> {
            self.go()?;
            RealFs.copy(snapshot, db)
        }
    }

    pub const OLD: &[u8] = b"OLD EXE";
    pub const NEW: &[u8] = b"NEW EXE";
    const DB_OLD: &[u8] = b"DB at schema 9";
    const DB_NEW: &[u8] = b"DB migrated to 10";

    pub fn setup(dir: &Path) -> (PathBuf, Journal) {
        let install = dir.join("Programs").join("AltHarbor");
        let updates = dir.join("updates");
        std::fs::create_dir_all(&install).unwrap();
        std::fs::create_dir_all(&updates).unwrap();
        std::fs::write(install.join("altharbor.exe"), OLD).unwrap();
        std::fs::write(updates.join("altharbor-0.2.0-windows-x64.exe"), NEW).unwrap();
        std::fs::write(dir.join("roalt.db"), DB_OLD).unwrap();
        let j = Journal {
            format: JOURNAL_FORMAT.into(),
            run: "run-1".into(),
            phase: Phase::Prepared,
            old_version: "0.1.0".into(),
            new_version: "0.2.0".into(),
            old_schema: 9,
            exe: install.join("altharbor.exe"),
            staged: updates.join("altharbor-0.2.0-windows-x64.exe"),
            staged_sha256: crate::update::crypto::hex(&crate::update::crypto::sha256(NEW)),
            staged_size: NEW.len() as u64,
            db: dir.join("roalt.db"),
            snapshot: updates.join("roalt.db.pre-0.2.0"),
            watchdog_exe: updates.join("watchdog-0.1.0.exe"),
            old_pid: 1,
            new_pid: None,
            restore_db: false,
            outcome: None,
            quiet: false,
        };
        (updates.join("journal.json"), j)
    }

    /// The whole forward run as the old app and the watchdog do it; `healthy` decides the end.
    fn forward(jpath: &Path, j: &mut Journal, fs: &dyn Fs, healthy: bool) -> Result<()> {
        let (db, snap) = (j.db.clone(), j.snapshot.clone());
        prepare(jpath, j, fs, &mut || fs.copy(&db, &snap))?;
        switch(jpath, j, fs)?;
        j.new_pid = Some(2);
        set(jpath, j, Phase::Started, fs)?;
        // The new version migrates the database as it starts.
        fs.copy(&db.with_extension("migrated"), &db)?;
        if healthy {
            set(jpath, j, Phase::Healthy, fs)?;
            finish(jpath, j, fs)
        } else {
            rollback(jpath, j, fs, "exited with code 3")
        }
    }

    /// What happens at the next start, with the watchdog's `--recover` where the start hands over.
    fn recover(jpath: &Path, fs: &dyn Fs) -> Result<()> {
        let Some(mut j) = load(jpath)? else { return Ok(()) };
        match on_start(&j, fs) {
            OnStart::Nothing => Ok(()),
            OnStart::Finish => finish(jpath, &mut j, fs),
            OnStart::RollbackHere => rollback(jpath, &mut j, fs, "interrupted"),
            OnStart::HandToWatchdog => match recover_action(&j) {
                Recover::Nothing => Ok(()),
                Recover::Finish => finish(jpath, &mut j, fs),
                Recover::Rollback => rollback(jpath, &mut j, fs, "interrupted"),
                Recover::Supervise => panic!("not in this matrix"),
            },
            OnStart::WatchdogMissing => panic!("the watchdog copy is made before anything is moved"),
        }
    }

    fn listing(dir: &Path) -> BTreeMap<String, Vec<u8>> {
        let mut out = BTreeMap::new();
        for e in walk(dir) {
            out.insert(e.strip_prefix(dir).unwrap().display().to_string(), std::fs::read(&e).unwrap());
        }
        out
    }

    fn walk(d: &Path) -> Vec<PathBuf> {
        std::fs::read_dir(d).unwrap().flatten().flat_map(|e| if e.path().is_dir() { walk(&e.path()) } else { vec![e.path()] }).collect()
    }

    /// The invariants after recovery: one exe, byte-identical to the old or the new one; the
    /// database matches it; no temp files; the journal finished.
    fn check_invariants(dir: &Path, jpath: &Path, j0: &Journal, label: &str) -> &'static str {
        let exe = std::fs::read(&j0.exe).unwrap_or_else(|_| panic!("{label}: no altharbor.exe"));
        assert!(exe == OLD || exe == NEW, "{label}: exe is neither old nor new");
        let db = std::fs::read(&j0.db).unwrap();
        for f in walk(dir) {
            let name = f.file_name().unwrap().to_string_lossy().into_owned();
            assert!(!name.ends_with(".new") && !name.contains("partial") && !name.contains("tmp-write") && !name.ends_with(".old"), "{label}: left {name}");
        }
        match load(jpath).unwrap() {
            None => {
                assert_eq!((exe.as_slice(), db.as_slice()), (OLD, DB_OLD), "{label}: no journal, nothing changed");
                "untouched"
            }
            Some(j) if j.phase == Phase::Done => {
                assert_eq!((exe.as_slice(), db.as_slice()), (NEW, DB_NEW), "{label}: done = new exe, migrated db");
                "done"
            }
            Some(j) if j.phase == Phase::RolledBack => {
                assert_eq!((exe.as_slice(), db.as_slice()), (OLD, DB_OLD), "{label}: rolled back = old exe, old db");
                "rolled-back"
            }
            Some(j) => panic!("{label}: journal left at {:?}", j.phase),
        }
    }

    /// Cuts the forward run at every operation, then cuts the recovery at every operation too,
    /// then recovers once more and checks the invariants; a further recovery must change nothing.
    #[test]
    fn interruption_matrix() {
        let mut outcomes: BTreeMap<&str, usize> = BTreeMap::new();
        let mut cases = 0;
        for healthy in [true, false] {
            // How many operations a full run has.
            let total = {
                let dir = tempfile_dir("matrix-count");
                let (jpath, mut j) = setup(&dir);
                std::fs::write(j.db.with_extension("migrated"), DB_NEW).unwrap();
                let fs = CutFs { cut: None, done: Cell::new(0) };
                forward(&jpath, &mut j, &fs, healthy).unwrap();
                let _ = std::fs::remove_dir_all(dir);
                fs.done.get()
            };
            for cut in 0..=total {
                for rcut in [None, Some(0), Some(1), Some(2), Some(3), Some(5)] {
                    let dir = tempfile_dir("matrix");
                    let (jpath, mut j) = setup(&dir);
                    let j0 = j.clone();
                    std::fs::write(j.db.with_extension("migrated"), DB_NEW).unwrap();
                    let fs = CutFs { cut: Some(cut), done: Cell::new(0) };
                    let _ = forward(&jpath, &mut j, &fs, healthy);
                    // The new version, if it ran, is gone; a first recovery may be cut as well.
                    let _ = recover(&jpath, &CutFs { cut: rcut, done: Cell::new(0) });
                    recover(&jpath, &CutFs { cut: None, done: Cell::new(0) }).unwrap();
                    let _ = std::fs::remove_file(j.db.with_extension("migrated"));
                    let label = format!("healthy={healthy} cut={cut} recovery-cut={rcut:?}");
                    let o = check_invariants(&dir, &jpath, &j0, &label);
                    let before = listing(&dir);
                    recover(&jpath, &CutFs { cut: None, done: Cell::new(0) }).unwrap();
                    assert_eq!(listing(&dir), before, "{label}: a second recovery changed something");
                    *outcomes.entry(o).or_default() += 1;
                    cases += 1;
                    let _ = std::fs::remove_dir_all(dir);
                }
            }
            println!("healthy={healthy}: {total} operations, each cut");
        }
        println!("outcomes: {outcomes:?} over {cases} cases");
        assert!(outcomes.get("done").is_some_and(|&n| n > 0) && outcomes.get("rolled-back").is_some_and(|&n| n > 0));
        println!("INTERRUPTION-MATRIX-OK");
    }

    #[test]
    fn a_journal_naming_other_files_is_refused() {
        let dir = tempfile_dir("swap-paths");
        let (_, j) = setup(&dir);
        let updates = dir.join("updates");
        assert!(j.paths_ok(&updates), "positive control");
        let outside = dir.join("Documents");
        std::fs::create_dir_all(&outside).unwrap();
        let cases: Vec<(&str, Journal)> = vec![
            ("exe name", Journal { exe: outside.join("notes.txt"), ..j.clone() }),
            ("db name", Journal { db: outside.join("important.db"), ..j.clone() }),
            ("snapshot outside", Journal { snapshot: outside.join("roalt.db.pre-0.2.0"), ..j.clone() }),
            ("staged outside", Journal { staged: outside.join("altharbor-0.2.0-windows-x64.exe"), ..j.clone() }),
            ("watchdog outside", Journal { watchdog_exe: outside.join("watchdog-0.1.0.exe"), ..j.clone() }),
            ("climbing out", Journal { snapshot: updates.join("..").join("Documents").join("x"), ..j.clone() }),
        ];
        for (what, bad) in cases {
            assert!(!bad.paths_ok(&updates), "{what}");
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Review finding: a rollback that can't restore the database says so.
    #[test]
    fn a_missing_snapshot_is_recorded_in_the_outcome() {
        let dir = tempfile_dir("swap-nosnap");
        let (jpath, mut j) = setup(&dir);
        let fs = CutFs { cut: None, done: Cell::new(0) };
        let (db, snap) = (j.db.clone(), j.snapshot.clone());
        prepare(&jpath, &mut j, &fs, &mut || fs.copy(&db, &snap)).unwrap();
        switch(&jpath, &mut j, &fs).unwrap();
        std::fs::remove_file(&j.snapshot).unwrap();
        rollback(&jpath, &mut j, &fs, "exited").unwrap();
        let outcome = load(&jpath).unwrap().unwrap().outcome.unwrap();
        assert!(outcome.contains("database snapshot was missing"), "{outcome}");
        assert_eq!(std::fs::read(&j.exe).unwrap(), OLD, "the exe still goes back");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Stage 4: a damaged snapshot is never put over the database, and the rollback still ends.
    /// Before, the restore failed at `RollingBack` every time, so each start handed it back to
    /// the watchdog, which restarted the old version, which handed it back again.
    #[test]
    fn a_damaged_snapshot_is_never_restored_and_the_rollback_ends() {
        let dir = tempfile_dir("swap-badsnap");
        let (jpath, mut j) = setup(&dir);
        let fs = CutFs { cut: None, done: Cell::new(0) };
        let (db, snap) = (j.db.clone(), j.snapshot.clone());
        prepare(&jpath, &mut j, &fs, &mut || fs.copy(&db, &snap)).unwrap();
        switch(&jpath, &mut j, &fs).unwrap();
        std::fs::write(&j.db, DB_NEW).unwrap();
        std::fs::write(&j.snapshot, b"torn page, not a database").unwrap();
        rollback(&jpath, &mut j, &fs, "exited").unwrap();
        let back = load(&jpath).unwrap().unwrap();
        assert_eq!(back.phase, Phase::RolledBack);
        let outcome = back.outcome.clone().unwrap();
        assert!(outcome.contains("snapshot was missing or damaged"), "{outcome}");
        assert_eq!(std::fs::read(&j.db).unwrap(), DB_NEW, "the database is left as it was");
        assert_eq!(std::fs::read(&j.exe).unwrap(), OLD, "the exe still goes back");
        assert_eq!(on_start(&back, &fs), OnStart::Nothing, "nothing more to recover");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_staged_file_changed_while_waiting_is_never_placed() {
        let dir = tempfile_dir("swap-tamper");
        let (jpath, mut j) = setup(&dir);
        let fs = CutFs { cut: None, done: Cell::new(0) };
        let (db, snap) = (j.db.clone(), j.snapshot.clone());
        prepare(&jpath, &mut j, &fs, &mut || fs.copy(&db, &snap)).unwrap();
        std::fs::write(&j.staged, b"SWAPPED").unwrap();
        assert!(switch(&jpath, &mut j, &fs).is_err());
        rollback(&jpath, &mut j, &fs, "staged file changed").unwrap();
        assert_eq!(std::fs::read(&j.exe).unwrap(), OLD);
        assert_eq!(load(&jpath).unwrap().unwrap().outcome.as_deref(), Some("staged file changed"));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_damaged_journal_changes_nothing() {
        let dir = tempfile_dir("swap-corrupt");
        let (jpath, mut j) = setup(&dir);
        let fs = CutFs { cut: None, done: Cell::new(0) };
        let (db, snap) = (j.db.clone(), j.snapshot.clone());
        prepare(&jpath, &mut j, &fs, &mut || fs.copy(&db, &snap)).unwrap();
        switch(&jpath, &mut j, &fs).unwrap();
        let full = std::fs::read(&jpath).unwrap();
        for damaged in [&full[..full.len() / 2], b"" as &[u8], b"{\"format\":\"something-else\"}"] {
            std::fs::write(&jpath, damaged).unwrap();
            let before = listing(&dir);
            assert!(load(&jpath).is_err(), "refused, not guessed");
            assert_eq!(listing(&dir), before, "nothing touched");
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn no_rollback_after_health_and_quit_by_user_is_supervised_again() {
        let dir = tempfile_dir("swap-health");
        let (jpath, mut j) = setup(&dir);
        j.phase = Phase::Healthy;
        assert!(rollback(&jpath, &mut j, &RealFs, "late").is_err());
        j.phase = Phase::Started;
        j.outcome = Some(QUIT_BY_USER.into());
        assert_eq!(recover_action(&j), Recover::Supervise);
        j.outcome = None;
        assert_eq!(recover_action(&j), Recover::Rollback);
        std::fs::remove_file(&j.watchdog_exe).ok();
        assert_eq!(on_start(&j, &RealFs), OnStart::WatchdogMissing);
        j.phase = Phase::DbBackedUp;
        assert_eq!(on_start(&j, &RealFs), OnStart::RollbackHere);
        let _ = std::fs::remove_dir_all(dir);
    }
}

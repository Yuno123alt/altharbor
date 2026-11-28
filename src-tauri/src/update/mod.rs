//! AltHarbor's private updates (stage 2: backend and watchdog). `self_update` is the app-facing
//! state machine and commands; this module holds the parts:
//!
//! - `manifest`: the signed release manifest, verified before anything downloads;
//! - `channel`: the private GitHub releases repository, the DPAPI-stored token, streaming download;
//! - `identity`: the downloaded exe's own version resource;
//! - `snapshot`: the database snapshot (SQLite backup API) and its verified restore;
//! - `swap` + `fsx`: the journaled exe switch and its recovery;
//! - `watchdog` / `probation` / `protocol`: the old version supervising the new one over
//!   authenticated messages;
//! - `hold`: nothing saved or launched between the snapshot and confirmed health.

pub mod channel;
pub mod cleanup;
pub mod crypto;
pub mod fsx;
pub mod hold;
pub mod identity;
pub mod manifest;
pub mod probation;
pub mod protocol;
pub mod snapshot;
pub mod swap;
pub mod watchdog;

use std::path::PathBuf;
use std::sync::OnceLock;

/// `%LOCALAPPDATA%\AltHarbor\updates`: the journal, the staged download, the snapshot and the
/// watchdog's exe copy. Not the data folder (which can be moved): the switch must find it first.
/// A test run (`ROALT_DATA_DIR`) uses `<its data folder>\updates` instead; the watchdog inherits
/// the environment, so it finds the same folder.
pub fn updates_dir() -> PathBuf {
    crate::test_dir().unwrap_or_else(crate::default_dir).join("updates")
}

pub fn journal_path() -> PathBuf {
    updates_dir().join("journal.json")
}

/// Standard base64 with `=` padding (surrounding whitespace ignored); None when malformed.
pub fn base64(text: &str) -> Option<Vec<u8>> {
    let s = text.trim().as_bytes();
    if !s.len().is_multiple_of(4) {
        return None;
    }
    let val = |c: u8| match c {
        b'A'..=b'Z' => Some(c - b'A'),
        b'a'..=b'z' => Some(c - b'a' + 26),
        b'0'..=b'9' => Some(c - b'0' + 52),
        b'+' => Some(62),
        b'/' => Some(63),
        _ => None,
    };
    let mut out = Vec::with_capacity(s.len() / 4 * 3);
    let last = s.len() / 4;
    for (i, chunk) in s.chunks(4).enumerate() {
        let pad = chunk.iter().rev().take_while(|&&c| c == b'=').count();
        if pad > 2 || (pad > 0 && i + 1 != last) {
            return None;
        }
        let mut n = 0u32;
        for &c in &chunk[..4 - pad] {
            n = n << 6 | u32::from(val(c)?);
        }
        n <<= 6 * pad as u32;
        out.extend_from_slice(&n.to_be_bytes()[1..4 - pad]);
    }
    Some(out)
}

#[cfg(test)]
pub fn base64_encode(b: &[u8]) -> String {
    const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for c in b.chunks(3) {
        let n = (u32::from(c[0]) << 16) | (u32::from(*c.get(1).unwrap_or(&0)) << 8) | u32::from(*c.get(2).unwrap_or(&0));
        for i in 0..4 {
            if i <= c.len() {
                out.push(A[(n >> (18 - 6 * i) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// What the start-up check found, said in the log once logging is up.
static START_NOTE: OnceLock<String> = OnceLock::new();

pub fn start_note() -> Option<&'static str> {
    START_NOTE.get().map(String::as_str)
}

/// What the start-up cleanup of obsolete updater files did, said in the log once logging is up.
static CLEANUP_NOTE: OnceLock<String> = OnceLock::new();

pub fn cleanup_note() -> Option<&'static str> {
    CLEANUP_NOTE.get().map(String::as_str)
}

/// After a healthy, finished update: obsolete recovery files go (`cleanup` has the policy). Never
/// fails start-up; what happened is only logged.
fn tidy(j: &swap::Journal) {
    let said = match cleanup::obsolete(&updates_dir(), j) {
        Ok(r) if r.removed.is_empty() && r.kept.is_empty() => match r.skipped {
            Some(why) => format!("obsolete updater files left as they are: {why}"),
            None => return,
        },
        Ok(r) => format!("obsolete updater files removed: {:?}; could not remove: {:?}", r.removed, r.kept),
        Err(e) => format!("obsolete updater files left as they are: {e}"),
    };
    let _ = CLEANUP_NOTE.set(said);
}

/// Run by a normal start (not the watchdog, not probation) before the data folder is opened: an
/// unfinished switch is finished (after confirmed health), undone here (when the exe was never
/// touched, so this is the old version), or handed to the old version's watchdog copy, and this
/// process then exits. Returns a message for `fatal` when the switch can't be resolved safely.
/// Waits while a watchdog works on the unfinished update `j`, re-reading it; false when the
/// watchdog is still at it after `limit` (the caller then gives up and touches nothing).
fn wait_out_watchdog(
    j: &mut swap::Journal,
    running: impl Fn() -> bool,
    reload: impl Fn() -> Option<swap::Journal>,
    limit: std::time::Duration,
    poll: std::time::Duration,
) -> bool {
    let started = std::time::Instant::now();
    while running() && !j.finished() {
        if started.elapsed() > limit {
            return false;
        }
        std::thread::sleep(poll);
        if let Some(now) = reload() {
            *j = now;
        }
    }
    true
}

pub fn on_normal_start() -> Option<String> {
    use swap::{OnStart, RealFs};
    let jpath = journal_path();
    let mut j = match swap::load(&jpath) {
        Ok(Some(j)) => j,
        Ok(None) => return None,
        Err(e) => {
            let _ = START_NOTE.set(format!("update journal unreadable, left as it is: {e}"));
            return None;
        }
    };
    let note = |s: String| {
        let _ = START_NOTE.set(s);
    };
    // A watchdog still at work decides; this start waits for it rather than racing it.
    let (limit, poll) = (std::time::Duration::from_secs(60), std::time::Duration::from_millis(250));
    if !wait_out_watchdog(&mut j, || watchdog::running(&updates_dir()), || swap::load(&jpath).ok().flatten(), limit, poll) {
        return Some(tr!("AltHarbor is still finishing an update. Start it again in a minute."));
    }
    if !j.paths_ok(&updates_dir()) {
        note("update journal names files outside AltHarbor's own places; left as it is".into());
        return None;
    }
    match swap::on_start(&j, &RealFs) {
        OnStart::Nothing => {
            tidy(&j);
            None
        }
        OnStart::Finish => {
            match swap::finish(&jpath, &mut j, &RealFs) {
                Ok(()) => {
                    note(format!("update to {} finished at start", j.new_version));
                    tidy(&j);
                }
                Err(e) => note(format!("update clean-up at start failed: {e}")),
            }
            None
        }
        OnStart::RollbackHere => {
            match swap::rollback(&jpath, &mut j, &RealFs, "interrupted before the switch") {
                Ok(()) => note(format!("unfinished update to {} undone at start", j.new_version)),
                Err(e) => note(format!("undoing an unfinished update failed: {e}")),
            }
            None
        }
        OnStart::HandToWatchdog => {
            let started = std::process::Command::new(&j.watchdog_exe).arg(watchdog::ARG).arg(&jpath).arg(watchdog::RECOVER).spawn();
            match started {
                Ok(_) => std::process::exit(0),
                Err(e) => Some(tr!(
                    "An AltHarbor update didn't finish and its recovery couldn't start ({why}). Rename {old} back to {exe} to return to the previous version.",
                    why = e,
                    old = j.old_exe().display(),
                    exe = j.exe.display()
                )),
            }
        }
        OnStart::WatchdogMissing => Some(tr!(
            "An AltHarbor update didn't finish and its recovery copy is missing. Rename {old} back to {exe} to return to the previous version.",
            old = j.old_exe().display(),
            exe = j.exe.display()
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    const PROBE: &str = "ALTHARBOR_TEST_UPDATES_PROBE";

    /// Run by `audit_updates_dir_follows_the_test_data_folder` in a child process with its own
    /// environment (this process's environment is shared by every test thread).
    #[test]
    #[ignore = "child process of audit_updates_dir_follows_the_test_data_folder"]
    fn updates_dir_probe() {
        if std::env::var_os(PROBE).is_some() {
            println!("UPDATES={}", updates_dir().display());
            println!("JOURNAL={}", journal_path().display());
        }
    }

    /// The updates folder and journal a fresh AltHarbor process would use with this environment.
    fn probe(local: &std::path::Path, test_dir: Option<&std::path::Path>) -> (PathBuf, PathBuf) {
        let mut c = std::process::Command::new(std::env::current_exe().unwrap());
        c.args(["--exact", "update::tests::updates_dir_probe", "--ignored", "--nocapture", "--test-threads=1"]).env(PROBE, "1").env("LOCALAPPDATA", local);
        match test_dir {
            Some(d) => c.env("ROALT_DATA_DIR", d),
            None => c.env_remove("ROALT_DATA_DIR"),
        };
        let out = String::from_utf8(c.output().unwrap().stdout).unwrap();
        let field = |k: &str| PathBuf::from(out.lines().find_map(|l| l.split_once(k).map(|(_, v)| v)).unwrap_or_else(|| panic!("no {k} in {out}")).trim());
        (field("UPDATES="), field("JOURNAL="))
    }

    /// Audit (2026-11-17): a test run (`ROALT_DATA_DIR`) used the real `%LOCALAPPDATA%\AltHarbor\updates`
    /// (its update token, journal and recovery files). It now keeps them in its own data folder. A
    /// normal install keeps `%LOCALAPPDATA%\AltHarbor\updates`, also after its data folder was moved.
    #[test]
    fn audit_updates_dir_follows_the_test_data_folder() {
        let dir = channel::tests::tempfile_dir("updates-dir");
        let local = dir.join("local");
        let test = dir.join("test-run");
        let (updates, journal) = probe(&local, Some(&test));
        assert_eq!(updates, test.join("updates"), "a test run keeps its updates in its own data folder");
        assert_eq!(journal, test.join("updates").join("journal.json"));

        // Normal install whose data folder was moved elsewhere: the updates folder stays put.
        let moved = dir.join("moved");
        std::fs::create_dir_all(local.join("AltHarbor")).unwrap();
        std::fs::create_dir_all(&moved).unwrap();
        std::fs::write(moved.join("roalt.db"), b"").unwrap();
        std::fs::write(local.join("AltHarbor").join("location.json"), serde_json::json!({ "dataDir": moved }).to_string()).unwrap();
        let (updates, journal) = probe(&local, None);
        assert_eq!(updates, local.join("AltHarbor").join("updates"), "a normal install keeps its update folder");
        assert_eq!(journal, local.join("AltHarbor").join("updates").join("journal.json"));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Stage 4: a normal start never races a watchdog. While one runs on an unfinished update it
    /// waits, and when the wait runs out it gives up (`on_normal_start` returns before it reads
    /// what to do), so it never starts a second recovery.
    #[test]
    fn a_normal_start_waits_out_a_watchdog_or_gives_up() {
        let dir = channel::tests::tempfile_dir("start-waits");
        let (_, mut j) = swap::tests::setup(&dir);
        j.phase = swap::Phase::Started;
        let unfinished = j.clone();
        let (limit, poll) = (Duration::from_millis(150), Duration::from_millis(10));
        let t = std::time::Instant::now();
        assert!(!wait_out_watchdog(&mut j, || true, || Some(unfinished.clone()), limit, poll), "still at it: give up");
        assert!(t.elapsed() >= limit, "waited the full limit first");
        let mut done = unfinished.clone();
        done.phase = swap::Phase::RolledBack;
        assert!(wait_out_watchdog(&mut j, || true, || Some(done.clone()), limit, poll), "the watchdog finished it");
        assert_eq!(j.phase, swap::Phase::RolledBack, "and this start sees its result");
        let mut j2 = unfinished.clone();
        assert!(wait_out_watchdog(&mut j2, || false, || None, limit, poll), "no watchdog: go ahead");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn base64_round_trips() {
        for b in [&b""[..], b"a", b"ab", b"abc", b"abcd", &[0u8, 255, 7, 128, 64]] {
            assert_eq!(super::base64(&super::base64_encode(b)).unwrap(), b);
        }
        assert!(super::base64("abc").is_none() && super::base64("a===").is_none() && super::base64("ab!=").is_none());
    }
}

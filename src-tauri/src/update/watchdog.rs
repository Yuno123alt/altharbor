//! Watchdog mode: `altharbor.exe --update-watchdog <journal> [--recover]`, run from the old
//! version's copy of itself (`updates\watchdog-<old>.exe`).
//!
//! `main_mode` is the very first thing `main` does, before logging, the Tauri builder, the
//! single-instance lock, the data folder, the database, the vault and every background task: the
//! watchdog opens no window and never touches accounts. It takes `updates\watchdog.lock` (one
//! watchdog at a time), logs to `updates\watchdog.log` (no account data), does the switch, starts
//! the new version and judges its authenticated health messages. On any failure it stops only the
//! process it started, rolls back, and starts the old version again.

use std::ffi::OsString;
use std::fs::OpenOptions;
use std::io::{BufRead, BufReader, Write};
use std::os::windows::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use super::protocol::{Dir, Kind, Session};
use super::swap::{self, Fs, Journal, Phase, RealFs, Recover};
use crate::error::Result;

pub const ARG: &str = "--update-watchdog";
pub const RECOVER: &str = "--recover";
pub const STALL: Duration = Duration::from_secs(90);
pub const CAP: Duration = Duration::from_secs(600);

#[derive(Debug, PartialEq)]
pub enum Verdict {
    Healthy,
    Failed(String),
    QuitByUser,
}

/// How the new version is started and how long it may take.
pub struct Supervision<'a> {
    pub launch_new: &'a dyn Fn(&Path) -> Command,
    pub stall: Duration,
    pub cap: Duration,
    pub log: &'a dyn Fn(&str),
}

/// Starts the new exe, gives it a fresh session over its stdin, and judges its messages. Healthy:
/// journal `Healthy`, "confirmed" sent, clean-up. Failed: it is stopped, then rolled back.
/// Quit by the user: the switch stays pending for the next start.
pub fn supervise(jpath: &Path, j: &mut Journal, fs: &dyn Fs, how: &Supervision) -> Result<Verdict> {
    let session = Session::new(&j.run);
    let mut child = (how.launch_new)(&j.exe).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn()?;
    j.new_pid = Some(child.id());
    j.outcome = None;
    j.phase = Phase::Started;
    fs.write_journal(jpath, j)?;
    let mut stdin = child.stdin.take().expect("piped");
    let sent = stdin.write_all(session.line().as_bytes()).and_then(|()| stdin.flush());
    let (tx, lines) = mpsc::channel::<String>();
    let stdout = child.stdout.take().expect("piped");
    std::thread::spawn(move || {
        for l in BufReader::new(stdout).lines().map_while(std::io::Result::ok) {
            if tx.send(l).is_err() {
                break;
            }
        }
    });
    let mut rx = session.receiver(Dir::Child);
    let (start, mut last) = (Instant::now(), Instant::now());
    let verdict = if sent.is_err() {
        Verdict::Failed("could not hand over the session".into())
    } else {
        loop {
            if let Ok(line) = lines.recv_timeout(Duration::from_millis(100)) {
                // Messages are sent on lines of their own, after a blank one.
                if line.trim().is_empty() {
                    continue;
                }
                match rx.accept(&line) {
                    Ok(m) => {
                        last = Instant::now();
                        match m.kind {
                            Kind::Ready => break Verdict::Healthy,
                            Kind::Error => break Verdict::Failed(format!("start-up error: {}", m.detail)),
                            Kind::QuitByUser => break Verdict::QuitByUser,
                            Kind::Progress => (how.log)(&format!("progress: {}", m.detail)),
                            Kind::Confirmed => {}
                        }
                    }
                    Err(r) => (how.log)(&format!("message refused: {r:?}")),
                }
                continue;
            }
            if let Some(status) = child.try_wait()? {
                break Verdict::Failed(format!("exited before it was healthy ({status})"));
            }
            if last.elapsed() > how.stall {
                break Verdict::Failed("no valid heartbeat".into());
            }
            if start.elapsed() > how.cap {
                break Verdict::Failed("start-up took too long".into());
            }
        }
    };
    (how.log)(&format!("verdict: {verdict:?}"));
    match &verdict {
        Verdict::Healthy => {
            j.phase = Phase::Healthy;
            fs.write_journal(jpath, j)?;
            let confirm = session.sender(Dir::Watchdog).line(Kind::Confirmed, "");
            let _ = stdin.write_all(confirm.as_bytes()).and_then(|()| stdin.flush());
            swap::finish(jpath, j, fs)?;
        }
        Verdict::QuitByUser => {
            // It is closing itself; give it time, then make sure.
            let deadline = Instant::now() + Duration::from_secs(30);
            while child.try_wait()?.is_none() && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(100));
            }
            let _ = child.kill();
            let _ = child.wait();
            j.outcome = Some(swap::QUIT_BY_USER.into());
            fs.write_journal(jpath, j)?;
        }
        Verdict::Failed(why) => {
            // Only the process this watchdog started.
            let _ = child.kill();
            let _ = child.wait();
            swap::rollback(jpath, j, fs, why)?;
        }
    }
    Ok(verdict)
}

/// True while a watchdog holds `updates\watchdog.lock`.
pub fn running(updates: &Path) -> bool {
    let lock = updates.join("watchdog.lock");
    // Held unshared by a running watchdog: opening it fails with a sharing violation.
    lock.exists() && OpenOptions::new().write(true).share_mode(0).open(&lock).is_err()
}

/// None unless started as the watchdog; then the exit code.
pub fn main_mode() -> Option<i32> {
    let args: Vec<OsString> = std::env::args_os().collect();
    if args.get(1).is_none_or(|a| a != ARG) {
        return None;
    }
    Some(run(&super::updates_dir(), &args[2..]))
}

fn file_log(updates: &Path) -> impl Fn(&str) + use<> {
    let path = updates.join("watchdog.log");
    move |msg: &str| {
        if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(&path) {
            let _ = writeln!(f, "{} {msg}", crate::commands::now_ms());
        }
    }
}

/// The watchdog proper. Exit codes: 0 done (or nothing to do), 2 rolled back, 3 left pending
/// (closed during start-up), 64+ refused to run.
pub fn run(updates: &Path, args: &[OsString]) -> i32 {
    let Some(jarg) = args.first().map(PathBuf::from) else { return 64 };
    let recover = args.get(1).is_some_and(|a| a == RECOVER);
    // Only the journal in AltHarbor's own updates folder.
    let ok_path = jarg.file_name().is_some_and(|n| n == "journal.json")
        && match (jarg.parent().and_then(|p| p.canonicalize().ok()), updates.canonicalize().ok()) {
            (Some(a), Some(b)) => a == b,
            _ => false,
        };
    if !ok_path {
        return 65;
    }
    let log = file_log(updates);
    // One watchdog at a time: the lock file is held, unshared, for the whole run.
    let Ok(_lock) = OpenOptions::new().create(true).truncate(false).write(true).share_mode(0).open(updates.join("watchdog.lock")) else {
        log("another watchdog is running");
        return 75;
    };
    let mut j = match swap::load(&jarg) {
        Ok(Some(j)) => j,
        Ok(None) => return 0,
        Err(_) => {
            log("journal unreadable: nothing changed");
            return 66;
        }
    };
    if !j.paths_ok(updates) {
        log("journal names files outside AltHarbor's own places: nothing changed");
        return 68;
    }
    log(&format!("watchdog for {} -> {} ({}), phase {:?}", j.old_version, j.new_version, if recover { "recover" } else { "install" }, j.phase));
    let quiet = j.quiet;
    let launch_new = |exe: &Path| {
        let mut c = Command::new(exe);
        c.arg(super::probation::ARG).arg(&jarg);
        if quiet {
            c.arg(super::probation::QUIET);
        }
        c
    };
    let how = Supervision { launch_new: &launch_new, stall: STALL, cap: CAP, log: &log };
    let fs = RealFs;
    let result = if recover {
        match swap::recover_action(&j) {
            Recover::Nothing => return 0,
            Recover::Finish => swap::finish(&jarg, &mut j, &fs).map(|()| Verdict::Healthy),
            Recover::Supervise => supervise(&jarg, &mut j, &fs, &how),
            Recover::Rollback => swap::rollback(&jarg, &mut j, &fs, "interrupted").map(|()| Verdict::Failed("interrupted".into())),
        }
    } else if j.phase != Phase::DbBackedUp {
        log("unexpected phase for an install");
        return 67;
    } else {
        if !wait_for_exit(j.old_pid, OLD_EXIT) {
            // Still running (and still holding the database): nothing is switched under it.
            log("the old version didn't close within 30 s: update abandoned");
            let _ = swap::rollback(&jarg, &mut j, &fs, "the old version didn't close");
            return 2;
        }
        match swap::switch(&jarg, &mut j, &fs) {
            Ok(()) => supervise(&jarg, &mut j, &fs, &how),
            Err(e) => {
                log(&format!("switch failed: {e}"));
                swap::rollback(&jarg, &mut j, &fs, "the new version couldn't be put in place").map(|()| Verdict::Failed("switch".into()))
            }
        }
    };
    match result {
        Ok(Verdict::Healthy) => 0,
        Ok(Verdict::QuitByUser) => 3,
        Ok(Verdict::Failed(_)) => {
            // Back on the old version: start it as you would.
            if let Err(e) = Command::new(&j.exe).spawn() {
                log(&format!("could not start the old version again: {e}"));
            }
            2
        }
        Err(e) => {
            log(&format!("watchdog error: {e}"));
            // Never leave it half done: try once more to put the old version back.
            // Restart the old version only once it is back: one still mid-rollback would hand the
            // update straight back to a watchdog, over and over.
            if needs_rollback_after_error(j.phase) && swap::rollback(&jarg, &mut j, &fs, "watchdog error").is_ok() {
                let _ = Command::new(&j.exe).spawn();
            }
            70
        }
    }
}

/// After a watchdog error: anything unfinished before confirmed health (including a rollback that
/// was cut off) goes back to the old version.
fn needs_rollback_after_error(phase: Phase) -> bool {
    !matches!(phase, Phase::Healthy | Phase::Done | Phase::RolledBack)
}

/// Waits (at most `limit`) for the old version's process to exit.
/// How long the old version gets to close after Install before the update is abandoned.
const OLD_EXIT: Duration = if cfg!(test) { Duration::from_secs(2) } else { Duration::from_secs(30) };

fn wait_for_exit(pid: u32, limit: Duration) -> bool {
    use windows::Win32::Foundation::{CloseHandle, WAIT_OBJECT_0};
    use windows::Win32::System::Threading::{OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject};
    // SAFETY: the handle is closed below; a pid that no longer exists just fails to open.
    unsafe {
        if let Ok(h) = OpenProcess(PROCESS_SYNCHRONIZE, false, pid) {
            let exited = WaitForSingleObject(h, limit.as_millis() as u32) == WAIT_OBJECT_0;
            let _ = CloseHandle(h);
            return exited;
        }
    }
    // It can't be opened: it has exited (and its pid wasn't reused by something we may wait on).
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::update::channel::tests::tempfile_dir;
    use crate::update::protocol::Session;
    use crate::update::swap::tests::{CutFs, NEW, OLD, setup};
    use std::cell::Cell;
    use std::io::Read;

    const FAKE: &str = "ALTHARBOR_FAKE_NEW_APP";

    /// Not a test by itself: the "new AltHarbor" the process tests start (this same test binary).
    /// It reads its session from stdin and behaves as `ALTHARBOR_FAKE_NEW_APP` says.
    #[test]
    #[ignore]
    fn fake_new_app() {
        let Ok(mode) = std::env::var(FAKE) else { return };
        let mut line = String::new();
        std::io::stdin().read_line(&mut line).unwrap();
        let session = Session::from_line(&line).unwrap();
        let mut tx = session.sender(Dir::Child);
        let mut out = std::io::stdout();
        // libtest has printed "test … " without a newline: start messages on a line of their own.
        let _ = out.write_all(b"
");
        let mut say = |k: Kind, d: &str| {
            let _ = out.write_all(tx.line(k, d).as_bytes());
            let _ = out.flush();
        };
        match mode.as_str() {
            "healthy" | "slow" => {
                say(Kind::Progress, "database");
                if mode == "slow" {
                    // Slower than the stall limit in total, but with heartbeats in between.
                    for _ in 0..6 {
                        std::thread::sleep(Duration::from_millis(500));
                        say(Kind::Progress, "alive");
                    }
                }
                say(Kind::Ready, "");
                // Waits for the confirmation, then (unlike the real app) exits.
                let mut rx = session.receiver(Dir::Watchdog);
                let mut rest = String::new();
                let _ = std::io::stdin().read_to_string(&mut rest);
                let confirmed = rest.lines().any(|l| rx.accept(l).is_ok_and(|m| m.kind == Kind::Confirmed));
                std::process::exit(if confirmed { 0 } else { 9 });
            }
            "crash" => {
                say(Kind::Progress, "database");
                std::process::exit(3);
            }
            "error" => say(Kind::Error, "migration failed"),
            "hang" => std::thread::sleep(Duration::from_secs(120)),
            "forged" => {
                // A "ready" signed with another key, then silence.
                let mut forger = Session::new(&session.run).sender(Dir::Child);
                let _ = out.write_all(forger.line(Kind::Ready, "").as_bytes());
                let _ = out.flush();
                std::thread::sleep(Duration::from_secs(120));
            }
            "quit" => {
                say(Kind::QuitByUser, "");
                std::process::exit(0);
            }
            _ => std::process::exit(8),
        }
    }

    fn run_fake(mode: &str, stall: Duration) -> (Verdict, Journal, PathBuf, std::time::Duration) {
        let dir = tempfile_dir(&format!("watchdog-{mode}"));
        let (jpath, mut j) = setup(&dir);
        let fs = CutFs { cut: None, done: Cell::new(0) };
        let (db, snap) = (j.db.clone(), j.snapshot.clone());
        swap::prepare(&jpath, &mut j, &fs, &mut || fs.copy(&db, &snap)).unwrap();
        swap::switch(&jpath, &mut j, &fs).unwrap();
        // The "new version" migrates the database as it starts (here: before it is started).
        std::fs::write(&j.db, b"DB migrated to 10").unwrap();
        let me = std::env::current_exe().unwrap();
        let mode = mode.to_owned();
        let launch = move |_: &Path| {
            let mut c = Command::new(&me);
            c.args(["--exact", "update::watchdog::tests::fake_new_app", "--ignored", "--nocapture", "--test-threads=1"]).env(FAKE, &mode);
            c
        };
        let how = Supervision { launch_new: &launch, stall, cap: Duration::from_secs(60), log: &|_| {} };
        let t = Instant::now();
        let v = supervise(&jpath, &mut j, &fs, &how).unwrap();
        (v, swap::load(&jpath).unwrap().unwrap(), dir, t.elapsed())
    }

    fn assert_rolled_back(j: &Journal, dir: &Path) {
        assert_eq!(j.phase, Phase::RolledBack);
        assert_eq!(std::fs::read(&j.exe).unwrap(), OLD, "old exe back");
        assert_eq!(std::fs::read(&j.db).unwrap(), b"DB at schema 9", "snapshot restored");
        assert!(!j.old_exe().exists());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_healthy_new_version_is_kept() {
        let (v, j, dir, _) = run_fake("healthy", Duration::from_secs(20));
        assert_eq!(v, Verdict::Healthy);
        assert_eq!(j.phase, Phase::Done);
        assert_eq!(std::fs::read(&j.exe).unwrap(), NEW);
        assert!(!j.old_exe().exists() && !j.staged.exists());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_slow_start_with_heartbeats_is_not_a_failure() {
        let (v, j, dir, took) = run_fake("slow", Duration::from_secs(2));
        assert!(took > Duration::from_secs(2), "took longer than the stall limit ({took:?})");
        assert_eq!(v, Verdict::Healthy);
        assert_eq!(j.phase, Phase::Done);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_crash_before_health_rolls_back() {
        let (v, j, dir, _) = run_fake("crash", Duration::from_secs(20));
        assert!(matches!(&v, Verdict::Failed(w) if w.contains("exited")), "{v:?}");
        assert_rolled_back(&j, &dir);
    }

    #[test]
    fn a_reported_start_up_error_rolls_back() {
        let (v, j, dir, _) = run_fake("error", Duration::from_secs(20));
        assert!(matches!(&v, Verdict::Failed(w) if w.contains("migration failed")), "{v:?}");
        assert_rolled_back(&j, &dir);
    }

    #[test]
    fn a_hang_rolls_back_after_the_stall_limit() {
        let (v, j, dir, _) = run_fake("hang", Duration::from_secs(2));
        assert_eq!(v, Verdict::Failed("no valid heartbeat".into()));
        assert_rolled_back(&j, &dir);
    }

    #[test]
    fn a_forged_ready_does_not_count() {
        let (v, j, dir, _) = run_fake("forged", Duration::from_secs(2));
        assert_eq!(v, Verdict::Failed("no valid heartbeat".into()), "the forged ready was ignored");
        assert_rolled_back(&j, &dir);
    }

    #[test]
    fn closing_during_start_up_leaves_the_switch_pending() {
        let (v, j, dir, _) = run_fake("quit", Duration::from_secs(20));
        assert_eq!(v, Verdict::QuitByUser);
        assert_eq!((j.phase, j.outcome.as_deref()), (Phase::Started, Some(swap::QUIT_BY_USER)));
        assert_eq!(swap::recover_action(&j), Recover::Supervise);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn the_watchdog_refuses_a_journal_outside_its_folder_or_damaged() {
        let dir = tempfile_dir("watchdog-args");
        let updates = dir.join("updates");
        std::fs::create_dir_all(&updates).unwrap();
        assert_eq!(run(&updates, &[]), 64);
        assert_eq!(run(&updates, &[dir.join("journal.json").into()]), 65, "outside the updates folder");
        assert_eq!(run(&updates, &[updates.join("other.json").into()]), 65, "another file name");
        std::fs::write(updates.join("journal.json"), b"{broken").unwrap();
        assert_eq!(run(&updates, &[updates.join("journal.json").into()]), 66);
        assert_eq!(std::fs::read(updates.join("journal.json")).unwrap(), b"{broken", "left as it was");
        // A second watchdog while one holds the lock.
        let held = OpenOptions::new().create(true).truncate(false).write(true).share_mode(0).open(updates.join("watchdog.lock")).unwrap();
        assert_eq!(run(&updates, &[updates.join("journal.json").into()]), 75);
        drop(held);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Regression (found by the end-to-end run): a rename refused mid-rollback left the journal at
    /// `RollingBack`, and the error path skipped its second attempt because `RollingBack` sorts
    /// after `Healthy`.
    #[test]
    fn an_error_mid_rollback_still_rolls_back() {
        assert!(needs_rollback_after_error(Phase::RollingBack));
        for p in [Phase::Prepared, Phase::DbBackedUp, Phase::OldMoved, Phase::NewPlaced, Phase::Started] {
            assert!(needs_rollback_after_error(p), "{p:?}");
        }
        for p in [Phase::Healthy, Phase::Done, Phase::RolledBack] {
            assert!(!needs_rollback_after_error(p), "{p:?}");
        }
    }

    /// Review finding: a normal start must not act on the journal while a watchdog runs.
    #[test]
    fn a_running_watchdog_is_seen() {
        let dir = tempfile_dir("watchdog-running");
        assert!(!running(&dir), "no lock file: none running");
        let held = OpenOptions::new().create(true).truncate(false).write(true).share_mode(0).open(dir.join("watchdog.lock")).unwrap();
        assert!(running(&dir), "lock held");
        drop(held);
        assert!(!running(&dir), "lock released (file left behind)");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Review finding: the switch must not go ahead while the old process is still alive.
    #[test]
    fn waiting_for_a_live_process_reports_it_alive() {
        let mut c = Command::new("cmd.exe").args(["/c", "ping -n 30 127.0.0.1 >nul"]).spawn().unwrap();
        assert!(!wait_for_exit(c.id(), Duration::from_millis(300)), "still running");
        c.kill().unwrap();
        c.wait().unwrap();
        assert!(wait_for_exit(c.id(), Duration::from_millis(300)), "gone");
    }

    /// Stage 4: an old version that never closes leaves the exe and the database as they were.
    #[test]
    fn an_old_version_that_wont_close_changes_nothing() {
        let dir = tempfile_dir("watchdog-oldstays");
        let (jpath, mut j) = setup(&dir);
        let mut old = Command::new("cmd.exe").args(["/c", "ping -n 30 127.0.0.1 >nul"]).spawn().unwrap();
        j.old_pid = old.id();
        let (db, snap) = (j.db.clone(), j.snapshot.clone());
        swap::prepare(&jpath, &mut j, &RealFs, &mut || RealFs.copy(&db, &snap)).unwrap();
        assert_eq!(j.phase, Phase::DbBackedUp);
        let db_before = std::fs::read(&j.db).unwrap();
        let updates = jpath.parent().unwrap().to_path_buf();
        let code = run(&updates, &[jpath.clone().into()]);
        let still_alive = old.try_wait().unwrap().is_none();
        old.kill().unwrap();
        old.wait().unwrap();
        assert!(still_alive, "the old process was alive throughout");
        assert_eq!(code, 2);
        let after = swap::load(&jpath).unwrap().unwrap();
        assert_eq!((after.phase, after.outcome.as_deref()), (Phase::RolledBack, Some("the old version didn't close")));
        assert_eq!(std::fs::read(&j.exe).unwrap(), OLD, "exe untouched");
        assert_eq!(std::fs::read(&j.db).unwrap(), db_before, "database untouched");
        assert!(!j.old_exe().exists() && !j.new_exe().exists(), "nothing moved or placed");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// `main` checks for watchdog mode before anything else it does.
    #[test]
    fn watchdog_mode_is_the_first_thing_main_does() {
        let main = include_str!("../main.rs");
        let body = &main[main.find("\nfn main() {").unwrap()..];
        let first = body.lines().nth(2).unwrap().trim();
        assert!(first.starts_with("if let Some(code) = update::watchdog::main_mode()"), "first statement: {first}");
    }
}

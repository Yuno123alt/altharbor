//! The new version's side of a supervised start (`altharbor.exe --update-probation <journal>`,
//! started only by the watchdog).
//!
//! - Reads its session from stdin before anything else, or exits (an unsupervised probation must
//!   not run).
//! - Turns the hold on: changes and launches are refused and background work waits (`defer`).
//! - Reports progress (and a heartbeat every 5 s) and, once the window's UI has mounted, "ready".
//! - Lifts the hold only when the watchdog's authenticated "confirmed" arrives **and** the journal
//!   reads `Healthy`; then the deferred background work starts.

use std::io::{BufRead, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use super::protocol::{Dir, Kind, Sender, Session};
use super::swap::{self, Phase};

pub const ARG: &str = "--update-probation";
/// After `ARG <journal>`: installed as AltHarbor quit, so this start stays hidden and quits once healthy.
pub const QUIET: &str = "--quiet";

static QUIET_START: AtomicBool = AtomicBool::new(false);

/// This start follows an install at quit (`QUIET`): no window, and it quits once confirmed.
pub fn quiet() -> bool {
    QUIET_START.load(Ordering::SeqCst)
}

type Deferred = Box<dyn FnOnce() + Send>;

struct State {
    sender: Mutex<Sender>,
    /// A verdict (ready, error, quit) was sent: nothing more is.
    ended: AtomicBool,
    confirmed: AtomicBool,
    deferred: Mutex<Option<Deferred>>,
}

static STATE: OnceLock<State> = OnceLock::new();

fn send(kind: Kind, detail: &str) {
    let Some(s) = STATE.get() else { return };
    if s.ended.load(Ordering::SeqCst) {
        return;
    }
    if kind != Kind::Progress && s.ended.swap(true, Ordering::SeqCst) {
        return;
    }
    let line = s.sender.lock().unwrap_or_else(|e| e.into_inner()).line(kind, detail);
    let mut out = std::io::stdout().lock();
    // On a line of its own, whatever else may have written to stdout.
    let _ = out.write_all(b"
");
    let _ = out.write_all(line.as_bytes());
    let _ = out.flush();
}

/// When started with `--update-probation <journal>`: takes the session from stdin and turns the
/// hold on. Exits if the session is missing or malformed.
pub fn enter_if_asked() {
    let args: Vec<std::ffi::OsString> = std::env::args_os().collect();
    if args.get(1).is_none_or(|a| a != ARG) {
        return;
    }
    let Some(journal) = args.get(2).map(PathBuf::from) else { std::process::exit(70) };
    QUIET_START.store(args.get(3).is_some_and(|a| a == QUIET), Ordering::SeqCst);
    let mut first = String::new();
    let stdin = std::io::stdin();
    if stdin.lock().read_line(&mut first).is_err() {
        std::process::exit(70);
    }
    let Some(session) = Session::from_line(&first) else { std::process::exit(70) };
    super::hold::begin_probation();
    let mut confirms = session.receiver(Dir::Watchdog);
    let _ = STATE.set(State {
        sender: Mutex::new(session.sender(Dir::Child)),
        ended: AtomicBool::new(false),
        confirmed: AtomicBool::new(false),
        deferred: Mutex::new(None),
    });
    drop(session);
    std::thread::spawn(|| {
        while STATE.get().is_some_and(|s| !s.ended.load(Ordering::SeqCst)) {
            send(Kind::Progress, "alive");
            std::thread::sleep(Duration::from_secs(5));
        }
    });
    std::thread::spawn(move || {
        for line in std::io::stdin().lock().lines().map_while(std::io::Result::ok) {
            if confirmation(&mut confirms, &line, &journal) {
                confirm();
                return;
            }
        }
    });
}

/// True only for the watchdog's authentic "confirmed" while the journal says `Healthy` (or done).
fn confirmation(rx: &mut super::protocol::Receiver, line: &str, journal: &std::path::Path) -> bool {
    let ok = rx.accept(line).is_ok_and(|m| m.kind == Kind::Confirmed);
    let healthy = swap::load(journal).ok().flatten().is_some_and(|j| matches!(j.phase, Phase::Healthy | Phase::Done));
    if ok && !healthy {
        log::warn!("update: confirmation arrived but the journal doesn't say healthy; the hold stays");
    }
    ok && healthy
}

fn confirm() {
    let Some(s) = STATE.get() else { return };
    s.confirmed.store(true, Ordering::SeqCst);
    super::hold::end_probation();
    log::info!("update: health confirmed by the watchdog; starting background work");
    if let Some(f) = s.deferred.lock().unwrap_or_else(|e| e.into_inner()).take() {
        f();
    }
}

pub fn active() -> bool {
    STATE.get().is_some_and(|s| !s.confirmed.load(Ordering::SeqCst))
}

pub fn progress(step: &str) {
    send(Kind::Progress, step);
}

/// The UI mounted (lock screen or not): healthy from this side.
pub fn ready() {
    send(Kind::Ready, "");
}

pub fn error(what: &str) {
    send(Kind::Error, what);
}

pub fn quit_by_user() {
    send(Kind::QuitByUser, "");
}

/// Runs `f` now, or after confirmed health while in probation.
pub fn defer(f: impl FnOnce() + Send + 'static) {
    match STATE.get() {
        Some(s) if !s.confirmed.load(Ordering::SeqCst) => {
            let mut slot = s.deferred.lock().unwrap_or_else(|e| e.into_inner());
            // Confirmation may have raced in between the check and the lock.
            if s.confirmed.load(Ordering::SeqCst) {
                drop(slot);
                f();
            } else {
                *slot = Some(Box::new(f));
            }
        }
        _ => f(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::update::channel::tests::tempfile_dir;
    use crate::update::swap::tests::setup;

    /// The hold lifts only for an authentic confirmation while the journal says healthy.
    #[test]
    fn only_an_authentic_confirmation_with_a_healthy_journal_counts() {
        let dir = tempfile_dir("probation");
        let (jpath, mut j) = setup(&dir);
        let watchdog = Session::new("run-1");
        let child = Session::from_line(&watchdog.line()).unwrap();
        let write = |j: &swap::Journal| std::fs::write(&jpath, serde_json::to_vec(j).unwrap()).unwrap();
        j.phase = Phase::Started;
        write(&j);
        let mut rx = child.receiver(Dir::Watchdog);
        let mut tx = watchdog.sender(Dir::Watchdog);
        assert!(!confirmation(&mut rx, &tx.line(Kind::Confirmed, ""), &jpath), "journal not healthy yet");
        j.phase = Phase::Healthy;
        write(&j);
        let mut forger = Session::new("run-1").sender(Dir::Watchdog);
        let mut rx = child.receiver(Dir::Watchdog);
        assert!(!confirmation(&mut rx, &forger.line(Kind::Confirmed, ""), &jpath), "forged");
        let mut rx = child.receiver(Dir::Watchdog);
        let mut tx = watchdog.sender(Dir::Watchdog);
        assert!(confirmation(&mut rx, &tx.line(Kind::Confirmed, ""), &jpath), "positive control");
        j.phase = Phase::RolledBack;
        write(&j);
        let mut rx = child.receiver(Dir::Watchdog);
        let mut tx = watchdog.sender(Dir::Watchdog);
        assert!(!confirmation(&mut rx, &tx.line(Kind::Confirmed, ""), &jpath), "rolled back");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Outside probation, deferred work runs at once and reports go nowhere.
    #[test]
    fn without_probation_nothing_waits() {
        let ran = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let r = ran.clone();
        super::defer(move || r.store(true, std::sync::atomic::Ordering::SeqCst));
        assert!(ran.load(std::sync::atomic::Ordering::SeqCst));
        super::ready();
        assert!(!super::active());
    }
}

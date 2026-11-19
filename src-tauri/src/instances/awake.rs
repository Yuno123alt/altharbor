//! Keep PC awake (`Settings::keep_awake`, off by default): while it is on and AltHarbor tracks at
//! least one running Roblox client (`Tracker::awake_clients`), Windows' automatic idle sleep is held
//! off. The display may still turn off; manual Sleep, closing the lid and shutting down still work.
//! No input is sent and nothing about Roblox's own idle kick changes: that is AFK's (`afk`) job.
//!
//! One dedicated thread owns the one request: `SetThreadExecutionState(ES_CONTINUOUS |
//! ES_SYSTEM_REQUIRED)` to make it and `SetThreadExecutionState(ES_CONTINUOUS)` to clear it, both
//! on that thread, since the state belongs to the thread that set it. The thread sleeps on a
//! condition variable and wakes only when the setting, the client count or shutdown changes.
//! Source: https://learn.microsoft.com/en-us/windows/win32/api/winbase/nf-winbase-setthreadexecutionstate
//! ("cannot be used to prevent the user from putting the computer to sleep"; NULL on failure).

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::Duration;

use tauri::{AppHandle, Emitter, Manager};

use windows::Win32::System::Power::{ES_CONTINUOUS, ES_SYSTEM_REQUIRED, EXECUTION_STATE, SetThreadExecutionState};

use crate::App;
use crate::model::{KeepAwakeState, KeepAwakeStatus};

/// How long shutdown waits for the worker to clear the request before the process ends anyway
/// (a thread's execution state ends with it).
const SHUTDOWN_WAIT: Duration = Duration::from_secs(2);

/// Making and clearing the request; `Real` on Windows, a scripted one in tests.
pub trait Power {
    fn hold(&mut self) -> Result<(), String>;
    fn release(&mut self) -> Result<(), String>;
}

/// What the worker is asked for. `version` changes with every real change, so a wake is never lost
/// and a repeat of the same count (the tracker reports every second) wakes nothing.
#[derive(Clone, Default)]
struct Want {
    enabled: bool,
    clients: u32,
    shutdown: bool,
    version: u64,
}

/// The worker's own view: whether its request is in place and the last failure, if any.
#[derive(Default)]
struct Held {
    on: bool,
    error: Option<String>,
}

pub struct KeepAwake {
    want: Mutex<Want>,
    cv: Condvar,
    status: Mutex<KeepAwakeStatus>,
    spawned: AtomicBool,
    ended: (Mutex<bool>, Condvar),
}

impl Default for KeepAwake {
    fn default() -> Self {
        Self::new()
    }
}

impl KeepAwake {
    pub fn new() -> KeepAwake {
        KeepAwake {
            want: Mutex::new(Want::default()),
            cv: Condvar::new(),
            status: Mutex::new(KeepAwakeStatus { state: KeepAwakeState::Off, clients: 0, reason: None }),
            spawned: AtomicBool::new(false),
            ended: (Mutex::new(false), Condvar::new()),
        }
    }

    fn want(&self) -> MutexGuard<'_, Want> {
        self.want.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn update(&self, f: impl FnOnce(&mut Want)) {
        let mut w = self.want();
        let before = (w.enabled, w.clients, w.shutdown);
        f(&mut w);
        if (w.enabled, w.clients, w.shutdown) != before {
            w.version += 1;
            self.cv.notify_all();
        }
    }

    pub fn set_enabled(&self, on: bool) {
        self.update(|w| w.enabled = on);
    }

    pub fn enabled(&self) -> bool {
        self.want().enabled
    }

    /// Running clients that may keep the PC awake (`Tracker::awake_clients`).
    pub fn set_clients(&self, n: u32) {
        self.update(|w| w.clients = n);
    }

    pub fn status(&self) -> KeepAwakeStatus {
        self.status.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    fn set_status(&self, s: KeepAwakeStatus) -> bool {
        let mut cur = self.status.lock().unwrap_or_else(|e| e.into_inner());
        if *cur == s {
            return false;
        }
        *cur = s;
        true
    }

    /// Makes or clears the request to match `w`; the status that follows.
    fn apply(&self, w: &Want, h: &mut Held, p: &mut impl Power) -> KeepAwakeStatus {
        let wanted = w.enabled && w.clients > 0 && !w.shutdown;
        if wanted != h.on {
            match if wanted { p.hold() } else { p.release() } {
                Ok(()) => {
                    log::info!("keep awake: automatic sleep {} ({} client(s))", if wanted { "held off" } else { "allowed again" }, w.clients);
                    h.on = wanted;
                    h.error = None;
                }
                Err(e) => {
                    log::warn!("keep awake: could not {} the request: {e}", if wanted { "make" } else { "clear" });
                    h.error = Some(e);
                }
            }
        } else if !wanted {
            // Nothing is asked of Windows now: an earlier refusal no longer applies.
            h.error = None;
        }
        let state = match (&h.error, w.enabled && !w.shutdown, h.on) {
            (Some(_), _, _) => KeepAwakeState::Unavailable,
            (None, false, _) => KeepAwakeState::Off,
            (None, true, true) => KeepAwakeState::Active,
            (None, true, false) => KeepAwakeState::Waiting,
        };
        KeepAwakeStatus { state, clients: w.clients, reason: h.error.clone() }
    }

    /// The worker: applies each change until shutdown, which always clears the request.
    fn run(&self, p: &mut impl Power, publish: &dyn Fn(&KeepAwakeStatus)) {
        let mut h = Held::default();
        let mut seen = None;
        loop {
            let w = {
                let mut g = self.want();
                while seen == Some(g.version) {
                    g = self.cv.wait(g).unwrap_or_else(|e| e.into_inner());
                }
                seen = Some(g.version);
                g.clone()
            };
            let st = self.apply(&w, &mut h, p);
            if self.set_status(st.clone()) {
                publish(&st);
            }
            if w.shutdown {
                break;
            }
        }
        let (lock, cv) = &self.ended;
        *lock.lock().unwrap_or_else(|e| e.into_inner()) = true;
        cv.notify_all();
    }

    /// Starts the one worker; false when it already runs or couldn't start (the status says why).
    fn spawn_worker(self: &Arc<Self>, body: impl FnOnce(&KeepAwake) + Send + 'static) -> bool {
        if self.spawned.swap(true, Ordering::SeqCst) {
            return false;
        }
        let me = self.clone();
        if let Err(e) = std::thread::Builder::new().name("keep-awake".into()).spawn(move || body(&me)) {
            log::warn!("keep awake: the worker couldn't start: {e}");
            self.spawned.store(false, Ordering::SeqCst);
            let reason = tr!("AltHarbor couldn't start its keep-awake helper: {why}", why = e);
            self.set_status(KeepAwakeStatus { state: KeepAwakeState::Unavailable, clients: 0, reason: Some(reason) });
            return false;
        }
        true
    }

    /// AltHarbor is quitting: clears the request and waits a little for the worker to end.
    pub fn shut_down(&self) {
        self.update(|w| w.shutdown = true);
        if !self.spawned.load(Ordering::SeqCst) {
            return;
        }
        let (lock, cv) = &self.ended;
        let ended = lock.lock().unwrap_or_else(|e| e.into_inner());
        let (ended, _) = cv.wait_timeout_while(ended, SHUTDOWN_WAIT, |e| !*e).unwrap_or_else(|e| e.into_inner());
        if !*ended {
            log::warn!("keep awake: the worker didn't end in time; the request ends with the process");
        }
    }
}

/// Starts the worker with the saved setting; the tracker's poll supplies the clients.
pub fn spawn(app: AppHandle) {
    let s = app.state::<App>();
    match s.db.settings() {
        Ok(v) => s.awake.set_enabled(v.keep_awake),
        Err(e) => log::warn!("keep awake: could not read settings, staying off: {e}"),
    }
    let me = s.awake.clone();
    me.spawn_worker(move |me| me.run(&mut Real, &|st| drop(app.emit("keep-awake://status", st))));
}

/// The Windows request, made and cleared on the worker's thread.
struct Real;

impl Real {
    fn set(flags: EXECUTION_STATE, refused: impl FnOnce() -> String) -> Result<(), String> {
        // SAFETY: takes flags only and changes this thread's own execution state.
        let previous = unsafe { SetThreadExecutionState(flags) };
        if previous.0 == 0 {
            // The documentation promises no last error here; logged as seen.
            log::warn!("keep awake: SetThreadExecutionState({:#x}) failed, last error {:?}", flags.0, windows::core::Error::from_thread());
            return Err(refused());
        }
        Ok(())
    }
}

impl Power for Real {
    fn hold(&mut self) -> Result<(), String> {
        // Never ES_DISPLAY_REQUIRED (the display may turn off) or ES_AWAYMODE_REQUIRED.
        Real::set(ES_CONTINUOUS | ES_SYSTEM_REQUIRED, || tr!("Windows didn't accept the request to stay awake."))
    }

    fn release(&mut self) -> Result<(), String> {
        Real::set(ES_CONTINUOUS, || tr!("Windows didn't accept the request to allow sleep again."))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A scripted request: counts holds and releases, and how many are in place at once.
    #[derive(Clone, Default)]
    struct Fake(Arc<Mutex<Calls>>);
    #[derive(Default)]
    struct Calls {
        active: i32,
        most: i32,
        holds: u32,
        releases: u32,
        fail_hold: Option<String>,
    }
    impl Fake {
        fn get(&self) -> MutexGuard<'_, Calls> {
            self.0.lock().unwrap()
        }
        /// (holds, releases, active, most), read under one lock.
        fn n(&self) -> (u32, u32, i32, i32) {
            let c = self.get();
            (c.holds, c.releases, c.active, c.most)
        }
    }
    impl Power for Fake {
        fn hold(&mut self) -> Result<(), String> {
            let mut c = self.get();
            c.holds += 1;
            if let Some(e) = c.fail_hold.clone() {
                return Err(e);
            }
            c.active += 1;
            c.most = c.most.max(c.active);
            Ok(())
        }
        fn release(&mut self) -> Result<(), String> {
            let mut c = self.get();
            c.releases += 1;
            c.active -= 1;
            Ok(())
        }
    }

    /// Runs the worker's step for what is asked now, as the thread does after a wake.
    fn step(k: &KeepAwake, h: &mut Held, p: &mut Fake) -> KeepAwakeState {
        let w = k.want().clone();
        let s = k.apply(&w, h, p);
        k.set_status(s.clone());
        s.state
    }

    #[test]
    fn keep_awake_is_off_by_default() {
        assert!(!crate::model::Settings::default().keep_awake);
        let k = KeepAwake::new();
        assert_eq!(k.status().state, KeepAwakeState::Off);
        assert!(!k.enabled());
    }

    #[test]
    fn on_without_clients_waits_and_makes_no_request() {
        let (k, mut h, mut p) = (KeepAwake::new(), Held::default(), Fake::default());
        k.set_enabled(true);
        assert_eq!(step(&k, &mut h, &mut p), KeepAwakeState::Waiting);
        assert_eq!(p.n(), (0, 0, 0, 0));
    }

    #[test]
    fn one_request_for_any_number_of_clients_released_with_the_last() {
        let (k, mut h, mut p) = (KeepAwake::new(), Held::default(), Fake::default());
        k.set_enabled(true);
        k.set_clients(1);
        assert_eq!(step(&k, &mut h, &mut p), KeepAwakeState::Active);
        for n in [2, 5, 3, 1] {
            k.set_clients(n);
            assert_eq!(step(&k, &mut h, &mut p), KeepAwakeState::Active);
        }
        assert_eq!(p.n(), (1, 0, 1, 1), "more clients: no second request");
        assert_eq!(k.status().clients, 1);
        k.set_clients(0);
        assert_eq!(step(&k, &mut h, &mut p), KeepAwakeState::Waiting);
        assert_eq!(p.n(), (1, 1, 0, 1));
    }

    #[test]
    fn turning_it_off_releases_at_once_and_off_never_holds() {
        let (k, mut h, mut p) = (KeepAwake::new(), Held::default(), Fake::default());
        k.set_clients(3);
        assert_eq!(step(&k, &mut h, &mut p), KeepAwakeState::Off);
        assert_eq!(p.get().holds, 0, "off: clients alone hold nothing");
        k.set_enabled(true);
        assert_eq!(step(&k, &mut h, &mut p), KeepAwakeState::Active);
        k.set_enabled(false);
        assert_eq!(step(&k, &mut h, &mut p), KeepAwakeState::Off);
        assert_eq!(p.n(), (1, 1, 0, 1));
    }

    #[test]
    fn rapid_toggles_and_client_changes_end_in_one_consistent_request() {
        let (k, mut h, mut p) = (KeepAwake::new(), Held::default(), Fake::default());
        // Several changes between two wakes: only the latest counts.
        for i in 0..50u32 {
            k.set_enabled(i % 2 == 0);
            k.set_clients(i % 3);
            if i % 7 == 0 {
                step(&k, &mut h, &mut p);
            }
            let (_, _, active, most) = p.n();
            assert!(active <= 1 && most <= 1);
        }
        k.set_enabled(true);
        k.set_clients(2);
        assert_eq!(step(&k, &mut h, &mut p), KeepAwakeState::Active);
        assert_eq!(p.get().active, 1);
        k.set_enabled(false);
        k.set_enabled(true);
        k.set_clients(0);
        assert_eq!(step(&k, &mut h, &mut p), KeepAwakeState::Waiting);
        assert_eq!((p.n().2, p.n().3), (0, 1));
    }

    #[test]
    fn a_refused_request_is_reported_and_tried_again_only_on_a_change() {
        let (k, mut h, mut p) = (KeepAwake::new(), Held::default(), Fake::default());
        p.get().fail_hold = Some("refused".into());
        k.set_enabled(true);
        k.set_clients(1);
        assert_eq!(step(&k, &mut h, &mut p), KeepAwakeState::Unavailable);
        assert_eq!(k.status().reason.as_deref(), Some("refused"));
        assert_eq!(p.get().active, 0, "the switch being on doesn't mean the request is in place");
        p.get().fail_hold = None;
        k.set_clients(2);
        assert_eq!(step(&k, &mut h, &mut p), KeepAwakeState::Active);
        assert_eq!((p.n().0, p.n().2), (2, 1));
        assert_eq!(k.status().reason, None);
        // Failing while no client runs is not shown: nothing was asked.
        p.get().fail_hold = Some("refused".into());
        k.set_clients(0);
        assert_eq!(step(&k, &mut h, &mut p), KeepAwakeState::Waiting);
    }

    #[test]
    fn the_same_count_again_does_not_wake_the_worker() {
        let k = KeepAwake::new();
        k.set_enabled(true);
        k.set_clients(2);
        let g = k.want().version;
        k.set_clients(2);
        k.set_enabled(true);
        assert_eq!(k.want().version, g);
        k.set_clients(3);
        assert_ne!(k.want().version, g);
    }

    #[test]
    fn after_resume_the_current_clients_decide() {
        // Sleep and resume change nothing by themselves; the tracker's next poll recounts.
        let (k, mut h, mut p) = (KeepAwake::new(), Held::default(), Fake::default());
        k.set_enabled(true);
        k.set_clients(2);
        step(&k, &mut h, &mut p);
        // The clients ended while the PC slept (manual Sleep still works): released.
        k.set_clients(0);
        assert_eq!(step(&k, &mut h, &mut p), KeepAwakeState::Waiting);
        // Others came back: one request again, not two.
        k.set_clients(1);
        assert_eq!(step(&k, &mut h, &mut p), KeepAwakeState::Active);
        assert_eq!(p.n(), (2, 1, 1, 1));
    }

    fn wait_for(k: &KeepAwake, state: KeepAwakeState) {
        for _ in 0..200 {
            if k.status().state == state {
                return;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        panic!("never {state:?}, still {:?}", k.status().state);
    }

    #[test]
    fn one_worker_and_shutdown_clears_the_request_and_ends_it() {
        let k = Arc::new(KeepAwake::new());
        let p = Fake::default();
        let published = Arc::new(Mutex::new(Vec::new()));
        let (mut wp, pubs) = (p.clone(), published.clone());
        assert!(k.spawn_worker(move |me| me.run(&mut wp, &|s| pubs.lock().unwrap().push(s.state))));
        assert!(!k.spawn_worker(|_| unreachable!("a second worker")), "one worker only");
        k.set_enabled(true);
        k.set_clients(1);
        wait_for(&k, KeepAwakeState::Active);
        assert_eq!(p.get().active, 1);
        k.shut_down();
        assert!(*k.ended.0.lock().unwrap(), "the worker ended");
        assert_eq!((p.n().2, p.n().1), (0, 1), "shutdown cleared the request");
        assert_eq!(k.status().state, KeepAwakeState::Off);
        assert!(published.lock().unwrap().contains(&KeepAwakeState::Active));
    }

    /// The system's execution state as Windows reports it (`CallNtPowerInformation`,
    /// `SystemExecutionState`): ES_SYSTEM_REQUIRED is set while any thread holds automatic sleep off.
    /// Source: https://learn.microsoft.com/en-us/windows/win32/api/powerbase/nf-powerbase-callntpowerinformation
    fn system_state() -> u32 {
        use windows::Win32::System::Power::{CallNtPowerInformation, SystemExecutionState};
        let mut v = 0u32;
        // SAFETY: no input buffer; the output is one ULONG we own, its size given.
        let st = unsafe { CallNtPowerInformation(SystemExecutionState, None, 0, Some((&raw mut v).cast()), 4) };
        assert_eq!(st.0, 0, "CallNtPowerInformation failed: {st:?}");
        v
    }

    /// The real request through the real worker, no Roblox: made on one client, still one on more,
    /// cleared on the last exit and on shutdown. Changes no power setting and never forces sleep.
    /// Inconclusive (says so) when something else on the PC already holds sleep off.
    #[test]
    #[ignore = "makes a real Windows power request; run alone: cargo test real_request -- --ignored --nocapture"]
    fn real_request_is_made_once_and_cleared() {
        let sys = ES_SYSTEM_REQUIRED.0;
        let before = system_state();
        println!("before: system execution state {before:#x}");
        let k = Arc::new(KeepAwake::new());
        assert!(k.spawn_worker(|me| me.run(&mut Real, &|s| println!("status {:?} clients {}", s.state, s.clients))));
        k.set_enabled(true);
        wait_for(&k, KeepAwakeState::Waiting);
        let waiting = system_state();
        k.set_clients(1);
        wait_for(&k, KeepAwakeState::Active);
        let held = system_state();
        k.set_clients(3);
        std::thread::sleep(Duration::from_millis(50));
        let more = system_state();
        k.set_clients(0);
        wait_for(&k, KeepAwakeState::Waiting);
        std::thread::sleep(Duration::from_millis(50));
        let released = system_state();
        k.set_clients(1);
        wait_for(&k, KeepAwakeState::Active);
        k.shut_down();
        std::thread::sleep(Duration::from_millis(50));
        let after = system_state();
        println!("waiting {waiting:#x}, held {held:#x}, 3 clients {more:#x}, last exit {released:#x}, after shutdown {after:#x}");
        assert_ne!(held & sys, 0, "while held, Windows reports ES_SYSTEM_REQUIRED");
        assert_ne!(more & sys, 0);
        if before & sys != 0 || waiting & sys != 0 {
            println!("INCONCLUSIVE release check: something else already held sleep off ({before:#x})");
        } else {
            assert_eq!(released & sys, 0, "cleared on the last client");
            assert_eq!(after & sys, 0, "cleared on shutdown");
            println!("REAL_REQUEST_OK");
        }
    }
}

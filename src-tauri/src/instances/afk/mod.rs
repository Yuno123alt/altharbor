//! Anti-AFK. Roblox disconnects a player after 20 minutes without input (reason 278). While AFK is
//! started (`Control::start`, never by itself after a restart), every `Settings.anti_afk.interval_min`
//! minutes each client in a game whose account has "Use AFK" on (and that wasn't opted out on its
//! card) gets one action through `SendInput`, as a keyboard or mouse sends it:
//!
//! - **F13**: F13 pressed and released by scan code (no game binds F13, so the character doesn't move).
//! - **Zoom nudge**: one mouse-wheel step in, then one out, with the cursor over the client. Roblox
//!   zooms the camera in steps, so the pair aims to put it back where it was; a game that changes
//!   its zoom limits or smoothing meanwhile may leave it slightly off.
//!
//! The client is brought to the front for the action (about 100 ms) and the window that was in front
//! gets the focus back only when it still exists and nobody touched the keyboard or mouse meanwhile.
//! One client at a time, only while the keyboard and mouse have been idle for 5 s
//! (`GetLastInputInfo`); otherwise it waits ("Waiting for you") and looks again 30 s later.
//!
//! Before each input: the client is still the tracked one (same process and start time, so a reused
//! PID never matches), still in a game, its account still on, AFK still running (the `epoch` didn't
//! move), its window still its own, still in front, still not minimized, and (for the wheel) still
//! the window under the cursor. Any change stops the action, with no compensating input. What
//! `SendInput` already queued can't be recalled, and between the last check and Windows delivering
//! the event another window can still take the focus: the checks narrow that race to the few
//! microseconds of one call, they don't close it. Input from other software looks like the user's
//! (only a low-level hook could tell them apart, and AltHarbor installs none).
//!
//! Minimized clients are skipped (no automatic restore or minimize). Nothing is injected into or read
//! from the client; auto-rejoin on the 278 kick stays the fallback, and a game's own idle handling can
//! still move or kick a player.
//!
//! Measured 2026-11-02: keys posted to a window (WM_KEYDOWN, with or without WM_ACTIVATE) and focus
//! without a key don't count as activity and the client is kicked; a real Space or F13 does.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use tauri::{AppHandle, Emitter, Manager};
use windows::Win32::Foundation::{HWND, POINT, RECT};
use windows::Win32::Graphics::Gdi::ClientToScreen;
use windows::Win32::System::SystemInformation::GetTickCount;
use windows::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetLastInputInfo, INPUT, INPUT_0, INPUT_KEYBOARD, INPUT_MOUSE, KEYBD_EVENT_FLAGS, KEYBDINPUT, KEYEVENTF_KEYUP,
    KEYEVENTF_SCANCODE, LASTINPUTINFO, MOUSEEVENTF_MOVE, MOUSEEVENTF_WHEEL, MOUSEINPUT, SendInput, VIRTUAL_KEY,
};
use windows::Win32::UI::WindowsAndMessaging::{
    BringWindowToTop, GA_ROOT, GetAncestor, GetClientRect, GetCursorPos, GetForegroundWindow, GetWindowThreadProcessId, IsIconic,
    IsWindow, SetCursorPos, SetForegroundWindow, WHEEL_DELTA, WindowFromPoint,
};

use super::process;
use crate::App;
use crate::commands::{instances_changed, now_ms};
use crate::model::{AfkAccount, AfkAction, AfkResult, AfkState, AfkStatus, AntiAfk};

mod act;
mod round;
mod real;
#[cfg(test)]
mod tests;

pub use act::*;
pub use round::*;
pub(in crate::instances) use real::*;

/// No keyboard or mouse input for this long counts as the user being away.
const IDLE_MS: u32 = 5_000;
/// The longest the worker sleeps without looking (a Start, Stop or change wakes it at once).
const TICK: Duration = Duration::from_secs(10);
/// After the user was active, a launch or reconnect was under way, or an action failed.
const RETRY: Duration = Duration::from_secs(30);
/// Between two clients of one round, so the previous focus change has settled (an initial value to
/// test, not a proven fix). Start, Stop, a change or shutdown cut it short.
const SPACING: Duration = Duration::from_millis(1500);
/// Skips or failures in a row that are retried after `RETRY`; after that, the next try is a full
/// interval away (no endless 30-second retries).
const MAX_RETRIES: u32 = 3;
/// Spread of the retry delay, per client, so two clients that missed together don't retry together.
const JITTER_MS: u64 = 10_000;
/// Between key down and up, and between the two wheel steps.
const HOLD: Duration = Duration::from_millis(40);
/// F13's set-1 scan code.
const F13: u16 = 0x64;
/// Recent results kept for the page.
const RECENT: usize = 20;
pub const EVENT: &str = "afk://status";
/// Roblox disconnects after 20 idle minutes.
pub const INTERVAL_MIN: std::ops::RangeInclusive<u32> = 1..=19;

/// A client AFK may act on (`Tracker::afk_clients`): in a game, not opted out on its card, not
/// being closed, its process known.
#[derive(Clone, Debug, PartialEq)]
pub struct AfkClient {
    pub id: String,
    pub account_id: i64,
    pub user_id: i64,
    pub pid: u32,
    /// Process start time (FILETIME): with `pid`, the client's identity.
    pub started: u64,
    /// Unix ms of its last action, else of reaching the game.
    pub since: i64,
    /// AltHarbor is relaunching it, or it is reconnecting.
    pub recovering: bool,
}

// ---------- The session's AFK state ----------

/// Whether AFK runs and what it planned. Not stored: a restart starts with AFK stopped.
pub struct Control {
    running: AtomicBool,
    /// Bumped by Start, Stop, a change of settings and shutdown: work started under an older value stops
    /// before its next input.
    epoch: AtomicU64,
    shutdown: AtomicBool,
    /// Wakes the worker (Start, Stop, changes, shutdown) instead of letting it sleep a whole tick.
    wake: (Mutex<bool>, Condvar),
    board: Mutex<Board>,
    /// Worker threads alive (one at most: `spawn` starts it once).
    workers: AtomicUsize,
    spawned: AtomicBool,
    /// The pause between two clients of one round (`SPACING`; shorter in tests).
    spacing: Duration,
}

#[derive(Default)]
struct Board {
    /// Per client id: when its next action is due (monotonic).
    due: HashMap<String, Due>,
    /// Per account: its state on the page, and why.
    state: HashMap<i64, (AfkState, Option<String>)>,
    recent: VecDeque<AfkResult>,
    /// Per client id: skips or failures in a row (reset by a success).
    misses: HashMap<String, u32>,
}

#[derive(Clone, Copy, Debug)]
struct Due {
    at: Instant,
    /// The client's identity when it was planned: a replaced client (new pid or start time) under the
    /// same id is planned afresh.
    pid: u32,
    started: u64,
}

impl Default for Control {
    fn default() -> Self {
        Self::new()
    }
}

impl Control {
    pub fn new() -> Control {
        Control {
            running: AtomicBool::new(false),
            epoch: AtomicU64::new(0),
            shutdown: AtomicBool::new(false),
            wake: (Mutex::new(false), Condvar::new()),
            board: Mutex::new(Board::default()),
            workers: AtomicUsize::new(0),
            spawned: AtomicBool::new(false),
            spacing: SPACING,
        }
    }

    fn board(&self) -> MutexGuard<'_, Board> {
        self.board.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn running(&self) -> bool {
        self.running.load(Ordering::SeqCst)
    }

    pub fn epoch(&self) -> u64 {
        self.epoch.load(Ordering::SeqCst)
    }

    /// Starts AFK when `eligible` (enabled accounts' clients in a game) isn't zero. Starting while
    /// running changes nothing (no second schedule).
    pub fn start(&self, eligible: usize) -> Result<(), String> {
        if eligible == 0 {
            return Err(tr!("Turn on Use AFK for an account that is in a game, then start."));
        }
        if !self.running.swap(true, Ordering::SeqCst) {
            self.epoch.fetch_add(1, Ordering::SeqCst);
            let mut b = self.board();
            b.due.clear();
            b.state.clear();
            drop(b);
            self.notify();
        }
        Ok(())
    }

    /// Stops AFK: pending waits end and no further input is sent (input already handed to Windows
    /// can't be recalled). Stopping while stopped changes nothing.
    pub fn stop(&self) {
        if self.running.swap(false, Ordering::SeqCst) {
            self.epoch.fetch_add(1, Ordering::SeqCst);
            self.board().due.clear();
            self.notify();
        }
    }

    /// Settings changed (interval, action, accounts): work under way stops before its next input and
    /// every client is planned afresh from now, once.
    pub fn changed(&self) {
        self.epoch.fetch_add(1, Ordering::SeqCst);
        let mut b = self.board();
        b.due.clear();
        b.state.clear();
        drop(b);
        self.notify();
    }

    /// AltHarbor is closing: the worker ends at its next look.
    pub fn shut_down(&self) {
        self.shutdown.store(true, Ordering::SeqCst);
        self.running.store(false, Ordering::SeqCst);
        self.epoch.fetch_add(1, Ordering::SeqCst);
        self.notify();
    }

    fn notify(&self) {
        let (lock, cv) = &self.wake;
        *lock.lock().unwrap_or_else(|e| e.into_inner()) = true;
        cv.notify_all();
    }

    /// Sleeps up to `d`, or until woken; true when woken. Never holds the board or any launch lock.
    fn sleep(&self, d: Duration) -> bool {
        let (lock, cv) = &self.wake;
        let mut woken = lock.lock().unwrap_or_else(|e| e.into_inner());
        if !*woken {
            woken = cv.wait_timeout_while(woken, d, |w| !*w).unwrap_or_else(|e| e.into_inner()).0;
        }
        std::mem::replace(&mut *woken, false)
    }

    /// The pause between two clients of one round; true when Start, Stop, a change or shutdown cut it
    /// short. Leaves the wake for the worker's own sleep (it doesn't consume it).
    fn gap(&self) -> bool {
        let (lock, cv) = &self.wake;
        let woken = lock.lock().unwrap_or_else(|e| e.into_inner());
        let (woken, _) = cv.wait_timeout_while(woken, self.spacing, |w| !*w).unwrap_or_else(|e| e.into_inner());
        *woken
    }

    /// Worker threads alive.
    pub fn workers(&self) -> usize {
        self.workers.load(Ordering::SeqCst)
    }

    /// Starts the one worker thread, once; false when it already runs (a second Start, or a second
    /// call, never makes a second worker).
    fn spawn_worker(self: &Arc<Self>, mut round: impl FnMut() -> Duration + Send + 'static) -> bool {
        if self.spawned.swap(true, Ordering::SeqCst) {
            return false;
        }
        let me = self.clone();
        let started = std::thread::Builder::new().name("anti-afk".into()).spawn(move || {
            me.workers.fetch_add(1, Ordering::SeqCst);
            while !me.shutdown.load(Ordering::SeqCst) {
                let wait = round();
                if me.shutdown.load(Ordering::SeqCst) {
                    break;
                }
                me.sleep(wait);
            }
            me.workers.fetch_sub(1, Ordering::SeqCst);
        });
        if let Err(e) = started {
            log::warn!("anti-AFK not running: {e}");
            self.spawned.store(false, Ordering::SeqCst);
            return false;
        }
        true
    }

    fn set_state(&self, account_id: i64, state: AfkState, detail: Option<String>) {
        self.board().state.insert(account_id, (state, detail));
    }

    fn record(&self, account_id: i64, ok: bool, note: String) {
        let mut b = self.board();
        b.recent.push_front(AfkResult { at_ms: now_ms(), account_id, ok, note });
        b.recent.truncate(RECENT);
    }

    /// The page's view: every account, its switch and state, the next action and recent results.
    pub fn status(&self, settings: &AntiAfk, accounts: &[(i64, i64)], clients: &[AfkClient]) -> AfkStatus {
        let running = self.running();
        let b = self.board();
        let now = Instant::now();
        let on = |user_id: i64| settings.user_ids.contains(&user_id);
        let mut next: Option<Instant> = None;
        let rows = accounts
            .iter()
            .map(|&(account_id, user_id)| {
                let has = clients.iter().filter(|c| c.account_id == account_id);
                let due = has.clone().filter_map(|c| b.due.get(&c.id).map(|d| d.at)).min();
                let (state, detail) = if !on(user_id) {
                    (AfkState::Off, None)
                } else if !running {
                    (AfkState::Ready, None)
                } else if has.clone().next().is_none() {
                    (AfkState::Ready, Some(tr!("Not in a game")))
                } else {
                    match b.state.get(&account_id) {
                        // Scheduled too: its detail says why a round waits (a launch, a reconnect).
                        Some((s @ (AfkState::Scheduled | AfkState::WaitingForYou | AfkState::SendingInput | AfkState::Failed), d)) => (*s, d.clone()),
                        _ => (AfkState::Scheduled, None),
                    }
                };
                if running && on(user_id) {
                    next = match (next, due) {
                        (Some(a), Some(b)) => Some(a.min(b)),
                        (a, b) => a.or(b),
                    };
                }
                AfkAccount { account_id, on: on(user_id), state, detail }
            })
            .collect();
        let next_at_ms = next.map(|at| now_ms() + i64::try_from(at.saturating_duration_since(now).as_millis()).unwrap_or(i64::MAX));
        AfkStatus {
            running,
            action: settings.action,
            interval_min: settings.interval_min,
            next_at_ms,
            accounts: rows,
            recent: b.recent.iter().cloned().collect(),
        }
    }
}

/// The tracked clients AFK could act on, with their accounts' Roblox user ids.
pub fn clients(s: &App) -> Vec<AfkClient> {
    let users: HashMap<i64, i64> = s.db.accounts().map(|l| l.into_iter().map(|a| (a.id, a.user_id)).collect()).unwrap_or_default();
    s.tracker
        .afk_clients()
        .into_iter()
        .filter_map(|c| Some(AfkClient { user_id: *users.get(&c.account_id)?, ..c }))
        .collect()
}

/// Clients AFK acts on: in a game, account switched on (pure).
pub fn eligible<'a>(clients: &'a [AfkClient], settings: &AntiAfk) -> Vec<&'a AfkClient> {
    clients.iter().filter(|c| settings.user_ids.contains(&c.user_id)).collect()
}

/// Checks an interval from the page or Settings.
pub fn check_interval(min: u32) -> Result<(), String> {
    if INTERVAL_MIN.contains(&min) {
        Ok(())
    } else {
        Err(tr!("Choose an interval from 1 to 19 minutes: Roblox disconnects after 20 idle minutes."))
    }
}

// ---------- Planning (pure) ----------

/// Plans clients not planned yet (or replaced under the same id): their last action or reaching the
/// game plus the interval, but never in the past. Forgets clients that are gone. Monotonic: the
/// unix-ms `since` is read once, here, and turned into an `Instant`.
fn plan(due: &mut HashMap<String, Due>, clients: &[&AfkClient], every: Duration, now: Instant, now_ms: i64) {
    due.retain(|id, d| clients.iter().any(|c| &c.id == id && c.pid == d.pid && c.started == d.started));
    for c in clients {
        due.entry(c.id.clone()).or_insert_with(|| {
            let left = (c.since + every.as_millis() as i64 - now_ms).clamp(0, every.as_millis() as i64);
            Due { at: now + Duration::from_millis(left as u64), pid: c.pid, started: c.started }
        });
    }
}

/// Ids due now, soonest first. Each client appears once however long the worker was asleep (no
/// catch-up burst): acting reschedules it from the moment it acted.
fn due_now(due: &HashMap<String, Due>, now: Instant) -> Vec<String> {
    let mut v: Vec<_> = due.iter().filter(|(_, d)| d.at <= now).map(|(id, d)| (d.at, id.clone())).collect();
    v.sort();
    v.into_iter().map(|(_, id)| id).collect()
}

/// When a client acts next after `o` (pure): a full interval after a success; after a skip or failure
/// (`misses` in a row, this one included) `RETRY` plus the client's own jitter, never at once, and a
/// full interval once `MAX_RETRIES` is reached; not planned anew after the user's return or a cancel.
fn reschedule(o: &Outcome, every: Duration, misses: u32, id: &str) -> Option<Duration> {
    match o {
        Outcome::Done => Some(every),
        Outcome::NotInFront | Outcome::Skipped(_) | Outcome::Failed { .. } if misses >= MAX_RETRIES => Some(every),
        Outcome::NotInFront | Outcome::Skipped(_) | Outcome::Failed { .. } => Some(RETRY + jitter(id, misses)),
        Outcome::UserBack { .. } | Outcome::Cancelled { .. } => None,
    }
}

/// A delay in `0..JITTER_MS` fixed by the client and the attempt (FNV-1a), so clients that missed in
/// the same round retry at different moments (pure).
fn jitter(id: &str, attempt: u32) -> Duration {
    let h = id.bytes().chain(attempt.to_le_bytes()).fold(0xcbf2_9ce4_8422_2325_u64, |h, b| (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3));
    Duration::from_millis(h % JITTER_MS)
}

/// Why a round waits for recovery: a launch, batch or rejoin under way, or a client reconnecting
/// (pure). AFK holds no launch lock while it waits; it just looks again later.
fn recovery_busy(launching: bool, clients: &[&AfkClient]) -> Option<String> {
    if launching {
        Some(tr!("Waits for the launch or rejoin under way"))
    } else if clients.iter().any(|c| c.recovering) {
        Some(tr!("Waits for a client to reconnect"))
    } else {
        None
    }
}

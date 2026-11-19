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

// ---------- One action (Windows effects behind `Desk`, so it can be tested) ----------

/// A window, as its handle's value.
pub type Win = isize;

/// What an action needs from Windows. `Real` is Windows itself; the tests use a script.
pub trait Desk {
    /// Tick count of the last keyboard or mouse input in the session (ours included).
    fn last_input(&self) -> Option<u32>;
    fn idle_ms(&self) -> u32;
    /// `pid` is still the process that started at `started` (a reused PID doesn't match).
    fn same_process(&self, pid: u32, started: u64) -> bool;
    /// The process's main window and whether it is minimized.
    fn window(&self, pid: u32) -> Option<(Win, bool)>;
    fn owner(&self, w: Win) -> Option<u32>;
    fn is_window(&self, w: Win) -> bool;
    fn minimized(&self, w: Win) -> bool;
    fn foreground(&self) -> Win;
    fn to_front(&mut self, w: Win) -> bool;
    /// One key event; false when Windows took none.
    fn key(&mut self, scan: u16, up: bool) -> bool;
    /// One wheel step (`delta` in WHEEL_DELTA units); false when Windows took none.
    fn wheel(&mut self, delta: i32) -> bool;
    fn cursor(&self) -> Option<(i32, i32)>;
    fn set_cursor(&mut self, at: (i32, i32)) -> bool;
    /// The top-level window under a screen point.
    fn window_at(&self, at: (i32, i32)) -> Win;
    /// The middle of the window's client area, on screen.
    fn center(&self, w: Win) -> Option<(i32, i32)>;
    fn pause(&mut self, d: Duration);
}

/// How one action ended.
#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    Done,
    /// The client didn't come to the front, so nothing was sent; Windows doesn't say why.
    NotInFront,
    /// Nothing was sent (minimized, gone, replaced, covered...): the reason.
    Skipped(String),
    /// Windows refused input: the reason. `partial`: part of the action went out.
    Failed { why: String, partial: bool },
    /// The user touched the keyboard or mouse: what was left wasn't sent and the focus stays with them.
    UserBack { partial: bool },
    /// AFK was stopped, the account switched off or settings changed: nothing more was sent.
    Cancelled { partial: bool },
}

/// What one action targets.
pub struct Target {
    pub pid: u32,
    pub started: u64,
}

/// One action in one client. `cancelled` is asked before every input (Stop, account off, settings
/// change). Never sends compensating input after a cancellation, a change of focus or the user's
/// return; the only exception is F13's key-up after its key-down (a held key would otherwise stay
/// down), and it too is skipped when F13 can no longer go to the client.
pub fn act(d: &mut impl Desk, t: &Target, action: AfkAction, cancelled: &dyn Fn() -> bool) -> Outcome {
    if cancelled() {
        return Outcome::Cancelled { partial: false };
    }
    if !d.same_process(t.pid, t.started) {
        return Outcome::Skipped(tr!("The client closed or was replaced"));
    }
    let Some((w, minimized)) = d.window(t.pid) else {
        return Outcome::Skipped(tr!("The client has no window"));
    };
    if minimized {
        return Outcome::Skipped(tr!("Minimized, so skipped"));
    }
    let prev = d.foreground();
    if !d.to_front(w) {
        return Outcome::NotInFront;
    }
    // `ours` is re-read after each of our inputs in case it moves the last-input time (measured
    // 2026-11-12: injected input didn't move it here), so anything newer is someone else's.
    let mut ours = d.last_input();
    let partial = |o: Outcome| match o {
        Outcome::Cancelled { .. } => Outcome::Cancelled { partial: true },
        Outcome::UserBack { .. } => Outcome::UserBack { partial: true },
        Outcome::Skipped(why) => Outcome::Failed { why, partial: true },
        o => o,
    };
    let outcome = 'act: {
        if let Some(stop) = still(d, t, w, ours, cancelled) {
            break 'act stop;
        }
        match action {
            AfkAction::F13 => {
                if !d.key(F13, false) {
                    break 'act Outcome::Failed { why: tr!("Windows didn't take the key press"), partial: false };
                }
                ours = d.last_input();
                d.pause(HOLD);
                // The key-up goes out as long as the client is still the one in front, so F13 isn't left
                // held; even after a cancel or the user's return (it releases, it doesn't add input).
                let can_release = d.foreground() == w && d.owner(w) == Some(t.pid);
                let back = d.last_input() != ours;
                let up = can_release && d.key(F13, true);
                ours = d.last_input();
                if back {
                    break 'act Outcome::UserBack { partial: true };
                }
                if cancelled() {
                    break 'act Outcome::Cancelled { partial: true };
                }
                if !up {
                    break 'act Outcome::Failed { why: tr!("The key release didn't go through"), partial: true };
                }
                Outcome::Done
            }
            AfkAction::Zoom => {
                let Some(at) = d.center(w) else {
                    break 'act Outcome::Skipped(tr!("The client has no window"));
                };
                // The wheel goes to the window under the cursor: only over the client, uncovered.
                if d.window_at(at) != w {
                    break 'act Outcome::Skipped(tr!("The client is covered by another window"));
                }
                let Some(home) = d.cursor() else {
                    break 'act Outcome::Failed { why: tr!("The cursor couldn't be read"), partial: false };
                };
                if !d.set_cursor(at) {
                    break 'act Outcome::Failed { why: tr!("The cursor couldn't be placed over the client"), partial: false };
                }
                ours = d.last_input();
                let done = 'pair: {
                    if let Some(stop) = still(d, t, w, ours, cancelled) {
                        break 'pair stop;
                    }
                    if d.window_at(at) != w || d.cursor() != Some(at) {
                        break 'pair Outcome::Skipped(tr!("The client is covered by another window"));
                    }
                    if !d.wheel(WHEEL_DELTA as i32) {
                        break 'pair Outcome::Failed { why: tr!("Windows didn't take the scroll"), partial: false };
                    }
                    ours = d.last_input();
                    d.pause(HOLD);
                    // The scroll-out only when everything still holds: never after a cancel, the user's
                    // return or a change of focus (it would land in the wrong window).
                    if let Some(stop) = still(d, t, w, ours, cancelled) {
                        break 'pair partial(stop);
                    }
                    if d.window_at(at) != w || d.cursor() != Some(at) {
                        break 'pair Outcome::Failed { why: tr!("The client is covered by another window"), partial: true };
                    }
                    if !d.wheel(-(WHEEL_DELTA as i32)) {
                        break 'pair Outcome::Failed { why: tr!("The scroll back didn't go through"), partial: true };
                    }
                    ours = d.last_input();
                    Outcome::Done
                };
                // The cursor goes back only if nobody moved it meanwhile.
                if d.last_input() == ours && d.cursor() == Some(at) {
                    d.set_cursor(home);
                    ours = d.last_input();
                }
                done
            }
        }
    };
    // The focus goes back only to a window that still exists, while the client is still in front and
    // nobody has touched the keyboard or mouse: never stolen back from the user.
    // (F13's key-up refreshes `ours` even after the user's return, hence the explicit UserBack check.)
    let user_back = matches!(outcome, Outcome::UserBack { .. });
    if !user_back && prev != 0 && prev != w && d.is_window(prev) && d.foreground() == w && d.last_input() == ours && !d.to_front(prev) {
        log::debug!("anti-AFK: the previous window didn't take the focus back");
    }
    outcome
}

/// Everything that must still hold right before an input goes out: not cancelled, nobody else's
/// input since ours, the same process, its own window, not minimized, in front.
fn still(d: &impl Desk, t: &Target, w: Win, ours: Option<u32>, cancelled: &dyn Fn() -> bool) -> Option<Outcome> {
    if cancelled() {
        return Some(Outcome::Cancelled { partial: false });
    }
    if d.last_input() != ours {
        return Some(Outcome::UserBack { partial: false });
    }
    if !d.same_process(t.pid, t.started) || d.owner(w) != Some(t.pid) || d.minimized(w) {
        return Some(Outcome::Skipped(tr!("The client closed or was replaced")));
    }
    if d.foreground() != w {
        return Some(Outcome::Skipped(tr!("Another window took the focus")));
    }
    None
}

// ---------- The worker ----------

/// Starts the one AFK worker for the app's lifetime (its own thread: focus changes and `SendInput`
/// block briefly). Idle while AFK is stopped.
pub fn spawn(app: AppHandle) {
    let ctl = app.state::<App>().afk.clone();
    let me = ctl.clone();
    ctl.spawn_worker(move || round(&me, &AppWorld(&app), &mut Real));
}

/// What a round needs from the rest of AltHarbor (`AppWorld`; the tests use a fake one), so the
/// round itself can be tested whole.
trait World {
    fn settings(&self) -> Result<AntiAfk, String>;
    /// The tracked clients AFK could act on (`clients`).
    fn clients(&self) -> Vec<AfkClient>;
    /// A launch, batch or rejoin is under way (`Bulk::any_busy`).
    fn launching(&self) -> bool;
    fn hung(&self, pid: u32) -> bool;
    fn mark_afk(&self, id: &str, at_ms: i64);
    /// The page's status changed (`afk://status`).
    fn publish(&self);
    /// A client's last-action time changed (the instances list).
    fn instances_changed(&self);
}

struct AppWorld<'a>(&'a AppHandle);

impl World for AppWorld<'_> {
    fn settings(&self) -> Result<AntiAfk, String> {
        self.0.state::<App>().db.settings().map(|v| v.anti_afk).map_err(|e| e.to_string())
    }
    fn clients(&self) -> Vec<AfkClient> {
        clients(&self.0.state::<App>())
    }
    fn launching(&self) -> bool {
        self.0.state::<App>().bulk.any_busy()
    }
    fn hung(&self, pid: u32) -> bool {
        process::hung(pid)
    }
    fn mark_afk(&self, id: &str, at_ms: i64) {
        self.0.state::<App>().tracker.mark_afk(id, at_ms);
    }
    fn publish(&self) {
        publish(self.0);
    }
    fn instances_changed(&self) {
        instances_changed(self.0);
    }
}

/// One round; how long to wait before the next.
fn round(ctl: &Control, w: &impl World, d: &mut impl Desk) -> Duration {
    if !ctl.running() {
        return TICK;
    }
    let epoch = ctl.epoch();
    let v = match w.settings() {
        Ok(v) => v,
        Err(e) => {
            log::warn!("anti-AFK: could not read settings: {e}");
            return TICK;
        }
    };
    let all = w.clients();
    let clients = eligible(&all, &v);
    let every = Duration::from_secs(u64::from(v.interval_min.clamp(*INTERVAL_MIN.start(), *INTERVAL_MIN.end())) * 60);
    let now = Instant::now();
    let due = {
        let mut b = ctl.board();
        plan(&mut b.due, &clients, every, now, now_ms());
        due_now(&b.due, now)
    };
    let next_wait = |ctl: &Control| {
        let b = ctl.board();
        b.due.values().map(|x| x.at.saturating_duration_since(Instant::now())).min().unwrap_or(TICK).min(TICK)
    };
    if due.is_empty() {
        w.publish();
        return next_wait(ctl);
    }
    let accounts_of = |ids: &[String]| clients.iter().filter(|c| ids.contains(&c.id)).map(|c| c.account_id).collect::<HashSet<_>>();
    if let Some(why) = recovery_busy(w.launching(), &clients) {
        for a in accounts_of(&due) {
            ctl.set_state(a, AfkState::Scheduled, Some(why.clone()));
        }
        w.publish();
        return RETRY;
    }
    if d.idle_ms() < IDLE_MS {
        for a in accounts_of(&due) {
            ctl.set_state(a, AfkState::WaitingForYou, None);
        }
        w.publish();
        return RETRY;
    }
    let mut retry = false;
    for (n, id) in due.iter().enumerate() {
        let Some(c) = clients.iter().find(|c| &c.id == id) else { continue };
        if n > 0 {
            // Let the previous client's focus change settle. Stop or a change cuts it short (checked
            // just below); the user may have come back meanwhile.
            ctl.gap();
            if d.idle_ms() < IDLE_MS {
                for a in accounts_of(&due[n..]) {
                    ctl.set_state(a, AfkState::WaitingForYou, None);
                }
                w.instances_changed();
                w.publish();
                return RETRY;
            }
        }
        let user_id = c.user_id;
        // Stop, a change of settings or this account switched off: nothing more this round.
        let cancelled = || {
            ctl.epoch() != epoch || !ctl.running() || !w.settings().is_ok_and(|v| v.user_ids.contains(&user_id))
        };
        if cancelled() {
            break;
        }
        if w.hung(c.pid) {
            ctl.set_state(c.account_id, AfkState::Failed, Some(tr!("The client isn't responding")));
            retry = true;
            continue;
        }
        ctl.set_state(c.account_id, AfkState::SendingInput, None);
        w.publish();
        let outcome = act(d, &Target { pid: c.pid, started: c.started }, v.action, &cancelled);
        let note = describe(v.action, &outcome);
        let misses = {
            let mut b = ctl.board();
            let m = match outcome {
                Outcome::Done => 0,
                Outcome::NotInFront | Outcome::Skipped(_) | Outcome::Failed { .. } => b.misses.get(&c.id).copied().unwrap_or(0) + 1,
                Outcome::UserBack { .. } | Outcome::Cancelled { .. } => b.misses.get(&c.id).copied().unwrap_or(0),
            };
            b.misses.insert(c.id.clone(), m);
            m
        };
        if let Some(after) = reschedule(&outcome, every, misses, &c.id) {
            ctl.board().due.insert(c.id.clone(), Due { at: Instant::now() + after, pid: c.pid, started: c.started });
        }
        match &outcome {
            Outcome::Done => {
                log::info!("anti-AFK: {:?} in instance {}", v.action, c.id);
                w.mark_afk(&c.id, now_ms());
                ctl.set_state(c.account_id, AfkState::Scheduled, None);
                ctl.record(c.account_id, true, note);
            }
            Outcome::UserBack { .. } => {
                ctl.set_state(c.account_id, AfkState::WaitingForYou, None);
                ctl.record(c.account_id, false, note);
                w.publish();
                return RETRY;
            }
            Outcome::Cancelled { .. } => {
                ctl.set_state(c.account_id, AfkState::Ready, None);
                if !matches!(outcome, Outcome::Cancelled { partial: false }) {
                    ctl.record(c.account_id, false, note);
                }
                break;
            }
            Outcome::NotInFront => {
                log::info!("anti-AFK: instance {}: skipped, not in front ({misses} in a row)", c.id);
                let detail = if misses >= MAX_RETRIES {
                    tr!("Windows didn't switch to the client several times; tries again at the next interval")
                } else {
                    tr!("Windows didn't switch to the client; tries again shortly")
                };
                ctl.set_state(c.account_id, AfkState::Scheduled, Some(detail));
                ctl.record(c.account_id, false, note);
                retry = true;
            }
            Outcome::Skipped(why) | Outcome::Failed { why, .. } => {
                log::info!("anti-AFK: instance {}: {why}", c.id);
                ctl.set_state(c.account_id, AfkState::Failed, Some(why.clone()));
                ctl.record(c.account_id, false, note);
                retry = true;
            }
        }
    }
    w.instances_changed();
    w.publish();
    if retry { RETRY.min(next_wait(ctl).max(Duration::from_secs(1))) } else { next_wait(ctl) }
}

/// A result's line on the page (no account details: the page names the account).
fn describe(action: AfkAction, o: &Outcome) -> String {
    let what = match action {
        AfkAction::F13 => tr!("F13 key"),
        AfkAction::Zoom => tr!("Zoom nudge"),
    };
    match o {
        Outcome::Done => tr!("{what} sent", what = what),
        Outcome::NotInFront => tr!("Skipped: Windows didn't switch to the client"),
        Outcome::Skipped(why) => why.clone(),
        Outcome::Failed { why, partial: true } => tr!("{why} (only part of the action went out)", why = why),
        Outcome::Failed { why, .. } => why.clone(),
        Outcome::UserBack { partial: true } => tr!("You used the PC: the rest of the action was left out"),
        Outcome::UserBack { .. } => tr!("You used the PC: nothing was sent"),
        Outcome::Cancelled { .. } => tr!("Stopped: the rest of the action was left out"),
    }
}

/// The page's view now, for the command and the event.
pub fn status(s: &App) -> AfkStatus {
    let v = s.db.settings().map(|v| v.anti_afk).unwrap_or_default();
    let accounts: Vec<(i64, i64)> = s.db.accounts().map(|l| l.into_iter().map(|a| (a.id, a.user_id)).collect()).unwrap_or_default();
    s.afk.status(&v, &accounts, &clients(s))
}

pub fn publish(app: &AppHandle) {
    let _ = app.emit(EVENT, status(&app.state::<App>()));
}

// ---------- Windows ----------

/// Windows itself.
struct Real;

fn hwnd(w: Win) -> HWND {
    HWND(w as *mut core::ffi::c_void)
}

impl Desk for Real {
    fn last_input(&self) -> Option<u32> {
        last_input()
    }
    fn idle_ms(&self) -> u32 {
        let Some(t) = last_input() else {
            log::warn!("anti-AFK: GetLastInputInfo failed: {}", std::io::Error::last_os_error());
            return 0;
        };
        // SAFETY: no arguments; the tick count wraps the same way dwTime does.
        unsafe { GetTickCount() }.wrapping_sub(t)
    }
    fn same_process(&self, pid: u32, started: u64) -> bool {
        use windows::Win32::System::Threading::{PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE};
        process::open(pid, PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE).and_then(|h| process::started(*h)) == Some(started)
    }
    fn window(&self, pid: u32) -> Option<(Win, bool)> {
        process::main_window(pid).map(|(h, min)| (h.0 as Win, min))
    }
    fn owner(&self, w: Win) -> Option<u32> {
        let mut pid = 0u32;
        // SAFETY: reads a window's owner into a local; a gone window gives 0.
        unsafe { GetWindowThreadProcessId(hwnd(w), Some(&raw mut pid)) };
        (pid != 0).then_some(pid)
    }
    fn is_window(&self, w: Win) -> bool {
        // SAFETY: only asks whether the handle is a window.
        unsafe { IsWindow(Some(hwnd(w))) }.as_bool()
    }
    fn minimized(&self, w: Win) -> bool {
        // SAFETY: reads one window's state.
        unsafe { IsIconic(hwnd(w)) }.as_bool()
    }
    fn foreground(&self) -> Win {
        // SAFETY: reads which window is in front.
        unsafe { GetForegroundWindow() }.0 as Win
    }
    fn to_front(&mut self, w: Win) -> bool {
        let before = front_process();
        let (ok, trace) = to_front_traced(hwnd(w));
        if ok {
            log::debug!("anti-AFK: focus switch to the client: {trace} (in front before: {before})");
        } else {
            log::info!("anti-AFK: the client didn't come to the front: {trace} (in front before: {before}, after: {})", front_process());
        }
        ok
    }
    fn key(&mut self, scan: u16, up: bool) -> bool {
        let flags = if up { KEYEVENTF_SCANCODE | KEYEVENTF_KEYUP } else { KEYEVENTF_SCANCODE };
        key(VIRTUAL_KEY(0), scan, flags)
    }
    fn wheel(&mut self, delta: i32) -> bool {
        let input = INPUT {
            r#type: INPUT_MOUSE,
            Anonymous: INPUT_0 { mi: MOUSEINPUT { mouseData: delta as u32, dwFlags: MOUSEEVENTF_WHEEL, ..Default::default() } },
        };
        // SAFETY: one fully initialised mouse INPUT and its size, as SendInput requires.
        let sent = unsafe { SendInput(&[input], size_of::<INPUT>() as i32) } == 1;
        if !sent {
            log::warn!("anti-AFK: SendInput sent no scroll: {}", std::io::Error::last_os_error());
        }
        sent
    }
    fn cursor(&self) -> Option<(i32, i32)> {
        let mut p = POINT::default();
        // SAFETY: writes the cursor position into a local.
        unsafe { GetCursorPos(&mut p) }.is_ok().then_some((p.x, p.y))
    }
    fn set_cursor(&mut self, at: (i32, i32)) -> bool {
        // SAFETY: moves the cursor; no other state.
        unsafe { SetCursorPos(at.0, at.1) }.is_ok()
    }
    fn window_at(&self, at: (i32, i32)) -> Win {
        // SAFETY: reads the window at a point and its top-level ancestor.
        unsafe { GetAncestor(WindowFromPoint(POINT { x: at.0, y: at.1 }), GA_ROOT) }.0 as Win
    }
    fn center(&self, w: Win) -> Option<(i32, i32)> {
        let mut r = RECT::default();
        // SAFETY: reads the client rectangle into a local; a gone window fails.
        unsafe { GetClientRect(hwnd(w), &mut r) }.ok()?;
        let mut p = POINT { x: (r.right - r.left) / 2, y: (r.bottom - r.top) / 2 };
        // SAFETY: converts a local point to screen coordinates.
        unsafe { ClientToScreen(hwnd(w), &mut p) }.as_bool().then_some((p.x, p.y))
    }
    fn pause(&mut self, d: Duration) {
        std::thread::sleep(d);
    }
}

/// Tick count of the last keyboard or mouse input anywhere in the session (ours included);
/// None if it can't be read.
fn last_input() -> Option<u32> {
    let mut li = LASTINPUTINFO { cbSize: size_of::<LASTINPUTINFO>() as u32, dwTime: 0 };
    // SAFETY: `li` is a local with cbSize set, as GetLastInputInfo requires.
    unsafe { GetLastInputInfo(&mut li) }.as_bool().then_some(li.dwTime)
}

/// Brings `hwnd` to the front: plainly; else attached to the input of the window in front
/// (whose thread may hand the focus over); else after a zero-movement mouse input, which makes
/// this process the last input source and so lifts Windows' foreground lock without any window
/// reacting (an ALT tap would open menus).
pub(super) fn to_front(hwnd: HWND) -> bool {
    to_front_traced(hwnd).0
}

/// `to_front`, plus what each attempt returned and whether the window was in front right after it.
/// Observations only: Windows doesn't say why a switch didn't happen, so the trace doesn't either.
fn to_front_traced(hwnd: HWND) -> (bool, String) {
    // SAFETY: reads which window is in front.
    let front = || unsafe { GetForegroundWindow() } == hwnd;
    let mut trace = Vec::new();
    // SAFETY: a window-manager call on a top-level window handle; one that is gone just fails.
    let ok = unsafe { SetForegroundWindow(hwnd) }.as_bool();
    let now = front();
    trace.push(format!("SetForegroundWindow returned {ok}, in front: {now}"));
    if ok && now {
        return (true, trace.join("; "));
    }
    // SAFETY: attaches this thread's input to the foreground window's thread only for these
    // calls and detaches it again; both thread ids are live (ours, the window's owner).
    let attached = unsafe {
        let fg_thread = GetWindowThreadProcessId(GetForegroundWindow(), None);
        let me = GetCurrentThreadId();
        if fg_thread == 0 || fg_thread == me {
            None
        } else if AttachThreadInput(me, fg_thread, true).as_bool() {
            let _ = BringWindowToTop(hwnd);
            let _ = SetForegroundWindow(hwnd);
            let _ = AttachThreadInput(me, fg_thread, false);
            Some(true)
        } else {
            Some(false)
        }
    };
    let now = front();
    trace.push(match attached {
        None => format!("input attach not tried (no other window thread), in front: {now}"),
        Some(a) => format!("AttachThreadInput returned {a}, in front: {now}"),
    });
    if now {
        return (true, trace.join("; "));
    }
    let nudge = INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 { mi: MOUSEINPUT { dx: 0, dy: 0, dwFlags: MOUSEEVENTF_MOVE, ..Default::default() } },
    };
    // SAFETY: one fully initialised mouse INPUT and its size, as SendInput requires.
    let sent = unsafe { SendInput(&[nudge], size_of::<INPUT>() as i32) } == 1;
    // SAFETY: as the first SetForegroundWindow.
    let ok = unsafe { SetForegroundWindow(hwnd) }.as_bool();
    let now = front();
    trace.push(format!("zero-move input sent: {sent}, SetForegroundWindow returned {ok}, in front: {now}"));
    (now, trace.join("; "))
}

/// The executable of the process whose window is in front (no title), for the focus log.
fn front_process() -> String {
    let mut pid = 0u32;
    // SAFETY: reads the foreground window's owner into a local.
    unsafe { GetWindowThreadProcessId(GetForegroundWindow(), Some(&raw mut pid)) };
    process::exe_name(pid).unwrap_or_else(|| "unknown".into())
}

/// One key event through `SendInput`; false when Windows took none.
fn key(vk: VIRTUAL_KEY, scan: u16, flags: KEYBD_EVENT_FLAGS) -> bool {
    let input = INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: vk, wScan: scan, dwFlags: flags, time: 0, dwExtraInfo: 0 } },
    };
    // SAFETY: one fully initialised keyboard INPUT and its size, as SendInput requires.
    let sent = unsafe { SendInput(&[input], size_of::<INPUT>() as i32) } == 1;
    if !sent {
        log::warn!("anti-AFK: SendInput sent no key: {}", std::io::Error::last_os_error());
    }
    sent
}

#[cfg(test)]
mod tests {
    //! Behaviour tests against a scripted desktop (`Mock`): no window, key or wheel event reaches
    //! Windows here. `act`'s pauses are where the script lets "the world" change (the user, another
    //! window, a Stop), since those are the gaps between two inputs.
    use super::*;
    use std::cell::Cell;
    use std::rc::Rc;

    const CLIENT: Win = 100;
    /// The user's window, in front before the action.
    const OTHER: Win = 200;
    /// Some third window (a popup, another app).
    const THIRD: Win = 300;
    const PID: u32 = 4242;
    const STARTED: u64 = 777;
    /// The client's centre on screen.
    const AT: (i32, i32) = (500, 400);
    /// Where the user's cursor rests.
    const HOME: (i32, i32) = (10, 10);
    const IN: i32 = WHEEL_DELTA as i32;

    #[derive(Debug, Clone, PartialEq)]
    enum Ev {
        Front(Win),
        Key(u16, bool),
        Wheel(i32),
        Cursor((i32, i32)),
        /// The moment `cancelled()` first answered true.
        CancelSeen,
    }

    type Hook = Box<dyn FnOnce(&mut Mock) + Send>;

    struct Mock {
        ev: Arc<Mutex<Vec<Ev>>>,
        /// Last-input tick: our key/wheel input and the user's both move it.
        tick: u32,
        fg: Win,
        cursor: (i32, i32),
        alive: HashSet<Win>,
        /// Start time of the process now at `PID`; None once it closed.
        proc_started: Option<u64>,
        minimized: bool,
        covered: bool,
        refuse_front: bool,
        keys_ok: usize,
        wheels_ok: usize,
        /// Run one per `pause`, in order.
        pauses: VecDeque<Hook>,
        /// Milliseconds since the last keyboard or mouse input.
        idle: u32,
        /// More clients (pid -> window), started at `STARTED`; each one's centre is `(window, 0)`.
        more: HashMap<u32, Win>,
    }

    impl Mock {
        fn new() -> Mock {
            Mock {
                ev: Arc::default(),
                tick: 1,
                fg: OTHER,
                cursor: HOME,
                alive: [CLIENT, OTHER, THIRD].into_iter().collect(),
                proc_started: Some(STARTED),
                minimized: false,
                covered: false,
                refuse_front: false,
                keys_ok: usize::MAX,
                wheels_ok: usize::MAX,
                pauses: VecDeque::new(),
                idle: 60_000,
                more: HashMap::new(),
            }
        }
        fn then(mut self, h: impl FnOnce(&mut Mock) + Send + 'static) -> Mock {
            self.pauses.push_back(Box::new(h));
            self
        }
        /// A second (third...) client: process `pid`, window `w`.
        fn with_client(mut self, pid: u32, w: Win) -> Mock {
            self.more.insert(pid, w);
            self.alive.insert(w);
            self
        }
        fn events(&self) -> Vec<Ev> {
            self.ev.lock().unwrap().clone()
        }
        fn wheels(&self) -> Vec<i32> {
            self.events().into_iter().filter_map(|e| if let Ev::Wheel(d) = e { Some(d) } else { None }).collect()
        }
        fn fronts(&self) -> usize {
            self.events().iter().filter(|e| matches!(e, Ev::Front(_))).count()
        }
        /// A physical mouse move by the user.
        fn user_moves_mouse(&mut self, to: (i32, i32)) {
            self.tick += 1;
            self.cursor = to;
        }
        fn run(&mut self, action: AfkAction) -> Outcome {
            self.run_with(action, || false)
        }
        fn run_with(&mut self, action: AfkAction, cancel: impl Fn() -> bool + 'static) -> Outcome {
            let ev = self.ev.clone();
            let seen = Cell::new(false);
            let cancelled = move || {
                let c = cancel();
                if c && !seen.replace(true) {
                    ev.lock().unwrap().push(Ev::CancelSeen);
                }
                c
            };
            act(self, &Target { pid: PID, started: STARTED }, action, &cancelled)
        }
    }

    impl Desk for Mock {
        fn last_input(&self) -> Option<u32> {
            Some(self.tick)
        }
        fn idle_ms(&self) -> u32 {
            self.idle
        }
        fn same_process(&self, pid: u32, started: u64) -> bool {
            (pid == PID && self.proc_started == Some(started)) || (self.more.contains_key(&pid) && started == STARTED)
        }
        fn window(&self, pid: u32) -> Option<(Win, bool)> {
            if pid == PID {
                return self.proc_started.is_some().then_some((CLIENT, self.minimized));
            }
            self.more.get(&pid).map(|&w| (w, false))
        }
        fn owner(&self, w: Win) -> Option<u32> {
            match w {
                CLIENT if self.proc_started == Some(STARTED) => Some(PID),
                CLIENT => None,
                w if self.more.values().any(|&m| m == w) => self.more.iter().find(|&(_, &m)| m == w).map(|(&p, _)| p),
                w if self.alive.contains(&w) => Some(1),
                _ => None,
            }
        }
        fn is_window(&self, w: Win) -> bool {
            self.alive.contains(&w)
        }
        fn minimized(&self, _: Win) -> bool {
            self.minimized
        }
        fn foreground(&self) -> Win {
            self.fg
        }
        fn to_front(&mut self, w: Win) -> bool {
            if self.refuse_front || !self.alive.contains(&w) {
                return false;
            }
            self.ev.lock().unwrap().push(Ev::Front(w));
            self.fg = w;
            true
        }
        fn key(&mut self, scan: u16, up: bool) -> bool {
            if self.keys_ok == 0 {
                return false;
            }
            self.keys_ok -= 1;
            self.ev.lock().unwrap().push(Ev::Key(scan, up));
            self.tick += 1;
            true
        }
        fn wheel(&mut self, delta: i32) -> bool {
            if self.wheels_ok == 0 {
                return false;
            }
            self.wheels_ok -= 1;
            self.ev.lock().unwrap().push(Ev::Wheel(delta));
            self.tick += 1;
            true
        }
        fn cursor(&self) -> Option<(i32, i32)> {
            Some(self.cursor)
        }
        fn set_cursor(&mut self, at: (i32, i32)) -> bool {
            // SetCursorPos isn't input: it doesn't move the last-input time.
            self.ev.lock().unwrap().push(Ev::Cursor(at));
            self.cursor = at;
            true
        }
        fn window_at(&self, at: (i32, i32)) -> Win {
            if let Some(&w) = self.more.values().find(|&&w| (w as i32, 0) == at) {
                return w;
            }
            match (at == AT, self.covered) {
                (false, _) => 0,
                (true, true) => THIRD,
                (true, false) => CLIENT,
            }
        }
        fn center(&self, w: Win) -> Option<(i32, i32)> {
            if self.more.values().any(|&m| m == w) {
                return Some((w as i32, 0));
            }
            (w == CLIENT).then_some(AT)
        }
        fn pause(&mut self, _: Duration) {
            if let Some(h) = self.pauses.pop_front() {
                h(self);
            }
        }
    }

    fn client(id: &str, user_id: i64, pid: u32, since: i64) -> AfkClient {
        AfkClient { id: id.into(), account_id: user_id * 10, user_id, pid, started: STARTED, since, recovering: false }
    }

    fn settings(user_ids: &[i64]) -> AntiAfk {
        AntiAfk { user_ids: user_ids.to_vec(), ..AntiAfk::default() }
    }

    /// Polls `f` for up to 2 s.
    fn until(f: impl Fn() -> bool) -> bool {
        for _ in 0..400 {
            if f() {
                return true;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        f()
    }

    #[test]
    fn start_and_stop_toggle_one_worker_and_bump_the_epoch() {
        let ctl = Arc::new(Control::new());
        let rounds = Arc::new(AtomicUsize::new(0));
        let r = rounds.clone();
        assert!(ctl.spawn_worker(move || {
            r.fetch_add(1, Ordering::SeqCst);
            Duration::from_millis(5)
        }));
        assert!(!ctl.spawn_worker(|| TICK), "a second spawn makes no second worker");
        assert!(until(|| ctl.workers() == 1));
        let e0 = ctl.epoch();
        ctl.board().due.insert("x".into(), Due { at: Instant::now(), pid: 1, started: 1 });
        ctl.start(1).unwrap();
        assert!(ctl.running());
        assert_eq!(ctl.epoch(), e0 + 1);
        assert!(ctl.board().due.is_empty(), "Start plans afresh");
        ctl.start(1).unwrap();
        assert_eq!(ctl.epoch(), e0 + 1, "Start while running changes nothing");
        ctl.stop();
        assert!(!ctl.running());
        assert_eq!(ctl.epoch(), e0 + 2);
        ctl.stop();
        assert_eq!(ctl.epoch(), e0 + 2, "Stop while stopped changes nothing");
        // Repeated Start/Stop: each toggle bumps once, still one worker.
        for _ in 0..50 {
            ctl.start(1).unwrap();
            ctl.stop();
        }
        assert_eq!(ctl.epoch(), e0 + 102);
        assert_eq!(ctl.workers(), 1);
        assert!(until(|| rounds.load(Ordering::SeqCst) > 0));
        ctl.shut_down();
        assert!(until(|| ctl.workers() == 0));
    }

    #[test]
    fn start_needs_an_enabled_eligible_client() {
        let ctl = Control::new();
        assert!(ctl.start(0).is_err());
        assert!(!ctl.running());
        assert_eq!(ctl.epoch(), 0);
        let all = [client("a", 1, 11, 0), client("b", 2, 12, 0)];
        assert!(eligible(&all, &settings(&[])).is_empty());
        let on = eligible(&all, &settings(&[2, 9]));
        assert_eq!(on.iter().map(|c| c.id.as_str()).collect::<Vec<_>>(), ["b"]);
        ctl.start(on.len()).unwrap();
        assert!(ctl.running());
    }

    #[test]
    fn turning_an_account_off_while_it_waits_cancels_its_action() {
        // Switched off between the two scrolls: no scroll-out.
        let off = Arc::new(AtomicBool::new(false));
        let o = off.clone();
        let mut m = Mock::new().then(move |_| o.store(true, Ordering::SeqCst));
        assert_eq!(m.run_with(AfkAction::Zoom, move || off.load(Ordering::SeqCst)), Outcome::Cancelled { partial: true });
        assert_eq!(m.wheels(), [IN]);
        // Switched off before its turn: nothing at all.
        let mut m = Mock::new();
        assert_eq!(m.run_with(AfkAction::F13, || true), Outcome::Cancelled { partial: false });
        assert_eq!(m.events(), [Ev::CancelSeen]);
        // It leaves the plan and shows as Off.
        let all = [client("a", 1, 11, 0)];
        let mut due = HashMap::new();
        plan(&mut due, &eligible(&all, &settings(&[1])), Duration::from_secs(60), Instant::now(), now_ms());
        assert_eq!(due.len(), 1);
        plan(&mut due, &eligible(&all, &settings(&[])), Duration::from_secs(60), Instant::now(), now_ms());
        assert!(due.is_empty());
        let ctl = Control::new();
        ctl.start(1).unwrap();
        let st = ctl.status(&settings(&[]), &[(10, 1)], &all);
        assert_eq!(st.accounts[0].state, AfkState::Off);
        assert!(st.next_at_ms.is_none());
    }

    #[test]
    fn interval_is_validated_and_a_change_reschedules_without_duplicates() {
        for bad in [0, 20, 60] {
            assert!(check_interval(bad).is_err(), "{bad}");
        }
        for ok in [1, 15, 19] {
            assert!(check_interval(ok).is_ok(), "{ok}");
        }
        let ctl = Control::new();
        ctl.start(1).unwrap();
        let all = [client("a", 1, 11, now_ms()), client("b", 2, 12, now_ms())];
        let on = eligible(&all, &settings(&[1, 2]));
        let now = Instant::now();
        plan(&mut ctl.board().due, &on, Duration::from_secs(15 * 60), now, now_ms());
        let e = ctl.epoch();
        ctl.changed();
        assert_eq!(ctl.epoch(), e + 1, "work under the old interval stops");
        assert!(ctl.board().due.is_empty());
        for _ in 0..3 {
            plan(&mut ctl.board().due, &on, Duration::from_secs(5 * 60), now, now_ms());
        }
        let b = ctl.board();
        assert_eq!(b.due.len(), 2, "one plan per client however often it is planned");
        assert!(b.due.values().all(|d| d.at <= now + Duration::from_secs(5 * 60)), "the new, shorter interval applies");
    }

    #[test]
    fn after_sleep_each_client_acts_once_not_a_burst() {
        let every = Duration::from_secs(15 * 60);
        let now = Instant::now();
        let hours_ago = now_ms() - 3 * 3_600_000;
        let all = [client("a", 1, 11, hours_ago), client("b", 2, 12, hours_ago), client("c", 3, 13, now_ms())];
        let on = eligible(&all, &settings(&[1, 2, 3]));
        let mut due = HashMap::new();
        plan(&mut due, &on, every, now, now_ms());
        assert!(due["a"].at <= now + Duration::from_millis(5), "overdue: due now, never in the past");
        assert!(due["c"].at > now + every - Duration::from_secs(1));
        // The PC wakes three intervals later: each client is due once.
        let woke = now + every * 3;
        let mut first = due_now(&due, woke);
        first.sort();
        assert_eq!(first, ["a", "b", "c"]);
        for id in &first {
            let d = due[id];
            due.insert(id.clone(), Due { at: woke + every, ..d });
        }
        assert!(due_now(&due, woke).is_empty(), "no catch-up burst");
        assert_eq!(due_now(&due, woke + every).len(), 3);
    }

    #[test]
    fn closed_replaced_or_reused_pid_targets_are_skipped() {
        // Closed.
        let mut m = Mock::new();
        m.proc_started = None;
        assert!(matches!(m.run(AfkAction::F13), Outcome::Skipped(_)));
        assert!(m.events().is_empty());
        // The PID now belongs to another process (a different start time).
        let mut m = Mock::new();
        m.proc_started = Some(STARTED + 1);
        assert!(matches!(m.run(AfkAction::Zoom), Outcome::Skipped(_)));
        assert!(m.events().is_empty());
        // Replaced between the scrolls: no scroll-out into the newcomer.
        let mut m = Mock::new().then(|m| m.proc_started = Some(STARTED + 1));
        assert!(matches!(m.run(AfkAction::Zoom), Outcome::Failed { partial: true, .. }));
        assert_eq!(m.wheels(), [IN]);
        // Replaced under the same id: planned afresh with the new identity.
        let now = Instant::now();
        let mut due = HashMap::new();
        due.insert("a".to_string(), Due { at: now, pid: 11, started: STARTED });
        let replaced = [client("a", 1, 99, now_ms())];
        plan(&mut due, &eligible(&replaced, &settings(&[1])), Duration::from_secs(600), now, now_ms());
        assert_eq!(due["a"].pid, 99);
        assert!(due["a"].at > now, "the new client gets its own interval");
    }

    #[test]
    fn focus_change_between_the_scrolls_sends_no_scroll_out() {
        // Another program takes the focus without any input.
        let mut m = Mock::new().then(|m| m.fg = THIRD);
        assert!(matches!(m.run(AfkAction::Zoom), Outcome::Failed { partial: true, .. }));
        assert_eq!(m.wheels(), [IN]);
        assert_eq!(m.fg, THIRD, "the focus stays where it went");
        assert_eq!(m.fronts(), 1);
        // The user clicks another window: no scroll-out, no cursor or focus taken back.
        let mut m = Mock::new().then(|m| {
            m.user_moves_mouse((900, 50));
            m.fg = THIRD;
        });
        assert_eq!(m.run(AfkAction::Zoom), Outcome::UserBack { partial: true });
        assert_eq!(m.wheels(), [IN]);
        assert_eq!((m.fg, m.cursor), (THIRD, (900, 50)));
        // A window opens over the client between the scrolls.
        let mut m = Mock::new().then(|m| m.covered = true);
        assert!(matches!(m.run(AfkAction::Zoom), Outcome::Failed { partial: true, .. }));
        assert_eq!(m.wheels(), [IN]);
    }

    #[test]
    fn user_activity_mid_cycle_cancels_and_does_not_steal_focus() {
        // A key press while F13 is down: F13 is released (no stuck key), nothing else, focus stays.
        let mut m = Mock::new().then(|m| m.tick += 1);
        assert_eq!(m.run(AfkAction::F13), Outcome::UserBack { partial: true });
        assert_eq!(m.events(), [Ev::Front(CLIENT), Ev::Key(F13, false), Ev::Key(F13, true)]);
        assert_eq!(m.fg, CLIENT, "the previous window doesn't take the focus back from the user");
        // A mouse move between the scrolls.
        let mut m = Mock::new().then(|m| m.user_moves_mouse((640, 360)));
        assert_eq!(m.run(AfkAction::Zoom), Outcome::UserBack { partial: true });
        assert_eq!(m.wheels(), [IN]);
        assert!(!m.events().contains(&Ev::Front(OTHER)));
    }

    #[test]
    fn cursor_is_restored_only_when_the_user_did_not_move_it() {
        // Nobody moved: the cursor goes home after the pair.
        let mut m = Mock::new();
        assert_eq!(m.run(AfkAction::Zoom), Outcome::Done);
        assert_eq!(m.events(), [Ev::Front(CLIENT), Ev::Cursor(AT), Ev::Wheel(IN), Ev::Wheel(-IN), Ev::Cursor(HOME), Ev::Front(OTHER)]);
        assert_eq!(m.cursor, HOME);
        // The user moved it between the scrolls: it stays where they put it.
        let mut m = Mock::new().then(|m| m.user_moves_mouse((1200, 700)));
        m.run(AfkAction::Zoom);
        assert_eq!(m.cursor, (1200, 700));
        assert!(!m.events().contains(&Ev::Cursor(HOME)));
        // Even when their move ends exactly over the client's centre.
        let mut m = Mock::new().then(|m| m.user_moves_mouse(AT));
        m.run(AfkAction::Zoom);
        assert!(!m.events().contains(&Ev::Cursor(HOME)));
        // Something else moved the cursor without input: not put back over it.
        let mut m = Mock::new().then(|m| m.cursor = (7, 7));
        m.run(AfkAction::Zoom);
        assert_eq!(m.cursor, (7, 7));
        assert_eq!(m.wheels(), [IN]);
    }

    #[test]
    fn minimized_clients_are_skipped_not_restored() {
        for action in [AfkAction::F13, AfkAction::Zoom] {
            let mut m = Mock::new();
            m.minimized = true;
            assert!(matches!(m.run(action), Outcome::Skipped(_)));
            assert!(m.events().is_empty(), "not brought to the front, no input");
            assert_eq!(m.fg, OTHER);
        }
        // Minimized between the scrolls: no scroll-out.
        let mut m = Mock::new().then(|m| m.minimized = true);
        assert!(matches!(m.run(AfkAction::Zoom), Outcome::Failed { partial: true, .. }));
        assert_eq!(m.wheels(), [IN]);
    }

    #[test]
    fn a_launch_or_reconnect_in_flight_defers_the_cycle() {
        let idle = client("a", 1, 11, 0);
        let reconnecting = AfkClient { recovering: true, ..client("b", 2, 12, 0) };
        assert!(recovery_busy(false, &[&idle]).is_none());
        assert!(recovery_busy(true, &[&idle]).is_some(), "a launch, batch or rejoin under way");
        assert!(recovery_busy(false, &[&idle, &reconnecting]).is_some(), "a client reconnecting");
        assert!(recovery_busy(true, &[]).is_some());
    }

    #[test]
    fn failed_or_partial_input_is_reported_and_not_retried_at_once() {
        let every = Duration::from_secs(900);
        // The key press refused: nothing went out.
        let mut m = Mock::new();
        m.keys_ok = 0;
        let refused = m.run(AfkAction::F13);
        assert!(matches!(refused, Outcome::Failed { partial: false, .. }));
        // The release refused: partial.
        let mut m = Mock::new();
        m.keys_ok = 1;
        let half = m.run(AfkAction::F13);
        assert!(matches!(half, Outcome::Failed { partial: true, .. }));
        // The scroll-out refused: partial, no further try.
        let mut m = Mock::new();
        m.wheels_ok = 1;
        assert!(matches!(m.run(AfkAction::Zoom), Outcome::Failed { partial: true, .. }));
        assert_eq!(m.wheels(), [IN]);
        // Couldn't come to the front: its own outcome, no input.
        let mut m = Mock::new();
        m.refuse_front = true;
        assert_eq!(m.run(AfkAction::Zoom), Outcome::NotInFront);
        assert!(m.events().is_empty());
        // Reported, and the partial one says so.
        assert_ne!(describe(AfkAction::F13, &half), describe(AfkAction::F13, &refused));
        assert_ne!(describe(AfkAction::F13, &refused), describe(AfkAction::F13, &Outcome::Done));
        // Retried after RETRY plus jitter, never at once; a success waits a whole interval.
        for o in [&refused, &half, &Outcome::Skipped(String::new()), &Outcome::NotInFront] {
            let after = reschedule(o, every, 1, "a").unwrap();
            assert!(after >= RETRY && after < RETRY + Duration::from_millis(JITTER_MS), "{o:?}: {after:?}");
        }
        assert_eq!(reschedule(&Outcome::Done, every, 0, "a"), Some(every));
        assert_eq!(reschedule(&Outcome::UserBack { partial: true }, every, 0, "a"), None);
        assert_eq!(reschedule(&Outcome::Cancelled { partial: true }, every, 0, "a"), None);
    }

    #[test]
    fn no_input_is_dispatched_after_cancellation_is_observed() {
        // A cancel at each look `act` makes, for both actions.
        for action in [AfkAction::F13, AfkAction::Zoom] {
            for k in 0..12 {
                let n = Rc::new(Cell::new(0));
                let mut m = Mock::new();
                let out = m.run_with(action, move || {
                    n.set(n.get() + 1);
                    n.get() > k
                });
                let ev = m.events();
                let Some(at) = ev.iter().position(|e| *e == Ev::CancelSeen) else {
                    assert_eq!(out, Outcome::Done, "{action:?} k={k}: never cancelled");
                    continue;
                };
                // Only F13's release, the cursor going home and the focus going back may follow.
                for e in &ev[at..] {
                    assert!(!matches!(e, Ev::Wheel(_) | Ev::Key(_, false) | Ev::Cursor(AT)), "{action:?} k={k}: {e:?} after the cancel in {ev:?}");
                }
                assert!(matches!(out, Outcome::Cancelled { .. }), "{action:?} k={k}: {out:?}");
            }
        }
    }

    #[test]
    fn stop_during_a_scroll_pair_sends_no_compensating_scroll() {
        let ctl = Arc::new(Control::new());
        ctl.start(1).unwrap();
        let epoch = ctl.epoch();
        let c2 = ctl.clone();
        let mut m = Mock::new().then(move |_| c2.stop());
        let c3 = ctl.clone();
        let out = m.run_with(AfkAction::Zoom, move || c3.epoch() != epoch || !c3.running());
        assert_eq!(out, Outcome::Cancelled { partial: true });
        assert_eq!(m.wheels(), [IN], "no scroll-out after Stop");
        assert!(!ctl.running());
        // Nobody touched the mouse: the cursor is put back (not input, and not over the user).
        assert_eq!(m.cursor, HOME);
    }

    #[test]
    fn f13_is_pressed_and_released_by_scan_code() {
        assert_eq!(F13, 0x64);
        let mut m = Mock::new();
        assert_eq!(m.run(AfkAction::F13), Outcome::Done);
        assert_eq!(m.events(), [Ev::Front(CLIENT), Ev::Key(0x64, false), Ev::Key(0x64, true), Ev::Front(OTHER)]);
    }

    #[test]
    fn focus_returns_only_to_a_valid_window_the_user_did_not_change() {
        // Done, nobody around: back to the user's window.
        let mut m = Mock::new();
        m.run(AfkAction::F13);
        assert_eq!(m.fg, OTHER);
        // The previous window closed meanwhile: the client keeps the focus.
        let mut m = Mock::new().then(|m| {
            m.alive.remove(&OTHER);
        });
        assert_eq!(m.run(AfkAction::F13), Outcome::Done);
        assert_eq!(m.fg, CLIENT);
        assert!(!m.events().contains(&Ev::Front(OTHER)));
        // The user typed meanwhile: not taken back.
        let mut m = Mock::new().then(|m| m.tick += 1);
        m.run(AfkAction::Zoom);
        assert!(!m.events().contains(&Ev::Front(OTHER)));
        // The user switched to a third window: left there.
        let mut m = Mock::new().then(|m| {
            m.tick += 1;
            m.fg = THIRD;
        });
        m.run(AfkAction::F13);
        assert_eq!(m.fg, THIRD);
        // The client was already in front, or nothing was: no switch back at all.
        for prev in [CLIENT, 0] {
            let mut m = Mock::new();
            m.fg = prev;
            m.run(AfkAction::F13);
            assert_eq!(m.fronts(), 1, "prev={prev}");
        }
    }

    #[test]
    fn shutdown_ends_the_worker() {
        let ctl = Arc::new(Control::new());
        // A worker sleeping a whole tick is woken by the shutdown, not left for 10 s.
        assert!(ctl.spawn_worker(|| TICK));
        assert!(until(|| ctl.workers() == 1));
        ctl.start(1).unwrap();
        let e = ctl.epoch();
        let t = Instant::now();
        ctl.shut_down();
        assert!(until(|| ctl.workers() == 0));
        assert!(t.elapsed() < Duration::from_secs(2));
        assert!(!ctl.running());
        assert!(ctl.epoch() > e, "an action under way is cancelled");
        assert!(!ctl.spawn_worker(|| TICK), "no second worker after shutdown");
    }

    // ---------- The round loop itself, against a fake AltHarbor (`Fake`) and the scripted desk ----------

    struct Fake {
        settings: Mutex<AntiAfk>,
        clients: Mutex<Vec<AfkClient>>,
        launching: AtomicBool,
        marked: Mutex<Vec<String>>,
        publishes: AtomicUsize,
    }

    impl World for Fake {
        fn settings(&self) -> Result<AntiAfk, String> {
            Ok(self.settings.lock().unwrap().clone())
        }
        fn clients(&self) -> Vec<AfkClient> {
            self.clients.lock().unwrap().clone()
        }
        fn launching(&self) -> bool {
            self.launching.load(Ordering::SeqCst)
        }
        fn hung(&self, _: u32) -> bool {
            false
        }
        fn mark_afk(&self, id: &str, _: i64) {
            self.marked.lock().unwrap().push(id.into());
        }
        fn publish(&self) {
            self.publishes.fetch_add(1, Ordering::SeqCst);
        }
        fn instances_changed(&self) {}
    }

    /// A controller whose pause between two clients is short, so round tests stay fast.
    fn quick() -> Control {
        let mut c = Control::new();
        c.spacing = Duration::from_millis(5);
        c
    }

    const PID_B: u32 = 5000;
    const WIN_B: Win = 500;

    /// Clients a (`PID`, window `CLIENT`, account 10) and b (`PID_B`, `WIN_B`, account 20), both on,
    /// in a game since `since`.
    fn world(since: i64) -> Arc<Fake> {
        let a = AfkClient { id: "a".into(), account_id: 10, user_id: 1, pid: PID, started: STARTED, since, recovering: false };
        let b = AfkClient { id: "b".into(), account_id: 20, user_id: 2, pid: PID_B, ..a.clone() };
        Arc::new(Fake {
            settings: Mutex::new(settings(&[1, 2])),
            clients: Mutex::new(vec![a, b]),
            launching: AtomicBool::new(false),
            marked: Mutex::default(),
            publishes: AtomicUsize::new(0),
        })
    }
    fn long_ago() -> i64 {
        now_ms() - 3_600_000
    }
    fn desk() -> Mock {
        Mock::new().with_client(PID_B, WIN_B)
    }
    fn state_of(ctl: &Control, w: &Fake, account: i64) -> (AfkState, Option<String>) {
        let st = ctl.status(&w.settings.lock().unwrap(), &[(10, 1), (20, 2)], &w.clients());
        st.accounts.into_iter().find(|a| a.account_id == account).map(|a| (a.state, a.detail)).unwrap()
    }
    fn fronts_of(ev: &[Ev]) -> Vec<Win> {
        ev.iter().filter_map(|e| if let Ev::Front(w) = e { Some(*w) } else { None }).collect()
    }

    #[test]
    fn round_acts_once_on_each_due_client_then_waits() {
        let (ctl, w, mut d) = (quick(), world(long_ago()), desk());
        ctl.start(2).unwrap();
        let wait = round(&ctl, &*w, &mut d);
        // One client at a time, each followed by the focus going back to the user's window.
        assert_eq!(fronts_of(&d.events()), [CLIENT, OTHER, WIN_B, OTHER]);
        assert_eq!(d.events().iter().filter(|e| matches!(e, Ev::Key(F13, _))).count(), 4, "one press and release each");
        assert_eq!(*w.marked.lock().unwrap(), ["a", "b"]);
        assert_eq!(wait, TICK, "the next action is an interval away; the worker looks again after a tick");
        assert_eq!(state_of(&ctl, &w, 10).0, AfkState::Scheduled);
        assert_eq!(ctl.status(&settings(&[1, 2]), &[], &[]).recent.len(), 2);
        // Right after, nothing is due: no second action.
        let before = d.events().len();
        round(&ctl, &*w, &mut d);
        assert_eq!(d.events().len(), before);
        assert!(w.publishes.load(Ordering::SeqCst) >= 2);
    }

    #[test]
    fn round_defers_while_a_launch_or_reconnect_is_under_way() {
        let (ctl, w, mut d) = (quick(), world(long_ago()), desk());
        ctl.start(2).unwrap();
        w.launching.store(true, Ordering::SeqCst);
        assert_eq!(round(&ctl, &*w, &mut d), RETRY);
        assert!(d.events().is_empty(), "no input while a launch, batch or rejoin runs");
        let (state, why) = state_of(&ctl, &w, 10);
        assert_eq!(state, AfkState::Scheduled);
        assert!(why.is_some(), "the page says why it waits");
        // A client reconnecting holds the round too.
        w.launching.store(false, Ordering::SeqCst);
        w.clients.lock().unwrap()[1].recovering = true;
        assert_eq!(round(&ctl, &*w, &mut d), RETRY);
        assert!(d.events().is_empty());
        // Once it is done, the due clients act.
        w.clients.lock().unwrap()[1].recovering = false;
        round(&ctl, &*w, &mut d);
        assert_eq!(fronts_of(&d.events()), [CLIENT, OTHER, WIN_B, OTHER]);
    }

    #[test]
    fn round_waits_while_the_pc_is_in_use() {
        let (ctl, w, mut d) = (quick(), world(long_ago()), desk());
        ctl.start(2).unwrap();
        d.idle = 1_000;
        assert_eq!(round(&ctl, &*w, &mut d), RETRY);
        assert!(d.events().is_empty());
        assert_eq!(state_of(&ctl, &w, 20).0, AfkState::WaitingForYou);
        d.idle = 60_000;
        round(&ctl, &*w, &mut d);
        assert_eq!(w.marked.lock().unwrap().len(), 2);
    }

    #[test]
    fn stop_change_or_account_off_mid_round_leaves_the_next_client_alone() {
        // Stop while the first F13 is down: that key is released, the second client gets nothing.
        let ctl = Arc::new(quick());
        let w = world(long_ago());
        ctl.start(2).unwrap();
        let c = ctl.clone();
        let mut d = desk().then(move |_| c.stop());
        round(&ctl, &*w, &mut d);
        assert_eq!(fronts_of(&d.events()), [CLIENT, OTHER]);
        assert_eq!(d.events().iter().filter(|e| matches!(e, Ev::Key(_, false))).count(), 1);
        assert!(w.marked.lock().unwrap().is_empty());
        assert!(!ctl.running());
        // A settings change mid-round: the same.
        let ctl = Arc::new(quick());
        ctl.start(2).unwrap();
        let c = ctl.clone();
        let mut d = desk().then(move |_| c.changed());
        round(&ctl, &*w, &mut d);
        assert!(!fronts_of(&d.events()).contains(&WIN_B));
        // The first account switched off mid-round: the round ends; the second acts next round, the first never again.
        let ctl = Arc::new(quick());
        let w = world(long_ago());
        ctl.start(2).unwrap();
        let w2 = w.clone();
        let mut d = desk().then(move |_| w2.settings.lock().unwrap().user_ids.retain(|&u| u != 1));
        round(&ctl, &*w, &mut d);
        assert!(!fronts_of(&d.events()).contains(&WIN_B));
        let n = d.events().len();
        round(&ctl, &*w, &mut d);
        assert_eq!(fronts_of(&d.events()[n..]), [WIN_B, OTHER]);
        assert_eq!(*w.marked.lock().unwrap(), ["b"]);
        assert_eq!(state_of(&ctl, &w, 10).0, AfkState::Off);
    }

    #[test]
    fn a_failed_client_waits_retry_and_a_replaced_one_its_own_interval() {
        let (ctl, w, mut d) = (quick(), world(long_ago()), desk());
        w.clients.lock().unwrap().truncate(1);
        ctl.start(1).unwrap();
        d.minimized = true;
        let wait = round(&ctl, &*w, &mut d);
        assert!(wait >= Duration::from_secs(1) && wait <= RETRY, "{wait:?}");
        assert_eq!(state_of(&ctl, &w, 10).0, AfkState::Failed);
        let at = ctl.board().due["a"].at;
        assert!(at > Instant::now() + RETRY - Duration::from_secs(2), "not retried at once");
        round(&ctl, &*w, &mut d);
        assert_eq!(ctl.status(&settings(&[1]), &[], &[]).recent.len(), 1, "no second attempt in the next round");
        // The client is replaced (same id and PID, new start time): planned afresh from now, no input.
        d.minimized = false;
        d.proc_started = Some(STARTED + 1);
        {
            let mut cl = w.clients.lock().unwrap();
            cl[0].started = STARTED + 1;
            cl[0].since = now_ms();
        }
        round(&ctl, &*w, &mut d);
        assert!(d.events().is_empty());
        assert_eq!(ctl.board().due["a"].started, STARTED + 1);
    }

    #[test]
    fn the_worker_wakes_for_start_and_stop_and_sends_nothing_while_stopped() {
        let ctl = Arc::new(quick());
        let w = world(now_ms()); // nothing due for an interval
        let mut d = desk();
        let ev = d.ev.clone();
        let (c, w2) = (ctl.clone(), w.clone());
        assert!(ctl.spawn_worker(move || round(&c, &*w2, &mut d)));
        assert!(until(|| ctl.workers() == 1));
        std::thread::sleep(Duration::from_millis(100)); // now asleep for a whole tick (10 s)
        let p = w.publishes.load(Ordering::SeqCst);
        ctl.start(2).unwrap();
        assert!(until(|| w.publishes.load(Ordering::SeqCst) > p), "Start wakes the sleeping worker");
        // Stopped, with both clients overdue: woken, and nothing is sent.
        ctl.stop();
        for c in w.clients.lock().unwrap().iter_mut() {
            c.since = long_ago();
        }
        std::thread::sleep(Duration::from_millis(300));
        assert!(ev.lock().unwrap().is_empty(), "no input while stopped");
        // Started again: the overdue clients act at once, not after the 10 s the worker went to sleep for.
        let t = Instant::now();
        ctl.start(2).unwrap();
        assert!(until(|| w.marked.lock().unwrap().len() == 2));
        assert!(t.elapsed() < Duration::from_secs(2));
        ctl.shut_down();
        assert!(until(|| ctl.workers() == 0));
    }

    #[test]
    fn shutdown_mid_round_ends_the_worker_before_the_next_client() {
        let ctl = Arc::new(quick());
        let w = world(long_ago());
        let c = ctl.clone();
        let mut d = desk().then(move |_| c.shut_down());
        let ev = d.ev.clone();
        let (c, w2) = (ctl.clone(), w.clone());
        assert!(ctl.spawn_worker(move || round(&c, &*w2, &mut d)));
        ctl.start(2).unwrap();
        assert!(until(|| ctl.workers() == 0), "the worker ended");
        let ev = ev.lock().unwrap().clone();
        assert!(!fronts_of(&ev).contains(&WIN_B), "the second client got nothing: {ev:?}");
        assert!(w.marked.lock().unwrap().is_empty());
    }

    #[test]
    fn a_client_not_coming_to_the_front_is_a_bounded_jittered_skip() {
        let every = Duration::from_secs(60);
        // Retries are bounded: after MAX_RETRIES misses in a row, the next try is a full interval away.
        for m in 1..MAX_RETRIES {
            assert!(reschedule(&Outcome::NotInFront, every, m, "a").unwrap() < RETRY + Duration::from_millis(JITTER_MS));
        }
        assert_eq!(reschedule(&Outcome::NotInFront, every, MAX_RETRIES, "a"), Some(every));
        assert_eq!(reschedule(&Outcome::Failed { why: String::new(), partial: false }, every, MAX_RETRIES + 2, "a"), Some(every));
        // Jitter: fixed per client and attempt, within its range, different for two clients.
        assert_eq!(jitter("a", 1), jitter("a", 1));
        assert!(jitter("a", 1) < Duration::from_millis(JITTER_MS));
        assert_ne!(jitter("a", 1), jitter("b", 1), "two clients that missed together don't retry together");
        // In a round: shown as Scheduled with why, recorded as skipped, retried after RETRY, not at once.
        let (ctl, w, mut d) = (quick(), world(long_ago()), desk());
        w.clients.lock().unwrap().truncate(1);
        ctl.start(1).unwrap();
        d.refuse_front = true;
        let t = Instant::now();
        round(&ctl, &*w, &mut d);
        assert!(d.events().is_empty(), "nothing sent");
        let (state, why) = state_of(&ctl, &w, 10);
        assert_eq!(state, AfkState::Scheduled, "a skip, not a failure");
        assert!(why.is_some());
        let st = ctl.status(&settings(&[1]), &[], &[]);
        assert_eq!(st.recent.len(), 1);
        assert!(!st.recent[0].ok);
        assert!(ctl.board().due["a"].at >= t + RETRY, "not retried at once");
        assert_eq!(ctl.board().misses["a"], 1);
        // A later success resets the count.
        d.refuse_front = false;
        ctl.board().due.get_mut("a").unwrap().at = Instant::now();
        round(&ctl, &*w, &mut d);
        assert_eq!(ctl.board().misses["a"], 0);
        assert_eq!(*w.marked.lock().unwrap(), ["a"]);
    }

    #[test]
    fn the_pause_between_clients_is_1_5_s_and_stop_cuts_it_short() {
        assert_eq!(Control::new().spacing, Duration::from_millis(1500));
        let mut c = Control::new();
        c.spacing = Duration::from_secs(5);
        let ctl = Arc::new(c);
        let (w, mut d) = (world(long_ago()), desk());
        ctl.start(2).unwrap();
        // The worker's sleep takes Start's wake before a round, as in the app.
        ctl.sleep(Duration::ZERO);
        let c2 = ctl.clone();
        let stopper = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(300));
            c2.stop();
        });
        let t = Instant::now();
        round(&ctl, &*w, &mut d);
        stopper.join().unwrap();
        assert!(t.elapsed() < Duration::from_secs(2), "Stop ended the 5 s pause: {:?}", t.elapsed());
        assert_eq!(fronts_of(&d.events()), [CLIENT, OTHER], "the second client got nothing after Stop");
        assert_eq!(*w.marked.lock().unwrap(), ["a"]);
    }

    #[test]
    fn the_user_coming_back_during_the_pause_defers_the_next_client() {
        let (ctl, w, _) = (quick(), world(long_ago()), ());
        ctl.start(2).unwrap();
        // The first client's action runs; during it (its F13 hold) the user's idle time drops.
        let mut d = desk().then(|m| m.idle = 1_000);
        assert_eq!(round(&ctl, &*w, &mut d), RETRY);
        assert_eq!(fronts_of(&d.events()), [CLIENT, OTHER], "only the first client acted");
        assert_eq!(state_of(&ctl, &w, 20).0, AfkState::WaitingForYou);
    }

    #[test]
    fn the_second_client_is_checked_again_after_the_pause() {
        // Replaced during the pause between clients: identity is checked again before any input.
        let (ctl, w, mut d) = (quick(), world(long_ago()), desk());
        ctl.start(2).unwrap();
        d.more.clear();
        d.alive.remove(&WIN_B);
        round(&ctl, &*w, &mut d);
        assert!(!fronts_of(&d.events()).contains(&WIN_B));
        let (state, why) = state_of(&ctl, &w, 20);
        assert_eq!(state, AfkState::Failed);
        assert!(why.is_some());
    }

    /// Real `SendInput` into a window this test creates and owns (never a Roblox client): F13 and a
    /// wheel pair arrive there, the cursor and focus go back. Moves the real cursor and focus for
    /// about a second, so it is ignored: `cargo test -- --ignored real_input_reaches`.
    #[test]
    #[ignore]
    fn real_input_reaches_only_a_disposable_window() {
        use std::sync::atomic::{AtomicI32, AtomicU32};
        use windows::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
        use windows::Win32::UI::WindowsAndMessaging::{
            CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, MSG, PM_REMOVE, PeekMessageW, RegisterClassW, TranslateMessage,
            WINDOW_EX_STYLE, WM_KEYDOWN, WM_KEYUP, WM_MOUSEWHEEL, WNDCLASSW, WS_OVERLAPPEDWINDOW, WS_VISIBLE,
        };
        use windows::core::w;
        static DOWN: AtomicU32 = AtomicU32::new(0);
        static UP: AtomicU32 = AtomicU32::new(0);
        static WHEEL_SUM: AtomicI32 = AtomicI32::new(0);
        static WHEELS: AtomicU32 = AtomicU32::new(0);
        unsafe extern "system" fn proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
            let scan = ((lp.0 >> 16) & 0xff) as u16;
            match msg {
                WM_KEYDOWN if scan == F13 => {
                    DOWN.fetch_add(1, Ordering::SeqCst);
                }
                WM_KEYUP if scan == F13 => {
                    UP.fetch_add(1, Ordering::SeqCst);
                }
                WM_MOUSEWHEEL => {
                    WHEEL_SUM.fetch_add(i32::from((wp.0 >> 16) as u16 as i16), Ordering::SeqCst);
                    WHEELS.fetch_add(1, Ordering::SeqCst);
                    return LRESULT(0);
                }
                _ => {}
            }
            // SAFETY: the default for everything else.
            unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
        }
        let (tx, rx) = std::sync::mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        let stop2 = stop.clone();
        // SAFETY: the window lives on this thread, which pumps its messages until the test is done.
        let owner = std::thread::spawn(move || unsafe {
            let class = WNDCLASSW { lpfnWndProc: Some(proc), lpszClassName: w!("altharbor-test-afk"), ..Default::default() };
            RegisterClassW(&class);
            let hwnd = CreateWindowExW(WINDOW_EX_STYLE(0), w!("altharbor-test-afk"), w!("AltHarbor AFK test window"), WS_OVERLAPPEDWINDOW | WS_VISIBLE, 160, 160, 480, 320, None, None, None, None).unwrap();
            tx.send(hwnd.0 as isize).unwrap();
            let mut msg = MSG::default();
            while !stop2.load(Ordering::Relaxed) {
                while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            let _ = DestroyWindow(hwnd);
        });
        let test_win: Win = rx.recv().unwrap();
        std::thread::sleep(Duration::from_millis(300));
        let pid = std::process::id();
        use windows::Win32::System::Threading::{PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE};
        let started = process::open(pid, PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE).and_then(|h| process::started(*h)).expect("own start time");
        let mut real = Real;
        assert_eq!(real.window(pid).map(|(w, _)| w), Some(test_win), "the test's own window is the target");
        // Like the worker, act only once the PC has been idle (here 3 s, waiting up to 2 minutes):
        // anyone using the mouse meanwhile makes the action stop (UserBack), as it should.
        let idle = |real: &Real| (0..1200).any(|_| real.idle_ms() >= 3_000 || (std::thread::sleep(Duration::from_millis(100)), false).1);
        assert!(idle(&real), "the PC never stayed idle for 3 s");
        let home = real.cursor();
        let prev = real.foreground();
        let f13 = act(&mut real, &Target { pid, started }, AfkAction::F13, &|| false);
        assert!(idle(&real), "the PC never stayed idle for 3 s");
        let zoom = act(&mut real, &Target { pid, started }, AfkAction::Zoom, &|| false);
        std::thread::sleep(Duration::from_millis(200));
        let after = (real.cursor(), real.foreground());
        stop.store(true, Ordering::Relaxed);
        owner.join().unwrap();
        assert_eq!(f13, Outcome::Done);
        assert_eq!(zoom, Outcome::Done);
        assert_eq!((DOWN.load(Ordering::SeqCst), UP.load(Ordering::SeqCst)), (1, 1), "one F13 press and release");
        assert_eq!((WHEELS.load(Ordering::SeqCst), WHEEL_SUM.load(Ordering::SeqCst)), (2, 0), "one step in, one out");
        assert_eq!(after.0, home, "cursor put back");
        if prev != 0 && prev != test_win && real.is_window(prev) {
            assert_eq!(after.1, prev, "focus given back");
        }
    }
}

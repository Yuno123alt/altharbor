//! One action on a client's window, behind the Desk trait so it can be tested.

use super::*;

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

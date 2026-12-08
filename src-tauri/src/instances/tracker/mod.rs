//! Following the clients AltHarbor starts: one entry per launch, polled once a second.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Manager};

use super::logwatch::{self, LogFacts};
use super::metrics::{MEM_STRIKES, mem_strikes, mem_throttled};
use super::process::{self, ProcInfo};
use crate::model::{CrashKind, Instance, InstanceState, LaunchInfo, LaunchTarget, Limits, WindowLayout};

mod layout;
mod observe;
mod poll;
mod relaunch;
mod restore;
mod slots;
#[cfg(test)]
mod tests;

pub use layout::{frame_size, layout_batch_done};
use layout::*;
use observe::*;
use restore::*;

/// A client that vanishes this soon after launch without reaching a game may come back under
/// a new PID (Roblox's updater relaunches it, research M8/M9), or, behind a bootstrapper, may
/// not have started yet.
const REBIND_MS: i64 = 120_000;
const MAX_ENDED: usize = 30;
/// How long a teleport may take to reach its next game; then it failed (`LogFacts::teleporting`).
const TELEPORT_MS: i64 = 60_000;
/// How far a client's start may be from its log file's creation, in seconds.
const LOG_SKEW_SECS: u64 = 3;
// Notes are made in the current language and compared against these (a note made before a
// language switch stops matching until the next poll remakes it).
/// The note of a client whose log signed in as a different user than its account.
pub fn wrong_account() -> String {
    tr!("Signed in as another account")
}
pub fn challenged() -> String {
    tr!("Roblox wants a human check")
}
/// The note of a client Roblox refused at sign-in (its error 403 dialog).
pub fn auth_failed() -> String {
    tr!("Roblox refused the sign-in (error 403)")
}
/// The note of a client that ended without AltHarbor closing it and with nothing else to blame.
pub fn unexpected() -> String {
    tr!("Closed unexpectedly")
}
/// The note of a running client whose window stopped responding.
pub fn hung() -> String {
    tr!("Not responding")
}
/// The note of a client the user (or AltHarbor) closed.
pub fn closed() -> String {
    tr!("Closed")
}
/// Polls (about seconds) a client's window must be not responding in a row to count as hung.
const HANG_POLLS: u32 = 30;
/// Polls a client's window must be not responding in a row for its limits to come off.
const HANG_FREE_POLLS: u32 = 5;
/// A log growing this long after its process went wasn't that process's last words ...
const WRITER_AFTER_MS: i64 = 2_000;
/// ... and proves a running client for this long: an idle client logs every 2 minutes (measured).
const WRITER_PROOF_MS: i64 = 150_000;

/// How long a reconnect (`rejoin`) keeps the PC awake without a client of its own (`awake_clients`).
const RECONNECT_AWAKE_MS: i64 = 5 * 60_000;

pub struct Tracker {
    inner: Mutex<Vec<Entry>>,
    /// Accounts being launched (`claim`); locked before `inner`.
    claimed: Mutex<Vec<i64>>,
    /// Clients that ended badly since the last `take_crashes`; locked after `inner`.
    crashes: Mutex<Vec<Ended>>,
    /// Playtime of entries cleared before `take_playtime` handed it out; locked after `inner`.
    unsaved_play: Mutex<Vec<(i64, i64, i64)>>,
    /// Clients to close that appeared after Close was asked (`take_closes`); locked after `inner`.
    closes: Mutex<Vec<(u32, Option<u64>)>>,
    /// What `persist` last wrote to the database; locked after `inner`.
    persisted: Mutex<Vec<Saved>>,
    /// The window layout's slots: account id by slot (`reserve`). In memory only; never locked
    /// together with `inner`.
    slots: Mutex<Vec<i64>>,
    /// A running batch's accounts: their slots are kept while they start (`reserve_slots`).
    slots_pending: Mutex<Vec<i64>>,
    /// How many slots the Fit grid was last laid out for; 0 after anything else placed windows.
    fit_n: AtomicUsize,
    /// Bumped by each re-layout (and Tile): an older one still placing stops (the newer has every window).
    pub(crate) layout_gen: AtomicUsize,
}

/// What a restarted AltHarbor needs to follow a running client again (`readopt`), kept in the
/// database while the client runs (`persist`).
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Saved {
    inst: Instance,
    btid: i64,
    /// Start time of `inst.pid`, the client itself.
    start_time: u64,
    log: Option<PathBuf>,
    offset: u64,
    facts: LogFacts,
    in_game_at: Option<i64>,
}

/// A client that ended badly (`crash_kind`), for the crash history.
#[derive(Clone, Debug, PartialEq)]
pub struct Ended {
    pub instance_id: String,
    pub account_id: i64,
    pub kind: CrashKind,
    /// Unix ms.
    pub at: i64,
    pub uptime_ms: i64,
    pub reason: Option<String>,
    pub place_id: Option<i64>,
    pub log: Option<PathBuf>,
    pub pid: u32,
    /// Unix ms.
    pub started_at: i64,
    /// From the launch to the client first being seen gone; `uptime_ms` can be up to `REBIND_MS`
    /// later, when it is given up on.
    pub died_after_ms: Option<i64>,
    /// What was known of it at the end, for `autopsy`.
    pub clues: String,
}

/// An account being launched; released on drop.
pub struct Claim<'a> {
    tracker: &'a Tracker,
    account_id: i64,
}

impl Drop for Claim<'_> {
    fn drop(&mut self) {
        self.tracker.claimed.lock().unwrap_or_else(|e| e.into_inner()).retain(|&a| a != self.account_id);
    }
}

/// One launch: what the UI sees plus what following it needs.
#[derive(Clone)]
struct Entry {
    inst: Instance,
    btid: i64,
    /// Start time of `inst.pid` when first seen (0: already gone), so a reused PID is not it.
    start_time: Option<u64>,
    /// `inst.pid` is the client, not a bootstrapper standing in for it.
    adopted: bool,
    alive: bool,
    log: Option<PathBuf>,
    offset: u64,
    facts: LogFacts,
    /// The account's Roblox user id, looked up on the first poll.
    expected_user: Option<i64>,
    user_checked: bool,
    closing: bool,
    /// Close was asked while it had no process (between processes for Roblox's own update): the
    /// client that appears is closed (`take_closes`), instead of the entry ending and that client
    /// running on untracked.
    close_pending: bool,
    /// Stop all or Close Roblox asked to close it (`close_targets`): if it survives, it is followed
    /// on but never auto-rejoined or restarted for that stop (`cause` is None). Only a launch the
    /// user starts (a new entry) recovers again; the account's auto-rejoin setting is untouched.
    stopped: bool,
    /// Unix ms the client first reached a server.
    in_game_at: Option<i64>,
    /// Polls in a row its window was not responding (`process::hung`).
    hung_polls: u32,
    /// AltHarbor gave up restarting it (the crash breaker): its note from then on.
    gave_up: Option<String>,
    /// Unix ms `rejoin` started working on relaunching it, which can take an hour: the one task for
    /// it, it isn't pruned, and Close all ends it (`cancel_relaunches`).
    relaunching: Option<i64>,
    /// Unix ms the bootstrapper of a not yet adopted entry was first seen gone.
    gone_at: Option<i64>,
    /// Unix ms the process it follows was first seen gone (`gone_at` is only for a bootstrapper's).
    died_at: Option<i64>,
    /// Unix ms its log last grew after that (`WRITER_AFTER_MS`): another process is writing it.
    writer_at: Option<i64>,
    /// "Can't be read but still running" was logged.
    unreadable_said: bool,
    /// Handed out by `take_rejoins` (or ended): not again until it is back in a game.
    rejoin_seen: bool,
    /// Unix ms a teleport was first seen under way.
    teleport_at: Option<i64>,
    /// Unix ms it last entered Starting or Joining; None once it is in a game.
    loading_since: Option<i64>,
    /// The server last handed out by `take_servers`.
    server_seen: Option<String>,
    /// Memory samples in a row over `Settings.mem_restart_mb` (`check_memory`).
    mem_strikes: u32,
    /// Its private memory at the last sample, MB.
    mem_mb: u64,
    /// AltHarbor is closing it for its memory (`mark_restart`): its exit is recorded as `Mem`.
    mem_restart: bool,
    /// Handed out by `first_in_game`, so "Minimize on launch" is done with it.
    window_seen: bool,
    /// A failure to read its log was already logged at warn (later ones go to debug).
    log_warned: bool,
    /// Its time in a game not yet handed out (`take_playtime`).
    played: Played,
}

/// Time in a game, counted at each poll and handed out in pieces (`Tracker::take_playtime`).
#[derive(Clone, Default, Debug)]
struct Played {
    /// The place it is counted toward; None while not in a game.
    place: Option<i64>,
    ms: i64,
    /// Unix ms of the last poll that counted.
    tick: Option<i64>,
}

/// The longest gap between two polls that counts: a PC asleep or hibernating with a client open
/// adds nothing.
const PLAY_GAP_MAX_MS: i64 = 5_000;

impl Played {
    /// Counts the time since the last poll toward `place` (Some while in a game). Hands out what
    /// was counted for a place it left (out of a game, another place, ended), and all of it when
    /// `flush` (pure).
    fn step(&mut self, place: Option<i64>, now: i64, flush: bool) -> Option<(i64, i64)> {
        let mut out = None;
        if self.place != place {
            out = self.place.filter(|_| self.ms > 0).map(|p| (p, self.ms));
            *self = Played { place, ..Played::default() };
        }
        if place.is_some() {
            if let Some(t) = self.tick {
                self.ms += (now - t).clamp(0, PLAY_GAP_MAX_MS);
            }
            self.tick = Some(now);
        }
        if flush && out.is_none() && self.ms > 0 {
            out = self.place.map(|p| (p, self.ms));
            self.ms = 0;
        }
        out
    }
}

impl Entry {
    fn new(inst: Instance, btid: i64, start_time: Option<u64>, adopted: bool) -> Entry {
        Entry {
            inst,
            btid,
            start_time,
            adopted,
            alive: true,
            log: None,
            offset: 0,
            facts: LogFacts::default(),
            expected_user: None,
            user_checked: false,
            closing: false,
            close_pending: false,
            stopped: false,
            in_game_at: None,
            hung_polls: 0,
            gave_up: None,
            relaunching: None,
            gone_at: None,
            died_at: None,
            writer_at: None,
            unreadable_said: false,
            rejoin_seen: false,
            teleport_at: None,
            loading_since: None,
            server_seen: None,
            mem_strikes: 0,
            mem_mb: 0,
            mem_restart: false,
            window_seen: false,
            log_warned: false,
            played: Played::default(),
        }
    }

    fn hung(&self) -> bool {
        self.hung_polls >= HANG_POLLS
    }

    /// Loading (for as long as a first load or a teleport may take: one stuck there is limited
    /// again) or not responding: limits would only slow that down (`limits::plan`).
    fn runs_free(&self, now: i64) -> bool {
        let may_take = if self.in_game_at.is_none() { REBIND_MS } else { TELEPORT_MS };
        self.hung_polls >= HANG_FREE_POLLS || self.loading_since.is_some_and(|t| now - t < may_take)
    }

    /// Over the memory limit long enough to be restarted.
    fn mem_high(&self) -> bool {
        self.mem_strikes >= MEM_STRIKES
    }

    /// Why it is worth launching again (`wants_rejoin`), or its memory (`Mem`) while it still
    /// runs with no problem note.
    fn stop_relaunch(&mut self) {
        self.relaunching = None;
        self.inst.relaunching = false;
        self.inst.relaunch_problem = None;
        self.inst.relaunch_waiting = false;
    }

    fn cause(&self) -> Option<CrashKind> {
        if self.stopped {
            return None;
        }
        wants_rejoin(&self.inst, &self.facts, self.hung()).or_else(|| {
            (self.mem_high() && self.inst.state != InstanceState::Exited && self.inst.note.is_none()).then_some(CrashKind::Mem)
        })
    }
}

impl Tracker {
    pub fn new() -> Tracker {
        Tracker {
            inner: Mutex::new(Vec::new()),
            claimed: Mutex::new(Vec::new()),
            crashes: Mutex::new(Vec::new()),
            unsaved_play: Mutex::new(Vec::new()),
            closes: Mutex::new(Vec::new()),
            persisted: Mutex::new(Vec::new()),
            slots: Mutex::new(Vec::new()),
            slots_pending: Mutex::new(Vec::new()),
            fit_n: AtomicUsize::new(0),
            layout_gen: AtomicUsize::new(0),
        }
    }

    fn entries(&self) -> MutexGuard<'_, Vec<Entry>> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Starts following a launch (state Starting).
    pub fn register(&self, info: &LaunchInfo, target: LaunchTarget) -> Instance {
        let inst = Instance {
            id: uuid::Uuid::new_v4().to_string(),
            account_id: info.account_id,
            pid: info.pid,
            state: InstanceState::Starting,
            target,
            place_id: info.place_id,
            job_id: None,
            started_at: info.started_at,
            ended_at: None,
            via_bootstrapper: info.via_bootstrapper,
            note: None,
            rejoins: 0,
            limits: Default::default(),
            anti_afk: true,
            afk_at: None,
            throttled: false,
            micro: false,
            fps_cap: info.fps_cap,
            relaunching: false,
            relaunch_problem: None,
            relaunch_waiting: false,
            sign_in_problem: false,
            micro_size: None,
            applied_limits: Limits::default(),
        };
        let mut entries = self.entries();
        // The account has a new client: nothing is waiting to bring back an older one any more.
        for e in entries.iter_mut().filter(|e| e.inst.account_id == info.account_id) {
            e.inst.relaunch_problem = None;
            e.inst.relaunch_waiting = false;
        }
        entries.push(Entry::new(inst.clone(), info.browser_tracker_id, info.pid_start, !info.via_bootstrapper));
        inst
    }

    /// The running clients a restarted AltHarbor can follow again: those known to be the client
    /// itself (not a bootstrapper standing in for it).
    pub fn saved(&self) -> Vec<Saved> {
        self.entries()
            .iter()
            .filter(|e| e.inst.state != InstanceState::Exited)
            .filter_map(|e| {
                let (_, start_time) = client_of(e)?;
                let (log, facts) = (e.log.clone(), e.facts.clone());
                Some(Saved { inst: e.inst.clone(), btid: e.btid, start_time, log, offset: e.offset, facts, in_game_at: e.in_game_at })
            })
            .collect()
    }

    /// Writes `saved` to the database when a client started, changed or ended; when only how
    /// far their logs were read changed, only if `due` (re-reading a few lines after a restart
    /// gives the same facts).
    pub fn persist(&self, db: &crate::storage::Db, due: bool) {
        let now = self.saved();
        let mut last = self.persisted.lock().unwrap_or_else(|e| e.into_inner());
        let moved = now.len() != last.len() || now.iter().zip(last.iter()).any(|(a, b)| a.inst != b.inst);
        if *last == now || !(moved || due) {
            return;
        }
        let rows: Vec<(String, String)> =
            now.iter()
                .filter_map(|c| match serde_json::to_string(c) {
                    Ok(j) => Some((c.inst.id.clone(), j)),
                    Err(e) => {
                        log::warn!("tracked instance {} not saved: {:?} error", c.inst.id, e.classify());
                        None
                    }
                })
                .collect();
        match db.save_tracked(&rows) {
            Ok(()) => *last = now,
            Err(e) => log::warn!("could not save the tracked clients: {e}"),
        }
    }

    /// Follows clients from before AltHarbor restarted again (before the first poll): each one
    /// `readoptable` among the running Roblox clients `roblox`, its log read on from where it
    /// was. Returns the (pid, start time) of each one followed again.
    /// `played`: accounts the window layout leaves alone (full quality), given no slot.
    pub fn readopt(&self, saved: Vec<Saved>, roblox: &[ProcInfo], played: &[i64]) -> Vec<(u32, u64)> {
        let mut entries = self.entries();
        let mut out = Vec::new();
        for s in saved {
            if !readoptable(&s, roblox, &entries) {
                continue;
            }
            out.push((s.inst.pid, s.start_time));
            let mut e = Entry::new(s.inst, s.btid, Some(s.start_time), true);
            (e.log, e.offset, e.facts, e.in_game_at) = (s.log, s.offset, s.facts, s.in_game_at);
            // "Minimize on launch" was done with it before.
            e.window_seen = true;
            entries.push(e);
        }
        // Layout slots in launch order, so new clients go after them, not over them.
        let mut back: Vec<(i64, i64)> = entries
            .iter()
            .filter(|e| e.inst.state != InstanceState::Exited && !played.contains(&e.inst.account_id))
            .map(|e| (e.inst.started_at, e.inst.account_id))
            .collect();
        drop(entries);
        back.sort_unstable();
        self.reserve_slots(&back.into_iter().map(|b| b.1).collect::<Vec<_>>(), false);
        out
    }

    /// Running ones first, then ended ones (newest first, at most 30 kept).
    pub fn list(&self) -> Vec<Instance> {
        let mut v: Vec<Instance> = self.entries().iter().map(|e| e.inst.clone()).collect();
        // Running ones in launch order.
        v.sort_by_key(|i| match i.state {
            InstanceState::Exited => (1, -i.ended_at.unwrap_or(0)),
            _ => (0, i.started_at),
        });
        v
    }

    pub fn get(&self, id: &str) -> Option<Instance> {
        self.entries().iter().find(|e| e.inst.id == id).map(|e| e.inst.clone())
    }

    /// The user asked to close it: its exit is not unexpected (no auto-rejoin, note "Closed").
    /// Returns the process to close, under the same lock: its pid and the start time it was
    /// first seen with (None before that). None once it ended or its process is gone, so a
    /// reused pid is never closed; the next poll ends the entry.
    pub fn mark_closing(&self, id: &str) -> Option<(u32, Option<u64>)> {
        self.mark_restart(id, None)
    }

    /// `mark_closing` for an auto-rejoin or restart of `cause`; a `Mem` one ends as `Mem`.
    pub fn mark_restart(&self, id: &str, cause: Option<CrashKind>) -> Option<(u32, Option<u64>)> {
        let mut entries = self.entries();
        let e = entries.iter_mut().find(|e| e.inst.id == id && e.inst.state != InstanceState::Exited)?;
        e.closing = true;
        e.mem_restart = cause == Some(CrashKind::Mem);
        // Nothing to close right now, yet its client may still appear: that one is closed then.
        e.close_pending = e.adopted && !e.alive;
        e.alive.then_some((e.inst.pid, e.start_time))
    }

    /// Clients to close that only showed up after Close was asked (`close_pending`), each once:
    /// pid and start time, as the process list gave them.
    pub fn take_closes(&self) -> Vec<(u32, Option<u64>)> {
        std::mem::take(&mut *self.closes.lock().unwrap_or_else(|e| e.into_inner()))
    }

    /// Close Roblox and Stop all: every entry counts as closed by the user, and what to close is
    /// the Roblox processes Windows lists (`listed`) plus the followed clients it doesn't list
    /// (their start time can't be read now), each with the start time it was last seen with.
    pub fn close_targets(&self, listed: &[ProcInfo]) -> Vec<(u32, Option<u64>)> {
        let mut out: Vec<(u32, Option<u64>)> = listed.iter().map(|p| (p.pid, Some(p.start_time))).collect();
        for e in self.entries().iter_mut().filter(|e| e.inst.state != InstanceState::Exited) {
            e.closing = true;
            e.stopped = true;
            e.mem_restart = false;
            e.close_pending = e.adopted && !e.alive;
            if e.alive && !out.iter().any(|t| t.0 == e.inst.pid) {
                out.push((e.inst.pid, e.start_time));
            }
        }
        out
    }

    /// The close of process `pid` couldn't be confirmed: its client is followed on as running
    /// (anti-AFK, keep-awake, limits; rejoin too, unless Stop all or Close Roblox asked: `stopped`),
    /// not left "closing" for good.
    pub fn close_unconfirmed(&self, pid: u32) {
        for e in self.entries().iter_mut().filter(|e| e.inst.pid == pid && e.inst.state != InstanceState::Exited) {
            e.closing = false;
            e.mem_restart = false;
            e.close_pending = false;
        }
    }

    /// Launches still in a bootstrapper's hands, whose client hasn't appeared: for the panic button.
    pub fn bootstrappers(&self) -> Vec<(u32, Option<u64>)> {
        self.entries().iter().filter(|e| !e.adopted && e.alive && e.inst.state != InstanceState::Exited).map(|e| (e.inst.pid, e.start_time)).collect()
    }

    /// Panic button: every entry, ended ones too, counts as closed by the user, so no rejoin or
    /// restart waiting for its turn goes ahead (`still_wants_rejoin`).
    pub fn mark_all_closing(&self) {
        self.entries().iter_mut().for_each(|e| {
            e.closing = true;
            e.close_pending = e.adopted && !e.alive && e.inst.state != InstanceState::Exited;
        });
    }

    /// The crash breaker tripped for this client: `note` ("Gave up after ...") stays its note,
    /// unless the user closes it.
    pub fn give_up(&self, id: &str, note: String) {
        if let Some(e) = self.entries().iter_mut().find(|e| e.inst.id == id) {
            if !e.closing {
                e.inst.note = Some(note.clone());
            }
            e.gave_up = Some(note);
        }
    }

    /// Clients that ended badly since the last call, oldest first.
    /// The servers clients reached since the last call: (account id, what to record). A teleport
    /// counts as a new one; a client followed again after a restart is sorted out by `add_server`.
    pub fn take_servers(&self) -> Vec<(i64, crate::model::ServerVisit)> {
        let mut out = Vec::new();
        for e in self.entries().iter_mut().filter(|e| e.facts.in_game && !e.facts.teleporting) {
            if let (Some(job), Some(place)) = (&e.facts.job_id, e.facts.place_id)
                && e.server_seen.as_ref() != Some(job)
            {
                // Where a teleport leads may need a code too, and its log doesn't say.
                let private = e.server_seen.is_some() || matches!(e.inst.target, LaunchTarget::PrivateLink { .. } | LaunchTarget::PrivateAccess { .. });
                out.push((e.inst.account_id, crate::model::ServerVisit { place_id: place, job_id: job.clone(), private, joined_at: crate::commands::now_ms() }));
                e.server_seen = Some(job.clone());
            }
        }
        out
    }

    /// Time clients spent in a game since it was last handed out, as (account id, place id, ms):
    /// counted at each poll (`Played::step`), handed out when a client leaves a game or its place
    /// or ends, and all of it when `flush` (once a minute, and at exit). Only AltHarbor's own clients.
    pub fn take_playtime(&self, now: i64, flush: bool) -> Vec<(i64, i64, i64)> {
        let mut out = std::mem::take(&mut *self.unsaved_play.lock().unwrap_or_else(|e| e.into_inner()));
        for e in self.entries().iter_mut() {
            let place = (e.inst.state == InstanceState::InGame).then_some(e.inst.place_id).flatten();
            if let Some((p, ms)) = e.played.step(place, now, flush) {
                out.push((e.inst.account_id, p, ms));
            }
        }
        out
    }

    pub fn take_crashes(&self) -> Vec<Ended> {
        std::mem::take(&mut *self.crashes.lock().unwrap_or_else(|e| e.into_inner()))
    }

    /// A close that didn't land: its exit counts as unexpected again.
    pub fn clear_closing(&self, id: &str) {
        if let Some(e) = self.entries().iter_mut().find(|e| e.inst.id == id) {
            e.closing = false;
            e.mem_restart = false;
            e.close_pending = false;
        }
    }

    /// The account has a client starting, joining or in a game (a disconnected one doesn't
    /// count: it is waiting to be closed or rejoined).
    pub fn has_live_client(&self, account_id: i64) -> bool {
        self.entries().iter().any(|e| {
            e.inst.account_id == account_id
                && matches!(e.inst.state, InstanceState::Starting | InstanceState::Joining | InstanceState::InGame)
        })
    }

    /// Reserves the account for one launch: None while it has a live client or another launch
    /// holds it. Hold the claim until the new client is registered.
    pub fn claim(&self, account_id: i64) -> Option<Claim<'_>> {
        let mut claimed = self.claimed.lock().unwrap_or_else(|e| e.into_inner());
        if claimed.contains(&account_id) || self.has_live_client(account_id) {
            return None;
        }
        claimed.push(account_id);
        Some(Claim { tracker: self, account_id })
    }

    /// The logs of clients that haven't ended (`logwatch::clean` leaves them).
    pub fn live_logs(&self) -> Vec<PathBuf> {
        self.entries().iter().filter(|e| e.inst.state != InstanceState::Exited).filter_map(|e| e.log.clone()).collect()
    }

    /// True while a client AltHarbor started hasn't ended.
    pub fn any_running(&self) -> bool {
        self.entries().iter().any(|e| e.inst.state != InstanceState::Exited)
    }

    /// How many auto-rejoins in a row led to the client `id` (shown in the UI).
    pub fn set_rejoins(&self, id: &str, rejoins: u32) {
        if let Some(e) = self.entries().iter_mut().find(|e| e.inst.id == id) {
            e.inst.rejoins = rejoins;
        }
    }

    /// Sets the client's limits; returns the previous ones and its process (pid, start time)
    /// once it is known to be the client itself (None while only a bootstrapper is seen).
    /// None when there is no such running client.
    pub fn set_limits(&self, id: &str, limits: Limits) -> Option<(Limits, Option<(u32, u64)>)> {
        let mut entries = self.entries();
        let e = entries.iter_mut().find(|e| e.inst.id == id && e.inst.state != InstanceState::Exited)?;
        let prev = std::mem::replace(&mut e.inst.limits, limits);
        Some((prev, client_of(e)))
    }

    /// Opts a running client in or out of anti-AFK; false when there is no such client.
    pub fn set_anti_afk(&self, id: &str, on: bool) -> bool {
        let mut entries = self.entries();
        let Some(e) = entries.iter_mut().find(|e| e.inst.id == id && e.inst.state != InstanceState::Exited) else { return false };
        e.inst.anti_afk = on;
        true
    }

    /// Clients anti-AFK may act on: in a game, not opted out, not being closed, the client itself
    /// known (pid and start time). `since`: its last anti-AFK press, else when it reached the game.
    pub fn afk_clients(&self) -> Vec<super::afk::AfkClient> {
        self.entries()
            .iter()
            .filter(|e| e.inst.state == InstanceState::InGame && e.inst.anti_afk && !e.closing)
            .filter_map(|e| {
                let (pid, started) = client_of(e)?;
                Some(super::afk::AfkClient {
                    id: e.inst.id.clone(),
                    account_id: e.inst.account_id,
                    // Filled in by `afk::clients` from the accounts (the tracker doesn't keep user ids).
                    user_id: 0,
                    pid,
                    started,
                    since: e.inst.afk_at.or(e.in_game_at)?,
                    recovering: e.inst.relaunching,
                })
            })
            .collect()
    }

    /// Marks a running client's window as made small at that client size (or back to normal,
    /// None); false when there is no such client. The tiny sweep keeps it at that size.
    pub fn set_micro(&self, id: &str, small: Option<(u32, u32)>) -> bool {
        let mut entries = self.entries();
        let Some(e) = entries.iter_mut().find(|e| e.inst.id == id && e.inst.state != InstanceState::Exited) else { return false };
        (e.inst.micro, e.inst.micro_size) = (small.is_some(), small);
        true
    }

    /// Pids of clients that reached a game and whose main window `has_window` sees, for the tiny and
    /// hide on launch: not while they load, when changing a window waits for a client that is busy
    /// and may trouble it. Each returned once per instance, also while "Minimize on launch" is off,
    /// so turning it on later leaves clients already up alone. Windows are looked for outside the lock.
    pub fn first_in_game(&self, has_window: &dyn Fn(u32) -> bool) -> Vec<u32> {
        let waiting: Vec<(String, u32)> = self
            .entries()
            .iter()
            .filter(|e| !e.window_seen && e.inst.state == InstanceState::InGame)
            .filter_map(|e| client_of(e).map(|(pid, _)| (e.inst.id.clone(), pid)))
            .collect();
        let seen: Vec<(String, u32)> = waiting.into_iter().filter(|&(_, pid)| has_window(pid)).collect();
        let mut entries = self.entries();
        seen.into_iter()
            .filter(|(id, pid)| {
                let Some(e) = entries.iter_mut().find(|e| e.inst.id == *id && e.inst.pid == *pid && !e.window_seen) else { return false };
                e.window_seen = true;
                true
            })
            .map(|(_, pid)| pid)
            .collect()
    }

    /// Clients that keep the PC awake (`awake`): the client itself known, not being closed, in a game
    /// or joining one, with its main window (`has_window`, looked for outside the lock), so a leftover
    /// process without a window doesn't count. A reconnect `rejoin` began under `RECONNECT_AWAKE_MS`
    /// ago also counts, so the PC doesn't fall asleep between the old client and the new one.
    pub fn awake_clients(&self, now: i64, has_window: &dyn Fn(u32) -> bool) -> u32 {
        let (mut n, mut look) = (0, Vec::new());
        for e in self.entries().iter() {
            if e.relaunching.is_some_and(|began| now - began < RECONNECT_AWAKE_MS) {
                n += 1;
            } else if !e.closing && matches!(e.inst.state, InstanceState::InGame | InstanceState::Joining) {
                look.extend(client_of(e).map(|(pid, _)| pid));
            }
        }
        n + look.into_iter().filter(|&pid| has_window(pid)).count() as u32
    }

    /// Anti-AFK pressed a key in the client at `at` (unix ms).
    pub fn mark_afk(&self, id: &str, at: i64) {
        if let Some(e) = self.entries().iter_mut().find(|e| e.inst.id == id) {
            e.inst.afk_at = Some(at);
        }
    }

    /// Running clients by (id, pid, start time, limits), for `Limiter::sync`.
    pub fn clients(&self) -> Vec<(String, u32, u64, Limits)> {
        self.entries()
            .iter()
            .filter(|e| e.inst.state != InstanceState::Exited)
            .filter_map(|e| client_of(e).map(|(pid, t0)| (e.inst.id.clone(), pid, t0, e.inst.limits)))
            .collect()
    }

    /// The running clients `limits::plan` lifts, besides the one in front: `runs_free` ones and
    /// those of the `full_quality` accounts.
    pub fn free(&self, full_quality: &[i64], now: i64) -> Vec<String> {
        self.entries()
            .iter()
            .filter(|e| e.inst.state != InstanceState::Exited && (e.runs_free(now) || full_quality.contains(&e.inst.account_id)))
            .map(|e| e.inst.id.clone())
            .collect()
    }

    /// Clients that got disconnected, crashed or hung since the last call and may be relaunched
    /// (`wants_rejoin`), each returned once per trouble (again after it got back into a game or
    /// responds again). Drained whether or not auto-rejoin or auto-restart is on, so turning
    /// one on later doesn't relaunch old troubles.
    pub fn take_rejoins(&self) -> Vec<Rejoin> {
        let mut out = Vec::new();
        for e in self.entries().iter_mut() {
            let trouble = e.hung() || e.mem_high() || matches!(e.inst.state, InstanceState::Disconnected | InstanceState::Exited);
            if !trouble {
                // Reconnected, teleported or responding again: later trouble counts again, and
                // an earlier "Gave up" no longer says anything about it.
                e.rejoin_seen = false;
                e.gave_up = None;
                e.inst.relaunch_problem = None;
                e.inst.relaunch_waiting = false;
            } else if !e.rejoin_seen {
                e.rejoin_seen = true;
                if let Some(cause) = e.cause() {
                    let i = &e.inst;
                    // Kicked for idling: says whether anti-AFK's presses counted in this game.
                    if e.facts.reason.as_deref().is_some_and(|r| r.ends_with(" 278")) {
                        let last = i.afk_at.map_or_else(|| "never".into(), |t| format!("{} min ago", (crate::commands::now_ms() - t) / 60_000));
                        log::warn!("instance {} kicked for idling (278); anti-AFK on for it: {}, its last press: {last}", i.id, i.anti_afk);
                    }
                    out.push(Rejoin {
                        from: i.id.clone(),
                        account_id: i.account_id,
                        target: i.target.clone(),
                        rejoins: i.rejoins + 1,
                        cause,
                    });
                }
            }
        }
        out
    }

    /// What `limits` really applied to each client (`Limiter::in_force`); whether any changed.
    pub fn set_in_force(&self, in_force: &[(String, Limits)]) -> bool {
        let mut changed = false;
        for e in self.entries().iter_mut() {
            let now = in_force.iter().find(|(id, _)| *id == e.inst.id).map_or_else(Limits::default, |(_, l)| *l);
            changed |= now != e.inst.applied_limits;
            e.inst.applied_limits = now;
        }
        changed
    }

    /// One memory sample of every running client (`private_mb` reads it, MB), counted against
    /// `limit_mb` (`metrics::mem_strikes`; 0: off) unless `count` is off: then it is only remembered,
    /// for the throttle, and the strikes stay. A client over it for `MEM_STRIKES` samples in a row
    /// is handed out by `take_rejoins` as `Mem`.
    pub fn check_memory(&self, limit_mb: u32, count: bool, private_mb: &dyn Fn(u32, u64) -> Option<u64>) {
        let read: Vec<(String, u32, u64)> = self
            .clients()
            .into_iter()
            .filter_map(|(id, pid, t0, _)| Some((id, pid, private_mb(pid, t0)?)))
            .collect();
        // One being closed keeps its count (and the memory it is recorded with).
        for e in self.entries().iter_mut().filter(|e| !e.closing) {
            match read.iter().find(|(id, pid, _)| *id == e.inst.id && *pid == e.inst.pid) {
                Some(&(_, _, mb)) => {
                    if count {
                        e.mem_strikes = mem_strikes(e.mem_strikes, mb, limit_mb);
                    }
                    e.mem_mb = mb;
                }
                None if count && e.inst.state != InstanceState::Exited => e.mem_strikes = 0,
                None => {}
            }
        }
    }

    /// Brings each running client's `throttled` to its last memory sample against `limit_mb`
    /// (`metrics::mem_throttled`; 0: off). The ids held, and whether any changed.
    pub fn throttle(&self, limit_mb: u32) -> (Vec<String>, bool) {
        let (mut held, mut changed) = (Vec::new(), false);
        for e in self.entries().iter_mut().filter(|e| e.inst.state != InstanceState::Exited) {
            let t = mem_throttled(e.inst.throttled, e.mem_mb, limit_mb);
            changed |= t != e.inst.throttled;
            e.inst.throttled = t;
            if t {
                held.push(e.inst.id.clone());
            }
        }
        (held, changed)
    }

    /// Forgets ended entries.
    pub fn clear_ended(&self) {
        let mut entries = self.entries();
        // Playtime not handed out yet goes to the next `take_playtime` with them gone.
        let mut unsaved = self.unsaved_play.lock().unwrap_or_else(|e| e.into_inner());
        entries.retain(|e| {
            let keep = e.inst.state != InstanceState::Exited;
            if !keep
                && let Some(place) = e.played.place.filter(|_| e.played.ms > 0)
            {
                unsaved.push((e.inst.account_id, place, e.played.ms));
            }
            keep
        });
    }
}

/// One client's change in a poll: what the UI saw before and sees now.
#[derive(Clone, Debug, PartialEq)]
pub struct Transition {
    pub before: Instance,
    pub after: Instance,
    /// It reached a game for the first time in this poll.
    pub first_game: bool,
}

fn client_of(e: &Entry) -> Option<(u32, u64)> {
    (e.adopted && e.alive).then_some((e.inst.pid, e.start_time?)).filter(|&(_, t0)| t0 != 0)
}

/// A client to launch again: same account, same target.
#[derive(Clone, Debug, PartialEq)]
pub struct Rejoin {
    /// The instance that ended (or is to be closed).
    pub from: String,
    pub account_id: i64,
    pub target: LaunchTarget,
    /// For the new client: the ended one's `rejoins` + 1.
    pub rejoins: u32,
    /// Disconnect: an auto-rejoin; crash or hang: an auto-restart.
    pub cause: CrashKind,
}

/// Why a client is worth launching again, if it is (pure; the settings and the crash breaker
/// decide later whether it happens):
/// - `Disconnect`: Roblox disconnected it (kicked, server shut down, connection lost) and it
///   still shows the disconnect dialog (no problem note) or then closed by itself;
/// - `Crash`: it ended by itself ("Closed unexpectedly") with no disconnect in its log. Closing
///   Roblox's window by hand leaves no trace in its log, so that looks the same;
/// - `Hang`: its window has not responded for `HANG_POLLS` polls (no other problem note).
///
/// Never when the player left (reason 285 / 273) or another client replaced it.
pub fn wants_rejoin(inst: &Instance, facts: &LogFacts, hung: bool) -> Option<CrashKind> {
    if facts.left || facts.replaced {
        return None;
    }
    match inst.state {
        InstanceState::Exited if inst.note.as_deref() == Some(&*unexpected()) => {
            Some(if facts.disconnected { CrashKind::Disconnect } else { CrashKind::Crash })
        }
        InstanceState::Exited => None,
        _ if hung => inst.note.as_deref().is_none_or(|n| n == self::hung()).then_some(CrashKind::Hang),
        InstanceState::Disconnected if inst.note.is_none() => Some(CrashKind::Disconnect),
        _ => None,
    }
}

/// How a client that just ended ended, when badly: hung, disconnected by Roblox, or gone by
/// itself (`note` as `state_of` gave it). None for a close by the user, a replacement, a wrong
/// account or a human check (pure).
fn crash_kind(facts: &LogFacts, hung: bool, note: Option<&str>) -> Option<CrashKind> {
    if hung {
        Some(CrashKind::Hang)
    } else if facts.disconnected && !facts.left {
        Some(CrashKind::Disconnect)
    } else if note == Some(&*unexpected()) && !facts.left {
        Some(CrashKind::Crash)
    } else {
        None
    }
}

fn ended(e: &Entry, kind: CrashKind, now: i64) -> Ended {
    Ended {
        instance_id: e.inst.id.clone(),
        account_id: e.inst.account_id,
        kind,
        at: now,
        uptime_ms: (now - e.inst.started_at).max(0),
        reason: match kind {
            CrashKind::Hang => Some(hung()),
            CrashKind::Mem => Some(tr!("Commit size reached {mb} MB", mb = e.mem_mb)),
            _ => e.facts.reason.clone(),
        },
        place_id: e.inst.place_id,
        log: e.log.clone(),
        pid: e.inst.pid,
        started_at: e.inst.started_at,
        died_after_ms: e.died_at.map(|d| (d - e.inst.started_at).max(0)),
        clues: format!(
            "pid {}, reached a game: {}, tiny and hide done: {}, hung polls {}, followed directly: {}, last job known: {}, disconnected: {}, left: {}, human check: {}, refused sign-in: {}, replaced: {}, teleporting: {}, closing: {}, relaunches: {}",
            e.inst.pid,
            e.in_game_at.is_some(),
            e.window_seen,
            e.hung_polls,
            e.adopted,
            e.facts.job_id.is_some(),
            e.facts.disconnected,
            e.facts.left,
            e.facts.challenged,
            e.facts.auth_failed,
            e.facts.replaced,
            e.facts.teleporting,
            e.closing,
            e.inst.rejoins,
        ),
    }
}

impl Default for Tracker {
    fn default() -> Self {
        Self::new()
    }
}

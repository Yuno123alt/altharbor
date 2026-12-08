//! Bulk launch: one batch at a time, strictly one account after another.
//!
//! The runner, per batch:
//! 1. Same server (both modes): resolve the target with the first account's cookie
//!    (`super::resolve`); a `Join::Game` means a public game. Any other `Join` (a job, a
//!    private server, a user) already is one server: same-server is ignored. A target that
//!    can't be resolved here: ignored, with a note.
//!    `PickFirst`: `pick_server` reads one page of the place's servers (Recommended, 100, full
//!    ones left out, first account's cookie; OccupancyDesc if Roblox refuses Recommended) and
//!    `choose_server` picks one; every account is
//!    sent there as `LaunchTarget::Server { place_id, job_id }` (launch data is dropped,
//!    RequestGameJob has none). No server with room, or no list → `FollowFirst`, with a note.
//!    `FollowFirst`: the first account that starts a client launches with the target as given;
//!    its server is read from its tracked instance (`Instance.job_id`, up to 90 s), else from
//!    its own presence (its own cookie, `game_id`); the rest are sent there. Not found → the
//!    rest launch with the target as given, with a note.
//!    Spreading (`OwnPrivate`, `RandomPublic`, `Closest`, `MostFull`, `MostEmpty`): one page of
//!    the place's public servers (`BestLatency` for `Closest`, by player count for `MostFull` and
//!    `MostEmpty`, else Recommended and shuffled), each with room for one more and a spare seat
//!    (`spread_list`). Each account, once before its launch, gets
//!    a private server it owns (`OwnPrivate`: its first page of private servers, its cookie),
//!    else the next public server, else the target as given (with a note).
//! 2. Per account: stage `Ticket`, then `commands::launch_tracked` (the favourite is touched
//!    for the first started client only), then `Starting` with its instance id; later stages
//!    mirror that instance (`stage_of`; a disconnect is `Done` for an account that allows it).
//! 3. Between launches: wait until the previous client is through signing in and joining (its
//!    instance left `starting` and `joining`, at most 30 s), then `delay_ms` ± 1 s (`jittered`).
//!    After the last launch, keep mirroring until every started client is in game or ended (at
//!    most 120 s), then `done = true`.
//!    Roblox refusing an account with a 403 (its ticket, or its client's sign-in: that client is
//!    closed) doubles the delay for the rest of the batch (`Pace`) and tries that account once
//!    more; a second 403 in a row stops the batch.
//! 4. Stops: `AppError::Challenge`, `AppError::Locked` (the vault locked mid-batch),
//!    multi-instance turned off mid-batch, or an instance note saying it signed in as another
//!    account or that Roblox wants a human check → that item `Failed`, the rest `Cancelled`,
//!    `stopped` says why and what to do. An account removed, replaced (same id, another user) or
//!    signed out (Invalid) mid-batch fails only its item; one found Challenged stops the batch.
//!    `CookieInvalid` and other errors fail only that item; the batch goes on. Cancel stops
//!    after the current step (never mid-launch): the rest `Cancelled`, `stopped = "Cancelled"`.
//!    A stopped batch is done at once (its started clients stay in the instances list).
//! 5. Every change emits `bulk://progress` with the whole `BulkProgress`, and `Bulk` keeps the
//!    latest copy for `bulk_current`.

use std::collections::{HashSet, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use tauri::{AppHandle, Emitter, Manager};
use uuid::Uuid;

use super::Join;
use super::target::is_uuid;
use crate::App;
use crate::error::{AppError, Result};
use crate::instances::rejoin::backoff;
use crate::instances::{auth_failed, challenged, wrong_account};
use crate::roblox_api::types::UserPresence;
use crate::model::{
    AccountStatus, AccountSummary, BulkItem, BulkProgress, BulkRequest, BulkStage, GameServer, Instance,
    InstanceState, LaunchTarget, PrivateServer, SameServer, ServerOrder,
};
use crate::vault::Secret;

mod run;
mod servers;
mod progress;
#[cfg(test)]
mod tests;

pub use servers::*;

/// All bulk sources as one text, for the tests that read them.
#[cfg(test)]
pub(crate) const SOURCE: &str = concat!(
    include_str!("mod.rs"),
    include_str!("progress.rs"),
    include_str!("run.rs"),
    include_str!("servers.rs"),
);
pub(crate) use progress::*;

const EVENT: &str = "bulk://progress";
const MIN_DELAY: u32 = 2_000;
const MAX_DELAY: u32 = 60_000;
fn cancelled() -> String {
    tr!("Cancelled")
}
fn rejoining() -> String {
    tr!("A rejoin is in progress, try again in a moment.")
}
fn launching() -> String {
    tr!("Another launch is in progress, try again in a moment.")
}
/// How often a wait looks at the clients and the cancel flag.
const TICK: Duration = Duration::from_millis(500);
const BIND_WAIT: Duration = Duration::from_secs(30);
const FOLLOW_WAIT: Duration = Duration::from_secs(90);
const SETTLE_WAIT: Duration = Duration::from_secs(120);
/// For a client closed after a 403 to count as gone, so that its account can launch again.
const CLOSE_WAIT: Duration = Duration::from_secs(10);
/// How long a 403 from Roblox keeps launches slower when nothing has got through since.
const REFUSAL_LASTS: Duration = Duration::from_secs(10 * 60);

/// The running or last batch.
pub struct Bulk {
    inner: Mutex<Option<Batch>>,
    /// Auto-rejoins closing or launching (set and checked under `inner`'s lock, so a batch and
    /// a rejoin never overlap).
    rejoining: AtomicUsize,
    /// Launches in flight (`commands::launch_tracked`).
    launches: AtomicUsize,
    /// Of the batch, launches and rejoins above, those parked in a resource-pressure wait
    /// (`admission::admit`): they hold nothing an update, an install, a data move or a memory restart
    /// has to wait for (`any_busy`), and a rejoin may go meanwhile (`begin_rejoin`).
    parked: AtomicUsize,
    /// Why the auto-rejoin in flight waits, while it waits for resources: what a launch it holds off says.
    rejoin_wait: Mutex<Option<String>>,
    /// When the last launch was let through (`cooldown`).
    last_launch: Mutex<Option<Instant>>,
    /// Bumped by Kill all (`kill`): a launch or rejoin that saw another value stops.
    kills: AtomicU64,
    /// Bumped by Cancel on a launch from Play or Home (`cancel_single`): the one launch still waiting
    /// out its launch delay stops.
    single_cancels: AtomicU64,
    /// Roblox's 403s since a client last reached a game, and the last one's time.
    refusals: Mutex<(u32, Option<Instant>)>,
}

/// Waits out a launch cooldown; false when `stop` (Stop all, a cancelled batch) said so.
pub async fn wait_cooldown(wait: Duration, stop: impl Fn() -> bool) -> bool {
    let end = Instant::now() + wait;
    loop {
        if stop() {
            return false;
        }
        let left = end.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return true;
        }
        tokio::time::sleep(left.min(Duration::from_millis(250))).await;
    }
}

/// A launch, batch or auto-rejoin runs, or a launch through a bootstrapper has returned and its
/// Roblox client isn't there to count or follow yet. What an AltHarbor update and a data-folder
/// move (both restart AltHarbor) wait for.
pub fn launch_in_flight(bulk: &Bulk, tracker: &crate::instances::Tracker) -> bool {
    bulk.any_busy() || !tracker.bootstrappers().is_empty()
}

/// A launch slot taken by `cooldown`; give it back with `release` when no client started.
pub struct Slot {
    at: Instant,
    prev: Option<Instant>,
}

/// Holds a count of `Bulk` up while alive.
/// What an auto-rejoin waits for before its turn (`Bulk::begin_rejoin`).
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum Held {
    Batch,
    /// A manual or tray launch is in flight.
    Launch,
}

pub struct Busy<'a>(&'a AtomicUsize);

impl Drop for Busy<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

fn busy(n: &AtomicUsize) -> Busy<'_> {
    n.fetch_add(1, Ordering::SeqCst);
    Busy(n)
}

struct Batch {
    progress: BulkProgress,
    cancel: Arc<AtomicBool>,
}

impl Bulk {
    pub fn new() -> Bulk {
        Bulk {
            inner: Mutex::new(None),
            rejoining: AtomicUsize::new(0),
            launches: AtomicUsize::new(0),
            parked: AtomicUsize::new(0),
            rejoin_wait: Mutex::new(None),
            last_launch: Mutex::new(None),
            kills: AtomicU64::new(0),
            single_cancels: AtomicU64::new(0),
            refusals: Mutex::new((0, None)),
        }
    }

    /// Roblox refused a launch with a 403, from any path: the next ones of any path wait longer.
    pub fn refused(&self) {
        let mut r = self.refusals.lock().unwrap_or_else(|e| e.into_inner());
        *r = (r.0.saturating_add(1), Some(Instant::now()));
    }

    /// A client reached a game: launches go at their usual pace again.
    pub fn got_through(&self) {
        *self.refusals.lock().unwrap_or_else(|e| e.into_inner()) = (0, None);
    }

    /// The time between launches for a delay of `delay_ms`: doubled per recent 403 (`refused`), up to
    /// the most a delay can be, less the jitter's second, so a batch's own jittered wait never adds to it.
    pub fn launch_gap(&self, delay_ms: u32, now: Instant) -> Duration {
        let (n, at) = *self.refusals.lock().unwrap_or_else(|e| e.into_inner());
        let n = if at.is_some_and(|t| now.duration_since(t) < REFUSAL_LASTS) { n } else { 0 };
        let wanted = if n > 0 { backoff(delay_ms, n).min(MAX_DELAY) } else { delay_ms };
        Duration::from_millis(u64::from(wanted.saturating_sub(1_000)))
    }

    /// The launch cooldown: reserves the next launch slot at least `gap` after the last one and
    /// returns how long to wait for it (zero when the gap already passed). Every launch takes a
    /// slot (`commands::launch_tracked`), so launches from any path are spaced out.
    pub fn cooldown(&self, gap: Duration) -> (Duration, Slot) {
        self.reserve(Instant::now(), gap)
    }

    fn reserve(&self, now: Instant, gap: Duration) -> (Duration, Slot) {
        let mut last = self.last_launch.lock().unwrap_or_else(|e| e.into_inner());
        let at = last.map_or(now, |l| (l + gap).max(now));
        let prev = last.replace(at);
        (at - now, Slot { at, prev })
    }

    /// Gives back a slot whose launch failed before its client started, unless a later launch
    /// already queued behind it.
    pub fn release(&self, slot: Slot) {
        let mut last = self.last_launch.lock().unwrap_or_else(|e| e.into_inner());
        if *last == Some(slot.at) {
            *last = slot.prev;
        }
    }

    /// Panic button: the running batch (if any) stops after its current step, and launches or
    /// rejoins in flight stop at their next check (`kills`).
    pub fn kill(&self) {
        self.kills.fetch_add(1, Ordering::SeqCst);
        if let Some(b) = self.batch().as_ref() {
            b.cancel.store(true, Ordering::SeqCst);
        }
    }

    /// How many times Kill all was pressed.
    pub fn kills(&self) -> u64 {
        self.kills.load(Ordering::SeqCst)
    }

    /// Cancel on a single launch's queue (Play, Home): a launch waiting out its delay stops.
    pub fn cancel_single(&self) {
        self.single_cancels.fetch_add(1, Ordering::SeqCst);
    }

    pub fn single_cancels(&self) -> u64 {
        self.single_cancels.load(Ordering::SeqCst)
    }

    /// A copy of the running or last batch.
    pub fn current(&self) -> Option<BulkProgress> {
        self.batch().as_ref().map(|b| b.progress.clone())
    }

    /// A batch is still running.
    pub fn running(&self) -> bool {
        self.batch().as_ref().is_some_and(|b| !b.progress.done)
    }

    /// Marks an auto-rejoin in flight until the guard drops; `Held` while a batch runs or a manual or
    /// tray launch is in flight, unless that one is parked waiting for resources (recovery isn't held up for as long as pressure lasts:
    /// both then take launch slots from the one cooldown, so they still go one after another).
    pub fn begin_rejoin(&self) -> std::result::Result<Busy<'_>, Held> {
        let batch = self.batch();
        let running = batch.as_ref().is_some_and(|b| !b.progress.done);
        let parked = self.parked.load(Ordering::SeqCst) > 0;
        if running && !parked {
            return Err(Held::Batch);
        }
        // Looked at and taken under the batch lock, as `begin_single_launch` does its side: a
        // manual or tray launch and a rejoin can't both get through. One parked for resources
        // holds nothing, as for a batch.
        if self.launches.load(Ordering::SeqCst) > 0 && !parked {
            return Err(Held::Launch);
        }
        Ok(busy(&self.rejoining))
    }

    /// Marks a launch, batch or rejoin as parked in a resource-pressure wait until the guard drops.
    pub fn park(&self) -> Busy<'_> {
        busy(&self.parked)
    }

    /// Records (or clears) why the auto-rejoin in flight waits for resources.
    pub fn set_rejoin_wait(&self, why: Option<String>) {
        *self.rejoin_wait.lock().unwrap_or_else(|e| e.into_inner()) = why;
    }

    /// What a launch held off by an auto-rejoin is told: the rejoin's own reason while it waits for resources.
    fn rejoin_busy(&self) -> String {
        match self.rejoin_wait.lock().unwrap_or_else(|e| e.into_inner()).as_deref() {
            Some(why) => tr!("A rejoin is waiting for resources: {why} Launch again once it has gone, or press Stop all.", why = why),
            None => rejoining(),
        }
    }

    /// Registers `new` as the running batch, unless a batch, an auto-rejoin or a launch is in flight or
    /// `veto` (asked with the batch already registered, under the lock) refuses it; the batch it
    /// replaced is then put back.
    fn begin_batch(&self, new: Batch, veto: impl FnOnce() -> Option<AppError>) -> Result<()> {
        let mut batch = self.batch();
        if batch.as_ref().is_some_and(|b| !b.progress.done) {
            return Err(AppError::Invalid(tr!("A batch is already running.")));
        }
        if self.rejoining.load(Ordering::SeqCst) > 0 {
            return Err(AppError::Invalid(self.rejoin_busy()));
        }
        // A batch's own launches start after this, so any launch in flight now is another path's.
        if self.launches.load(Ordering::SeqCst) > 0 {
            return Err(AppError::Invalid(launching()));
        }
        let last = batch.replace(new);
        if let Some(e) = veto() {
            *batch = last;
            return Err(e);
        }
        Ok(())
    }

    /// Marks a launch in flight until the guard drops.
    pub fn begin_launch(&self) -> Busy<'_> {
        busy(&self.launches)
    }

    /// Why a single launch can't start now: a batch or an auto-rejoin is running.
    pub fn check_single_launch(&self) -> Result<()> {
        self.single_refusal(&self.batch())
    }

    fn single_refusal(&self, batch: &Option<Batch>) -> Result<()> {
        if batch.as_ref().is_some_and(|b| !b.progress.done) {
            Err(AppError::Invalid(tr!("A batch is still running.")))
        } else if self.rejoining.load(Ordering::SeqCst) > 0 {
            Err(AppError::Invalid(self.rejoin_busy()))
        } else {
            Ok(())
        }
    }

    /// Starts a single launch (button, tray): refused while a batch, an auto-rejoin or another
    /// launch runs, so launches go one at a time. In flight until the guard drops.
    pub fn begin_single_launch(&self) -> Result<Busy<'_>> {
        // Checked and taken under the batch lock (as `begin_batch` does), so a batch and a single
        // launch asked for at once can't both start; the swap keeps two single launches apart.
        let batch = self.batch();
        self.single_refusal(&batch)?;
        self.launches.compare_exchange(0, 1, Ordering::SeqCst, Ordering::SeqCst).map_err(|_| AppError::Invalid(launching()))?;
        Ok(Busy(&self.launches))
    }

    /// A batch, launch or auto-rejoin is running and not merely parked in a resource-pressure wait.
    /// A parked one holds nothing (`commands::launch_tracked` takes its launch guard after the wait and
    /// looks at installs and the update hold again), so updates, installs, data moves and memory
    /// restarts aren't held up for as long as the pressure lasts.
    pub fn any_busy(&self) -> bool {
        let active = usize::from(self.running()) + self.rejoining.load(Ordering::SeqCst) + self.launches.load(Ordering::SeqCst);
        active > self.parked.load(Ordering::SeqCst)
    }

    /// Asks the running batch to stop after its current step. `NotFound` when `batch_id` isn't
    /// the current batch; Ok (no-op) when it already finished.
    pub fn cancel(&self, batch_id: &str) -> Result<()> {
        match self.batch().as_ref() {
            Some(b) if b.progress.batch_id == batch_id => {
                b.cancel.store(true, Ordering::SeqCst);
                Ok(())
            }
            _ => Err(AppError::NotFound),
        }
    }

    fn batch(&self) -> MutexGuard<'_, Option<Batch>> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }
}

impl Default for Bulk {
    fn default() -> Self {
        Self::new()
    }
}

/// Validates `req` and starts the runner (module docs) on the async runtime; returns the new
/// batch id (a UUID). Fails before anything starts when:
/// - `account_ids` is empty or has duplicates → `Invalid`;
/// - an id isn't a stored account with a valid cookie → `Invalid("<name> can't launch: ...")`
///   (`NotFound` for an unknown id);
/// - a batch is still running → `Invalid("A batch is already running.")`;
/// - an auto-rejoin is closing or launching → `Invalid("A rejoin is in progress, ...")`;
/// - an account already has a client starting, joining or in game → `Invalid`;
/// - more than one account while multi-instance isn't active (after trying to take it, see
///   `commands::retake_multi`) → `Invalid("Turn on multi-instance to launch several accounts.")`
///   or the lock's own message when Roblox is running;
/// - the vault is locked → `Locked`.
///
/// `delay_ms` is clamped to 2 000..=60 000.
pub fn start(app: AppHandle, mut req: BulkRequest) -> Result<String> {
    req.fps_cap = crate::commands::launch_fps(req.fps_cap)?;
    let s = app.state::<App>();
    let ids = &req.account_ids;
    if ids.is_empty() {
        return Err(AppError::Invalid(tr!("Pick at least one account.")));
    }
    if ids.iter().enumerate().any(|(i, id)| ids[..i].contains(id)) {
        return Err(AppError::Invalid(tr!("An account is in the list twice.")));
    }
    if s.vault.is_locked() {
        return Err(AppError::Locked);
    }
    if s.update.installing() {
        return Err(AppError::Invalid(crate::commands::installing()));
    }
    if let Some(why) = crate::update::hold::refusal() {
        return Err(AppError::Invalid(why));
    }
    let mut accounts = Vec::with_capacity(ids.len());
    // The ones the window layout places: the accounts the user plays (full quality) keep their window.
    let mut laid_out = Vec::new();
    for &id in ids {
        let a = s.db.account(id)?;
        if !a.full_quality {
            laid_out.push(id);
        }
        let name = name_of(&a);
        if let Some(why) = cant_launch(a.status) {
            return Err(AppError::Invalid(tr!("{name} can't launch: {why}", name = name, why = why)));
        }
        if s.tracker.has_live_client(id) {
            return Err(AppError::Invalid(tr!("{name} is already running. Untick it or close its client first.", name = name)));
        }
        accounts.push(Account { id, user_id: a.user_id, name, allow_disconnect: a.allow_disconnect });
    }
    if ids.len() > 1 && !s.multi.is_active() {
        let v = s.db.settings()?;
        if !v.multi_instance {
            return Err(AppError::Invalid(tr!("Turn on multi-instance to launch several accounts.")));
        }
        s.multi.enable()?;
    }

    let progress = new_progress(Uuid::new_v4().to_string(), &req, &accounts);
    let cancel = Arc::new(AtomicBool::new(false));
    // After registering: an install starting now sees this batch, one already running is seen here.
    s.bulk.begin_batch(Batch { progress: progress.clone(), cancel: cancel.clone() }, || {
        if s.update.installing() {
            return Some(AppError::Invalid(crate::commands::installing()));
        }
        crate::update::hold::refusal().map(AppError::Invalid)
    })?;
    // Layout slots up front, in list order: clients reach a game in whatever order they load.
    if s.db.settings().is_ok_and(|v| v.window_layout != crate::model::WindowLayout::Off) {
        s.tracker.reserve_slots(&laid_out, true);
    }
    let _ = app.emit(EVENT, &progress);
    log::info!("bulk batch {}: {} account(s)", progress.batch_id, accounts.len());
    let run = Run { app: app.clone(), batch_id: progress.batch_id.clone(), cancel, accounts, before_pause: Mutex::new(None) };
    tauri::async_runtime::spawn(run.run(req));
    Ok(progress.batch_id)
}

/// The fullest server that still fits `n` more players with one seat to spare; else the
/// fullest that fits exactly; None when none fits. Ids that aren't GUIDs are skipped.
pub fn choose_server(servers: &[GameServer], n: usize) -> Option<String> {
    let n = i64::try_from(n).ok()?;
    let fullest = |spare: i64| {
        servers
            .iter()
            .filter(|s| is_uuid(&s.id) && s.playing >= 0)
            .filter(|s| i64::from(s.playing) + n + spare <= i64::from(s.max_players))
            .min_by_key(|s| std::cmp::Reverse(s.playing))
    };
    fullest(1).or_else(|| fullest(0)).map(|s| s.id.clone())
}

/// `delay_ms` (clamped 2 000..=60 000) plus a random ±1 s, never below 1 s.
pub fn jittered(delay_ms: u32) -> Duration {
    let jitter = (Uuid::new_v4().as_u128() % 2_001) as i64 - 1_000;
    let ms = i64::from(delay_ms.clamp(MIN_DELAY, MAX_DELAY)) + jitter;
    Duration::from_millis(ms.max(1_000) as u64)
}

/// The batch stage a started client is at: `starting` → `Starting`, `joining` → `Joining`,
/// `inGame` → `InGame`, `disconnected` → `Done` when its account allows disconnects, else
/// `Failed` with the instance's note (or "Disconnected"); `exited` → `Failed` with the note
/// (or "Closed").
pub fn stage_of(instance: &Instance, allow_disconnect: bool) -> BulkStage {
    let failed = |default: fn() -> String| BulkStage::Failed { message: instance.note.clone().unwrap_or_else(default) };
    match instance.state {
        InstanceState::Starting => BulkStage::Starting,
        InstanceState::Joining => BulkStage::Joining,
        InstanceState::InGame => BulkStage::InGame,
        InstanceState::Disconnected if allow_disconnect => BulkStage::Done,
        InstanceState::Disconnected => failed(|| tr!("Disconnected")),
        InstanceState::Exited => failed(crate::instances::closed),
    }
}

/// How a batch answers Roblox's 403s (pure). ponytail: only this batch slows down, not the launches
/// and rejoins after it; a shared cooldown if logs show those get refused too.
#[derive(Default)]
struct Pace {
    /// Refusals so far: the delay stays doubled for each.
    refusals: u32,
    /// Refusals since an account last got through.
    in_a_row: u32,
}

impl Pace {
    fn delay(&self, delay_ms: u32) -> u32 {
        backoff(delay_ms, self.refusals)
    }

    /// One more refusal; true when the batch has to stop.
    fn refused(&mut self) -> bool {
        self.refusals += 1;
        self.in_a_row += 1;
        self.in_a_row >= 2
    }

    fn got_through(&mut self) {
        self.in_a_row = 0;
    }
}

/// One account of a batch, as the runner needs it.
struct Account {
    id: i64,
    user_id: i64,
    name: String,
    allow_disconnect: bool,
}

/// A running batch: owns nothing but its id; progress lives in `App.bulk`.
struct Run {
    app: AppHandle,
    batch_id: String,
    cancel: Arc<AtomicBool>,
    accounts: Vec<Account>,
    /// While launches are paused for resources: the note shown before the pause (`pause_note`).
    before_pause: Mutex<Option<Option<String>>>,
}

/// The batch note through a resource pause (pure): `Some(why)` shows the pause in place of the
/// note, keeping the old one; `None` (launches go on) puts the old note back.
fn pause_note(note: &mut Option<String>, before: &mut Option<Option<String>>, why: Option<String>) {
    match why {
        Some(why) => {
            if before.is_none() {
                *before = Some(note.take());
            }
            *note = Some(why);
        }
        None => {
            if let Some(old) = before.take() {
                *note = old;
            }
        }
    }
}

/// The batch's last progress (pure): a pause note goes (the batch isn't waiting any more), `stop`
/// halts what hasn't launched, then it is done.
fn end(p: &mut BulkProgress, before: &mut Option<Option<String>>, stop: Option<String>) {
    pause_note(&mut p.note, before, None);
    if let Some(why) = stop {
        halt(p, why);
    }
    p.done = true;
}

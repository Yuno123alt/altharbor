//! One poll of a client: what its process and log say, and the state that follows.

use super::*;

/// The process queries a poll makes (a fixed list in tests).
pub(super) trait Procs {
    fn start_time(&self, pid: u32) -> Option<u64>;
    fn roblox(&self) -> Vec<ProcInfo>;
    fn hung(&self, pid: u32) -> bool;
    /// `start_time` said None, but this client hasn't exited.
    fn unreadable_client(&self, pid: u32) -> bool;
}

pub(super) struct Live;

impl Procs for Live {
    fn start_time(&self, pid: u32) -> Option<u64> {
        process::start_time(pid)
    }

    fn roblox(&self) -> Vec<ProcInfo> {
        process::roblox_processes()
    }

    fn hung(&self, pid: u32) -> bool {
        process::hung(pid)
    }

    fn unreadable_client(&self, pid: u32) -> bool {
        process::unreadable_client(pid)
    }
}

/// The blocking part of a poll for one entry: liveness, rebinding, log binding and reading.
/// `roblox` lists the Roblox processes at most once per poll; `taken` holds the PIDs entries follow.
pub(super) fn observe(e: &mut Entry, dir: Option<&Path>, procs: &dyn Procs, roblox: &mut Option<Vec<ProcInfo>>, taken: &mut Vec<u32>, now: i64) {
    let seen = procs.start_time(e.inst.pid);
    // 0: unread so far. The first good read is its identity, else a client read late never matches.
    if e.start_time == Some(0) {
        e.start_time = seen;
    }
    let first = *e.start_time.get_or_insert(seen.unwrap_or(0));
    // None isn't always gone: Windows can refuse the read of a client that runs on. Exited entries
    // are never looked at again, so this one call has to be right.
    let unreadable = seen.is_none() && procs.unreadable_client(e.inst.pid);
    e.alive = seen == Some(first) || unreadable;
    if unreadable && !e.unreadable_said {
        e.unreadable_said = true;
        log::warn!("instance {}: process {} can't be read but is still running: following it", e.inst.id, e.inst.pid);
    }
    if e.alive {
        e.died_at = None;
    } else {
        e.died_at.get_or_insert(now);
    }
    if !e.adopted && !e.alive {
        e.gone_at.get_or_insert(now);
    }
    // ponytail: one window enumeration per client per poll; batch them if clients number hundreds.
    // Kept once it is gone, so a hung client AltHarbor then closed still ends as hung.
    if e.alive && e.adopted {
        e.hung_polls = if procs.hung(e.inst.pid) { e.hung_polls.saturating_add(1) } else { 0 };
    }
    let Some(dir) = dir else { return };
    // Read back from the database: a value too large must not panic.
    let launched = UNIX_EPOCH.checked_add(Duration::from_millis(e.inst.started_at.max(0) as u64)).unwrap_or(UNIX_EPOCH);
    // A client starts after the launch (whole seconds: one of slack) and after the process it
    // replaces or that started it.
    let after = first.max(u64::try_from(e.inst.started_at / 1000 - 1).unwrap_or(0));

    // Roblox's updater relaunched it: a log created after the dead client's own (which is
    // created within seconds of its start) names the same tracker id. Judged by creation time,
    // not by the bound path: the dead client may have died before its log was bound, or the
    // relaunch's log may have been bound to the dead PID.
    if !e.alive
        && e.adopted
        && may_appear(e, now)
        && let Some(path) = logwatch::find_log(dir, e.btid, launched)
        && let Some(created) = created_secs(&path).filter(|&c| c > after + LOG_SKEW_SECS)
        && let Some(p) = pick_client(roblox.get_or_insert_with(|| procs.roblox()), Some(created), after, taken)
    {
        log::info!("instance {}: rebound from process {} to {} (updater relaunch)", e.inst.id, e.inst.pid, p.pid);
        adopt(e, p, taken);
        if e.log.as_ref() != Some(&path) {
            e.log = Some(path);
            e.offset = 0;
            e.facts = LogFacts::default();
        }
    }
    if e.log.is_none() {
        e.log = logwatch::find_log(dir, e.btid, launched);
    }
    // Behind a bootstrapper: the client is the one that wrote the log.
    if !e.adopted
        && let Some(path) = &e.log
        && let Some(p) = pick_client(roblox.get_or_insert_with(|| procs.roblox()), created_secs(path), after, taken)
    {
        log::debug!("instance {}: adopted client process {} behind bootstrapper {}", e.inst.id, p.pid, e.inst.pid);
        adopt(e, p, taken);
    }
    if let Some(path) = &e.log {
        let (account, id) = (e.inst.account_id, &e.inst.id);
        let on_problem = |p: &str, n: usize| {
            let times = if n > 1 { format!(" (x{n})") } else { String::new() };
            // Read every second and the client repeats its problems: info, not warn.
            log::info!(target: "roblox", "account {account} instance {id}: {p}{times}");
        };
        match logwatch::read_new(path, e.offset, &mut e.facts, on_problem) {
            Ok(offset) => {
                if offset > e.offset && e.died_at.is_some_and(|d| now - d >= WRITER_AFTER_MS) {
                    if e.writer_at.is_none() {
                        log::warn!("instance {}: process {} is gone but its log still grows: a client is running", e.inst.id, e.inst.pid);
                    }
                    e.writer_at = Some(now);
                }
                e.offset = offset;
            }
            Err(err) if e.log_warned => log::debug!("instance {}: client log not readable: {err}", e.inst.id),
            Err(err) => {
                e.log_warned = true;
                log::warn!("instance {}: client log not readable: {err}", e.inst.id);
            }
        }
    }
    // Who writes that log, if it can be told.
    if e.writer_at.is_some()
        && let Some(p) = pick_client(roblox.get_or_insert_with(|| procs.roblox()), e.log.as_deref().and_then(created_secs), after, taken)
    {
        log::info!("instance {}: rebound from process {} to {} (it writes its log)", e.inst.id, e.inst.pid, p.pid);
        adopt(e, p, taken);
    }
}

pub(super) fn adopt(e: &mut Entry, p: ProcInfo, taken: &mut Vec<u32>) {
    e.inst.pid = p.pid;
    e.start_time = Some(p.start_time);
    e.adopted = true;
    e.alive = true;
    e.died_at = None;
    e.writer_at = None;
    // Its load starts now, not with the bootstrapper or the client it replaces.
    e.loading_since = None;
    taken.push(p.pid);
}

/// The client that wrote a log: started within a few seconds of the log's creation and since
/// `after`. PIDs already followed are skipped. Nothing else counts: a client the user started
/// themselves must never be taken for AltHarbor's.
pub(super) fn pick_client(procs: &[ProcInfo], log_created: Option<u64>, after: u64, taken: &[u32]) -> Option<ProcInfo> {
    let c = log_created?;
    procs.iter().filter(|p| p.start_time >= after && !taken.contains(&p.pid) && p.start_time.abs_diff(c) <= LOG_SKEW_SECS).min_by_key(|p| p.start_time.abs_diff(c)).cloned()
}

pub(super) fn created_secs(path: &Path) -> Option<u64> {
    let created = std::fs::metadata(path)
        .and_then(|m| m.created())
        .inspect_err(|e| log::debug!("log creation time unreadable: {e}"))
        .ok()?;
    Some(created.duration_since(UNIX_EPOCH).ok()?.as_secs())
}

/// Too early to call a vanished client gone: it never reached a game, was not replaced, was
/// launched under 120 s ago, and wasn't closed (a close that reached only a bootstrapper gets
/// 5 s for the client it may already have started to show up).
fn may_appear(e: &Entry, now: i64) -> bool {
    let closed = e.closing && !e.close_pending && (e.adopted || e.gone_at.is_some_and(|g| now - g >= BOOTSTRAPPER_GRACE_MS));
    e.in_game_at.is_none() && !closed && !e.facts.replaced && now - e.inst.started_at < REBIND_MS
}

const BOOTSTRAPPER_GRACE_MS: i64 = 5_000;

/// Recomputes what the UI sees (under the lock, with the current closing flag). Returns how
/// the client ended when this ended it badly (`crash_kind`).
pub(super) fn settle(e: &mut Entry, now: i64) -> Option<CrashKind> {
    if e.facts.in_game && e.in_game_at.is_none() {
        e.in_game_at = Some(now);
    }
    if !e.facts.teleporting {
        e.teleport_at = None;
    } else if now - *e.teleport_at.get_or_insert(now) >= TELEPORT_MS {
        log::info!("instance {}: its teleport didn't reach a game in {} s", e.inst.id, TELEPORT_MS / 1000);
        e.facts.teleporting = false;
        e.teleport_at = None;
    }
    let written = !e.closing && e.writer_at.is_some_and(|w| now - w < WRITER_PROOF_MS);
    let ended = !e.alive && !may_appear(e, now) && !written;
    let (state, mut note) = state_of(&e.facts, e.log.is_some(), ended, e.closing, e.expected_user);
    // A client AltHarbor closed for its memory ends as `Mem` (its note: "Closed").
    let crash = match ended {
        true if e.closing && e.mem_restart => Some(CrashKind::Mem),
        true => crash_kind(&e.facts, e.hung(), note.as_deref()),
        false => None,
    };
    e.inst.sign_in_problem = note.as_ref().is_some_and(|n| *n == wrong_account() || *n == challenged() || *n == auth_failed());
    if !ended && e.hung() && note.is_none() {
        note = Some(hung());
    }
    if let Some(g) = e.gave_up.as_ref().filter(|_| !e.closing) {
        note = Some(g.clone());
    }
    e.inst.state = state;
    e.inst.note = note;
    if matches!(state, InstanceState::Starting | InstanceState::Joining) {
        e.loading_since.get_or_insert(now);
    } else {
        e.loading_since = None;
    }
    if e.facts.place_id.is_some() {
        e.inst.place_id = e.facts.place_id;
    }
    if e.facts.job_id.is_some() {
        e.inst.job_id.clone_from(&e.facts.job_id);
    }
    if ended {
        e.inst.ended_at = Some(now);
    }
    crash
}

/// State and note from what the log said, whether the log is bound, whether the client is
/// gone for good, whether the user closed it, and the account's user id (pure).
pub(super) fn state_of(facts: &LogFacts, bound: bool, ended: bool, closing: bool, expected_user: Option<i64>) -> (InstanceState, Option<String>) {
    let problem = if facts.replaced {
        Some(tr!("Replaced by another Roblox client"))
    } else if matches!((facts.user_id, expected_user), (Some(got), Some(want)) if got != want) {
        Some(wrong_account())
    } else if facts.challenged {
        Some(challenged())
    } else if facts.auth_failed {
        Some(auth_failed())
    } else {
        None
    };
    if ended {
        let note = if closing { closed() } else { problem.unwrap_or_else(unexpected) };
        return (InstanceState::Exited, Some(note));
    }
    let state = if facts.teleporting {
        InstanceState::Joining
    } else if facts.disconnected {
        InstanceState::Disconnected
    } else if facts.in_game {
        InstanceState::InGame
    } else if bound {
        InstanceState::Joining
    } else {
        InstanceState::Starting
    };
    (state, problem)
}

/// Keeps the newest `MAX_ENDED` ended entries, and those still being relaunched.
pub(super) fn prune(entries: &mut Vec<Entry>) {
    loop {
        // Not before its playtime is handed out (`take_playtime`, later this tick).
        let ended = entries.iter().enumerate().filter(|(_, e)| e.inst.state == InstanceState::Exited && e.relaunching.is_none() && e.played.place.is_none());
        if ended.clone().count() <= MAX_ENDED {
            return;
        }
        let Some((i, _)) = ended.min_by_key(|(_, e)| e.inst.ended_at) else { return };
        entries.remove(i);
    }
}

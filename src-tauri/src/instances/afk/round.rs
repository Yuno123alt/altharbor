//! The worker: one look at every client per round.

use super::*;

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
pub(super) trait World {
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
pub(super) fn round(ctl: &Control, w: &impl World, d: &mut impl Desk) -> Duration {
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
pub(super) fn describe(action: AfkAction, o: &Outcome) -> String {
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

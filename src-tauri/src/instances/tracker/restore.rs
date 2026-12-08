//! Following again the clients saved before AltHarbor closed.

use super::*;

/// Follows the clients saved before AltHarbor closed again (`readopt`), as its own (not multi-
/// instance survivors); the saved ones no longer running go from the database.
pub(super) fn restore(app: &AppHandle) {
    let s = app.state::<crate::App>();
    let saved: Vec<Saved> = match s.db.tracked() {
        Ok(rows) => rows
            .iter()
            .filter_map(|j| {
                serde_json::from_str(j)
                    .inspect_err(|e| {
                        log::warn!("a saved tracked client was dropped: {:?} error at {}:{}", e.classify(), e.line(), e.column())
                    })
                    .ok()
            })
            .collect(),
        Err(e) => return log::warn!("could not read the tracked clients: {e}"),
    };
    if saved.is_empty() {
        return;
    }
    // What the database holds, so `persist` drops the ones not followed again.
    *s.tracker.persisted.lock().unwrap_or_else(|e| e.into_inner()) = saved.clone();
    let total = saved.len();
    let roblox = with_unreadable(&saved, process::roblox_processes(), process::unreadable_client);
    let found = s.tracker.readopt(saved, &roblox, &s.db.full_quality_accounts().unwrap_or_default());
    for &(pid, t0) in &found {
        super::super::limits::reset_followed(pid, t0);
    }
    s.multi.adopt(&found);
    log::info!("following {} client(s) from before AltHarbor restarted", found.len());
    if total > found.len() {
        log::debug!("{} saved client(s) no longer running, dropped", total - found.len());
    }
    s.tracker.persist(&s.db, true);
}

/// `roblox`, plus the saved clients Windows won't let be read but that run on (`is_unreadable`,
/// `process::unreadable_client`), taken at their saved start time. Reading is the only way to check
/// that, so another Roblox client that took the pid can't be told apart.
pub(super) fn with_unreadable(saved: &[Saved], mut roblox: Vec<ProcInfo>, is_unreadable: impl Fn(u32) -> bool) -> Vec<ProcInfo> {
    for s in saved {
        if !roblox.iter().any(|p| p.pid == s.inst.pid) && is_unreadable(s.inst.pid) {
            log::warn!("instance {}: process {} can't be read but is still running: following it again", s.inst.id, s.inst.pid);
            roblox.push(ProcInfo { pid: s.inst.pid, start_time: s.start_time });
        }
    }
    roblox
}

/// A saved client to follow again (pure): its pid still runs as a Roblox client started at the
/// same time, and no entry follows that instance or that process already.
pub(super) fn readoptable(s: &Saved, roblox: &[ProcInfo], entries: &[Entry]) -> bool {
    roblox.iter().any(|p| p.pid == s.inst.pid && p.start_time == s.start_time)
        && !entries.iter().any(|e| e.inst.id == s.inst.id || (e.inst.pid == s.inst.pid && e.inst.state != InstanceState::Exited))
}

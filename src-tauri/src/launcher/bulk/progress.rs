//! Batch progress and the helpers that update it.

use super::*;

/// A new batch: every account `Queued`, the delay clamped.
pub(super) fn new_progress(batch_id: String, req: &BulkRequest, accounts: &[Account]) -> BulkProgress {
    let queued =
        |a: &Account| BulkItem { account_id: a.id, user_id: a.user_id, stage: BulkStage::Queued, instance_id: None };
    BulkProgress {
        batch_id,
        target: req.target.clone(),
        same_server: req.same_server,
        delay_ms: req.delay_ms.clamp(MIN_DELAY, MAX_DELAY),
        job_id: None,
        items: accounts.iter().map(queued).collect(),
        stopped: None,
        done: false,
        note: None,
    }
}

/// Alias, else display name, else username.
pub(crate) fn name_of(a: &AccountSummary) -> String {
    [&a.alias, &a.display_name, &a.username].into_iter().find(|n| !n.trim().is_empty()).cloned().unwrap_or_default()
}

/// Why an account can't be in a batch (None when its cookie is valid).
pub(super) fn cant_launch(status: AccountStatus) -> Option<String> {
    match status {
        AccountStatus::Valid => None,
        AccountStatus::Invalid => Some(tr!("its cookie is no longer valid. Sign in to it again.")),
        AccountStatus::Challenged => Some(tr!("Roblox wants a human check. Sign in to it again.")),
        AccountStatus::Unknown => Some(tr!("its sign-in hasn't been checked yet. Check it first.")),
    }
}

/// A launch error that stops the batch (why and what to do); None when only that item fails.
/// A refusal for now (`Wait`: an update that would close the running clients, Roblox's
/// installer, a public network) refuses every account the same way, so it stops the rest too.
pub(super) fn stop_reason(e: &AppError, name: &str) -> Option<String> {
    match e {
        AppError::Challenge => {
            Some(tr!("Roblox wants a human check for {name}. Sign in to it again with Add account > Sign in with Roblox.", name = name))
        }
        AppError::Locked => Some(tr!("The vault locked. Unlock it.")),
        AppError::Wait(why) => Some(why.clone()),
        _ => None,
    }
}

/// Mirrors one started client into its item; `Some(why)` when it signed in as another account
/// or Roblox wants a human check. A refused sign-in is `launch_all`'s to answer.
pub(super) fn mirror_item(item: &mut BulkItem, inst: &Instance, a: &Account) -> Option<String> {
    let name = &a.name;
    let why = match inst.note.as_deref() {
        Some(n) if n == auth_failed() => {
            item.stage = BulkStage::Failed { message: n.to_owned() };
            return None;
        }
        Some(n) if n == wrong_account() => tr!(
            "{name}'s client signed in as another account. Close that client and turn on Settings > Protect \
             each client's sign-in.",
            name = name
        ),
        Some(n) if n == challenged() => {
            tr!("Roblox wants a human check for {name}. Finish it in that client or close it.", name = name)
        }
        _ => {
            item.stage = stage_of(inst, a.allow_disconnect);
            return None;
        }
    };
    item.stage = BulkStage::Failed { message: inst.note.clone().unwrap_or_default() };
    Some(why)
}

/// A started client that left the tracker: it ended.
pub(super) fn gone(item: &mut BulkItem) {
    if !matches!(item.stage, BulkStage::Failed { .. }) {
        item.stage = BulkStage::Failed { message: crate::instances::closed() };
    }
}

/// The leader's server from its own presence, only when it is in game in `place_id`'s game.
pub(super) fn presence_server(p: &UserPresence, place_id: i64) -> Option<(i64, String)> {
    const IN_GAME: i64 = 2;
    let same_game = p.place_id == Some(place_id) || p.root_place_id == Some(place_id);
    if p.user_presence_type == IN_GAME && same_game { server_of(p.place_id, p.game_id.as_deref()) } else { None }
}

/// A server to send the rest to: a known place and a GUID job id.
pub(super) fn server_of(place_id: Option<i64>, job_id: Option<&str>) -> Option<(i64, String)> {
    let job_id = job_id.filter(|j| is_uuid(j))?;
    Some((place_id.filter(|&p| p > 0)?, job_id.to_owned()))
}

/// What one account launches into: the shared server once known, else the target as given.
pub(super) fn target_for(given: &LaunchTarget, server: Option<&(i64, String)>) -> LaunchTarget {
    match server {
        Some((place_id, job_id)) => LaunchTarget::Server { place_id: *place_id, job_id: job_id.clone() },
        None => given.clone(),
    }
}

/// Ends the batch early: what hasn't launched is `Cancelled`, `stopped` says why (and, when
/// something was cancelled for a reason, what to do next).
pub(super) fn halt(p: &mut BulkProgress, why: String) {
    let mut cancelled = false;
    for item in &mut p.items {
        if matches!(item.stage, BulkStage::Queued | BulkStage::Ticket) {
            item.stage = BulkStage::Cancelled;
            cancelled = true;
        }
    }
    p.stopped = Some(match why.strip_suffix('.') {
        Some(s) if cancelled && why != self::cancelled() => tr!("{why}, then launch the accounts that were cancelled.", why = s),
        _ => why,
    });
}

/// Every started client is in game, done or ended.
pub(super) fn settled(p: &BulkProgress) -> bool {
    p.items
        .iter()
        .filter(|i| i.instance_id.is_some())
        .all(|i| matches!(i.stage, BulkStage::InGame | BulkStage::Done | BulkStage::Failed { .. }))
}

//! One batch run: the worker that launches, follows and settles each account.

use super::*;

impl Run {
    pub(super) async fn run(self, req: BulkRequest) {
        let stop = match self.launch_all(&req).await {
            Some(why) => Some(why),
            None => self.wait(SETTLE_WAIT, || self.progress().is_none_or(|p| settled(&p))).await,
        };
        if let Some(why) = &stop {
            log::warn!("bulk batch {} stopped early: {why}", self.batch_id);
        }
        // Accounts that never started give their layout slots up; a Fit grid closes up. Before `done`:
        // a batch started after that must not have its own up-front slots cleared by this one.
        crate::instances::layout_batch_done(&self.app);
        let mut before = self.before_pause.lock().unwrap_or_else(|e| e.into_inner());
        self.update(|p| end(p, &mut before, stop));
        drop(before);
        if let Some(p) = self.progress().filter(|p| p.batch_id == self.batch_id) {
            crate::discord::batch_done(&self.app, &p);
        }
    }

    /// Every launch in order; `Some(why)` when the batch has to stop.
    async fn launch_all(&self, req: &BulkRequest) -> Option<String> {
        let (mut server, mut follow, mut spread) = (None, None, None);
        if req.same_server.spreads() {
            self.set_stage(0, BulkStage::Ticket);
            spread = self.spread(req).await;
        } else if req.same_server != SameServer::Off {
            self.set_stage(0, BulkStage::Ticket);
            (server, follow) = self.same_server(req).await;
            if let Some(found) = &server {
                self.update(|p| p.job_id = Some(found.1.clone()));
            }
        }
        let (mut started, mut pace) = (false, Pace::default());
        for (i, a) in self.accounts.iter().enumerate() {
            if i > 0
                && let Some(why) = self.wait(jittered(pace.delay(req.delay_ms)), || false).await
            {
                return Some(why);
            }
            if self.cancel.load(Ordering::SeqCst) {
                return Some(cancelled());
            }
            // Sustained resource pressure: wait (cancellable) instead of piling on more clients.
            if let Some(why) = self.wait_for_room(i, &a.name).await {
                return Some(why);
            }
            let s = self.app.state::<App>();
            if i > 0 && !s.multi.is_active() {
                return Some(tr!("Multi-instance was turned off. Turn it on."));
            }
            // Ids are reused: the account picked must still be this one, with a valid cookie.
            match s.db.account(a.id) {
                Ok(x) if x.user_id == a.user_id => {
                    if let Some(why) = cant_launch(x.status) {
                        log::debug!("bulk batch {}: account {} can't launch: {why}", self.batch_id, a.id);
                        self.set_stage(i, BulkStage::Failed { message: why });
                        if x.status == AccountStatus::Challenged {
                            return stop_reason(&AppError::Challenge, &a.name);
                        }
                        continue;
                    }
                }
                r => {
                    if let Some(e) = r.as_ref().err().filter(|e| !matches!(e, AppError::NotFound)) {
                        log::warn!("bulk batch {}: account {} could not be read: {e}", self.batch_id, a.id);
                    }
                    self.set_stage(i, BulkStage::Failed { message: tr!("Removed during the batch") });
                    continue;
                }
            }

            self.set_stage(i, BulkStage::Ticket);
            // Once per account: a retry after a 403 must not take a second server.
            let target = match spread.as_mut() {
                Some(sp) => self.spread_target(a, sp, req).await,
                None => target_for(&req.target, server.as_ref()),
            };
            loop {
                self.set_stage(i, BulkStage::Ticket);
                let favourite = if started { None } else { req.favourite_id };
                let stop = || self.cancel.load(Ordering::SeqCst);
                let paused = |why: &str| self.paused(i, &a.name, why);
                let gate = crate::commands::Gate { entry: crate::instances::admission::Entry::Bulk, cancelled: &stop, paused: &paused };
                let refused = match crate::commands::launch_tracked(&self.app, &s, a.id, target.clone(), favourite, Some(req.delay_ms), req.fps_cap, true, gate).await {
                    Ok((info, inst)) => {
                        started = true;
                        self.update(|p| {
                            p.items[i].instance_id = Some(inst.id.clone());
                            p.items[i].stage = BulkStage::Starting;
                            if p.note.is_none() {
                                p.note = info.warning;
                            }
                        });
                        let refused = |x: &Instance| x.note.as_deref().is_some_and(|n| n == auth_failed());
                        let through = || self.instance(&inst.id).is_none_or(|x| refused(&x) || !matches!(x.state, InstanceState::Starting | InstanceState::Joining));
                        if let Some(why) = self.wait(BIND_WAIT, through).await {
                            return Some(why);
                        }
                        if self.instance(&inst.id).is_some_and(|x| refused(&x)) {
                            if let Some(why) = self.close_refused(i, &inst.id).await {
                                return Some(why);
                            }
                            true
                        } else {
                            // The first client that gets through leads when the rest follow it.
                            if let Some(place_id) = follow.take() {
                                match self.followed(a, &inst.id, place_id).await {
                                    Err(why) => return Some(why),
                                    Ok(Some(found)) => {
                                        self.update(|p| p.job_id = Some(found.1.clone()));
                                        server = Some(found);
                                    }
                                    Ok(None) => self.note(tr!(
                                        "{name}'s server couldn't be read, so the rest were matched by Roblox on their own.",
                                        name = a.name
                                    )),
                                }
                            }
                            false
                        }
                    }
                    // Cancel (or Stop all) pressed while this launch waited for its turn or for room.
                    Err(_) if self.cancel.load(Ordering::SeqCst) => {
                        self.set_stage(i, BulkStage::Cancelled);
                        return Some(cancelled());
                    }
                    Err(e) => {
                        log::warn!("bulk batch {}: account {} failed: {e}", self.batch_id, a.id);
                        if !e.is_forbidden() {
                            self.set_stage(i, BulkStage::Failed { message: e.message() });
                            if let Some(why) = stop_reason(&e, &a.name) {
                                return Some(why);
                            }
                        }
                        e.is_forbidden()
                    }
                };
                if !refused {
                    pace.got_through();
                    break;
                }
                if pace.refused() {
                    self.set_stage(i, BulkStage::Failed { message: auth_failed() });
                    return Some(tr!("Roblox keeps refusing sign-ins (error 403). Wait a few minutes."));
                }
                self.set_stage(i, BulkStage::Queued);
                self.note(tr!("Roblox refused {name} (error 403). Trying it once more, with more time between launches.", name = a.name));
                if let Some(why) = self.wait(jittered(pace.delay(req.delay_ms)), || false).await {
                    return Some(why);
                }
            }
        }
        None
    }

    /// Closes a client Roblox refused and waits until it counts as gone, so that its account can
    /// launch again. `Some(why)` when the batch has to stop meanwhile.
    async fn close_refused(&self, i: usize, id: &str) -> Option<String> {
        self.update(|p| p.items[i].instance_id = None);
        let s = self.app.state::<App>();
        if let Some((pid, started)) = s.tracker.mark_closing(id) {
            match tauri::async_runtime::spawn_blocking(move || crate::instances::process::close(pid, started, true, Duration::ZERO)).await {
                Ok(Ok(())) => {}
                Ok(Err(e)) => {
                    log::warn!("could not close refused client {pid}: {e}");
                    // Not confirmed closed: followed on as running, not left "closing" for good.
                    s.tracker.close_unconfirmed(pid);
                }
                Err(e) => log::warn!("close of refused client {pid} failed: {e}"),
            }
        }
        self.wait(CLOSE_WAIT, || self.instance(id).is_none_or(|x| x.state == InstanceState::Exited)).await
    }

    /// The server everyone is sent to (`PickFirst`), or the place whose server the rest follow
    /// the first started client into (module docs, step 1).
    async fn same_server(&self, req: &BulkRequest) -> (Option<(i64, String)>, Option<i64>) {
        let Some((place_id, cookie)) = self.resolve_place(req).await else { return (None, None) };
        let s = self.app.state::<App>();
        let first = &self.accounts[0];
        if req.same_server == SameServer::FollowFirst {
            return (None, Some(place_id));
        }
        let n = self.accounts.len();
        let why = match pick_server(&s.api, first.id, &cookie, place_id, n).await {
            Ok(Some(job_id)) => return (Some((place_id, job_id)), None),
            Ok(None) => trn!(n, "No server had room for all {n} accounts", "No server had room for all {n} accounts"),
            Err(e) => tr!("The server list couldn't be read ({why})", why = e.message()),
        };
        self.note(tr!("{why}, so the rest follow the first account's server.", why = why));
        (None, Some(place_id))
    }

    /// The public game the target names, resolved with the first account's cookie, and that
    /// cookie. None when the target already names one server, or couldn't be checked (a note).
    async fn resolve_place(&self, req: &BulkRequest) -> Option<(i64, Secret)> {
        let s = self.app.state::<App>();
        let first = &self.accounts[0];
        let resolved = match super::super::account_cookie(&s, first.id) {
            Ok(cookie) => super::super::resolve(&s.api, first.id, &cookie, &req.target).await.map(|(join, _)| (join, cookie)),
            Err(e) => Err(e),
        };
        match resolved {
            Ok((Join::Game { place_id, .. }, cookie)) => Some((place_id, cookie)),
            Ok(_) => None,
            Err(e) => {
                self.note(tr!("The target couldn't be checked ({why}), so each account joins on its own.", why = e.message()));
                None
            }
        }
    }

    /// The game and the public servers a spreading batch hands out (module docs, step 1).
    async fn spread(&self, req: &BulkRequest) -> Option<Spread> {
        let (place_id, cookie) = self.resolve_place(req).await?;
        let s = self.app.state::<App>();
        let order = match req.same_server {
            SameServer::Closest => ServerOrder::BestLatency,
            SameServer::MostFull => ServerOrder::OccupancyDesc,
            SameServer::MostEmpty => ServerOrder::OccupancyAsc,
            _ => ServerOrder::Recommended,
        };
        let public = match server_page(&s.api, self.accounts[0].id, &cookie, place_id, order).await {
            Ok(list) => spread_list(list, req.same_server),
            Err(e) => {
                self.note(tr!("The server list couldn't be read ({why}), so accounts were matched by Roblox on their own.", why = e.message()));
                VecDeque::new()
            }
        };
        Some(Spread { place_id, public })
    }

    /// One account's server in a spreading batch: a private server it owns (`OwnPrivate`), else
    /// the next public one, else the target as given.
    async fn spread_target(&self, a: &Account, sp: &mut Spread, req: &BulkRequest) -> LaunchTarget {
        if req.same_server == SameServer::OwnPrivate {
            match self.own_private(a, sp.place_id).await {
                Some(access_code) => return LaunchTarget::PrivateAccess { place_id: sp.place_id, access_code },
                None => self.note(tr!("{name} has no private server of this game, so it joins a public one.", name = a.name)),
            }
        }
        match sp.public.pop_front() {
            Some(job_id) => LaunchTarget::Server { place_id: sp.place_id, job_id },
            None => {
                self.note(tr!("Not enough servers with room were listed, so the rest were matched by Roblox on their own."));
                req.target.clone()
            }
        }
    }

    /// The access code of a private server `a` owns of `place_id`.
    async fn own_private(&self, a: &Account, place_id: i64) -> Option<String> {
        let s = self.app.state::<App>();
        let cookie = super::super::account_cookie(&s, a.id)
            .inspect_err(|e| log::warn!("bulk batch {}: cookie of account {} could not be read: {e}", self.batch_id, a.id))
            .ok()?;
        // shortcut: first page of the list only, enough unless an account owns a page's worth of servers of one game.
        match s.api.private_servers(a.id, &cookie, place_id, None).await {
            Ok(page) if !page.join_restricted => own_server(&page.servers, a.user_id),
            Ok(_) => None,
            Err(e) => {
                log::warn!("bulk batch {}: private servers of account {} could not be read: {e}", self.batch_id, a.id);
                None
            }
        }
    }

    /// The server the leading client went to: from its log (up to 90 s), else from its own
    /// presence, only when that shows it in game in `place_id`'s game (it may be playing
    /// something else elsewhere). `Err(why)` when the batch has to stop meanwhile.
    async fn followed(
        &self,
        a: &Account,
        instance_id: &str,
        place_id: i64,
    ) -> std::result::Result<Option<(i64, String)>, String> {
        let known = |i: Instance| i.job_id.is_some() || matches!(i.state, InstanceState::Disconnected | InstanceState::Exited);
        if let Some(why) = self.wait(FOLLOW_WAIT, || self.instance(instance_id).is_none_or(known)).await {
            return Err(why);
        }
        let inst = self.instance(instance_id);
        if let Some(found) = inst.as_ref().and_then(|i| server_of(i.place_id, i.job_id.as_deref())) {
            return Ok(Some(found));
        }
        let s = self.app.state::<App>();
        let cookie = match super::super::account_cookie(&s, a.id) {
            Ok(cookie) => cookie,
            Err(e) => {
                log::warn!("bulk batch {}: cookie of account {} could not be read: {e}", self.batch_id, a.id);
                return Ok(None);
            }
        };
        let rows = s.api.presence(a.id, &cookie, &[a.user_id]).await.unwrap_or_default();
        Ok(rows.iter().find(|p| p.user_id == a.user_id).and_then(|p| presence_server(p, place_id)))
    }

    /// Mirrors the started clients until `done()` or `max`; `Some(why)` on cancel or when a
    /// client signed in as another account.
    async fn wait(&self, max: Duration, done: impl Fn() -> bool) -> Option<String> {
        let end = Instant::now() + max;
        loop {
            if let Some(why) = self.mirror() {
                return Some(why);
            }
            if self.cancel.load(Ordering::SeqCst) {
                return Some(cancelled());
            }
            let left = end.saturating_duration_since(Instant::now());
            if done() || left.is_zero() {
                return None;
            }
            tokio::time::sleep(left.min(TICK)).await;
        }
    }

    /// Every started client's state into its item; `Some(why)` when one must stop the batch.
    fn mirror(&self) -> Option<String> {
        let s = self.app.state::<App>();
        let mut stop = None;
        self.update(|p| {
            for (item, a) in p.items.iter_mut().zip(&self.accounts) {
                match item.instance_id.as_deref().map(|id| s.tracker.get(id)) {
                    Some(Some(inst)) => {
                        let why = mirror_item(item, &inst, a);
                        stop = stop.take().or(why);
                    }
                    // Only ended entries leave the tracker (Clear ended, pruning).
                    Some(None) => gone(item),
                    None => {}
                }
            }
        });
        stop
    }

    fn instance(&self, id: &str) -> Option<Instance> {
        self.app.state::<App>().tracker.get(id)
    }

    fn progress(&self) -> Option<BulkProgress> {
        self.app.state::<App>().bulk.current()
    }

    fn set_stage(&self, i: usize, stage: BulkStage) {
        let resumed = stage != BulkStage::Queued;
        let mut before = self.before_pause.lock().unwrap_or_else(|e| e.into_inner());
        self.update(|p| {
            p.items[i].stage = stage;
            if resumed {
                pause_note(&mut p.note, &mut before, None);
            }
        });
    }

    /// Keeps the first note.
    fn note(&self, note: String) {
        log::info!("bulk batch {}: {note}", self.batch_id);
        self.update(|p| {
            p.note.get_or_insert(note);
        });
    }

    /// Waits while the resource monitor holds launches (`instances::pressure`), saying why once
    /// per pause. `Some(why)` on cancel.
    /// Checked before the server is picked, so a pause doesn't use one up; `launch_tracked` looks again
    /// after the cooldown, right before the client starts (`admission::admit` both times).
    async fn wait_for_room(&self, i: usize, name: &str) -> Option<String> {
        use crate::instances::admission::{admit, Entry, Room};
        let s = self.app.state::<App>();
        let mut parked = None;
        let paused = |why: &str| {
            parked.get_or_insert_with(|| s.bulk.park());
            self.paused(i, name, why);
        };
        let room = admit(Entry::Bulk, || s.pressure.launch_gate().or_else(|| crate::instances::admission::startup_hold_now(&s, Entry::Bulk)), || self.cancel.load(Ordering::SeqCst), paused, TICK).await;
        drop(parked);
        match room {
            Room::Cancelled => Some(cancelled()),
            Room::Waited => {
                log::info!("bulk batch {}: resources recovered, launching {name}", self.batch_id);
                None
            }
            Room::Free | Room::Refused(_) => None,
        }
    }

    /// A pause for resources: the account waits in the queue and the batch says why (once).
    fn paused(&self, i: usize, name: &str, why: &str) {
        self.set_stage(i, BulkStage::Queued);
        let why = tr!("Launches paused before {name}: {why} They go on by themselves once it eases, or press Cancel batch.", name = name, why = why);
        log::info!("bulk batch {}: {why}", self.batch_id);
        let mut before = self.before_pause.lock().unwrap_or_else(|e| e.into_inner());
        self.update(|p| pause_note(&mut p.note, &mut before, Some(why)));
    }

    /// Changes this batch's progress and emits it when anything changed.
    fn update(&self, f: impl FnOnce(&mut BulkProgress)) {
        let s = self.app.state::<App>();
        let changed = {
            let mut batch = s.bulk.batch();
            let Some(b) = batch.as_mut().filter(|b| b.progress.batch_id == self.batch_id) else { return };
            let before = b.progress.clone();
            f(&mut b.progress);
            (b.progress != before).then(|| b.progress.clone())
        };
        if let Some(p) = changed {
            let _ = self.app.emit(EVENT, p);
        }
    }
}

//! Starting and running the one-second poll.

use super::*;

impl Tracker {
    /// Runs for the app's lifetime (started in setup). Once a second: process liveness by
    /// (pid, start time); binds each entry to its log (`logwatch::find_log` by browser tracker
    /// id) and reads new lines; maps facts to states (Joining / InGame / Disconnected; note
    /// "Signed in as another account" when the log's userid differs from the account's,
    /// "Roblox wants a human check", "Replaced by another Roblox client"); when a process ends
    /// before reaching the game within 120 s, looks for a new client whose log names the same
    /// browser tracker id (Roblox's updater relaunches with a new PID) and rebinds to it;
    /// otherwise marks it Exited (note "Closed" if mark_closing was called, else "Closed
    /// unexpectedly"). A client whose window doesn't respond for 30 polls is hung (note "Not
    /// responding"). Clients that ended badly go to the crash history. Emits
    /// `instances://changed` whenever an entry changes. The bootstrapper case
    /// (`via_bootstrapper`): the started PID is the bootstrapper; bind to the client by log.
    /// Each poll also brings the clients to their limits (`limits::plan`: the adaptive manager
    /// by the window in front, fair cap, default trim, auto-spread), and every 10 s samples their memory
    /// for the memory restart (not while a launch or batch runs). With `clean_logs`, Roblox's old
    /// logs go hourly (`logwatch::clean`).
    pub fn spawn(app: AppHandle) {
        restore(&app);
        super::super::resize::start();
        // Not on this thread: changing a window waits for its client.
        std::thread::spawn(super::super::window::recover);
        tauri::async_runtime::spawn(async move {
            let mut tick: u64 = 0;
            loop {
                tokio::time::sleep(Duration::from_secs(1)).await;
                tick += 1;
                let handle = app.clone();
                let (moved, rejoins, throttle_moved) = tauri::async_runtime::spawn_blocking(move || {
                    let s = handle.state::<crate::App>();
                    // Polled every second: a settings error is said once, until it reads again.
                    static SETTINGS_BAD: AtomicBool = AtomicBool::new(false);
                    let v = match s.db.settings() {
                        Ok(v) => {
                            SETTINGS_BAD.store(false, Ordering::Relaxed);
                            v
                        }
                        Err(e) => {
                            if !SETTINGS_BAD.swap(true, Ordering::Relaxed) {
                                log::warn!("tracker: could not read settings, using defaults: {e}");
                            }
                            crate::model::Settings::default()
                        }
                    };
                    let user_of = |account_id| {
                        s.db.account(account_id)
                            .inspect_err(|e| {
                                if !matches!(e, crate::error::AppError::NotFound) {
                                    // Polled every second: debug, not warn.
                                    log::debug!("tracker: could not read account {account_id}, wrong-account check off: {e}");
                                }
                            })
                            .ok()
                            .map(|a| a.user_id)
                    };
                    let dir = logwatch::logs_dir();
                    if dir.is_none() {
                        static ONCE: std::sync::Once = std::sync::Once::new();
                        ONCE.call_once(|| log::warn!("LOCALAPPDATA not set: Roblox client logs can't be followed"));
                    }
                    let moved = s.tracker.poll(dir.as_deref(), &Live, &user_of, crate::commands::now_ms());
                    // The shared login files are held only while AltHarbor's clients run (or launch).
                    s.multi.release_if(|| !s.tracker.any_running());
                    // Windows are looked for only while Keep PC awake is on.
                    let awake = if s.awake.enabled() { s.tracker.awake_clients(crate::commands::now_ms(), &|pid| process::main_window(pid).is_some()) } else { 0 };
                    s.awake.set_clients(awake);
                    // Also gives a client re-adopted under a new pid its limits again.
                    let clients = s.tracker.clients();
                    super::super::resize::set_clients(clients.iter().map(|c| c.1).collect());
                    let (held, throttle_moved) = s.tracker.throttle(v.mem_throttle.mb);
                    if !clients.is_empty() {
                        s.limiter.sync(&super::super::limits::plan_now(&s, &v, &clients, &held));
                    }
                    let throttle_moved = s.tracker.set_in_force(&s.limiter.in_force()) || throttle_moved;
                    // Once per client, without taking the focus.
                    for pid in s.tracker.first_in_game(&|pid| process::main_window(pid).is_some()) {
                        let id = clients.iter().find(|c| c.1 == pid).map(|c| c.0.clone());
                        let inst = id.as_deref().and_then(|id| s.tracker.get(id));
                        let full_quality = inst.as_ref().and_then(|i| s.db.account(i.account_id).ok()).is_some_and(|a| a.full_quality);
                        let size = (v.micro_width, v.micro_height);
                        // In the window layout: this client's slot, and every other one's again when a Fit
                        // grid changed size. The accounts the user plays keep their window, as with tiny and minimize.
                        let (places, round) = match (full_quality, id.as_deref(), inst.as_ref()) {
                            (false, Some(id), Some(inst)) => plan_layout(&handle, &s, &v, Some((id, pid, inst.account_id))),
                            _ => (Vec::new(), 0),
                        };
                        let layout_app = handle.clone();
                        // A layout replaces "Tiny on launch" (also for a minimized arrival it leaves alone),
                        // and a minimized client stays so either way.
                        let in_layout = !full_quality && v.window_layout != WindowLayout::Off;
                        let visible = matches!(process::main_window(pid), Some((_, false)));
                        let tiny = id.filter(|id| !in_layout && visible && v.tiny_on_launch && !full_quality && s.tracker.set_micro(id, Some(size)));
                        let minimize = v.minimize_on_launch && !full_quality;
                        // The accounts the user plays keep their sound, as they keep their window.
                        let mute = v.mute_on_launch && !full_quality;
                        log::info!("client {pid}: in a game; placing {} window(s), making it tiny: {}, minimizing it: {minimize}, muting it: {mute}", places.len(), tiny.is_some());
                        // Not on this thread: a busy client's ShowWindow would stop every poll.
                        tauri::async_runtime::spawn_blocking(move || {
                            // This client's own place always runs: its minimize follows.
                            do_places(&layout_app, places, 1, round);
                            if let Some(id) = tiny
                                && let Err(e) = super::super::window::micro(&id, pid, true, size)
                            {
                                log::debug!("instance {id}: not made tiny at launch: {e}");
                            }
                            if minimize {
                                super::super::window::hide_on_launch(pid);
                            }
                            // Last: it may wait seconds for the client's audio. Always set, unmuted when
                            // the setting is off or the client is full quality: Windows can carry one
                            // client's mute over to the next one.
                            if !super::super::audio::set_mute(pid, mute) {
                                log::info!("client {pid}: no audio session found to set muted: {mute}");
                            }
                        });
                    }
                    // Tiny clients stay at their size. One round at a time, off this thread.
                    static SWEEPING: AtomicBool = AtomicBool::new(false);
                    if !clients.is_empty() && !SWEEPING.swap(true, Ordering::Relaxed) {
                        let size = (v.micro_width, v.micro_height);
                        // Each at the size it was made small at (a layout cell can differ from Settings').
                        let list: Vec<_> = clients.iter().map(|c| (c.1, s.tracker.get(&c.0).filter(|i| i.micro).map(|i| i.micro_size.unwrap_or(size)))).collect();
                        tauri::async_runtime::spawn_blocking(move || {
                            super::super::window::sweep(&list);
                            SWEEPING.store(false, Ordering::Relaxed);
                        });
                    }
                    // Restarts wait (not reset) while a launch, batch or rejoin runs; the throttle doesn't.
                    if tick.is_multiple_of(10) && !clients.is_empty() {
                        let mb = |pid, t0| super::super::metrics::read(pid, t0).map(|r| r.private >> 20);
                        s.tracker.check_memory(v.mem_restart_mb, !s.bulk.any_busy(), &mb);
                    }
                    // Roblox's own logs: 30 s after start, then hourly.
                    if v.clean_logs
                        && tick % 3600 == 30
                        && let Some(dir) = logwatch::logs_dir()
                    {
                        let done = logwatch::clean(&dir, &s.tracker.live_logs());
                        log::info!("cleaned {} Roblox logs ({} MB)", done.files, done.bytes >> 20);
                    }
                    for (account, visit) in s.tracker.take_servers() {
                        if let Err(e) = s.db.add_server(account, &visit) {
                            log::warn!("could not record a server of account {account}: {e}");
                        }
                    }
                    let now = crate::commands::now_ms();
                    let played = s.tracker.take_playtime(now, tick.is_multiple_of(60));
                    if !played.is_empty()
                        && let Err(e) = s.db.add_playtime(&played, now)
                    {
                        log::warn!("could not record playtime: {e}");
                    }
                    for c in s.tracker.take_crashes() {
                        log::warn!(
                            "instance {} of account {} ended: {:?}, given up on after {} s (gone after {:?} ms), place {:?}, reason {:?}",
                            c.instance_id,
                            c.account_id,
                            c.kind,
                            c.uptime_ms / 1000,
                            c.died_after_ms,
                            c.place_id,
                            c.reason
                        );
                        let row = crate::storage::NewCrash {
                            instance_id: &c.instance_id,
                            account_id: c.account_id,
                            kind: c.kind,
                            at: c.at,
                            uptime_ms: c.uptime_ms,
                            reason: c.reason.as_deref(),
                            place_id: c.place_id,
                            log_path: c.log.as_ref().and_then(|p| p.to_str()),
                        };
                        if let Err(e) = s.db.add_crash(&row) {
                            log::warn!("could not record the end of instance {}: {e}", c.instance_id);
                        }
                        // AltHarbor closed that one itself, for its memory.
                        if c.kind != CrashKind::Mem && let Ok(accounts) = s.db.accounts() {
                            let names = accounts.into_iter().flat_map(|a| [a.username, a.display_name, a.alias]).collect::<Vec<_>>();
                            std::thread::spawn(move || super::super::autopsy::report(&c, &names));
                        }
                    }
                    s.tracker.persist(&s.db, tick.is_multiple_of(10));
                    (moved, s.tracker.take_rejoins(), throttle_moved)
                })
                .await
                .unwrap_or_else(|e| {
                    log::error!("tracker poll failed: {e}");
                    Default::default()
                });
                for t in &moved {
                    let (b, a) = (&t.before, &t.after);
                    if b.state != a.state || b.note != a.note {
                        // Ordinary progress (and the user's own close) at info; problems at warn.
                        let problem = a.state == InstanceState::Disconnected || a.note.as_ref().is_some_and(|n| *n != closed());
                        let level = if problem { log::Level::Warn } else { log::Level::Info };
                        let note = a.note.as_deref().unwrap_or("");
                        log::log!(level, "instance {} of account {}: {:?} -> {:?} {note}", a.id, a.account_id, b.state, a.state);
                        // Launches from any path slow down for this, until one gets through.
                        let bulk = &app.state::<crate::App>().bulk;
                        if a.note != b.note && a.note.as_ref().is_some_and(|n| *n == auth_failed()) {
                            bulk.refused();
                        } else if a.state == InstanceState::InGame && b.state != InstanceState::InGame {
                            bulk.got_through();
                        }
                    }
                }
                if !moved.is_empty() || throttle_moved {
                    crate::commands::instances_changed(&app);
                    crate::discord::transitions(&app, &moved);
                }
                super::super::rejoin::handle(&app, rejoins);
                let late = app.state::<crate::App>().tracker.take_closes();
                if !late.is_empty() {
                    crate::commands::close_late(&app, late);
                }
            }
        });
    }

    /// One round over the running entries; what the UI sees of each one that changed (none:
    /// nothing changed). The files and processes are looked at on copies, outside the lock.
    pub(super) fn poll(&self, dir: Option<&Path>, procs: &dyn Procs, user_of: &dyn Fn(i64) -> Option<i64>, now: i64) -> Vec<Transition> {
        let mut work: Vec<Entry> = self.entries().iter().filter(|e| e.inst.state != InstanceState::Exited).cloned().collect();
        if work.is_empty() {
            return Vec::new();
        }
        let mut taken: Vec<u32> = work.iter().filter(|e| e.adopted).map(|e| e.inst.pid).collect();
        let mut roblox = None;
        for e in &mut work {
            if !e.user_checked {
                e.expected_user = user_of(e.inst.account_id);
                e.user_checked = true;
            }
            observe(e, dir, procs, &mut roblox, &mut taken, now);
        }
        let mut entries = self.entries();
        let mut moved = Vec::new();
        for w in work {
            // Only this loop ends entries, so a running one is still there.
            let Some(e) = entries.iter_mut().find(|e| e.inst.id == w.inst.id) else { continue };
            // A close that reached only the bootstrapper doesn't cover the client it started.
            let closing = e.closing && (e.adopted || !w.adopted);
            let old = std::mem::replace(e, w);
            e.closing = closing;
            e.close_pending = old.close_pending;
            e.stopped = old.stopped;
            // The client a Close was waiting for has appeared (rebound by its log, pid and start
            // time from the process list): handed out to be closed, once.
            if e.close_pending && e.alive {
                e.close_pending = false;
                self.closes.lock().unwrap_or_else(|e| e.into_inner()).push((e.inst.pid, e.start_time));
            }
            // set_rejoins / set_limits / give_up / set_anti_afk / mark_afk may have run since the
            // copy was taken.
            e.inst.rejoins = old.inst.rejoins;
            (e.inst.limits, e.inst.applied_limits) = (old.inst.limits, old.inst.applied_limits);
            (e.inst.anti_afk, e.inst.afk_at) = (old.inst.anti_afk, old.inst.afk_at);
            (e.inst.throttled, e.inst.micro, e.inst.micro_size, e.window_seen) = (old.inst.throttled, old.inst.micro, old.inst.micro_size, old.window_seen);
            (e.gave_up, e.relaunching) = (old.gave_up, old.relaunching);
            (e.inst.relaunching, e.inst.relaunch_problem) = (old.inst.relaunching, old.inst.relaunch_problem.clone());
            e.inst.relaunch_waiting = old.inst.relaunch_waiting;
            let had_game = old.in_game_at.is_some();
            (e.mem_strikes, e.mem_mb, e.mem_restart) = (old.mem_strikes, old.mem_mb, old.mem_restart);
            // take_playtime may have handed its time out since (the exit flush): not counted twice.
            e.played = old.played.clone();
            if let Some(kind) = settle(e, now) {
                self.crashes.lock().unwrap_or_else(|e| e.into_inner()).push(ended(e, kind, now));
            }
            if e.inst != old.inst {
                moved.push(Transition { before: old.inst, after: e.inst.clone(), first_game: !had_game && e.in_game_at.is_some() });
            }
        }
        prune(&mut entries);
        moved
    }
}

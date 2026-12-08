//! Following a client from start to exit.

use super::*;

#[test]
fn states_from_facts() {
    let f = |set: fn(&mut LogFacts)| {
        let mut f = LogFacts::default();
        set(&mut f);
        f
    };
    let none = LogFacts::default();
    let in_game = f(|f| f.in_game = true);
    assert_eq!(state_of(&none, false, false, false, Some(USER)), (Starting, None));
    assert_eq!(state_of(&none, true, false, false, Some(USER)), (Joining, None));
    assert_eq!(state_of(&in_game, true, false, false, Some(USER)), (InGame, None));
    let dropped = f(|f| {
        f.in_game = true;
        f.disconnected = true;
    });
    assert_eq!(state_of(&dropped, true, false, false, Some(USER)), (Disconnected, None));

    let other = f(|f| f.user_id = Some(USER + 1));
    assert_eq!(state_of(&other, true, false, false, Some(USER)), (Joining, note("Signed in as another account")));
    assert_eq!(state_of(&other, true, false, false, None), (Joining, None));
    assert_eq!(state_of(&f(|f| f.user_id = Some(USER)), true, false, false, Some(USER)), (Joining, None));
    let challenged = f(|f| f.challenged = true);
    assert_eq!(state_of(&challenged, true, false, false, Some(USER)), (Joining, note("Roblox wants a human check")));
    let mut refused = LogFacts::default();
    refused.auth_failed = true;
    assert_eq!(state_of(&refused, true, false, false, Some(USER)), (Joining, note("Roblox refused the sign-in (error 403)")));
    assert_eq!(state_of(&refused, true, true, false, Some(USER)), (Exited, note("Roblox refused the sign-in (error 403)")));
    assert_eq!(state_of(&refused, true, true, true, Some(USER)), (Exited, note("Closed")));

    let teleport = f(|f| (f.in_game, f.teleporting, f.disconnected) = (true, true, true));
    assert_eq!(state_of(&teleport, true, false, false, Some(USER)), (Joining, None), "not a disconnect");
    let failed = f(|f| (f.in_game, f.disconnected) = (true, true));
    assert_eq!(state_of(&failed, true, false, false, Some(USER)), (Disconnected, None));

    let replaced = f(|f| f.replaced = true);
    assert_eq!(state_of(&replaced, true, true, false, Some(USER)), (Exited, note("Replaced by another Roblox client")));
    assert_eq!(state_of(&replaced, true, true, true, Some(USER)), (Exited, note("Closed")));
    assert_eq!(state_of(&in_game, true, true, false, Some(USER)), (Exited, note("Closed unexpectedly")));
    assert_eq!(state_of(&in_game, true, true, true, Some(USER)), (Exited, note("Closed")));
    assert_eq!(state_of(&other, true, true, false, Some(USER)), (Exited, note("Signed in as another account")));
    assert_eq!(state_of(&challenged, false, true, false, Some(USER)), (Exited, note("Roblox wants a human check")));
}

#[test]
fn lists_running_first_and_keeps_30_ended() {
    let t = Tracker::new();
    let ids: Vec<String> = (0..40).map(|n| t.register(&info(100 + n, 1_000 + n as i64, false), target()).id).collect();
    {
        let mut v = t.entries();
        // 35 end (the first one last), 5 keep running.
        for (n, e) in v.iter_mut().enumerate().take(35) {
            e.inst.state = Exited;
            e.inst.ended_at = Some(if n == 0 { 99_999 } else { 5_000 + n as i64 });
        }
        prune(&mut v);
    }
    let list = t.list();
    assert_eq!(list.len(), 35);
    let running: Vec<&str> = list[..5].iter().map(|i| i.id.as_str()).collect();
    assert_eq!(running, ids[35..].iter().map(String::as_str).collect::<Vec<_>>());
    assert_eq!(list[5].id, ids[0]);
    assert_eq!(list[6].id, ids[34]);
    assert_eq!(list.last().unwrap().id, ids[6]);

    t.mark_closing(&ids[0]);
    assert!(!t.entries().iter().any(|e| e.closing));
    t.clear_ended();
    assert_eq!(t.list().len(), 5);
}

#[test]
fn follows_a_client_from_start_to_exit() {
    let dir = temp_dir();
    let t = Tracker::new();
    let start = now_ms();
    let secs = (start / 1000) as u64;
    let id = t.register(&info(100, start, false), target()).id;
    let procs = Fake::new(&[(100, secs)]);
    let poll = |now: i64| t.poll(Some(&dir), &procs, &user_of, now);

    assert!(poll(start + 1_000).is_empty());
    assert_eq!(state(&t, &id), (Starting, None, 100));

    let log = dir.join("0.744.0.7441080_20261024T120000Z_Player_ABCDE_last.log");
    append(&dir.join("0.744.0.7441080_20261024T120000Z_Player_ABCDE_CrashHandler_last.log"), &[btid_line(BTID)]);
    append(&log, &[btid_line(BTID)]);
    assert!(!poll(start + 2_000).is_empty());
    assert_eq!(state(&t, &id), (Joining, None, 100));
    assert!(poll(start + 3_000).is_empty());

    append(&log, &join_lines(USER));
    append(&log, &[replicator()]);
    assert!(!poll(start + 4_000).is_empty());
    let i = t.get(&id).unwrap();
    assert_eq!((i.state, i.job_id.as_deref(), i.place_id), (InGame, Some("0d6c3f4e-5b2a-4c1d-9e8f-7a6b5c4d3e2f"), Some(1818)));
    // In a game: anti-AFK may press keys in it, counting from when it got there.
    assert_eq!(t.afk_clients().iter().map(|c| (c.pid, c.since)).collect::<Vec<_>>(), [(100, start + 4_000)]);
    t.mark_afk(&id, start + 4_500);
    assert_eq!(t.afk_clients()[0].since, start + 4_500);
    assert!(t.set_anti_afk(&id, false) && t.afk_clients().is_empty());

    append(&log, &["[FLog::Network] Disconnection Notification. Reason: 267".into()]);
    let moved = poll(start + 5_000);
    assert_eq!(moved.iter().map(|m| (m.before.state, m.after.state)).collect::<Vec<_>>(), [(InGame, Disconnected)]);
    assert_eq!(state(&t, &id).0, Disconnected);
    // The opt-out and the last press outlive the poll.
    assert_eq!(t.get(&id).map(|i| (i.anti_afk, i.afk_at)), Some((false, Some(start + 4_500))));

    // Reached the game, so a vanished process is gone at once.
    procs.set(&[]);
    assert!(!poll(start + 6_000).is_empty());
    assert_eq!(state(&t, &id), (Exited, note("Closed unexpectedly"), 100));
    assert_eq!(t.get(&id).unwrap().ended_at, Some(start + 6_000));
    assert!(poll(start + 7_000).is_empty());
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn notes_the_wrong_account_and_a_requested_close() {
    let dir = temp_dir();
    let t = Tracker::new();
    let start = now_ms();
    let id = t.register(&info(100, start, false), target()).id;
    let procs = Fake::new(&[(100, (start / 1000) as u64)]);
    let log = dir.join("0.744.0.7441080_20261024T120000Z_Player_ABCDE_last.log");
    append(&log, &[btid_line(BTID)]);
    append(&log, &join_lines(USER + 1));
    t.poll(Some(&dir), &procs, &user_of, start + 1_000);
    assert_eq!(state(&t, &id), (Joining, note("Signed in as another account"), 100));

    t.mark_closing(&id);
    procs.set(&[]);
    t.poll(Some(&dir), &procs, &user_of, start + 2_000);
    assert_eq!(state(&t, &id), (Exited, note("Closed"), 100));
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn readopts_only_the_same_running_client() {
    let old = Tracker::new();
    let start = now_ms();
    let a = old.register(&LaunchInfo { pid_start: Some(50), ..info(900, start, false) }, target()).id;
    old.register(&LaunchInfo { pid_start: Some(60), ..info(901, start, true) }, target());
    old.entries()[0].offset = 4_096;
    old.entries()[0].facts.in_game = true;
    old.entries()[0].in_game_at = Some(start + 9);
    // Per-client options travel with it.
    assert!(old.set_limits(&a, Limits { cpu_cap: Some(20), ..Limits::default() }).is_some() && old.set_anti_afk(&a, false));
    // The bootstrapper one isn't the client yet: not saved.
    let saved = old.saved();
    assert_eq!(saved.len(), 1);
    let json = serde_json::to_string(&saved).unwrap();
    let saved: Vec<Saved> = serde_json::from_str(&json).unwrap();
    assert_eq!(saved, old.saved(), "JSON round trip");

    let p = |pid, start_time| ProcInfo { pid, start_time };
    let fresh = Tracker::new();
    assert!(readoptable(&saved[0], &[p(900, 50)], &fresh.entries()));
    assert!(!readoptable(&saved[0], &[], &fresh.entries()), "gone");
    assert!(!readoptable(&saved[0], &[p(900, 51)], &fresh.entries()), "pid reused");
    assert!(!readoptable(&saved[0], &[p(900, 50)], &old.entries()), "already followed");

    assert_eq!(fresh.readopt(saved.clone(), &[p(900, 50)], &[]), [(900, 50)]);
    assert_eq!(fresh.readopt(saved, &[p(900, 50)], &[]), [], "not twice");
    let e = fresh.entries()[0].clone();
    assert_eq!((e.offset, e.facts.in_game, e.in_game_at, e.window_seen), (4_096, true, Some(start + 9), true));
    assert_eq!(fresh.get(&a), old.get(&a), "the UI sees it as before");
    assert_eq!(fresh.clients().len(), 1, "limits apply to it again");
}

#[test]
fn a_client_that_cant_be_read_is_followed_again_after_a_restart() {
    let old = Tracker::new();
    old.register(&LaunchInfo { pid_start: Some(50), ..info(900, now_ms(), false) }, target());
    let saved = old.saved();
    let p = |pid, start_time| ProcInfo { pid, start_time };
    assert!(with_unreadable(&saved, vec![], |_| false).is_empty(), "gone");
    assert_eq!(with_unreadable(&saved, vec![], |pid| pid == 900), [p(900, 50)], "at its saved start time");
    assert_eq!(with_unreadable(&saved, vec![p(900, 51)], |_| true), [p(900, 51)], "readable: another process took the pid");
    let fresh = Tracker::new();
    assert_eq!(fresh.readopt(saved.clone(), &with_unreadable(&saved, vec![], |_| true), &[]), [(900, 50)]);
}

#[test]
fn a_reused_pid_is_not_the_client() {
    let t = Tracker::new();
    let start = now_ms();
    let id = t.register(&info(100, start, false), target()).id;
    let procs = Fake::new(&[(100, 10)]);
    t.poll(None, &procs, &user_of, start + 1_000);
    procs.set(&[(100, 20)]);
    t.poll(None, &procs, &user_of, start + 121_000);
    assert_eq!(state(&t, &id).0, Exited);
}

/// A log written by a client that started at `secs`: created then, modified a bit ago.
fn old_log(path: &Path, secs: u64) {
    use std::os::windows::fs::FileTimesExt;
    let times = std::fs::FileTimes::new()
        .set_created(UNIX_EPOCH + Duration::from_secs(secs))
        .set_modified(std::time::SystemTime::now() - Duration::from_secs(2));
    std::fs::File::options().write(true).open(path).unwrap().set_times(times).unwrap();
}

/// Audit 2026-11-17: Close pressed while a client is between processes for Roblox's own update
/// ended its entry at once; the client the updater then started was signed in, untracked, and
/// its account could be launched a second time.
#[test]
fn audit_a_close_between_processes_reaches_the_client_the_updater_starts() {
    let dir = temp_dir();
    let t = Tracker::new();
    let start = now_ms() - 10_000;
    let secs = (start / 1000) as u64;
    let id = t.register(&info(100, start, false), target()).id;
    let procs = Fake::new(&[(100, secs)]);
    let poll = |now: i64| t.poll(Some(&dir), &procs, &user_of, now);
    let old = dir.join("0.743.0.7431134_20261024T120000Z_Player_AAAAA_last.log");
    append(&old, &[btid_line(BTID), "[FLog::UpdateController] Update check thread: updateRequired TRUE".into()]);
    old_log(&old, secs);
    poll(start + 1_000);
    procs.set(&[]);
    poll(start + 2_000);
    assert_eq!(state(&t, &id), (Joining, None, 100), "between processes");

    assert_eq!(t.mark_closing(&id), None, "Close: there is no process to close right now");
    poll(start + 3_000);
    assert_ne!(state(&t, &id).0, Exited, "the updater may still start its client: not written off");
    assert!(t.has_live_client(1), "so the account can't be launched a second time meanwhile");
    assert!(t.take_closes().is_empty(), "nothing to close yet");

    let new = dir.join("0.744.0.7441080_20261024T120010Z_Player_BBBBB_last.log");
    append(&new, &[btid_line(BTID)]);
    append(&new, &join_lines(USER));
    // Another Roblox client started at the same moment is not ours and is never handed out.
    procs.set(&[(200, secs + 10), (999, secs - 500)]);
    poll(start + 12_000);
    assert_eq!(t.take_closes(), vec![(200, Some(secs + 10))], "the client that appeared is handed out to be closed, by pid and start time");
    assert!(t.take_closes().is_empty(), "once");
    assert_eq!(state(&t, &id).2, 200, "and is followed until it has closed");

    procs.set(&[(999, secs - 500)]);
    poll(start + 13_000);
    assert_eq!(state(&t, &id), (Exited, note("Closed"), 200));
    std::fs::remove_dir_all(&dir).unwrap();
}

/// The same Close when the updater never starts a client: the entry ends as closed once the
/// time a client may still appear in is over (control for the test above).
#[test]
fn audit_a_close_between_processes_ends_when_no_client_appears() {
    let dir = temp_dir();
    let t = Tracker::new();
    let start = now_ms() - 10_000;
    let secs = (start / 1000) as u64;
    let id = t.register(&info(100, start, false), target()).id;
    let procs = Fake::new(&[(100, secs)]);
    let poll = |now: i64| t.poll(Some(&dir), &procs, &user_of, now);
    poll(start + 1_000);
    procs.set(&[]);
    poll(start + 2_000);
    assert_eq!(t.mark_closing(&id), None);
    poll(start + REBIND_MS + 1_000);
    assert_eq!(state(&t, &id), (Exited, note("Closed"), 100));
    assert!(t.take_closes().is_empty());
    std::fs::remove_dir_all(&dir).unwrap();
}

/// Audit 2026-11-17: Close Roblox and Stop all took their targets from the process list, which
/// leaves out a client whose start time Windows won't give: it was never asked to close, no
/// error was seen, and it stayed "closing" for good (no anti-AFK, no keep-awake, no rejoin).
#[test]
fn audit_a_client_windows_wont_read_is_a_close_target_and_is_not_left_closing() {
    let dir = temp_dir();
    let t = Tracker::new();
    let start = now_ms() - 10_000;
    let secs = (start / 1000) as u64;
    let id = t.register(&info(100, start, false), target()).id;
    let procs = Fake::new(&[(100, secs), (300, secs)]);
    let poll = |now: i64| t.poll(Some(&dir), &procs, &user_of, now);
    poll(start + 1_000);
    // From here Windows refuses to read it: it is no longer in the list of readable processes.
    procs.set(&[(300, secs)]);
    procs.set_unreadable(&[100]);
    poll(start + 2_000);
    assert_ne!(state(&t, &id).0, Exited, "still running, still followed");

    let targets = t.close_targets(&procs.roblox());
    assert!(targets.contains(&(300, Some(secs))), "a listed Roblox process, as before");
    assert!(targets.contains(&(100, Some(secs))), "the followed client Windows won't list is a target too, with the start time it was last seen with");
    assert_eq!(targets.len(), 2, "each once");
    assert!(t.entries()[0].closing, "asked to close");

    // Its close could not be confirmed (`process::close` only asks such a client, and says so).
    t.close_unconfirmed(100);
    poll(start + 3_000);
    assert!(!t.entries()[0].closing, "not closing for good: it is followed on as running");
    assert_ne!(state(&t, &id).0, Exited);
    // Control: one that does close ends as closed.
    let id2 = t.register(&LaunchInfo { account_id: 2, browser_tracker_id: BTID + 1, ..info(300, start, false) }, target()).id;
    poll(start + 4_000);
    t.close_targets(&procs.roblox());
    procs.set(&[]);
    poll(start + 5_000);
    assert_eq!(state(&t, &id2).0, Exited);
    std::fs::remove_dir_all(&dir).unwrap();
}

/// Decision 2026-11-17: a client that survives Stop all or Close Roblox stays followed, but is
/// never auto-rejoined or restarted for that stop; only a launch the user starts recovers again.
#[test]
fn audit_a_stop_all_survivor_is_followed_but_never_rejoined() {
    let dir = temp_dir();
    let t = Tracker::new();
    let start = now_ms();
    let secs = (start / 1000) as u64;
    let log = |pid: u32| dir.join(format!("0.744.0.7441080_20261024T1200{pid}Z_Player_R{pid}_last.log"));
    let in_game = |pid: u32| {
        append(&log(pid), &[btid_line(BTID + i64::from(pid))]);
        append(&log(pid), &join_lines(USER));
        append(&log(pid), &[replicator()]);
    };
    let launch = |pid: u32| LaunchInfo { browser_tracker_id: BTID + i64::from(pid), ..info(pid, start, false) };
    let id = t.register(&launch(100), target()).id;
    in_game(100);
    let procs = Fake::new(&[(100, secs)]);
    let poll = |now: i64| t.poll(Some(&dir), &procs, &user_of, now);
    poll(start + 1_000);
    assert_eq!(state(&t, &id).0, InGame);

    // Stop all: its close can't be confirmed.
    t.cancel_relaunches();
    t.close_targets(&procs.roblox());
    t.close_unconfirmed(100);
    poll(start + 2_000);
    assert_eq!(state(&t, &id).0, InGame, "still followed as running");
    assert!(!t.entries()[0].closing, "not left closing");

    // Kicked later, then gone: neither is handed out for a rejoin or restart.
    append(&log(100), &["[FLog::Network] Lost connection with reason : You have been kicked from the game".into()]);
    poll(start + 3_000);
    assert_eq!(state(&t, &id).0, Disconnected, "its trouble is still shown");
    assert!(t.take_rejoins().is_empty(), "no rejoin for a client Stop all couldn't close");
    assert!(!t.still_wants_rejoin(&id));
    procs.set(&[]);
    poll(start + 4_000);
    assert!(t.take_rejoins().is_empty(), "no restart either");

    // Control: a launch the user starts afterwards recovers as usual.
    let id2 = t.register(&launch(200), target()).id;
    in_game(200);
    procs.set(&[(200, secs)]);
    poll(start + 5_000);
    assert_eq!(state(&t, &id2).0, InGame);
    append(&log(200), &["[FLog::Network] Lost connection with reason : You have been kicked from the game".into()]);
    poll(start + 6_000);
    assert_eq!(t.take_rejoins().len(), 1, "a new launch is rejoined again");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn rebinds_after_an_updater_relaunch() {
    let dir = temp_dir();
    let t = Tracker::new();
    // Launched 10 s ago; the updater ran in between.
    let start = now_ms() - 10_000;
    let secs = (start / 1000) as u64;
    let id = t.register(&info(100, start, false), target()).id;
    let other = t.register(&LaunchInfo { browser_tracker_id: BTID + 1, ..info(300, start, false) }, target()).id;
    let procs = Fake::new(&[(100, secs), (300, secs)]);
    let poll = |now: i64| t.poll(Some(&dir), &procs, &user_of, now);

    let old = dir.join("0.743.0.7431134_20261024T120000Z_Player_AAAAA_last.log");
    append(&old, &[btid_line(BTID), "[FLog::UpdateController] Update check thread: updateRequired TRUE".into()]);
    old_log(&old, secs);
    poll(start + 1_000);
    assert_eq!(state(&t, &id), (Joining, None, 100));

    // The client quits for the update: not gone yet, nothing new to bind.
    procs.set(&[(300, secs)]);
    poll(start + 2_000);
    assert_eq!(state(&t, &id), (Joining, None, 100));

    // The relaunched client: new PID, new log naming the same tracker id. The other
    // entry's client is never picked.
    let new = dir.join("0.744.0.7441080_20261024T120010Z_Player_BBBBB_last.log");
    append(&new, &[btid_line(BTID)]);
    append(&new, &join_lines(USER));
    procs.set(&[(300, secs), (200, secs + 10)]);
    poll(start + 12_000);
    assert_eq!(state(&t, &id), (Joining, None, 200));
    append(&new, &[replicator()]);
    poll(start + 13_000);
    assert_eq!(state(&t, &id), (InGame, None, 200));
    assert_eq!(state(&t, &other), (Starting, None, 300));
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn the_dead_clients_own_log_is_not_a_relaunch() {
    let dir = temp_dir();
    let t = Tracker::new();
    let start = now_ms() - 10_000;
    let secs = (start / 1000) as u64;
    let id = t.register(&info(100, start, false), target()).id;
    let procs = Fake::new(&[(100, secs)]);
    t.poll(Some(&dir), &procs, &user_of, start + 1_000);

    // It quits before its log is bound; a client the user started at about the same time
    // keeps running. Still waiting for a relaunch, not adopting that one.
    let own = dir.join("0.743.0.7431134_20261024T120000Z_Player_AAAAA_last.log");
    append(&own, &[btid_line(BTID)]);
    old_log(&own, secs);
    procs.set(&[(400, secs + 1)]);
    t.poll(Some(&dir), &procs, &user_of, start + 2_000);
    assert_eq!(state(&t, &id), (Joining, None, 100));
    std::fs::remove_dir_all(&dir).unwrap();
}

//! Rejoins, restarts and bootstrappers.

use super::*;

/// A client in a game, followed since `start`, with its log bound; (tracker, id, fake, log).
fn in_game_client(dir: &Path, start: i64) -> (Tracker, String, Fake, PathBuf) {
    let t = Tracker::new();
    let id = t.register(&info(100, start, false), target()).id;
    let procs = Fake::new(&[(100, (start / 1000) as u64)]);
    let log = dir.join("0.744.0.7441080_20261024T120000Z_Player_ABCDE_last.log");
    append(&log, &[btid_line(BTID)]);
    append(&log, &join_lines(USER));
    append(&log, &["[FLog::Network] Replicator created".to_owned()]);
    t.poll(Some(dir), &procs, &user_of, start + 1_000);
    assert_eq!(state(&t, &id), (InGame, None, 100));
    (t, id, procs, log)
}

#[test]
fn a_client_that_cant_be_read_but_runs_isnt_closed() {
    let dir = temp_dir();
    let start = now_ms() - 600_000;
    let (t, id, procs, _) = in_game_client(&dir, start);
    procs.set(&[]);
    procs.set_unreadable(&[100]);
    t.poll(Some(&dir), &procs, &user_of, start + 2_000);
    t.poll(Some(&dir), &procs, &user_of, start + 300_000);
    assert_eq!(state(&t, &id), (InGame, None, 100));
    assert!(t.take_crashes().is_empty());
    // Once it really has gone, it ended.
    procs.set_unreadable(&[]);
    t.poll(Some(&dir), &procs, &user_of, start + 301_000);
    assert_eq!(state(&t, &id), (Exited, note("Closed unexpectedly"), 100));
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_start_time_unread_at_launch_is_read_later() {
    let t = Tracker::new();
    let start = now_ms() - 600_000;
    let launched = LaunchInfo { pid_start: Some(0), ..info(100, start, false) };
    let id = t.register(&launched, target()).id;
    let procs = Fake::new(&[(100, 555)]);
    t.poll(None, &procs, &user_of, start + 300_000);
    assert_eq!(state(&t, &id).0, Starting);
    // Another process taking the pid later is still told apart.
    procs.set(&[(100, 556)]);
    t.poll(None, &procs, &user_of, start + 301_000);
    assert_eq!(state(&t, &id).0, Exited);
}

#[test]
fn a_log_that_grows_after_its_process_went_means_a_running_client() {
    let dir = temp_dir();
    let start = now_ms() - 600_000;
    let (t, id, procs, log) = in_game_client(&dir, start);
    procs.set(&[]);
    let gone = start + 2_000;
    t.entries().iter_mut().for_each(|e| e.died_at = Some(gone));
    append(&log, &["[FLog::Network] still here".to_owned()]);
    t.poll(Some(&dir), &procs, &user_of, gone + WRITER_AFTER_MS);
    assert_eq!(state(&t, &id), (InGame, None, 100), "the log grew after it went");
    assert!(t.take_crashes().is_empty());

    // Whoever started with that log is the client now.
    procs.set(&[(200, created_secs(&log).unwrap())]);
    t.poll(Some(&dir), &procs, &user_of, gone + WRITER_AFTER_MS + 1_000);
    assert_eq!(state(&t, &id), (InGame, None, 200));
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn only_the_client_started_with_the_log_is_picked() {
    let p = |pid, start_time| ProcInfo { pid, start_time };
    let procs = [p(1, 100), p(2, 104), p(3, 200), p(4, 106)];
    assert_eq!(pick_client(&procs, Some(105), 90, &[]).map(|c| c.pid), Some(2), "the closest in time");
    assert_eq!(pick_client(&procs, Some(105), 90, &[2]).map(|c| c.pid), Some(4), "not one already followed");
    assert_eq!(pick_client(&procs, Some(105), 105, &[]).map(|c| c.pid), Some(4), "not one from before the launch");
    // The user's own client, started later, isn't taken just for being the newest.
    assert_eq!(pick_client(&procs, Some(150), 90, &[]), None);
    assert_eq!(pick_client(&procs, None, 90, &[]), None, "no log, no claim");
}

#[test]
fn a_crashing_clients_last_words_prove_nothing() {
    let dir = temp_dir();
    let start = now_ms() - 600_000;
    let (t, id, procs, log) = in_game_client(&dir, start);
    procs.set(&[]);
    append(&log, &["[FLog::Network] last words".to_owned()]);
    t.poll(Some(&dir), &procs, &user_of, start + 2_000);
    assert_eq!(state(&t, &id), (Exited, note("Closed unexpectedly"), 100));
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_log_that_stops_growing_ends_the_client_after_all() {
    let dir = temp_dir();
    let start = now_ms() - 600_000;
    let (t, id, procs, log) = in_game_client(&dir, start);
    procs.set(&[]);
    let gone = start + 2_000;
    t.entries().iter_mut().for_each(|e| e.died_at = Some(gone));
    append(&log, &["[FLog::Network] still here".to_owned()]);
    t.poll(Some(&dir), &procs, &user_of, gone + WRITER_AFTER_MS);
    assert_eq!(state(&t, &id).0, InGame);
    t.poll(Some(&dir), &procs, &user_of, gone + WRITER_AFTER_MS + WRITER_PROOF_MS);
    assert_eq!(state(&t, &id), (Exited, note("Closed unexpectedly"), 100));
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_client_gone_before_the_game_ends_after_120_s() {
    let t = Tracker::new();
    let start = now_ms();
    let id = t.register(&info(100, start, false), target()).id;
    let procs = Fake::new(&[]);
    t.poll(None, &procs, &user_of, start + 1_000);
    assert_eq!(state(&t, &id).0, Starting);
    t.poll(None, &procs, &user_of, start + 119_000);
    assert_eq!(state(&t, &id).0, Starting);
    t.poll(None, &procs, &user_of, start + 120_000);
    assert_eq!(state(&t, &id), (Exited, note("Closed unexpectedly"), 100));
    let ended = t.take_crashes().remove(0);
    assert_eq!((ended.uptime_ms, ended.died_after_ms), (120_000, Some(1_000)), "when it really went, not when it was given up on");
}

#[test]
fn adopts_the_client_behind_a_bootstrapper() {
    let dir = temp_dir();
    let t = Tracker::new();
    let start = now_ms();
    let secs = (start / 1000) as u64;
    let id = t.register(&info(900, start, true), target()).id;
    // An older Roblox (the user's own) is never the one.
    let procs = Fake::new(&[(900, secs), (50, secs - 600)]);
    let poll = |now: i64| t.poll(Some(&dir), &procs, &user_of, now);
    poll(start + 1_000);
    assert_eq!(state(&t, &id), (Starting, None, 900));

    // The bootstrapper exits after starting the client; its log appears.
    procs.set(&[(50, secs - 600), (901, secs + 1)]);
    poll(start + 3_000);
    assert_eq!(state(&t, &id), (Starting, None, 900));
    append(&dir.join("0.744.0.7441080_20261024T120002Z_Player_CCCCC_last.log"), &[btid_line(BTID)]);
    poll(start + 4_000);
    assert_eq!(state(&t, &id), (Joining, None, 901));
    procs.set(&[(50, secs - 600)]);
    poll(start + 5_000);
    assert_eq!(state(&t, &id).0, Joining);
    assert!(t.get(&id).unwrap().via_bootstrapper);
    poll(start + 121_000);
    assert_eq!(state(&t, &id), (Exited, note("Closed unexpectedly"), 901));
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn closing_a_bootstrapper_leaves_its_client_running() {
    let dir = temp_dir();
    let t = Tracker::new();
    let start = now_ms();
    let secs = (start / 1000) as u64;
    let id = t.register(&info(900, start, true), target()).id;
    let procs = Fake::new(&[(900, secs)]);
    let poll = |now: i64| t.poll(Some(&dir), &procs, &user_of, now);
    poll(start + 1_000);
    assert_eq!(t.mark_closing(&id), Some((900, Some(secs))));

    // The close reached only the bootstrapper; its client shows up within the grace.
    procs.set(&[(901, secs + 1)]);
    poll(start + 3_000);
    assert_eq!(state(&t, &id), (Starting, None, 900));
    append(&dir.join("0.744.0.7441080_20261024T120002Z_Player_DDDDD_last.log"), &[btid_line(BTID)]);
    poll(start + 4_000);
    assert_eq!(state(&t, &id), (Joining, None, 901));
    // Closing applies to the client again, which then ends as closed.
    assert_eq!(t.mark_closing(&id), Some((901, Some(secs + 1))));
    procs.set(&[]);
    poll(start + 5_000);
    assert_eq!(state(&t, &id), (Exited, note("Closed"), 901));

    // No client within the grace (and no log naming it): closed.
    let empty = temp_dir();
    let poll = |now: i64| t.poll(Some(&empty), &procs, &user_of, now);
    let id = t.register(&info(910, start, true), target()).id;
    procs.set(&[(910, secs)]);
    poll(start + 1_000);
    t.mark_closing(&id);
    procs.set(&[]);
    poll(start + 2_000);
    assert_eq!(state(&t, &id).0, Starting);
    poll(start + 8_000);
    assert_eq!(state(&t, &id), (Exited, note("Closed"), 910));
    assert_eq!(t.mark_closing(&id), None);
    std::fs::remove_dir_all(&dir).unwrap();
    std::fs::remove_dir_all(&empty).unwrap();
}

#[test]
fn rejoins_disconnects_and_restarts_crashes_and_hangs() {
    use CrashKind::*;
    let base = Tracker::new().register(&info(100, 0, false), target());
    let inst = |state, note: Option<&str>| Instance { state, note: note.map(Into::into), ..base.clone() };
    let facts = |disconnected, left| {
        let mut f = LogFacts::default();
        (f.disconnected, f.left) = (disconnected, left);
        f
    };
    let (kicked, none) = (facts(true, false), facts(false, false));
    assert_eq!(wants_rejoin(&inst(Disconnected, None), &kicked, false), Some(Disconnect));
    assert_eq!(wants_rejoin(&inst(Exited, Some(UNEXPECTED)), &kicked, false), Some(Disconnect), "closed by itself after the kick");
    assert_eq!(wants_rejoin(&inst(Disconnected, None), &facts(true, true), false), None, "the player left");
    assert_eq!(wants_rejoin(&inst(Exited, Some(UNEXPECTED)), &facts(true, true), false), None, "left, then closed");
    // Ended by itself with nothing in its log: a crash (or the window closed by hand).
    assert_eq!(wants_rejoin(&inst(Exited, Some(UNEXPECTED)), &none, false), Some(Crash));
    let mut replaced = none.clone();
    replaced.replaced = true;
    assert_eq!(wants_rejoin(&inst(Exited, Some(UNEXPECTED)), &replaced, false), None);
    for n in ["Closed", WRONG_ACCOUNT, CHALLENGED, "Gave up after 3 restarts"] {
        assert_eq!(wants_rejoin(&inst(Exited, Some(n)), &kicked, false), None, "{n}");
        assert_eq!(wants_rejoin(&inst(InGame, Some(n)), &none, true), None, "hung, {n}");
    }
    assert_eq!(wants_rejoin(&inst(Disconnected, Some(CHALLENGED)), &kicked, false), None);
    for state in [Starting, Joining, InGame] {
        assert_eq!(wants_rejoin(&inst(state, None), &none, false), None, "{state:?}");
        assert_eq!(wants_rejoin(&inst(state, Some(HUNG)), &none, true), Some(Hang), "{state:?}");
    }
    assert_eq!(wants_rejoin(&inst(Disconnected, Some(HUNG)), &kicked, true), Some(Hang));
    assert_eq!(wants_rejoin(&inst(Exited, Some("Closed")), &none, true), None, "a hung client AltHarbor closed");
}

#[test]
fn what_ended_badly() {
    let facts = |disconnected, left| {
        let mut f = LogFacts::default();
        (f.disconnected, f.left) = (disconnected, left);
        f
    };
    assert_eq!(crash_kind(&facts(false, false), false, Some(UNEXPECTED)), Some(CrashKind::Crash));
    assert_eq!(crash_kind(&facts(true, false), false, Some("Closed")), Some(CrashKind::Disconnect));
    assert_eq!(crash_kind(&facts(false, false), true, Some("Closed")), Some(CrashKind::Hang));
    for note in ["Closed", "Replaced by another Roblox client", WRONG_ACCOUNT, CHALLENGED] {
        assert_eq!(crash_kind(&facts(false, false), false, Some(note)), None, "{note}");
    }
    assert_eq!(crash_kind(&facts(true, true), false, Some(UNEXPECTED)), None, "the player left");
}

#[test]
fn hands_out_each_disconnect_once() {
    let dir = temp_dir();
    let t = Tracker::new();
    let start = now_ms();
    let secs = (start / 1000) as u64;
    let launch = |pid: u32, account_id: i64| LaunchInfo { account_id, browser_tracker_id: BTID + i64::from(pid), ..info(pid, start, false) };
    let follow = LaunchTarget::FollowUser { user_id: 42 };
    let kicked = t.register(&launch(100, 7), follow.clone()).id;
    let left = t.register(&launch(200, 1), target()).id;
    let closed = t.register(&launch(300, 1), target()).id;
    t.set_rejoins(&kicked, 1);
    let log = |pid: u32| dir.join(format!("0.744.0.7441080_20261024T1200{pid}Z_Player_R{pid}_last.log"));
    for pid in [100, 200, 300] {
        append(&log(pid), &[btid_line(BTID + i64::from(pid))]);
        append(&log(pid), &join_lines(USER));
        append(&log(pid), &[replicator()]);
    }
    let procs = Fake::new(&[(100, secs), (200, secs), (300, secs)]);
    let poll = |now: i64| t.poll(Some(&dir), &procs, &user_of, now);
    poll(start + 1_000);
    assert_eq!(state(&t, &kicked).0, InGame);
    assert!(t.take_rejoins().is_empty());

    // Kicked (idle, 267) and left by the player (285): only the kick is handed out, once.
    append(&log(100), &["[FLog::Network] Sending disconnect with reason: 267".into()]);
    append(&log(200), &["[FLog::Network] Disconnection Notification. Reason: 285".into()]);
    // A plain exit (the window closed, or a crash) is no disconnect: a restart.
    procs.set(&[(100, secs), (200, secs)]);
    poll(start + 2_000);
    assert_eq!(state(&t, &kicked).0, Disconnected);
    assert_eq!(state(&t, &closed), (Exited, note("Closed unexpectedly"), 300));
    let crash = Rejoin { from: closed.clone(), account_id: 1, target: target(), rejoins: 1, cause: CrashKind::Crash };
    let kick = Rejoin { from: kicked.clone(), account_id: 7, target: follow.clone(), rejoins: 2, cause: CrashKind::Disconnect };
    assert_eq!(t.take_rejoins(), vec![kick, crash]);
    assert!(t.take_rejoins().is_empty());
    // The crash went to the history; the disconnect hasn't ended yet.
    let ended = t.take_crashes();
    assert_eq!(ended.iter().map(|c| (c.instance_id.as_str(), c.kind)).collect::<Vec<_>>(), [(closed.as_str(), CrashKind::Crash)]);
    assert_eq!((ended[0].reason.as_ref(), ended[0].uptime_ms, ended[0].log.as_ref()), (None, 2_000, Some(&log(300))));
    poll(start + 3_000);
    assert!(t.take_rejoins().is_empty());

    // Reconnected, then kicked again: handed out again.
    append(&log(100), &join_lines(USER));
    append(&log(100), &[replicator()]);
    poll(start + 4_000);
    assert!(t.take_rejoins().is_empty());
    append(&log(100), &["[FLog::Network] Lost connection with reason : You have been kicked from the game".into()]);
    poll(start + 5_000);
    assert_eq!(t.take_rejoins().len(), 1);
    assert_eq!(state(&t, &left).0, Disconnected);
    std::fs::remove_dir_all(&dir).unwrap();
}

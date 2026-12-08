//! Waiting relaunches.

use super::*;

#[test]
fn a_waiting_relaunch_ends_with_close_all_a_clear_or_a_newer_launch() {
    let dir = temp_dir();
    let t = Tracker::new();
    let start = now_ms();
    let secs = (start / 1000) as u64;
    let id = t.register(&info(100, start, false), target()).id;
    let procs = Fake::new(&[(100, secs)]);
    let poll = |now: i64| t.poll(Some(&dir), &procs, &user_of, now);
    poll(start + 1_000);
    procs.set(&[]);
    poll(start + 200_000);
    assert_eq!(t.take_rejoins().len(), 1);
    assert!(!t.relaunch_wanted(&id, false), "no task at work");

    // One task per client, and it survives the poll.
    assert!(t.begin_relaunch(&id, start));
    assert!(!t.begin_relaunch(&id, start) && t.is_relaunching(&id));
    poll(start + 201_000);
    assert!(t.relaunch_wanted(&id, false));
    // AltHarbor's own close: `closing` no longer ends it, once it says so.
    t.entries()[0].closing = true;
    assert!(!t.relaunch_wanted(&id, false));
    assert!(t.relaunch_wanted(&id, true));
    t.entries()[0].closing = false;

    // Over the ended limit it stays; finished, it goes.
    for pid in 0..(MAX_ENDED as u32 + 2) {
        let other = t.register(&LaunchInfo { account_id: 50 + i64::from(pid), browser_tracker_id: BTID + 10 + i64::from(pid), ..info(1_000 + pid, start, false) }, target()).id;
        let mut entries = t.entries();
        let e = entries.iter_mut().find(|e| e.inst.id == other).unwrap();
        (e.inst.state, e.inst.ended_at) = (Exited, Some(start + 300_000 + i64::from(pid)));
    }
    prune(&mut t.entries());
    assert_eq!(t.entries().iter().filter(|e| e.inst.state == Exited).count(), MAX_ENDED + 1);
    assert!(t.get(&id).is_some());
    t.end_relaunch(&id);
    prune(&mut t.entries());
    assert!(t.get(&id).is_none());

    // Close all stops the next one, ended or not.
    let second = t.register(&LaunchInfo { account_id: 2, browser_tracker_id: BTID + 1, ..info(200, start + 1, false) }, target()).id;
    procs.set(&[(200, secs)]);
    poll(start + 400_000);
    procs.set(&[]);
    poll(start + 600_000);
    assert!(t.begin_relaunch(&second, start) && t.relaunch_wanted(&second, false));
    assert_eq!(t.relaunches_open(), 0, "ended: nothing to close");
    t.cancel_relaunches();
    assert!(!t.relaunch_wanted(&second, false) && !t.relaunch_wanted(&second, true) && !t.is_relaunching(&second));
    assert!(t.begin_relaunch(&second, start + 1));
    assert!(!t.relaunch_wanted(&second, false), "handed out after Close all: counts as closed by the user");
    t.entries().iter_mut().find(|e| e.inst.id == second).unwrap().closing = false;

    // An older ended client of the account says nothing about this relaunch.
    let older = t.register(&LaunchInfo { account_id: 2, browser_tracker_id: BTID + 3, ..info(202, start, false) }, target()).id;
    t.entries().iter_mut().find(|e| e.inst.id == older).unwrap().inst.state = Exited;
    assert!(t.relaunch_wanted(&second, false));
    t.set_relaunch_problem(&second, Some("no network".into()));
    // The account launched since it began: nothing left to do, whatever became of that client.
    let newer = t.register(&LaunchInfo { account_id: 2, browser_tracker_id: BTID + 2, ..info(201, start + 2, false) }, target()).id;
    assert!(!t.relaunch_wanted(&second, true));
    assert_eq!(t.get(&second).unwrap().relaunch_problem, None, "the new client ended the wait");
    t.entries().iter_mut().find(|e| e.inst.id == newer).unwrap().inst.state = Exited;
    assert!(!t.relaunch_wanted(&second, true));
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_recovered_client_loses_its_gave_up_note() {
    let dir = temp_dir();
    let t = Tracker::new();
    let start = now_ms();
    let secs = (start / 1000) as u64;
    let id = t.register(&info(100, start, false), target()).id;
    let log = dir.join("0.744.0.7441080_20261024T120100Z_Player_R100_last.log");
    append(&log, &[btid_line(BTID)]);
    append(&log, &join_lines(USER));
    append(&log, &[replicator()]);
    let procs = Fake::new(&[(100, secs)]);
    let poll = |now: i64| t.poll(Some(&dir), &procs, &user_of, now);
    poll(start + 1_000);
    append(&log, &["[FLog::Network] Sending disconnect with reason: 267".into()]);
    poll(start + 2_000);
    assert_eq!(t.take_rejoins().len(), 1);
    t.begin_relaunch(&id, start);
    // Audit 2026-11-16: a wait for another launch is told apart from a problem, and a problem replaces it.
    t.set_relaunch_waiting(&id, "Waiting for another launch.".into());
    assert!(t.get(&id).unwrap().relaunch_waiting && t.get(&id).unwrap().relaunch_problem.is_some());
    t.set_relaunch_problem(&id, Some("no network".into()));
    assert!(!t.get(&id).unwrap().relaunch_waiting, "a real problem is shown as one");
    t.set_relaunch_waiting(&id, "Waiting for another launch.".into());
    t.give_up(&id, "Gave up".into());
    poll(start + 3_000);
    assert_eq!(state(&t, &id).1, note("Gave up"));
    assert!(t.take_rejoins().is_empty(), "still the same trouble");

    // The player pressed Reconnect: a normal client again, and its next disconnect counts.
    append(&log, &join_lines(USER));
    append(&log, &[replicator()]);
    poll(start + 4_000);
    assert!(t.take_rejoins().is_empty());
    assert_eq!(t.get(&id).unwrap().relaunch_problem, None, "back in a game: nothing to wait for");
    assert!(!t.get(&id).unwrap().relaunch_waiting);
    poll(start + 5_000);
    assert_eq!(state(&t, &id), (InGame, None, 100));
    append(&log, &["[FLog::Network] Sending disconnect with reason: 267".into()]);
    poll(start + 6_000);
    assert_eq!(t.take_rejoins().len(), 1);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_closed_client_is_not_rejoined() {
    let dir = temp_dir();
    let t = Tracker::new();
    let start = now_ms();
    let secs = (start / 1000) as u64;
    let id = t.register(&info(100, start, false), target()).id;
    let log = dir.join("0.744.0.7441080_20261024T120100Z_Player_R100_last.log");
    append(&log, &[btid_line(BTID)]);
    append(&log, &join_lines(USER));
    append(&log, &[replicator()]);
    let procs = Fake::new(&[(100, secs)]);
    let poll = |now: i64| t.poll(Some(&dir), &procs, &user_of, now);
    poll(start + 1_000);
    t.set_rejoins(&id, 5);
    append(&log, &["[FLog::Network] Sending disconnect with reason: 267".into()]);
    poll(start + 2_000);
    assert_eq!(t.take_rejoins(), vec![Rejoin { from: id.clone(), account_id: 1, target: target(), rejoins: 6, cause: CrashKind::Disconnect }]);
    assert!(t.still_wants_rejoin(&id));

    // Closed by the user during the launch delay: no longer wanted at once, then ended as
    // closed, with the disconnect in the history; cleared: still not.
    t.mark_closing(&id);
    assert!(!t.still_wants_rejoin(&id));
    procs.set(&[]);
    poll(start + 3_000);
    assert_eq!(state(&t, &id).1, note("Closed"));
    assert!(!t.still_wants_rejoin(&id));
    let ended = t.take_crashes();
    assert_eq!((ended.len(), ended[0].kind), (1, CrashKind::Disconnect));
    assert_eq!(ended[0].reason.as_deref(), Some("Sending disconnect with reason: 267"));
    t.clear_ended();
    assert!(!t.still_wants_rejoin(&id));

    // The panic button covers ended ones waiting for a restart too.
    let crashed = t.register(&LaunchInfo { browser_tracker_id: BTID + 1, ..info(200, start, false) }, target()).id;
    procs.set(&[(200, secs)]);
    poll(start + 4_000);
    procs.set(&[]);
    poll(start + 200_000);
    assert!(t.still_wants_rejoin(&crashed));
    t.mark_all_closing();
    assert!(!t.still_wants_rejoin(&crashed));
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_hung_client_is_restarted_once_and_given_up_on() {
    let t = Tracker::new();
    let start = now_ms();
    let secs = (start / 1000) as u64;
    let id = t.register(&info(100, start, false), target()).id;
    let procs = Fake::new(&[(100, secs)]);
    let poll = |n: i64| t.poll(None, &procs, &user_of, start + n * 1_000);
    poll(1);
    procs.set_hung(&[100]);
    for n in 2..=i64::from(HANG_POLLS) {
        poll(n);
    }
    assert_eq!(state(&t, &id).1, None, "not yet");
    assert!(t.take_rejoins().is_empty());
    poll(i64::from(HANG_POLLS) + 1);
    assert_eq!(state(&t, &id), (Starting, note(HUNG), 100));
    assert_eq!(t.take_rejoins().iter().map(|r| r.cause).collect::<Vec<_>>(), [CrashKind::Hang]);
    assert!(t.take_rejoins().is_empty() && t.still_wants_rejoin(&id));

    // Responding again: no longer wanted, and a later hang counts again.
    procs.set_hung(&[]);
    poll(40);
    assert_eq!(state(&t, &id).1, None);
    assert!(!t.still_wants_rejoin(&id) && t.take_rejoins().is_empty());

    // The breaker gave up: its note stays, and it is not handed out again.
    procs.set_hung(&[100]);
    for n in 41..=41 + i64::from(HANG_POLLS) {
        poll(n);
    }
    assert_eq!(t.take_rejoins().len(), 1);
    t.give_up(&id, "Gave up after 3 restarts".into());
    poll(80);
    assert_eq!(state(&t, &id).1, note("Gave up after 3 restarts"));
    assert!(!t.still_wants_rejoin(&id));

    // It then ends (never reached a game: after 120 s) as hung.
    procs.set(&[]);
    poll(200);
    assert_eq!(state(&t, &id), (Exited, note("Gave up after 3 restarts"), 100));
    let ended = t.take_crashes();
    assert_eq!((ended.len(), ended[0].kind, ended[0].reason.as_deref()), (1, CrashKind::Hang, Some(HUNG)));
}

#[test]
fn samples_during_a_batch_reach_the_throttle_but_not_the_restart() {
    let t = Tracker::new();
    let start = now_ms();
    let id = t.register(&info(100, start, false), target()).id;
    let procs = Fake::new(&[(100, (start / 1000) as u64)]);
    t.poll(None, &procs, &user_of, start + 1_000);
    for _ in 0..MEM_STRIKES + 1 {
        t.check_memory(4_096, false, &|_, _| Some(5_000));
    }
    assert!(t.take_rejoins().is_empty(), "restarts wait for the batch");
    assert_eq!(t.throttle(4_096).0, [id], "the throttle doesn't");
}

#[test]
fn what_is_in_force_reaches_the_instance() {
    let t = Tracker::new();
    let id = t.register(&info(100, now_ms(), false), target()).id;
    let on = Limits { eco: true, ..Limits::default() };
    assert!(t.set_in_force(&[(id.clone(), on)]));
    assert_eq!(t.get(&id).unwrap().applied_limits, on);
    assert!(!t.set_in_force(&[(id.clone(), on)]), "no change");
    assert!(t.set_in_force(&[]), "nothing in force any more");
    assert_eq!(t.get(&id).unwrap().applied_limits, Limits::default());
}

#[test]
fn a_client_over_its_memory_limit_is_restarted_once() {
    let t = Tracker::new();
    let start = now_ms();
    let secs = (start / 1000) as u64;
    let id = t.register(&info(100, start, false), target()).id;
    let procs = Fake::new(&[(100, secs)]);
    t.poll(None, &procs, &user_of, start + 1_000);
    let mb = Mutex::new(5_000u64);
    let read = |_: u32, _: u64| Some(*mb.lock().unwrap());
    t.check_memory(4_096, true, &read);
    t.check_memory(4_096, true, &read);
    assert!(t.take_rejoins().is_empty(), "two samples aren't enough");
    // Back under it: counting starts over.
    *mb.lock().unwrap() = 1_000;
    t.check_memory(4_096, true, &read);
    *mb.lock().unwrap() = 5_000;
    for _ in 0..MEM_STRIKES {
        t.check_memory(4_096, true, &read);
    }
    t.poll(None, &procs, &user_of, start + 2_000);
    assert_eq!(t.take_rejoins().iter().map(|r| r.cause).collect::<Vec<_>>(), [CrashKind::Mem]);
    assert!(t.take_rejoins().is_empty() && t.still_wants_rejoin(&id));
    t.check_memory(0, true, &read);
    assert!(!t.still_wants_rejoin(&id), "turned off");
    for _ in 0..MEM_STRIKES {
        t.check_memory(4_096, true, &read);
    }

    // AltHarbor closes it: it ends as a memory restart, with what it used.
    t.mark_restart(&id, Some(CrashKind::Mem));
    procs.set(&[]);
    t.poll(None, &procs, &user_of, start + 3_000);
    assert_eq!(state(&t, &id).1, note("Closed"));
    let ended = t.take_crashes();
    assert_eq!((ended.len(), ended[0].kind, ended[0].reason.as_deref()), (1, CrashKind::Mem, Some("Commit size reached 5000 MB")));
}

#[test]
fn a_user_close_over_the_memory_limit_is_not_a_memory_restart() {
    let t = Tracker::new();
    let start = now_ms();
    let id = t.register(&info(100, start, false), target()).id;
    let procs = Fake::new(&[(100, (start / 1000) as u64)]);
    t.poll(None, &procs, &user_of, start + 1_000);
    for _ in 0..MEM_STRIKES {
        t.check_memory(4_096, true, &|_, _| Some(5_000));
    }
    t.mark_closing(&id);
    procs.set(&[]);
    t.poll(None, &procs, &user_of, start + 2_000);
    assert!(t.take_crashes().is_empty());
}

#[test]
fn a_replaced_client_ends_at_once() {
    let dir = temp_dir();
    let t = Tracker::new();
    let start = now_ms();
    let id = t.register(&info(100, start, false), target()).id;
    let procs = Fake::new(&[(100, (start / 1000) as u64)]);
    let log = dir.join("0.744.0.7441080_20261024T120000Z_Player_ABCDE_last.log");
    append(&log, &[btid_line(BTID)]);
    t.poll(Some(&dir), &procs, &user_of, start + 1_000);
    append(
        &log,
        &[
            "[FLog::WndProcessCheck] WindowsAppReloadTelemetry EventWaitResultUpdate".into(),
            "[FLog::Systray] Main thread: Received close main window request".into(),
        ],
    );
    procs.set(&[]);
    t.poll(Some(&dir), &procs, &user_of, start + 2_000);
    assert_eq!(state(&t, &id), (Exited, note("Replaced by another Roblox client"), 100));
    std::fs::remove_dir_all(&dir).unwrap();
}

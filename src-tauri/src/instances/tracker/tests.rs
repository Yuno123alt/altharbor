use super::*;
use crate::model::InstanceState::*;

// The notes in English (tests run in English).
const WRONG_ACCOUNT: &str = "Signed in as another account";

#[test]
fn the_layout_preview_changes_nothing() {
    let t = Tracker::new();
    t.set_slots(vec![4], false);
    let (seen, _) = t.preview_slots(&[1, 2]);
    assert_eq!(seen, [1, 2], "nothing runs: slot 0 is free again and the batch follows the list");
    assert_eq!(*t.slots(), [4], "the real slots are untouched");
    t.reserve_slots(&[1, 2], true);
    assert_eq!(*t.slots(), seen, "a real batch gets what the preview showed");
}

#[test]
fn the_layout_preview_marks_only_started_clients_running() {
    let t = Tracker::new();
    t.reserve_slots(&[1, 2], true);
    let (seen, running) = t.preview_slots(&[3]);
    assert_eq!(seen, [1, 2, 3], "the batch still starting keeps its slots");
    assert!(running.is_empty(), "none of its accounts has a client yet");
}

#[test]
fn a_batch_keeps_its_slots_until_it_ends() {
    let t = Tracker::new();
    t.reserve_slots(&[1, 2, 3], true);
    assert_eq!(t.slot_of(9), (3, 4), "a launch during the batch goes after it, not into a pending slot");
    t.end_batch_slots();
    assert!(t.slots().is_empty(), "none of them started: their slots go");
    t.set_slots(vec![7, 8], true);
    assert_eq!((t.slot_of(8), t.fit_n.load(Ordering::Relaxed)), ((1, 2), 2), "Tile's order is the layout's");
}

#[test]
fn layout_slots_follow_the_list() {
    let none = |_| false;
    let mut s = Vec::new();
    reserve(&mut s, &[5, 3, 9], &none);
    assert_eq!(s, [5, 3, 9], "list order, not load order");
    // An account keeps its slot; a new one takes the lowest free (not live, not asked for) one.
    let live = |a| a == 5 || a == 9;
    reserve(&mut s, &[9, 7], &live);
    assert_eq!(s, [5, 7, 9]);
    // A live account is never displaced, and free slots at the end go.
    let only5 = |a| a == 5;
    reserve(&mut s, &[], &only5);
    assert_eq!(s, [5]);
    reserve(&mut s, &[], &none);
    assert!(s.is_empty(), "nothing running: no slots");
}
const CHALLENGED: &str = "Roblox wants a human check";
const UNEXPECTED: &str = "Closed unexpectedly";
const HUNG: &str = "Not responding";
const BTID: i64 = 5_550_001;
const USER: i64 = 261;

/// Fake processes: what `roblox()` lists and `start_time` finds (bootstrappers included),
/// and which of them don't respond.
struct Fake(Mutex<Vec<ProcInfo>>, Mutex<Vec<u32>>, Mutex<Vec<u32>>);

impl Fake {
    fn new(procs: &[(u32, u64)]) -> Fake {
        let f = Fake(Mutex::new(Vec::new()), Mutex::new(Vec::new()), Mutex::new(Vec::new()));
        f.set(procs);
        f
    }

    fn set(&self, procs: &[(u32, u64)]) {
        *self.0.lock().unwrap() = procs.iter().map(|&(pid, start_time)| ProcInfo { pid, start_time }).collect();
    }

    fn set_hung(&self, pids: &[u32]) {
        *self.1.lock().unwrap() = pids.to_vec();
    }

    fn set_unreadable(&self, pids: &[u32]) {
        *self.2.lock().unwrap() = pids.to_vec();
    }
}

impl Procs for Fake {
    fn start_time(&self, pid: u32) -> Option<u64> {
        self.0.lock().unwrap().iter().find(|p| p.pid == pid).map(|p| p.start_time)
    }

    fn roblox(&self) -> Vec<ProcInfo> {
        self.0.lock().unwrap().clone()
    }

    fn unreadable_client(&self, pid: u32) -> bool {
        self.2.lock().unwrap().contains(&pid)
    }

    fn hung(&self, pid: u32) -> bool {
        self.1.lock().unwrap().contains(&pid)
    }
}

fn now_ms() -> i64 {
    crate::commands::now_ms()
}

fn info(pid: u32, started_at: i64, via_bootstrapper: bool) -> LaunchInfo {
    LaunchInfo { account_id: 1, pid, browser_tracker_id: BTID, place_id: Some(1818), started_at, via_bootstrapper, warning: None, fps_cap: None, pid_start: None }
}

fn target() -> LaunchTarget {
    LaunchTarget::Place { place_id: 1818, launch_data: None }
}

#[test]
fn live_client_per_account() {
    let t = Tracker::new();
    let id = t.register(&info(900, now_ms(), false), target()).id;
    assert!(t.has_live_client(1) && !t.has_live_client(2));
    assert!(t.claim(1).is_none(), "a running account can't be claimed");
    let claim = t.claim(2).unwrap();
    assert!(t.claim(2).is_none(), "nor one being launched");
    drop(claim);
    assert!(t.claim(2).is_some());
    t.entries().iter_mut().find(|e| e.inst.id == id).unwrap().inst.state = Disconnected;
    assert!(!t.has_live_client(1) && t.claim(1).is_some());
}

#[test]
fn a_client_taken_over_is_timed_from_then() {
    let t = Tracker::new();
    let start = now_ms();
    t.register(&LaunchInfo { pid_start: Some(50), ..info(900, start, false) }, target());
    let mut entries = t.entries();
    let e = &mut entries[0];
    settle(e, start);
    let later = start + 100_000;
    adopt(e, ProcInfo { pid: 901, start_time: 60 }, &mut Vec::new());
    settle(e, later);
    assert!(e.runs_free(later + REBIND_MS - 1), "its whole load is free");
    assert!(!e.runs_free(later + REBIND_MS));
}

#[test]
fn playtime_counts_in_game_time_and_caps_gaps() {
    let mut p = Played::default();
    assert_eq!(p.step(None, 0, false), None, "not in a game: nothing");
    assert_eq!(p.step(Some(7), 1_000, false), None, "the first poll in a game only starts counting");
    assert_eq!(p.step(Some(7), 2_000, false), None);
    assert_eq!(p.step(Some(7), 3_000, true), Some((7, 2_000)), "a flush hands out what was counted");
    assert_eq!(p.step(Some(7), 3_603_000, false), None, "an hour asleep...");
    assert_eq!(p.step(Some(7), 3_604_000, true), Some((7, PLAY_GAP_MAX_MS + 1_000)), "...counts 5 s");
    assert_eq!(p.step(Some(7), 3_605_000, false), None);
    assert_eq!(p.step(Some(9), 3_606_000, false), Some((7, 1_000)), "a new place hands out the old one's");
    assert_eq!(p.step(Some(9), 3_607_000, false), None);
    assert_eq!(p.step(None, 3_608_000, false), Some((9, 1_000)), "leaving the game hands it out");
    assert_eq!(p.step(None, 3_609_000, true), None, "nothing left");
}

#[test]
fn loading_hung_and_full_quality_clients_run_free() {
    let t = Tracker::new();
    let start = now_ms();
    let a = t.register(&LaunchInfo { pid_start: Some(50), ..info(900, start, false) }, target()).id;
    let free = |now| t.free(&[], now);
    let set = |f: &dyn Fn(&mut Entry)| f(t.entries().iter_mut().find(|e| e.inst.id == a).unwrap());
    let settled = |now| set(&|e| _ = settle(e, now));
    assert!(free(start).is_empty(), "not seen by a poll yet");

    // A first load: free from the poll that sees it, for as long as a load may take.
    settled(start);
    assert_eq!(free(start + REBIND_MS - 1), std::slice::from_ref(&a));
    assert!(free(start + REBIND_MS).is_empty(), "stuck loading: limited again");

    // In a game: limited.
    set(&|e| e.facts.in_game = true);
    settled(start + 200_000);
    assert_eq!(t.get(&a).unwrap().state, InGame);
    assert!(free(start + 200_000).is_empty());

    // A teleport is timed from itself, not from the launch.
    let tp = start + 3_600_000;
    set(&|e| e.facts.teleporting = true);
    settled(tp);
    assert_eq!(t.get(&a).unwrap().state, Joining);
    assert_eq!(free(tp + TELEPORT_MS - 1), std::slice::from_ref(&a));
    assert!(free(tp + TELEPORT_MS).is_empty());
    settled(tp + TELEPORT_MS);
    assert_eq!(t.get(&a).unwrap().state, InGame, "the teleport gave up");
    assert!(free(tp + TELEPORT_MS).is_empty());

    // Not responding: free well before it counts as hung.
    let later = tp + 100_000;
    set(&|e| e.hung_polls = HANG_FREE_POLLS - 1);
    assert!(free(later).is_empty());
    set(&|e| e.hung_polls = HANG_FREE_POLLS);
    assert_eq!(free(later), std::slice::from_ref(&a));
    set(&|e| e.hung_polls = 0);

    assert_eq!(t.free(&[1], later), std::slice::from_ref(&a), "Full quality");
    assert!(t.free(&[2], later).is_empty(), "another account");
}

#[test]
fn only_running_clients_with_a_window_keep_the_pc_awake() {
    let t = Tracker::new();
    let now = now_ms();
    let a = t.register(&LaunchInfo { pid_start: Some(50), ..info(900, now, false) }, target()).id;
    t.register(&LaunchInfo { pid_start: Some(60), ..info(901, now, true) }, target());
    let set = |f: &dyn Fn(&mut Entry)| t.entries().iter_mut().filter(|e| e.inst.id == a).for_each(f);
    assert_eq!(t.awake_clients(now, &|_| true), 0, "starting: not yet");
    t.entries().iter_mut().for_each(|e| e.inst.state = InGame);
    assert_eq!(t.awake_clients(now, &|_| true), 1, "a bootstrapper isn't the client");
    assert_eq!(t.awake_clients(now, &|_| false), 0, "a leftover without a window");
    set(&|e| e.inst.state = Joining);
    assert_eq!(t.awake_clients(now, &|_| true), 1, "joining a game");
    set(&|e| e.inst.state = Disconnected);
    assert_eq!(t.awake_clients(now, &|_| true), 0, "disconnected, no reconnect under way");
    set(&|e| e.relaunching = Some(now));
    assert_eq!(t.awake_clients(now + 1_000, &|_| false), 1, "a reconnect under way");
    assert_eq!(t.awake_clients(now + RECONNECT_AWAKE_MS, &|_| false), 0, "a reconnect that takes long doesn't hold it");
    set(&|e| e.relaunching = None);
    set(&|e| e.inst.state = InGame);
    set(&|e| e.closing = true);
    assert_eq!(t.awake_clients(now, &|_| true), 0, "being closed");
    set(&|e| e.closing = false);
    set(&|e| e.alive = false);
    assert_eq!(t.awake_clients(now, &|_| true), 0, "its process is gone");
    set(&|e| e.alive = true);
    set(&|e| e.inst.state = Exited);
    assert_eq!(t.awake_clients(now, &|_| true), 0, "ended");
}

#[test]
fn each_client_is_handed_out_once_when_it_reaches_a_game() {
    let t = Tracker::new();
    let a = t.register(&LaunchInfo { pid_start: Some(50), ..info(900, now_ms(), false) }, target()).id;
    let b = t.register(&LaunchInfo { pid_start: Some(60), ..info(901, now_ms(), true) }, target()).id;
    assert_eq!(t.first_in_game(&|_| true), Vec::<u32>::new(), "still loading: left alone");
    t.entries().iter_mut().for_each(|e| e.inst.state = InGame);
    assert_eq!(t.first_in_game(&|_| false), Vec::<u32>::new(), "no window yet");
    assert_eq!(t.first_in_game(&|_| true), [900], "a bootstrapper isn't the client");
    assert_eq!(t.first_in_game(&|_| true), Vec::<u32>::new(), "once");
    t.entries().iter_mut().find(|e| e.inst.id == b).unwrap().adopted = true;
    assert_eq!(t.first_in_game(&|_| true), [901]);
    assert!(t.set_micro(&a, Some((320, 240))) && t.get(&a).unwrap().micro);
    assert_eq!(t.get(&a).unwrap().micro_size, Some((320, 240)));
    assert!(!t.set_micro("nope", Some((320, 240))));
}

fn temp_dir() -> PathBuf {
    let dir = std::env::temp_dir().join(format!("roalt-tracker-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn append(path: &Path, msgs: &[String]) {
    use std::io::Write;
    let mut f = std::fs::File::options().create(true).append(true).open(path).unwrap();
    for m in msgs {
        writeln!(f, "2026-10-19T09:08:03.437Z,0.437181,0a50,6,Info {m}").unwrap();
    }
}

fn btid_line(btid: i64) -> String {
    format!("[FLog::LogWin32BTId] LogWin32BTId, App, web launch, websiteBTId is {btid}")
}

fn join_lines(user: i64) -> Vec<String> {
    vec![
        "[FLog::Output] ! Joining game '0d6c3f4e-5b2a-4c1d-9e8f-7a6b5c4d3e2f' place 1818 at 10.9.2.90".into(),
        format!("[FLog::GameJoinLoadTime] Report game_join_loadtime: placeid:1818, join_time:0.68, userid:{user},"),
    ]
}

fn replicator() -> String {
    "[FLog::Network] Replicator created: 000000007A26CF00".into()
}

fn user_of(_: i64) -> Option<i64> {
    Some(USER)
}

fn state(t: &Tracker, id: &str) -> (InstanceState, Option<String>, u32) {
    let i = t.get(id).unwrap();
    (i.state, i.note, i.pid)
}

fn note(s: &str) -> Option<String> {
    Some(s.into())
}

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

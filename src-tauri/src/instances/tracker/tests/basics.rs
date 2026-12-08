//! Layout previews, slots and playtime.

use super::*;

// The notes in English (tests run in English).
pub(super) const WRONG_ACCOUNT: &str = "Signed in as another account";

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
pub(super) const CHALLENGED: &str = "Roblox wants a human check";
pub(super) const UNEXPECTED: &str = "Closed unexpectedly";
pub(super) const HUNG: &str = "Not responding";
pub(super) const BTID: i64 = 5_550_001;
pub(super) const USER: i64 = 261;

/// Fake processes: what `roblox()` lists and `start_time` finds (bootstrappers included),
/// and which of them don't respond.
pub(super) struct Fake(Mutex<Vec<ProcInfo>>, Mutex<Vec<u32>>, Mutex<Vec<u32>>);

impl Fake {
    pub(super) fn new(procs: &[(u32, u64)]) -> Fake {
        let f = Fake(Mutex::new(Vec::new()), Mutex::new(Vec::new()), Mutex::new(Vec::new()));
        f.set(procs);
        f
    }

    pub(super) fn set(&self, procs: &[(u32, u64)]) {
        *self.0.lock().unwrap() = procs.iter().map(|&(pid, start_time)| ProcInfo { pid, start_time }).collect();
    }

    pub(super) fn set_hung(&self, pids: &[u32]) {
        *self.1.lock().unwrap() = pids.to_vec();
    }

    pub(super) fn set_unreadable(&self, pids: &[u32]) {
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

pub(super) fn now_ms() -> i64 {
    crate::commands::now_ms()
}

pub(super) fn info(pid: u32, started_at: i64, via_bootstrapper: bool) -> LaunchInfo {
    LaunchInfo { account_id: 1, pid, browser_tracker_id: BTID, place_id: Some(1818), started_at, via_bootstrapper, warning: None, fps_cap: None, pid_start: None }
}

pub(super) fn target() -> LaunchTarget {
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

pub(super) fn temp_dir() -> PathBuf {
    let dir = std::env::temp_dir().join(format!("roalt-tracker-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

pub(super) fn append(path: &Path, msgs: &[String]) {
    use std::io::Write;
    let mut f = std::fs::File::options().create(true).append(true).open(path).unwrap();
    for m in msgs {
        writeln!(f, "2026-10-19T09:08:03.437Z,0.437181,0a50,6,Info {m}").unwrap();
    }
}

pub(super) fn btid_line(btid: i64) -> String {
    format!("[FLog::LogWin32BTId] LogWin32BTId, App, web launch, websiteBTId is {btid}")
}

pub(super) fn join_lines(user: i64) -> Vec<String> {
    vec![
        "[FLog::Output] ! Joining game '0d6c3f4e-5b2a-4c1d-9e8f-7a6b5c4d3e2f' place 1818 at 10.9.2.90".into(),
        format!("[FLog::GameJoinLoadTime] Report game_join_loadtime: placeid:1818, join_time:0.68, userid:{user},"),
    ]
}

pub(super) fn replicator() -> String {
    "[FLog::Network] Replicator created: 000000007A26CF00".into()
}

pub(super) fn user_of(_: i64) -> Option<i64> {
    Some(USER)
}

pub(super) fn state(t: &Tracker, id: &str) -> (InstanceState, Option<String>, u32) {
    let i = t.get(id).unwrap();
    (i.state, i.note, i.pid)
}

pub(super) fn note(s: &str) -> Option<String> {
    Some(s.into())
}

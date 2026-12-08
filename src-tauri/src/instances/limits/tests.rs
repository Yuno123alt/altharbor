use std::os::windows::process::CommandExt;
use std::process::{Child, Command, Stdio};

use windows::Win32::Foundation::E_INVALIDARG;
use windows::Win32::System::Threading::GetProcessInformation;

use super::*;
use crate::instances::process::start_time;

/// A harmless process to limit, with its pid and start time.
fn ping() -> (Child, u32, u64) {
    let root = std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into());
    let child = Command::new(std::path::Path::new(&root).join(r"System32\PING.EXE"))
        .args(["-n", "30", "127.0.0.1"])
        .stdout(Stdio::null())
        .creation_flags(0x0800_0000)
        .spawn()
        .unwrap();
    let (pid, t0) = (child.id(), start_time(child.id()).unwrap());
    (child, pid, t0)
}

#[test]
fn caps_and_frees_a_process() {
    let (mut child, pid, t0) = ping();
    let l = Limiter::new();
    let capped = Limits { cpu_cap: Some(15), eco: true, ..Limits::default() };
    l.apply("i", pid, t0, capped).unwrap();
    l.apply("i", pid, t0, Limits { cpu_cap: Some(50), ..Limits::default() }).unwrap(); // same job, new rate
    // One core, then every core again; trimmed now, and on a schedule from then on.
    l.apply("i", pid, t0, Limits { affinity: Some(1), trim_every_min: Some(5), ..Limits::default() }).unwrap();
    assert_eq!(affinity(pid), 1);
    trim(pid, t0).unwrap();
    assert!(trim(pid, t0 - 10).is_err(), "a reused pid must not be trimmed");
    l.apply("i", pid, t0, Limits::default()).unwrap();
    assert_eq!(affinity(pid), system(), "back to every core");
    if system().count_ones() < 64 {
        assert!(set_affinity(pid, t0, Some(1 << 63)).is_err(), "only cores that don't exist");
    }
    assert!(l.apply("j", pid, t0 - 10, capped).is_err(), "a reused pid must not be limited");
    l.sync(&[]);
    assert!(l.applied.lock().unwrap().is_empty());
    l.apply("i", pid, t0, Limits { cpu_cap: Some(15), eco: true, affinity: Some(1), ..Limits::default() }).unwrap();
    l.release_all();
    assert_eq!(affinity(pid), system(), "every core again at exit");
    assert!(l.applied.lock().unwrap().is_empty());
    child.kill().unwrap();
    child.wait().unwrap();
}

/// Audit 2026-11-16: (1) an entry dropped while its process still ran kept its limits on,
/// with nothing left that knew to take them off; (2) a poll or a limits change racing the
/// exit could put limits back after `release_all` had taken them off.
#[test]
fn audit_limits_come_off_when_an_entry_is_dropped_and_stay_off_after_release() {
    let (mut child, pid, t0) = ping();
    let l = Limiter::new();
    let pinned = Limits { eco: true, affinity: Some(1), ..Limits::default() };
    l.apply("i", pid, t0, pinned).unwrap();
    assert_eq!(affinity(pid), 1, "positive control: the limit was on");
    l.sync(&[]);
    assert_eq!(affinity(pid), system(), "no longer listed, still running: every core again");
    l.apply("i", pid, t0, pinned).unwrap();
    l.release_all();
    assert_eq!(affinity(pid), system());
    l.apply("i", pid, t0, pinned).unwrap();
    assert_eq!(affinity(pid), system(), "nothing is put back once AltHarbor is exiting");
    assert!(l.applied.lock().unwrap().is_empty());
    // Another limiter (another test) is not silenced by this one's exit.
    let other = Limiter::new();
    other.apply("i", pid, t0, pinned).unwrap();
    assert_eq!(affinity(pid), 1);
    other.release_all();
    child.kill().unwrap();
    child.wait().unwrap();
}

fn system() -> u64 {
    let (mut own, mut system) = (0usize, 0usize);
    // SAFETY: the pseudo handle of this process; the out pointers are locals.
    unsafe { GetProcessAffinityMask(windows::Win32::System::Threading::GetCurrentProcess(), &mut own, &mut system) }.unwrap();
    system as u64
}

fn affinity(pid: u32) -> u64 {
    let h = open(pid, PROCESS_QUERY_LIMITED_INFORMATION).unwrap();
    let (mut own, mut system) = (0usize, 0usize);
    // SAFETY: `h` is live with PROCESS_QUERY_LIMITED_INFORMATION; the out pointers are locals.
    unsafe { GetProcessAffinityMask(*h, &mut own, &mut system) }.unwrap();
    own as u64
}

/// The process's power throttling masks, as Windows has them: (control, state). None where
/// Windows can't read them back (before Windows 11), though it still sets them.
fn throttling(pid: u32) -> Option<(u32, u32)> {
    let h = open(pid, PROCESS_QUERY_LIMITED_INFORMATION).unwrap();
    let mut s = PROCESS_POWER_THROTTLING_STATE { Version: PROCESS_POWER_THROTTLING_CURRENT_VERSION, ControlMask: 0, StateMask: 0 };
    // SAFETY: `h` is live with that right; `s` is a local of the size passed.
    match unsafe { GetProcessInformation(*h, ProcessPowerThrottling, (&raw mut s).cast(), size_of::<PROCESS_POWER_THROTTLING_STATE>() as u32) } {
        Err(e) if e.code() == E_INVALIDARG => None,
        r => {
            r.unwrap();
            Some((s.ControlMask, s.StateMask))
        }
    }
}

#[test]
fn efficiency_mode_holds_and_goes_back_to_the_system() {
    let (mut child, pid, t0) = ping();
    set_eco(pid, t0, true).unwrap();
    let both = PROCESS_POWER_THROTTLING_EXECUTION_SPEED | PROCESS_POWER_THROTTLING_IGNORE_TIMER_RESOLUTION;
    if let Some(masks) = throttling(pid) {
        assert_eq!(masks, (both, both));
    }
    set_eco(pid, t0, false).unwrap();
    if let Some(masks) = throttling(pid) {
        assert_eq!(masks, (0, 0));
    }
    child.kill().unwrap();
    child.wait().unwrap();
}

#[test]
fn a_followed_client_gets_its_efficiency_mode_and_cores_back() {
    let (mut child, pid, t0) = ping();
    // What a AltHarbor that was killed leaves behind: it never told this one.
    Limiter::new().apply("i", pid, t0, Limits { eco: true, affinity: Some(1), ..Limits::default() }).unwrap();
    reset_followed(pid, t0);
    if let Some(masks) = throttling(pid) {
        assert_eq!(masks, (0, 0));
    }
    assert_eq!(affinity(pid), system());
    child.kill().unwrap();
    child.wait().unwrap();
}

#[test]
fn a_client_back_from_the_front_keeps_its_trim_schedule() {
    let now = Instant::now();
    assert_eq!(next_trim(now, None, Some(15)), now + FIRST_TRIM, "never trimmed");
    let an_hour_ago = now.checked_sub(Duration::from_secs(3600)).unwrap();
    assert_eq!(next_trim(now, Some(an_hour_ago), Some(15)), now + FIRST_TRIM, "overdue, but it settles first");
    assert_eq!(next_trim(now, Some(now), Some(15)), now + Duration::from_secs(15 * 60), "trimmed just now");
    assert_eq!(next_trim(now, Some(now), None), now + FIRST_TRIM);
}

#[test]
fn one_trim_per_sync_and_the_first_after_settling() {
    let l = Limiter::new();
    let every = |m| Limits { trim_every_min: Some(m), ..Limits::default() };
    let now = Instant::now();
    {
        let mut map = l.applied.lock().unwrap();
        for (id, pid, limits) in [("a", 1, every(15)), ("b", 2, every(15)), ("off", 3, every(0)), ("none", 4, Limits::default())] {
            map.insert(id.to_owned(), Applied { limits, next_trim: now, ..Applied::new(pid, 1) });
        }
    }
    let first = l.due_trim(now).unwrap().0;
    let second = l.due_trim(now).unwrap().0;
    assert!(first != second && first <= 2 && second <= 2, "one each, one a call");
    assert_eq!(l.due_trim(now), None, "not again until its interval has passed");
    assert!(l.due_trim(now + Duration::from_secs(15 * 60)).is_some());

    // Its interval being set (a client settling) puts the first trim off.
    let (mut child, pid, t0) = ping();
    let l = Limiter::new();
    l.apply("i", pid, t0, every(1)).unwrap();
    let now = Instant::now();
    assert_eq!(l.due_trim(now), None);
    assert_eq!(l.due_trim(now + FIRST_TRIM), Some((pid, t0)));
    child.kill().unwrap();
    child.wait().unwrap();
}

#[test]
fn memory_growth_trims_between_the_scheduled_ones() {
    const MB: u64 = 1024 * 1024;
    assert!(!grew(300 * MB, 200 * MB), "under 150 MB");
    assert!(grew(351 * MB, 200 * MB));
    assert!(!grew(1200 * MB, 1000 * MB), "under a quarter");
    assert!(grew(1251 * MB, 1000 * MB));

    let l = Limiter::new();
    let start = Instant::now();
    let every = Limits { trim_every_min: Some(15), ..Limits::default() };
    l.applied.lock().unwrap().insert("a".to_owned(), Applied { limits: every, next_trim: start + Duration::from_secs(3600), ..Applied::new(1, 1) });
    let at = |s: u64| start + Duration::from_secs(s);
    let busy = |_: &str, _: u32| false;
    let grown = |s: u64, mb: u64| l.grown_trim(at(s), busy, |_, _| Some(mb * MB));
    // Settles at `mb`: two readings a minute apart. The next look is 70 s after `s`.
    let settle = |s: u64, mb: u64| {
        assert_eq!(grown(s, mb), None);
        assert_eq!(grown(s + 60, mb), None);
        assert_eq!(l.applied.lock().unwrap()["a"].baseline, Some(mb * MB));
    };

    assert_eq!(grown(0, 900), None, "never trimmed yet: the schedule goes first");
    l.applied.lock().unwrap().get_mut("a").unwrap().trimmed(at(0), 15);
    assert_eq!(l.grown_trim(at(30), busy, |_, _| panic!("read while it gets its memory back")), None);

    // Still faulting back in: never settles, so nothing reads as growth.
    for (s, mb) in [(60, 100), (70, 200), (80, 300), (90, 400), (100, 500), (110, 600), (120, 700)] {
        assert_eq!(grown(s, mb), None);
    }
    assert_eq!(l.applied.lock().unwrap()["a"].baseline, None);

    settle(130, 700);
    assert_eq!(l.grown_trim(at(195), busy, |_, _| panic!("read before the next look")), None);
    assert_eq!(grown(200, 850), None, "under a quarter");
    assert_eq!(grown(210, 850), None);
    // Far lower without a trim of AltHarbor's: the user's, or Windows'. It must settle again.
    assert_eq!(grown(220, 50), None);
    assert_eq!(l.applied.lock().unwrap()["a"].baseline, None);
    assert_eq!(grown(230, 900), None, "not growth");

    settle(240, 700);
    assert_eq!(grown(310, 1000), Some((1, 1)), "grown, 2 min after the last");
    assert_eq!(l.applied.lock().unwrap()["a"].gap, Duration::from_secs(240));

    // Coming back at once: each trim for growth waits twice as long, up to the interval.
    settle(370, 700);
    assert_eq!(grown(440, 1000), None, "4 min, not 2");
    assert!(l.applied.lock().unwrap()["a"].regrew);
    assert_eq!(grown(550, 1000), Some((1, 1)));
    assert_eq!(l.applied.lock().unwrap()["a"].gap, Duration::from_secs(480));
    assert_eq!(l.applied.lock().unwrap()["a"].next_trim, at(550 + 15 * 60), "the schedule starts over");
    assert!(!l.applied.lock().unwrap()["a"].regrew);

    // The schedule running out while it keeps growing: the wait holds.
    settle(610, 700);
    assert_eq!(grown(680, 1000), None);
    assert_eq!(l.due_trim(at(1450)), Some((1, 1)));
    assert_eq!(l.applied.lock().unwrap()["a"].gap, Duration::from_secs(480));
    // Quiet for a whole interval: short again.
    assert_eq!(l.due_trim(at(2350)), Some((1, 1)));
    assert_eq!(l.applied.lock().unwrap()["a"].gap, TRIM_GAP);

    // In use: not read, and what it took meanwhile doesn't count when it leaves.
    settle(2410, 700);
    assert_eq!(l.grown_trim(at(2480), |_, _| true, |_, _| panic!("free")), None);
    assert_eq!(l.applied.lock().unwrap()["a"].baseline, None);
    assert_eq!(l.grown_trim(at(2490), busy, |_, _| panic!("settling after the front")), None);

    // No trim set: not read at all.
    l.applied.lock().unwrap().get_mut("a").unwrap().limits.trim_every_min = None;
    assert_eq!(l.grown_trim(at(9000), busy, |_, _| panic!("no trim set")), None);
}

#[test]
fn a_refused_cap_keeps_the_other_limits_and_the_pin() {
    let (mut child, pid, t0) = ping();
    let l = Limiter::new();
    // A rate Windows refuses, standing in for one refused under RDS.
    let bad = Limits { cpu_cap: Some(0), affinity: Some(1), trim_every_min: Some(5), eco: true };
    assert!(l.apply("i", pid, t0, bad).is_err());
    assert_eq!(l.uncapped(), ["i"]);
    assert_eq!(affinity(pid), 1, "cores set all the same");
    {
        let map = l.applied.lock().unwrap();
        let a = &map["i"];
        assert!(a.limits.eco && a.limits.cpu_cap.is_none() && a.limits.trim_every_min == Some(5));
    }
    // No cap wanted any more clears it.
    l.apply("i", pid, t0, Limits { cpu_cap: None, ..bad }).unwrap();
    assert!(l.uncapped().is_empty());
    assert!(l.apply("i", pid, t0, bad).is_err());
    // So does a cap that works.
    l.apply("i", pid, t0, Limits { cpu_cap: Some(50), ..bad }).unwrap();
    assert!(l.uncapped().is_empty());
    child.kill().unwrap();
    child.wait().unwrap();
}

#[test]
fn affinity_masks_are_clamped() {
    assert_eq!(clamp_affinity(0b1111, 0b0011), Some(0b0011));
    assert_eq!(clamp_affinity(0b1100, 0b0011), None, "no such core");
    assert_eq!(clamp_affinity(0, u64::MAX), None);
    assert_eq!(clamp_affinity(u64::MAX, u64::MAX), Some(u64::MAX));
}

#[test]
fn auto_spread_shares_cores_round_robin() {
    assert_eq!(spread(0, 2, 8), Some(0b0101_0101));
    assert_eq!(spread(1, 2, 8), Some(0b1010_1010));
    assert_eq!(spread(0, 3, 6), Some(0b00_1001));
    // Too few cores for two each: not pinned.
    assert_eq!((spread(2, 3, 4), spread(0, 3, 5), spread(4, 6, 4), spread(0, u32::MAX, 8)), (None, None, None, None));
    assert_eq!(spread(1, 32, 200), Some(0b10 | 1 << 33), "at most 64 cores");
    assert_eq!(spread(1, 33, 200), None);
    // Every core is used, none twice.
    let all: Vec<u64> = (0..3).map(|i| spread(i, 3, 12).unwrap()).collect();
    assert_eq!(all.iter().fold(0, |m, s| m | s), 0xFFF);
    assert_eq!(all.iter().map(|s| s.count_ones()).sum::<u32>(), 12);
    // The pin of a client whose cap failed: one core each, wrapping, with more clients than cores.
    assert_eq!(pin(2, 3, 4), 0b0100);
    assert_eq!(pin(0, 3, 4), 0b1001);
    assert_eq!((pin(0, 6, 4), pin(4, 6, 4), pin(5, 6, 4)), (1, 1, 2));
    assert_eq!(pin(63, 100, 200), 1 << 63, "at most 64 cores");
}

#[test]
fn a_failed_trim_comes_again_soon() {
    let limiter = Limiter::new();
    let mut a = Applied::new(7, 9);
    a.limits.trim_every_min = Some(60);
    let now = Instant::now();
    a.next_trim = now;
    limiter.applied.lock().unwrap().insert("i".into(), a);
    assert_eq!(limiter.due_trim(now), Some((7, 9)));
    assert_eq!(limiter.due_trim(now + TRIM_RETRY), None, "the next is an interval away");
    limiter.trim_failed(7, 9, now);
    assert_eq!(limiter.due_trim(now + TRIM_RETRY), Some((7, 9)), "sooner after a failure");
}

#[test]
fn a_trim_is_followed_until_its_last_measurement() {
    let limiter = Limiter::new();
    let at = Instant::now();
    limiter.follows.lock().unwrap().push(TrimFollow { why: "test", pid: 1, t0: 2, at, done: 0 });
    let r = super::super::metrics::Reading { cpu: 0, memory: 2 << 20, working_set: 3 << 20, private: 5 << 20, read: 0, write: 0 };
    assert_eq!(memory_line(&r), "working set 3 MB, private working set 2 MB, commit 5 MB");
    let left = || limiter.follows.lock().unwrap().first().map(|f| f.done);
    limiter.follow_trims(at + Duration::from_secs(9), |_, _| Some(r));
    assert_eq!(left(), Some(0), "not yet");
    for (secs, done) in [(10, Some(1)), (60, Some(2)), (300, None)] {
        limiter.follow_trims(at + Duration::from_secs(secs), |_, _| Some(r));
        assert_eq!(left(), done, "at {secs} s");
    }
    // A client gone ends it.
    limiter.follows.lock().unwrap().push(TrimFollow { why: "test", pid: 1, t0: 2, at, done: 0 });
    limiter.follow_trims(at + Duration::from_secs(10), |_, _| None);
    assert_eq!(left(), None);
}

#[test]
fn the_fair_cap_divides_the_budget_above_a_floor() {
    assert_eq!(fair_cap(1, 8), 75);
    assert_eq!(fair_cap(3, 8), 25);
    assert_eq!(fair_cap(10, 8), 7);
    assert_eq!(fair_cap(50, 8), 4, "at least a quarter of a core: 3 % of 8 would be less");
    assert_eq!(fair_cap(50, 16), 2);
    assert_eq!(fair_cap(500, 64), 1, "never 0: Windows has no such rate");
    assert_eq!((fair_cap(0, 1), fair_cap(200, 1)), (75, 25));
}

#[test]
fn adaptive_limits_background_clients_and_manual_ones_win() {
    let bg = Limits { cpu_cap: Some(25), eco: true, ..Limits::default() };
    let mut v = Settings { adaptive: crate::model::Adaptive { enabled: true, background: bg }, ..Settings::default() };
    let none = Limits::default();
    let mine = Limits { cpu_cap: Some(50), ..Limits::default() };
    assert_eq!(effective(none, false, &v, None, None), bg, "in the background");
    assert_eq!(effective(none, true, &v, None, None), none, "in front: lifted");
    // A limit set on the client wins for that limit only: the rest stay the background's.
    assert_eq!(effective(mine, false, &v, None, None), Limits { cpu_cap: Some(50), eco: true, ..Limits::default() });
    let cores = Limits { affinity: Some(0b11), ..Limits::default() };
    assert_eq!(effective(cores, false, &v, None, None), Limits { cpu_cap: Some(25), eco: true, affinity: Some(0b11), ..Limits::default() });
    v.adaptive.enabled = false;
    assert_eq!(effective(mine, false, &v, None, None), mine, "adaptive off");
    assert_eq!(effective(none, false, &v, None, None), none, "off");

    // Defaults fill what the client's own limits leave open.
    v.trim_every_min = 15;
    let filled = effective(none, false, &v, Some(0b11), None);
    assert_eq!((filled.trim_every_min, filled.affinity), (Some(15), Some(0b11)));
    let own = Limits { trim_every_min: Some(0), affinity: Some(0b100), ..Limits::default() };
    assert_eq!(effective(own, false, &v, Some(0b11), None), own, "its own trim (off) and cores");

    // A free client gets none of the defaults, and keeps what the user set for it.
    assert_eq!(effective(none, true, &v, Some(0b11), Some(5)), none);
    assert_eq!(effective(mine, true, &v, Some(0b11), Some(5)), mine);

    // The fair cap: alone, tightening the adaptive manager's, never a client's own.
    assert_eq!(effective(none, false, &v, None, Some(5)).cpu_cap, Some(5));
    assert_eq!(effective(mine, false, &v, None, Some(5)).cpu_cap, Some(50));
    v.adaptive.enabled = true;
    assert_eq!(effective(none, false, &v, None, Some(5)).cpu_cap, Some(5));
    assert_eq!(effective(none, false, &v, None, Some(60)).cpu_cap, Some(25));

    // plan: the foreground pid is lifted; auto-spread only with several clients.
    v.auto_spread = true;
    let c = |id: &str, pid| (id.to_owned(), pid, 1, none);
    let p = plan(&[c("a", 10), c("b", 20)], &v, Some(20), 4, &[], &[], &[]);
    assert_eq!(p[0].3, Limits { trim_every_min: Some(15), affinity: Some(0b0101), ..bg });
    assert_eq!(p[1].3, none);
    assert_eq!(plan(&[c("a", 10)], &v, None, 4, &[], &[], &[])[0].3.affinity, None);

    // Loading, hung and Full quality clients are lifted the same way, the fair cap too.
    v.fair_cap = true;
    let p = plan(&[c("a", 10), c("b", 20), c("c", 30)], &v, None, 6, &[], &["b".to_owned()], &[]);
    assert_eq!(p[0].3.cpu_cap, Some(25));
    assert_eq!(p[1].3, none);
    v.fair_cap = false;

    // Too few cores for two each: no pin, unless the CPU cap failed and it is all that's left.
    let three = [c("a", 10), c("b", 20), c("c", 30)];
    assert_eq!(plan(&three, &v, None, 4, &[], &[], &[])[0].3.affinity, None);
    assert_eq!(plan(&three, &v, None, 4, &[], &[], &["a".to_owned()])[0].3.affinity, Some(0b1001));

    // The memory throttle tightens the cap of the clients it holds, the one in front too.
    v.mem_throttle = crate::model::MemThrottle { mb: 4_096, cpu_cap: 10 };
    let held = ["b".to_owned()];
    let p = plan(&[c("a", 10), c("b", 20)], &v, Some(20), 4, &held, &[], &[]);
    assert_eq!((p[0].3.cpu_cap, p[1].3.cpu_cap), (Some(25), Some(10)));
    let tight = Limits { cpu_cap: Some(5), ..none };
    assert_eq!(plan(&[("b".to_owned(), 20, 1, tight)], &v, None, 4, &held, &[], &[])[0].3.cpu_cap, Some(5), "its own tighter cap");
    v.mem_throttle.mb = 0;
    assert_eq!(plan(&[c("b", 20)], &v, Some(20), 4, &held, &[], &[])[0].3.cpu_cap, None, "off");
}

#[test]
fn throttle_cap_only_tightens() {
    assert_eq!((throttle_cap(None, 10), throttle_cap(Some(50), 10), throttle_cap(Some(5), 10)), (10, 10, 5));
}

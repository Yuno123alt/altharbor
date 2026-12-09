#[test]
fn a_pause_note_shows_only_while_paused_and_keeps_the_earlier_note() {
    let (mut note, mut before) = (Some("earlier".to_string()), None);
    super::pause_note(&mut note, &mut before, Some("paused A".into()));
    assert_eq!(note.as_deref(), Some("paused A"));
    super::pause_note(&mut note, &mut before, Some("paused B".into()));
    assert_eq!(note.as_deref(), Some("paused B"), "a later pause replaces the first");
    super::pause_note(&mut note, &mut before, None);
    assert_eq!(note.as_deref(), Some("earlier"), "back to the note before the pause");
    super::pause_note(&mut note, &mut before, None);
    assert_eq!(note.as_deref(), Some("earlier"), "no pause: nothing changes");
    let (mut none, mut b2) = (None, None);
    super::pause_note(&mut none, &mut b2, Some("p".into()));
    super::pause_note(&mut none, &mut b2, None);
    assert_eq!(none, None);
}

use super::*;

// The notes in English (tests run in English).
const WRONG_ACCOUNT: &str = "Signed in as another account";
const CHALLENGED: &str = "Roblox wants a human check";

fn guid(n: u8) -> String {
    format!("aaaaaaaa-0000-4000-8000-0000000000{n:02}")
}

fn server(id: &str, playing: i32, max_players: i32) -> GameServer {
    GameServer { id: id.into(), playing, max_players, fps: None, ping: None, friend_count: None }
}

fn instance(state: InstanceState, note: Option<&str>) -> Instance {
    Instance {
        id: "i1".into(),
        account_id: 1,
        pid: 100,
        state,
        target: LaunchTarget::Place { place_id: 1818, launch_data: None },
        place_id: Some(1818),
        job_id: None,
        started_at: 0,
        ended_at: None,
        via_bootstrapper: false,
        note: note.map(Into::into),
        rejoins: 0,
        limits: Default::default(),
        anti_afk: true,
        afk_at: None,
        throttled: false,
        micro: false,
        fps_cap: None,
        relaunching: false,
        relaunch_problem: None,
        relaunch_waiting: false,
        sign_in_problem: false,
        micro_size: None,
        applied_limits: Default::default(),
    }
}

fn accounts(ids: &[i64]) -> Vec<Account> {
    ids.iter().map(|&id| Account { id, user_id: id * 1_000, name: format!("A{id}"), allow_disconnect: false }).collect()
}

fn item(stage: BulkStage, started: bool) -> BulkItem {
    BulkItem { account_id: 1, user_id: 1, stage, instance_id: started.then(|| "i1".into()) }
}

fn failed(message: &str) -> BulkStage {
    BulkStage::Failed { message: message.into() }
}

#[test]
fn choose_server_prefers_the_fullest_with_a_spare_seat() {
    let (a, b, c, d) = (guid(1), guid(2), guid(3), guid(4));
    // n = 3: b (33/35) doesn't fit; d (32/35) fits exactly; a (30/35) and c (20/35) have a spare seat.
    let list = [server(&c, 20, 35), server(&b, 33, 35), server(&d, 32, 35), server(&a, 30, 35)];
    assert_eq!(choose_server(&list, 3), Some(a.clone()));
    // No spare seat anywhere: the fullest exact fit.
    let exact = [server(&b, 33, 35), server(&d, 32, 35), server(&c, 31, 34)];
    assert_eq!(choose_server(&exact, 3), Some(d.clone()));
    // Nothing fits.
    assert_eq!(choose_server(&[server(&b, 33, 35), server(&a, 35, 35)], 3), None);
    assert_eq!(choose_server(&[], 1), None);
    // Duplicates (pages repeat servers) change nothing.
    assert_eq!(choose_server(&[server(&a, 30, 35), server(&c, 20, 35), server(&a, 30, 35)], 3), Some(a.clone()));
}

#[test]
fn smallest_other_skips_the_current_and_full_ones() {
    let (a, b, c, d) = (guid(1), guid(2), guid(3), guid(4));
    // a is the current one (emptiest), b is full, "x" isn't a GUID: c (5) beats d (12).
    let list = [server(&d, 12, 20), server(&a, 1, 20), server(&b, 20, 20), server("x", 0, 20), server(&c, 5, 20)];
    assert_eq!(smallest_other(&list, &a), Some(c.clone()));
    assert_eq!(smallest_other(&list, &a.to_uppercase()), Some(c), "job ids compare without case");
    assert_eq!(smallest_other(&[server(&a, 1, 20), server(&b, 20, 20)], &a), None);
    assert_eq!(smallest_other(&[], &a), None);
}

#[test]
fn spread_servers_hands_out_each_server_with_room_once() {
    let (a, b, c, d) = (guid(1), guid(2), guid(3), guid(4));
    let list = [
        server(&a, 10, 20),
        server(&b, 19, 20), // room for one, no spare seat
        server(&c, 0, 8),
        server(&a, 10, 20), // pages repeat servers
        server("not-a-guid", 1, 20),
        server(&guid(5), -1, 20),
        server(&d, 18, 20),
    ];
    let kept = [a.clone(), c.clone(), d.clone()];
    assert_eq!(spread_servers(&list, false), kept, "list order kept (Closest)");
    let mut shuffled: Vec<String> = spread_servers(&list, true).into();
    shuffled.sort();
    assert_eq!(shuffled, kept, "shuffled, the same servers");
    assert!(spread_servers(&[], true).is_empty());
}

#[test]
fn spread_list_orders_by_player_count() {
    let (a, b, c, d) = (guid(1), guid(2), guid(3), guid(4));
    // Out of order, as a refused sort's fallback page would be; d (19/20) has no spare seat.
    let list = vec![server(&b, 10, 20), server(&a, 2, 20), server(&d, 19, 20), server(&c, 15, 20)];
    assert_eq!(spread_list(list.clone(), SameServer::MostEmpty), [a.clone(), b.clone(), c.clone()]);
    assert_eq!(spread_list(list.clone(), SameServer::MostFull), [c.clone(), b.clone(), a.clone()]);
    assert_eq!(spread_list(list, SameServer::Closest), [b, a, c], "Closest keeps the list's order");
}

#[test]
fn own_server_is_one_this_user_owns_and_can_join() {
    let ps = |owner: Option<i64>, code: Option<&str>| PrivateServer {
        vip_server_id: 1,
        name: "S".into(),
        owner_id: owner,
        owner_name: None,
        playing: 0,
        max_players: 10,
        job_id: None,
        access_code: code.map(Into::into),
    };
    let list = [ps(Some(7), Some("friend")), ps(Some(5), None), ps(Some(5), Some("mine")), ps(Some(5), Some("second"))];
    assert_eq!(own_server(&list, 5), Some("mine".into()));
    assert_eq!(own_server(&list, 9), None);
    assert_eq!(own_server(&[ps(None, Some("x"))], 5), None);
}

#[test]
fn choose_server_skips_ids_that_are_not_guids() {
    let bad = ["not-a-guid", "", "aaaaaaaa-0000-4000-8000-00000000001", "aaaaaaaa_0000_4000_8000_000000000001"];
    let mut list: Vec<GameServer> = bad.iter().map(|id| server(id, 30, 35)).collect();
    assert_eq!(choose_server(&list, 2), None);
    list.push(server(&guid(9), 5, 35));
    assert_eq!(choose_server(&list, 2), Some(guid(9)));
    // A negative player count is nonsense, not room.
    assert_eq!(choose_server(&[server(&guid(1), -5, 10)], 2), None);
}

#[test]
fn jitter_stays_within_a_second_of_the_clamped_delay() {
    for _ in 0..500 {
        let ms = |d| jittered(d).as_millis();
        assert!((5_000..=7_000).contains(&ms(6_000)));
        assert!((1_000..=3_000).contains(&ms(0)));
        assert!((1_000..=3_000).contains(&ms(2_000)));
        assert!((59_000..=61_000).contains(&ms(u32::MAX)));
    }
    let spread: std::collections::HashSet<u128> = (0..50).map(|_| jittered(6_000).as_millis()).collect();
    assert!(spread.len() > 1, "jitter is random");
}

#[test]
fn a_refusal_slows_every_launch_for_a_while() {
    let b = Bulk::new();
    let now = Instant::now();
    assert_eq!(b.launch_gap(6_000, now), Duration::from_secs(5), "as ever, less the jitter");
    assert_eq!(b.launch_gap(0, now), Duration::ZERO);
    b.refused();
    let now = Instant::now();
    assert_eq!(b.launch_gap(6_000, now), Duration::from_secs(11));
    b.refused();
    assert_eq!(b.launch_gap(6_000, now), Duration::from_secs(23));
    for _ in 0..30 {
        b.refused();
    }
    assert_eq!(b.launch_gap(6_000, now), Duration::from_secs(59), "never past the longest delay");
    assert_eq!(b.launch_gap(6_000, now + REFUSAL_LASTS + Duration::from_secs(1)), Duration::from_secs(5), "forgotten in time");
    b.got_through();
    assert_eq!(b.launch_gap(6_000, Instant::now()), Duration::from_secs(5), "over once a client gets through");
}

#[test]
fn refusals_slow_the_batch_and_two_in_a_row_stop_it() {
    let mut pace = Pace::default();
    assert_eq!(pace.delay(6_000), 6_000);
    assert!(!pace.refused(), "tried once more");
    assert_eq!(pace.delay(6_000), 12_000);
    pace.got_through();
    assert!(!pace.refused(), "another account, after one got through");
    assert_eq!(pace.delay(6_000), 24_000, "still slower");
    assert!(pace.refused(), "twice in a row");
}

#[test]
fn a_refused_client_fails_its_item_without_stopping_the_batch() {
    let a = accounts(&[1]).remove(0);
    let mut it = item(BulkStage::Joining, true);
    assert_eq!(mirror_item(&mut it, &instance(InstanceState::Joining, Some("Roblox refused the sign-in (error 403)")), &a), None);
    assert_eq!(it.stage, failed("Roblox refused the sign-in (error 403)"));
}

#[test]
fn stages_mirror_the_instance() {
    use InstanceState::*;
    assert_eq!(stage_of(&instance(Starting, None), false), BulkStage::Starting);
    assert_eq!(stage_of(&instance(Joining, None), false), BulkStage::Joining);
    assert_eq!(stage_of(&instance(InGame, None), false), BulkStage::InGame);
    assert_eq!(stage_of(&instance(Disconnected, None), false), failed("Disconnected"));
    assert_eq!(stage_of(&instance(Exited, None), false), failed("Closed"));
    assert_eq!(stage_of(&instance(Exited, Some("Closed unexpectedly")), false), failed("Closed unexpectedly"));
    assert_eq!(stage_of(&instance(Disconnected, Some("Roblox wants a human check")), false), failed("Roblox wants a human check"));
}

#[test]
fn a_disconnect_is_done_when_the_account_allows_it() {
    use InstanceState::*;
    assert_eq!(stage_of(&instance(Disconnected, None), true), BulkStage::Done);
    assert_eq!(stage_of(&instance(Disconnected, Some("Not responding")), true), BulkStage::Done);
    assert_eq!(stage_of(&instance(InGame, None), true), BulkStage::InGame);
    assert_eq!(stage_of(&instance(Exited, Some("Closed unexpectedly")), true), failed("Closed unexpectedly"));
    let mut a = accounts(&[1]).remove(0);
    a.allow_disconnect = true;
    let mut it = item(BulkStage::InGame, true);
    assert_eq!(mirror_item(&mut it, &instance(Disconnected, None), &a), None);
    assert_eq!(it.stage, BulkStage::Done);
    let req = BulkRequest { account_ids: vec![1], target: LaunchTarget::FollowUser { user_id: 1 }, delay_ms: 0, same_server: SameServer::Off, favourite_id: None, fps_cap: None };
    let mut p = new_progress("b".into(), &req, &[a]);
    p.items[0] = it;
    assert!(settled(&p));
}

#[test]
fn launches_are_spaced_out_by_the_cooldown() {
    let b = Bulk::new();
    let (t0, gap) = (Instant::now(), Duration::from_secs(5));
    assert_eq!(b.reserve(t0, gap).0, Duration::ZERO, "the first goes at once");
    // Two asked for at once queue up one gap apart.
    assert_eq!(b.reserve(t0 + Duration::from_secs(1), gap).0, Duration::from_secs(4));
    let (wait, slot) = b.reserve(t0 + Duration::from_secs(1), gap);
    assert_eq!(wait, Duration::from_secs(9));
    // A failed launch gives its slot back: the next one takes it.
    b.release(slot);
    assert_eq!(b.reserve(t0 + Duration::from_secs(1), gap).0, Duration::from_secs(9));
    // Not when another queued behind it meanwhile.
    let (_, slot) = b.reserve(t0 + Duration::from_secs(1), gap);
    b.reserve(t0 + Duration::from_secs(1), gap);
    b.release(slot);
    assert_eq!(b.reserve(t0 + Duration::from_secs(1), gap).0, Duration::from_secs(24));
    // Long after: at once again.
    assert_eq!(b.reserve(t0 + Duration::from_secs(60), gap).0, Duration::ZERO);
    assert_eq!(Bulk::new().cooldown(gap).0, Duration::ZERO);
}

#[test]
fn a_rejoin_holds_off_single_launches_and_waits_for_a_batch() {
    let b = Bulk::new();
    assert!(b.check_single_launch().is_ok() && !b.any_busy());
    let launch = b.begin_launch();
    assert!(b.any_busy() && b.check_single_launch().is_ok());
    assert!(matches!(b.begin_single_launch(), Err(AppError::Refused(m)) if m == launching()));
    drop(launch);
    let single = b.begin_single_launch().unwrap();
    assert!(b.begin_single_launch().is_err());
    drop(single);
    let rejoin = b.begin_rejoin().unwrap();
    assert!(matches!(b.check_single_launch(), Err(AppError::Refused(m)) if m == rejoining()));
    assert!(b.any_busy());
    drop(rejoin);
    assert!(b.check_single_launch().is_ok() && !b.any_busy());

    let req = BulkRequest { account_ids: vec![1], target: LaunchTarget::Place { place_id: 1, launch_data: None }, delay_ms: 0, same_server: SameServer::PickFirst, favourite_id: None, fps_cap: None };
    let progress = new_progress("b".into(), &req, &accounts(&[1]));
    *b.batch() = Some(Batch { progress, cancel: Arc::new(AtomicBool::new(false)) });
    assert!(b.begin_rejoin().is_err() && b.any_busy());
}

#[test]
fn only_a_challenge_a_locked_vault_a_refusal_for_now_or_a_wrong_account_stops_the_batch() {
    let why = stop_reason(&AppError::Challenge, "Alt 1").unwrap();
    assert!(why.contains("Alt 1") && why.contains("Sign in"), "{why}");
    assert!(stop_reason(&AppError::Locked, "Alt 1").unwrap().contains("Unlock"));
    // The update hold refuses every account alike: said once, not on each row.
    let hold = "Roblox has an update. Close your clients first, then launch.";
    assert_eq!(stop_reason(&AppError::Wait(hold.into()), "Alt 1").as_deref(), Some(hold));
    // One account being busy is about that account only: the rest go on.
    assert_eq!(stop_reason(&AppError::Busy("Alt 1 is already running.".into()), "Alt 1"), None);
    for e in [AppError::CookieInvalid, AppError::Network("x".into()), AppError::Roblox("HTTP 500".into())] {
        assert_eq!(stop_reason(&e, "Alt 1"), None, "{e}");
    }

    let alt = Account { id: 1, user_id: 1, name: "Alt 1".into(), allow_disconnect: true };
    let mut it = item(BulkStage::Starting, true);
    assert_eq!(mirror_item(&mut it, &instance(InstanceState::InGame, None), &alt), None);
    assert_eq!(it.stage, BulkStage::InGame);
    let why = mirror_item(&mut it, &instance(InstanceState::Joining, Some(WRONG_ACCOUNT)), &alt).unwrap();
    assert!(why.starts_with("Alt 1's client signed in as another account"), "{why}");
    assert_eq!(it.stage, failed(WRONG_ACCOUNT));
    // A human check stops it too; other notes only mirror.
    let why = mirror_item(&mut it, &instance(InstanceState::Joining, Some(CHALLENGED)), &alt).unwrap();
    assert!(why.starts_with("Roblox wants a human check for Alt 1"), "{why}");
    assert_eq!(it.stage, failed(CHALLENGED));
    let replaced = "Replaced by another Roblox client";
    assert_eq!(mirror_item(&mut it, &instance(InstanceState::Joining, Some(replaced)), &alt), None);
    assert_eq!(it.stage, BulkStage::Joining);

    // A client that left the tracker ended; an earlier failure is kept.
    let mut it = item(BulkStage::Joining, true);
    gone(&mut it);
    assert_eq!(it.stage, failed("Closed"));
    let mut it = item(failed("Kicked"), true);
    gone(&mut it);
    assert_eq!(it.stage, failed("Kicked"));
}

#[test]
fn presence_counts_only_in_game_in_the_same_game() {
    let row = |kind: i64, place: i64, root: i64| UserPresence {
        user_id: 1,
        user_presence_type: kind,
        last_location: None,
        place_id: Some(place),
        root_place_id: Some(root),
        game_id: Some(guid(1)),
        universe_id: None,
    };
    assert_eq!(presence_server(&row(2, 1818, 1818), 1818), Some((1818, guid(1))));
    // A sub-place of the game counts (by its root place).
    assert_eq!(presence_server(&row(2, 77, 1818), 1818), Some((77, guid(1))));
    assert_eq!(presence_server(&row(2, 5, 5), 1818), None, "another game");
    assert_eq!(presence_server(&row(1, 1818, 1818), 1818), None, "online, not in game");
    assert_eq!(presence_server(&row(3, 1818, 1818), 1818), None, "in Studio");
}

#[test]
fn halting_cancels_only_what_has_not_launched() {
    let req = BulkRequest {
        account_ids: vec![1, 2, 3, 4, 5],
        target: LaunchTarget::Place { place_id: 1818, launch_data: None },
        delay_ms: 6_000,
        same_server: SameServer::Off,
        favourite_id: None,
        fps_cap: None,
    };
    let mut p = new_progress("b".into(), &req, &accounts(&req.account_ids));
    assert_eq!(p.items[4].user_id, 5_000);
    p.items[0] = item(BulkStage::InGame, true);
    p.items[1] = item(failed("HTTP 500"), false);
    p.items[2] = item(BulkStage::Ticket, false);
    let fresh = p.clone();
    halt(&mut p, cancelled());
    let stages: Vec<_> = p.items.iter().map(|i| i.stage.clone()).collect();
    let cancelled = BulkStage::Cancelled;
    assert_eq!(stages, [BulkStage::InGame, failed("HTTP 500"), cancelled.clone(), cancelled.clone(), cancelled]);
    assert_eq!((p.stopped.as_deref(), p.done), (Some("Cancelled"), false));

    // A reason says what to do only when something was cancelled.
    let mut stopped = fresh.clone();
    halt(&mut stopped, "The vault locked. Unlock it.".into());
    assert_eq!(stopped.stopped.as_deref(), Some("The vault locked. Unlock it, then launch the accounts that were cancelled."));
    let mut settled = fresh;
    settled.items.iter_mut().for_each(|i| i.stage = BulkStage::InGame);
    halt(&mut settled, "The vault locked. Unlock it.".into());
    assert_eq!(settled.stopped.as_deref(), Some("The vault locked. Unlock it."));
}

#[test]
fn a_batch_cancelled_while_paused_drops_the_pause_note() {
    let req = BulkRequest {
        account_ids: vec![1, 2],
        target: LaunchTarget::Place { place_id: 1818, launch_data: None },
        delay_ms: 6_000,
        same_server: SameServer::Off,
        favourite_id: None,
        fps_cap: None,
    };
    let mut p = new_progress("b".into(), &req, &accounts(&req.account_ids));
    p.note = Some("Launch delay raised to 8 s.".into());
    let mut before = None;
    // Paused for resources, then Cancel batch: the report must not still say it is paused.
    pause_note(&mut p.note, &mut before, Some("Launches paused before Alt: memory low. … press Cancel batch.".into()));
    end(&mut p, &mut before, Some(cancelled()));
    assert_eq!((p.note.as_deref(), p.done, p.stopped.as_deref()), (Some("Launch delay raised to 8 s."), true, Some("Cancelled")));
    // Without a pause, ending changes no note.
    let mut q = new_progress("c".into(), &req, &accounts(&req.account_ids));
    end(&mut q, &mut None, None);
    assert_eq!((q.note, q.done), (None, true));
}

#[test]
fn settled_once_every_started_client_is_in_game_or_ended() {
    let req = BulkRequest {
        account_ids: vec![1, 2],
        target: LaunchTarget::FollowUser { user_id: 1 },
        delay_ms: 500,
        same_server: SameServer::PickFirst,
        favourite_id: Some(3),
        fps_cap: None,
    };
    let accounts = accounts(&req.account_ids);
    let mut p = new_progress("b".into(), &req, &accounts);
    assert_eq!(p.delay_ms, 2_000);
    assert_eq!(new_progress("b".into(), &BulkRequest { delay_ms: 90_000, ..req.clone() }, &accounts).delay_ms, 60_000);
    assert!(p.items.iter().all(|i| i.stage == BulkStage::Queued && i.instance_id.is_none()));
    assert!(settled(&p), "nothing started");
    p.items = vec![item(BulkStage::InGame, true), item(BulkStage::Joining, true)];
    assert!(!settled(&p));
    p.items[1] = item(failed("Closed"), true);
    assert!(settled(&p));
    p.items[1] = item(failed("HTTP 500"), false);
    assert!(settled(&p));
}

#[test]
fn the_rest_go_to_the_known_server_else_the_given_target() {
    let job = guid(7);
    assert_eq!(server_of(Some(1818), Some(&job)), Some((1818, job.clone())));
    assert_eq!(server_of(None, Some(&job)), None);
    assert_eq!(server_of(Some(0), Some(&job)), None);
    assert_eq!(server_of(Some(1818), None), None);
    assert_eq!(server_of(Some(1818), Some("1818' place 1")), None);

    let given = LaunchTarget::Place { place_id: 1818, launch_data: Some("x".into()) };
    assert_eq!(target_for(&given, None), given);
    let server = target_for(&given, Some(&(4483381587, job.clone())));
    assert_eq!(server, LaunchTarget::Server { place_id: 4483381587, job_id: job });
}

#[test]
fn accounts_are_named_and_checked_like_the_ui() {
    let mut a = AccountSummary {
        id: 1,
        user_id: 2,
        username: "nova_alt01".into(),
        display_name: "Nova Alt".into(),
        alias: "Alt 01".into(),
        notes: String::new(),
        color: None,
        favourite: false,
        sort_order: 0,
        group_ids: vec![],
        status: AccountStatus::Valid,
        status_checked_at: None,
        created_at: 0,
        allow_disconnect: false,
        launch_args: None,
        discord_muted: false,
        full_quality: false,
        main: false,
        pinned: false,
        ban: None,
        cookie_at: 0,
        custom_flags: Default::default(),
        fps_cap: None,

    };
    assert_eq!(name_of(&a), "Alt 01");
    a.alias.clear();
    assert_eq!(name_of(&a), "Nova Alt");
    a.display_name = " ".into();
    assert_eq!(name_of(&a), "nova_alt01");
    assert_eq!(cant_launch(AccountStatus::Valid), None);
    for s in [AccountStatus::Invalid, AccountStatus::Challenged, AccountStatus::Unknown] {
        assert!(cant_launch(s).is_some(), "{s:?}");
    }
}

// ---- A launch parked for resources holds nothing others must wait for (behavioural) ----
//
// `Waiter` waits as `commands::launch_tracked` does: it holds the account's claim (duplicate
// protection), parks (`Bulk::park`) when `admission::admit` pauses, and takes the launch guard only
// after the wait. These tests run it on another task and act on the shared state meanwhile.

use crate::instances::admission::{admit, Entry, Room};
use crate::instances::Tracker;
use std::sync::atomic::AtomicBool as Flag;

const WHY: &str = "Only 900 MB of memory available (launches wait below 3072 MB).";

struct Shared {
    bulk: Bulk,
    tracker: Tracker,
    pressure: Flag,
    /// A batch's Cancel, or Close all for a rejoin (`relaunch_wanted` false).
    called_off: Flag,
}

fn shared() -> Arc<Shared> {
    Arc::new(Shared { bulk: Bulk::new(), tracker: Tracker::new(), pressure: Flag::new(true), called_off: Flag::new(false) })
}

/// One launch of `account` as `entry`: Some(room) once the wait ends (the launch guard taken on Free/Waited
/// is dropped at once), None when its account was already claimed.
async fn waiter(x: Arc<Shared>, account: i64, entry: Entry) -> Option<Room> {
    let _claim = x.tracker.claim(account)?;
    let kills = x.bulk.kills();
    let mut parked = None;
    let room = admit(
        entry,
        || x.pressure.load(Ordering::SeqCst).then(|| WHY.to_owned()),
        || x.bulk.kills() != kills || x.called_off.load(Ordering::SeqCst),
        |why| {
            parked.get_or_insert_with(|| x.bulk.park());
            if entry == Entry::Rejoin {
                x.bulk.set_rejoin_wait(Some(why.to_owned()));
            }
        },
        Duration::from_millis(5),
    )
    .await;
    drop(parked);
    if entry == Entry::Rejoin {
        x.bulk.set_rejoin_wait(None);
    }
    if matches!(room, Room::Free | Room::Waited) {
        drop(x.bulk.begin_launch());
    }
    Some(room)
}

async fn until(what: impl Fn() -> bool) {
    let end = Instant::now() + Duration::from_secs(2);
    while !what() {
        assert!(Instant::now() < end, "timed out");
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
}

/// Finishes within a second, or the test fails (a wait that something can't end).
async fn ends<T>(h: tokio::task::JoinHandle<T>) -> T {
    tokio::time::timeout(Duration::from_secs(1), h).await.expect("the wait ended").expect("no panic")
}

fn running_batch(b: &Bulk) {
    let req = BulkRequest { account_ids: vec![1], target: LaunchTarget::Place { place_id: 1, launch_data: None }, delay_ms: 0, same_server: SameServer::PickFirst, favourite_id: None, fps_cap: None };
    *b.batch() = Some(Batch { progress: new_progress("b".into(), &req, &accounts(&[1])), cancel: Arc::new(AtomicBool::new(false)) });
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_parked_batch_holds_up_no_update_install_restart_or_rejoin() {
    let x = shared();
    running_batch(&x.bulk);
    assert!(x.bulk.any_busy(), "a batch that is launching holds updates and installs off");
    let h = tokio::spawn(waiter(x.clone(), 1, Entry::Bulk));
    until(|| x.bulk.parked.load(Ordering::SeqCst) == 1).await;
    // What Roblox's auto-update, the installer, AltHarbor's update, a data move and memory restarts ask:
    assert!(!x.bulk.any_busy(), "parked: nothing waits for it");
    // Recovery may start meanwhile.
    let rejoin = x.bulk.begin_rejoin().expect("a rejoin may go while the batch is parked");
    assert!(x.bulk.any_busy(), "the rejoin itself counts while it runs");
    drop(rejoin);
    // The shared locks are free: the cooldown, the batch, other accounts' claims; the same account stays claimed.
    let t = Instant::now();
    let (_, slot) = x.bulk.cooldown(Duration::ZERO);
    x.bulk.release(slot);
    assert!(x.bulk.current().is_some());
    assert!(x.tracker.claim(2).is_some(), "another account can launch");
    assert!(x.tracker.claim(1).is_none(), "the parked account can't be started twice");
    assert!(t.elapsed() < Duration::from_millis(200), "nothing blocked");
    // Pressure eases: the launch goes on, and is busy again while it launches.
    x.pressure.store(false, Ordering::SeqCst);
    assert_eq!(ends(h).await, Some(Room::Waited));
    assert_eq!(x.bulk.parked.load(Ordering::SeqCst), 0);
    assert!(x.bulk.any_busy(), "the batch itself still runs");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stop_all_ends_a_parked_wait_and_frees_its_account() {
    let x = shared();
    let h = tokio::spawn(waiter(x.clone(), 1, Entry::Move));
    until(|| x.bulk.parked.load(Ordering::SeqCst) == 1).await;
    x.bulk.kill();
    assert_eq!(ends(h).await, Some(Room::Cancelled));
    assert_eq!(x.bulk.parked.load(Ordering::SeqCst), 0);
    assert!(x.tracker.claim(1).is_some(), "the claim went with the cancelled launch");
    assert!(!x.bulk.any_busy());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_batch_cancel_ends_its_parked_wait() {
    let x = shared();
    running_batch(&x.bulk);
    let h = tokio::spawn(waiter(x.clone(), 1, Entry::Bulk));
    until(|| x.bulk.parked.load(Ordering::SeqCst) == 1).await;
    x.called_off.store(true, Ordering::SeqCst);
    assert_eq!(ends(h).await, Some(Room::Cancelled));
    assert_eq!(x.bulk.parked.load(Ordering::SeqCst), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_parked_rejoin_says_why_and_close_all_ends_it() {
    let x = shared();
    let rejoin = x.bulk.begin_rejoin().unwrap();
    let h = tokio::spawn(waiter(x.clone(), 1, Entry::Rejoin));
    until(|| x.bulk.parked.load(Ordering::SeqCst) == 1).await;
    // One at a time: a launch is still held off, and now told what the rejoin waits for.
    let refused = x.bulk.begin_single_launch().err().expect("held off");
    assert!(refused.message().contains(WHY), "{}", refused.message());
    assert!(matches!(x.bulk.check_single_launch(), Err(AppError::Refused(m)) if m.contains("waiting for resources")));
    assert!(!x.bulk.any_busy(), "a parked rejoin doesn't hold updates or installs off");
    x.called_off.store(true, Ordering::SeqCst);
    assert_eq!(ends(h).await, Some(Room::Cancelled));
    // The reason goes with the wait.
    assert!(matches!(x.bulk.check_single_launch(), Err(AppError::Refused(m)) if m == rejoining()));
    drop(rejoin);
    assert!(x.bulk.check_single_launch().is_ok());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn shutting_down_drops_a_parked_wait_cleanly() {
    // The runtime dropping the task at exit is what shutdown does to a launch in flight.
    let x = shared();
    let h = tokio::spawn(waiter(x.clone(), 1, Entry::Rejoin));
    until(|| x.bulk.parked.load(Ordering::SeqCst) == 1).await;
    h.abort();
    let ended = tokio::time::timeout(Duration::from_secs(1), h).await.expect("the task ended");
    assert!(ended.unwrap_err().is_cancelled());
    assert_eq!(x.bulk.parked.load(Ordering::SeqCst), 0, "the park guard went with the task");
    assert!(x.tracker.claim(1).is_some(), "so did the claim");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_launch_that_doesnt_wait_never_parks() {
    let x = shared();
    for entry in [Entry::Manual, Entry::Tray] {
        assert!(matches!(ends(tokio::spawn(waiter(x.clone(), 1, entry))).await, Some(Room::Refused(why)) if why == WHY));
        assert_eq!(x.bulk.parked.load(Ordering::SeqCst), 0);
    }
}
/// Audit 2026-11-16: a batch could start while a single launch was in flight (only the other
/// direction was refused), and a single launch could slip in between a batch's check and its start.
#[test]
fn audit_a_batch_and_a_single_launch_never_overlap() {
    let b = Bulk::new();
    let req = BulkRequest { account_ids: vec![1], target: LaunchTarget::Place { place_id: 1, launch_data: None }, delay_ms: 0, same_server: SameServer::PickFirst, favourite_id: None, fps_cap: None };
    let batch = || Batch { progress: new_progress("b".into(), &req, &accounts(&[1])), cancel: Arc::new(AtomicBool::new(false)) };
    let single = b.begin_single_launch().unwrap();
    assert!(b.begin_batch(batch(), || None).is_err(), "a single launch is in flight");
    assert!(!b.running(), "and no batch was registered");
    drop(single);
    b.begin_batch(batch(), || None).unwrap();
    assert!(b.begin_single_launch().is_err(), "positive control: a running batch refuses a single launch");
}

/// Audit 2026-11-16: a launch through a bootstrapper (Bloxstrap) has returned and dropped its
/// guards, but Roblox itself hasn't appeared: the old check (`any_busy`) called that idle, so
/// "Install and restart" and the data-folder move could go ahead and leave the client untracked.
#[test]
fn audit_a_bootstrapper_launch_counts_as_in_flight() {
    let x = shared();
    assert!(!launch_in_flight(&x.bulk, &x.tracker), "nothing running");
    let info = |pid, via_bootstrapper| crate::model::LaunchInfo { account_id: 1, pid, browser_tracker_id: 7, place_id: Some(1), started_at: 0, via_bootstrapper, warning: None, fps_cap: None, pid_start: None };
    let target = || LaunchTarget::Place { place_id: 1, launch_data: None };
    x.tracker.register(&info(4242, false), target());
    assert!(!launch_in_flight(&x.bulk, &x.tracker), "a client started directly is already followed");
    x.tracker.register(&info(4243, true), target());
    assert!(!x.bulk.any_busy(), "the launch itself is over: the old check saw nothing");
    assert!(launch_in_flight(&x.bulk, &x.tracker));
}

/// Audit 2026-11-16 (approved policy): an auto-rejoin whose turn comes while a manual or tray
/// launch is in flight waits for it instead of going at the same time, and once it is admitted
/// no launch can slip in behind it.
#[test]
fn audit_a_rejoin_waits_for_a_launch_in_flight_then_goes() {
    let b = Bulk::new();
    let single = b.begin_single_launch().unwrap();
    assert_eq!(b.begin_rejoin().err(), Some(Held::Launch), "waiting: a launch is in flight");
    assert_eq!(b.rejoining.load(Ordering::SeqCst), 0, "and nothing was taken while it waits");
    assert!(b.check_single_launch().is_ok(), "so a waiting rejoin holds nobody else up");
    drop(single);
    let rejoin = b.begin_rejoin().expect("resumes once the launch is over");
    assert!(b.begin_single_launch().is_err(), "admitted: no launch slips in behind it");
    drop(rejoin);
    // Unchanged: a running batch holds a rejoin, a batch parked for resources doesn't, and
    // neither does a single launch parked for resources (a Move).
    running_batch(&b);
    assert_eq!(b.begin_rejoin().err(), Some(Held::Batch));
    let parked = b.park();
    assert!(b.begin_rejoin().is_ok(), "a parked batch lets recovery through");
    drop(parked);
    let b = Bulk::new();
    let (_moving, _parked) = (b.begin_single_launch().unwrap(), b.park());
    assert!(b.begin_rejoin().is_ok(), "a parked launch lets recovery through");
}

/// Stop all while a rejoin waits behind a launch: its wait ends at once and it was never admitted.
#[tokio::test]
async fn audit_stop_all_calls_off_a_rejoin_waiting_for_a_launch() {
    let b = Arc::new(Bulk::new());
    let _single = b.begin_single_launch().unwrap();
    let kills = b.kills();
    assert_eq!(b.begin_rejoin().err(), Some(Held::Launch));
    let (b2, t) = (b.clone(), Instant::now());
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(100)).await;
        b2.kill();
    });
    assert!(!wait_cooldown(Duration::from_secs(30), || b.kills() != kills).await, "the wait was called off");
    assert!(t.elapsed() < Duration::from_secs(1), "took {:?}", t.elapsed());
    assert_eq!(b.rejoining.load(Ordering::SeqCst), 0, "never admitted");
}

/// Shutdown is the runtime dropping the task (as for a parked launch above): a rejoin dropped
/// while it waits behind a manual launch has taken nothing, and that launch is untouched.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn audit_shutting_down_drops_a_rejoin_waiting_for_a_launch_cleanly() {
    let b = Arc::new(Bulk::new());
    let _single = b.begin_single_launch().unwrap();
    let waiting = Arc::new(AtomicBool::new(false));
    let (b2, w2) = (b.clone(), waiting.clone());
    let h = tokio::spawn(async move {
        // What the retry loop does behind a launch: look, wait with nothing held, look again.
        while b2.begin_rejoin().is_err() {
            w2.store(true, Ordering::SeqCst);
            wait_cooldown(Duration::from_secs(2), || false).await;
        }
    });
    until(|| waiting.load(Ordering::SeqCst)).await;
    h.abort();
    let ended = tokio::time::timeout(Duration::from_secs(1), h).await.expect("the task ended");
    assert!(ended.unwrap_err().is_cancelled());
    assert_eq!(b.rejoining.load(Ordering::SeqCst), 0, "the waiting rejoin held nothing");
    assert_eq!(b.launches.load(Ordering::SeqCst), 1, "the manual launch is untouched");
    assert!(b.any_busy(), "and still counts as in flight for an update or a data move");
}

/// Audit 2026-11-16: Stop all during the launch cooldown was only seen once the whole wait was over.
#[tokio::test]
async fn audit_stop_all_ends_a_cooldown_wait_at_once() {
    let b = Arc::new(Bulk::new());
    let kills = b.kills();
    let (b2, t) = (b.clone(), Instant::now());
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(100)).await;
        b2.kill();
    });
    assert!(!wait_cooldown(Duration::from_secs(4), || b.kills() != kills).await, "stopped");
    assert!(t.elapsed() < Duration::from_secs(1), "took {:?}", t.elapsed());
    assert!(wait_cooldown(Duration::from_millis(20), || false).await, "positive control: an undisturbed wait runs out");
}

/// Cancel on a queue of single launches (Home "Play with N", Play all again): the launch waiting out its
/// launch delay stops at once, as `commands::launch` waits (its `cancelled` gate), and the gate then
/// reports it cancelled. A Cancel from before this launch began doesn't count.
#[tokio::test]
async fn cancel_ends_a_single_launchs_delay_at_once() {
    use crate::instances::admission::{admit, Entry, Room};
    let b = Arc::new(Bulk::new());
    b.cancel_single();
    let asked = b.single_cancels();
    let cancelled = || b.single_cancels() != asked;
    assert!(!cancelled(), "an earlier Cancel is not this launch's");
    let (b2, t) = (b.clone(), Instant::now());
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(100)).await;
        b2.cancel_single();
    });
    assert!(!wait_cooldown(Duration::from_secs(4), cancelled).await, "stopped");
    assert!(t.elapsed() < Duration::from_secs(1), "took {:?}", t.elapsed());
    assert_eq!(admit(Entry::Manual, || None, cancelled, |_| {}, Duration::from_millis(5)).await, Room::Cancelled);
    assert_eq!(b.kills(), 0, "Cancel is not Stop all");
}

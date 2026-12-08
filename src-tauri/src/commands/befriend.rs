//! "Make friends": befriends the picked accounts with each other, each pair with its own two cookies.
//! `run` is the loop, behind `Friends` (what it asks of Roblox and the vault), so a test drives it
//! with a fake; `Live` is the real one.

use std::collections::{HashMap, HashSet};

use super::*;
use crate::roblox_api::types::FriendStatus;

/// The most accounts one "make friends" run takes.
pub const BEFRIEND_MAX: usize = 20;

/// A failed call: the account whose cookie made it, and why.
type Failed = (i64, AppError);

/// What a run asks of the outside world. `Live` answers from Roblox and the vault.
#[allow(async_fn_in_trait)]
pub(super) trait Friends {
    /// Before each account's calls: the vault must still be open, and a run is activity (minutes of
    /// calls must not auto-lock under it). A lock by hand stops the run.
    fn begin_account(&self) -> Result<()>;
    /// How `user` stands with each of `others`, asked with `id`'s cookie.
    async fn statuses(&self, id: i64, user: i64, others: &[i64]) -> std::result::Result<HashMap<i64, FriendStatus>, Failed>;
    /// `id` sends `to_user` a request.
    async fn request(&self, id: i64, to_user: i64) -> std::result::Result<(), Failed>;
    /// `by` accepts the request `from_user` sent.
    async fn accept(&self, by: i64, from_user: i64) -> std::result::Result<(), Failed>;
    /// A dead cookie: it is recorded on the account.
    fn cookie_dead(&self, id: i64, e: &AppError) -> Result<()>;
}

/// The run's tally and which accounts can still make calls.
#[derive(Default)]
struct Tally {
    report: FriendReport,
    /// Dead cookies make no more calls.
    dead: HashSet<i64>,
    /// A captcha only stops new requests (accepting still works).
    captcha: HashSet<i64>,
}

impl Tally {
    fn note(&mut self, f: &impl Friends, id: i64, e: AppError) -> Result<()> {
        if matches!(e, AppError::Challenge) {
            if self.captcha.insert(id) {
                self.report.challenged.push(id);
            }
        } else if matches!(e, AppError::CookieInvalid | AppError::BoundSessionRequired) {
            self.dead.insert(id);
            f.cookie_dead(id, &e)?;
        } else {
            log::info!("befriend: account {id}: {e}");
        }
        Ok(())
    }
}

/// Friends `accts` ((account id, Roblox user id)) with each other: for each pair, the first sends a
/// request and the second accepts it. Pairs already friends are skipped; a pending request is just
/// accepted. Everything that fails counts as failed and the run goes on.
pub(super) async fn run(f: &impl Friends, accts: &[(i64, i64)]) -> Result<FriendReport> {
    let mut t = Tally::default();
    for (i, &(a_id, a_user)) in accts.iter().enumerate() {
        f.begin_account()?;
        let rest = &accts[i + 1..];
        let others: Vec<i64> = rest.iter().map(|b| b.1).collect();
        let statuses = if t.dead.contains(&a_id) {
            None
        } else {
            match f.statuses(a_id, a_user, &others).await {
                Ok(m) => Some(m),
                Err((id, e)) => {
                    t.note(f, id, e)?;
                    None
                }
            }
        };
        let Some(statuses) = statuses else {
            t.report.failed += rest.len() as u32;
            continue;
        };
        for &(b_id, b_user) in rest {
            let status = statuses.get(&b_user).copied().unwrap_or(FriendStatus::NotFriends);
            let step = befriend_step(status, t.dead.contains(&a_id), t.captcha.contains(&a_id), t.dead.contains(&b_id));
            let done = match step {
                BefriendStep::Skip => {
                    t.report.already += 1;
                    continue;
                }
                BefriendStep::Fail => {
                    t.report.failed += 1;
                    continue;
                }
                BefriendStep::Accept { by_b: false } => f.accept(a_id, b_user).await,
                BefriendStep::Accept { by_b: true } => f.accept(b_id, a_user).await,
                BefriendStep::RequestThenAccept => match f.request(a_id, b_user).await {
                    Ok(()) => f.accept(b_id, a_user).await,
                    Err(e) => Err(e),
                },
            };
            match done {
                Ok(()) => t.report.added += 1,
                Err((id, e)) => {
                    t.report.failed += 1;
                    t.note(f, id, e)?;
                }
            }
        }
    }
    Ok(t.report)
}

/// The real Roblox and vault. The cookie is read right before each call, not once: Roblox may rotate
/// one mid-run (the store gets the new one).
struct Live<'a> {
    app: &'a AppHandle,
    s: &'a App,
}

impl Friends for Live<'_> {
    fn begin_account(&self) -> Result<()> {
        unlocked(self.s)?;
        self.s.vault.touch();
        Ok(())
    }

    async fn statuses(&self, id: i64, user: i64, others: &[i64]) -> std::result::Result<HashMap<i64, FriendStatus>, Failed> {
        let c = stored_cookie(self.s, id).map_err(|e| (id, e))?;
        self.s.api.friend_statuses(id, &c, user, others).await.map_err(|e| (id, e))
    }

    async fn request(&self, id: i64, to_user: i64) -> std::result::Result<(), Failed> {
        let c = stored_cookie(self.s, id).map_err(|e| (id, e))?;
        self.s.api.request_friendship(id, &c, to_user).await.map_err(|e| (id, e))
    }

    async fn accept(&self, by: i64, from_user: i64) -> std::result::Result<(), Failed> {
        let c = stored_cookie(self.s, by).map_err(|e| (by, e))?;
        self.s.api.accept_friend(by, &c, from_user).await.map_err(|e| (by, e))
    }

    fn cookie_dead(&self, id: i64, e: &AppError) -> Result<()> {
        record_cookie_error(self.app, self.s, id, e).map(drop)
    }
}

/// Friends the given valid accounts with each other: for each pair, the first sends a request
/// and the second accepts it, each with its own cookie. Pairs already friends are skipped; a
/// pending request is just accepted. A captcha stops that account sending (never solved here,
/// it can still accept); a dead cookie marks it invalid. Everything else counts as failed and the run goes on.
#[tauri::command]
pub async fn accounts_befriend(app: AppHandle, s: State<'_, App>, ids: Vec<i64>) -> Result<FriendReport> {
    unlocked(&s)?;
    // (account id, Roblox user id)
    let accts: Vec<(i64, i64)> = s
        .db
        .accounts()?
        .into_iter()
        .filter(|a| ids.contains(&a.id) && a.status == AccountStatus::Valid)
        .map(|a| (a.id, a.user_id))
        .collect();
    // Pairs grow with the square: 20 accounts are 190 pairs, already minutes of Roblox calls.
    // shortcut: no progress events, add them if a capped run still feels stuck.
    if accts.len() > BEFRIEND_MAX {
        return Err(AppError::Invalid(tr!("Make friends takes up to {max} accounts at a time.", max = BEFRIEND_MAX)));
    }
    run(&Live { app: &app, s: &s }, &accts).await
}

/// What "make friends" does for one pair (A earlier in the list, B later).
#[derive(Debug, PartialEq, Eq)]
enum BefriendStep {
    /// Already friends.
    Skip,
    /// The account that would make the call is blocked.
    Fail,
    /// Accept the pending request: by B when A asked, else by A.
    Accept { by_b: bool },
    /// A sends a request, B accepts it.
    RequestThenAccept,
}

/// Picks the step for one pair. A dead cookie blocks every call; a captcha only blocks sending.
fn befriend_step(status: crate::roblox_api::types::FriendStatus, a_dead: bool, a_captcha: bool, b_dead: bool) -> BefriendStep {
    use crate::roblox_api::types::FriendStatus;
    match status {
        FriendStatus::Friends => BefriendStep::Skip,
        // B asked A: A accepts.
        FriendStatus::RequestReceived if a_dead => BefriendStep::Fail,
        FriendStatus::RequestReceived => BefriendStep::Accept { by_b: false },
        // A asked B: B accepts.
        FriendStatus::RequestSent if b_dead => BefriendStep::Fail,
        FriendStatus::RequestSent => BefriendStep::Accept { by_b: true },
        FriendStatus::NotFriends if a_dead || a_captcha || b_dead => BefriendStep::Fail,
        FriendStatus::NotFriends => BefriendStep::RequestThenAccept,
    }
}


#[cfg(test)]
mod befriend_tests {
    use super::{BefriendStep as S, befriend_step};
    use crate::roblox_api::types::FriendStatus as F;

    #[test]
    fn friends_always_skip() {
        for (a, c, b) in [(false, false, false), (true, true, true), (false, true, false)] {
            assert_eq!(befriend_step(F::Friends, a, c, b), S::Skip);
        }
    }

    #[test]
    fn received_is_accepted_by_a() {
        assert_eq!(befriend_step(F::RequestReceived, false, false, false), S::Accept { by_b: false });
        // A captcha on A or a dead B does not stop A accepting.
        assert_eq!(befriend_step(F::RequestReceived, false, true, false), S::Accept { by_b: false });
        assert_eq!(befriend_step(F::RequestReceived, false, false, true), S::Accept { by_b: false });
        assert_eq!(befriend_step(F::RequestReceived, true, false, false), S::Fail);
    }

    #[test]
    fn sent_is_accepted_by_b() {
        assert_eq!(befriend_step(F::RequestSent, false, false, false), S::Accept { by_b: true });
        assert_eq!(befriend_step(F::RequestSent, true, false, false), S::Accept { by_b: true });
        assert_eq!(befriend_step(F::RequestSent, false, true, false), S::Accept { by_b: true });
        assert_eq!(befriend_step(F::RequestSent, false, false, true), S::Fail);
    }

    #[test]
    fn new_request_needs_both_and_no_captcha_on_a() {
        assert_eq!(befriend_step(F::NotFriends, false, false, false), S::RequestThenAccept);
        assert_eq!(befriend_step(F::NotFriends, true, false, false), S::Fail);
        assert_eq!(befriend_step(F::NotFriends, false, true, false), S::Fail);
        assert_eq!(befriend_step(F::NotFriends, false, false, true), S::Fail);
    }
}

#[cfg(test)]
mod run_tests {
    use std::cell::RefCell;

    use super::*;

    /// A fake Roblox: `status` is how each user stands with whoever asks, `fails` makes one call of one
    /// account fail, and every call is recorded as (account, call, other user).
    #[derive(Default)]
    struct Fake {
        status: HashMap<i64, FriendStatus>,
        fails: HashMap<(i64, &'static str), fn() -> AppError>,
        calls: RefCell<Vec<(i64, &'static str, i64)>>,
        dead: RefCell<Vec<i64>>,
        lock_after: Option<usize>,
        begun: RefCell<usize>,
    }

    impl Fake {
        fn go(&self, id: i64, name: &'static str, other: i64) -> std::result::Result<(), Failed> {
            self.calls.borrow_mut().push((id, name, other));
            match self.fails.get(&(id, name)) {
                Some(e) => Err((id, e())),
                None => Ok(()),
            }
        }
    }

    impl Friends for Fake {
        fn begin_account(&self) -> Result<()> {
            *self.begun.borrow_mut() += 1;
            if self.lock_after.is_some_and(|n| *self.begun.borrow() > n) { Err(AppError::Locked) } else { Ok(()) }
        }
        async fn statuses(&self, id: i64, _user: i64, others: &[i64]) -> std::result::Result<HashMap<i64, FriendStatus>, Failed> {
            self.go(id, "statuses", 0)?;
            Ok(others.iter().filter_map(|o| self.status.get(o).map(|s| (*o, *s))).collect())
        }
        async fn request(&self, id: i64, to_user: i64) -> std::result::Result<(), Failed> {
            self.go(id, "request", to_user)
        }
        async fn accept(&self, by: i64, from_user: i64) -> std::result::Result<(), Failed> {
            self.go(by, "accept", from_user)
        }
        fn cookie_dead(&self, id: i64, _e: &AppError) -> Result<()> {
            self.dead.borrow_mut().push(id);
            Ok(())
        }
    }

    // Accounts 1, 2, 3 with Roblox users 11, 22, 33.
    const A: &[(i64, i64)] = &[(1, 11), (2, 22), (3, 33)];

    fn fails(id: i64, call: &'static str, e: fn() -> AppError) -> HashMap<(i64, &'static str), fn() -> AppError> {
        HashMap::from([((id, call), e)])
    }

    #[tokio::test]
    async fn friends_are_counted_and_no_request_or_accept_is_made_for_them() {
        let f = Fake { status: HashMap::from([(22, FriendStatus::Friends), (33, FriendStatus::Friends)]), ..Default::default() };
        let r = run(&f, A).await.unwrap();
        assert_eq!((r.added, r.already, r.failed), (0, 3, 0));
        assert!(f.calls.borrow().iter().all(|c| c.1 == "statuses"));
    }

    #[tokio::test]
    async fn a_new_pair_is_a_request_by_the_first_and_an_accept_by_the_second() {
        let f = Fake::default();
        let r = run(&f, &A[..2]).await.unwrap();
        assert_eq!((r.added, r.already, r.failed), (1, 0, 0));
        assert_eq!(*f.calls.borrow(), vec![(1, "statuses", 0), (1, "request", 22), (2, "accept", 11), (2, "statuses", 0)]);
    }

    #[tokio::test]
    async fn a_captcha_stops_that_account_sending_but_not_accepting() {
        // 1's request to 2 meets a captcha; 3 has already asked 1 and 2, so both accept.
        let f = Fake { status: HashMap::from([(33, FriendStatus::RequestReceived)]), fails: fails(1, "request", || AppError::Challenge), ..Default::default() };
        let r = run(&f, A).await.unwrap();
        assert_eq!(r.challenged, vec![1]);
        assert_eq!((r.added, r.failed), (2, 1), "the two accepts went through, the captcha'd request failed");
        assert!(f.calls.borrow().contains(&(1, "accept", 33)), "1 still accepts 3's request");
        assert_eq!(f.calls.borrow().iter().filter(|c| c.1 == "request" && c.0 == 1).count(), 1, "no second request after the captcha");
    }

    #[tokio::test]
    async fn a_dead_cookie_is_recorded_and_makes_no_more_calls() {
        let f = Fake { fails: fails(1, "statuses", || AppError::CookieInvalid), ..Default::default() };
        let r = run(&f, A).await.unwrap();
        assert_eq!(*f.dead.borrow(), vec![1]);
        assert_eq!((r.added, r.failed), (1, 2), "1's two pairs fail; 2 and 3 still befriend each other");
        assert_eq!(f.calls.borrow().iter().filter(|c| c.0 == 1).count(), 1, "the one failed call, nothing more for the dead account");
    }

    #[tokio::test]
    async fn the_vault_locking_stops_the_run() {
        let f = Fake { lock_after: Some(1), ..Default::default() };
        assert!(matches!(run(&f, A).await, Err(AppError::Locked)));
    }
}

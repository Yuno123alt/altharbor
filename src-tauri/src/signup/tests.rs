use super::*;

fn counter(seed: u8) -> impl FnMut() -> Result<u8> {
    let mut x = seed;
    move || {
        x = x.wrapping_mul(37).wrapping_add(11);
        Ok(x)
    }
}

#[test]
fn passwords_have_every_class_and_the_length() {
    for seed in 0..50 {
        let p = password_from(20, &mut counter(seed)).unwrap();
        assert_eq!(p.len(), 20);
        assert!(p.bytes().any(|b| LOWER.contains(&b)));
        assert!(p.bytes().any(|b| UPPER.contains(&b)));
        assert!(p.bytes().any(|b| DIGITS.contains(&b)));
        assert!(p.bytes().any(|b| SYMBOLS.contains(&b)));
    }
    assert_eq!(password_from(3, &mut counter(1)).unwrap().len(), 12, "clamped up");
}

#[test]
fn real_generator_differs_each_time() {
    let a = generate_password().unwrap();
    let b = generate_password().unwrap();
    assert_ne!(a.expose(), b.expose());
}

#[test]
fn pick_is_unbiased_by_rejection() {
    // For n = 3 the accepted bytes are 0..255 (a multiple of 3): 255 is rejected, 4 maps to 1.
    let mut seq = vec![255u8, 4].into_iter();
    assert_eq!(pick(3, &mut || Ok(seq.next().unwrap())).unwrap(), 1);
}

#[test]
fn username_rules() {
    for ok in ["abc", "Abc_123", "a1b2c3d4e5f6g7h8i9j0"] {
        assert!(valid_username(ok), "{ok}");
    }
    for bad in ["ab", "_abc", "abc_", "a__b", "a_b_c", "has space", "toolongtoolongtoolong1", "é123"] {
        assert!(!valid_username(bad), "{bad}");
    }
}

#[test]
fn suggestions_are_valid_and_distinct() {
    for base in ["", "x", "Cool Name!!", "__a__b__c__", "averyveryverylongbasename"] {
        let s = suggestions_from(base, 5, &mut counter(7)).unwrap();
        assert!(!s.is_empty(), "{base}");
        for n in &s {
            assert!(valid_username(n), "{base} -> {n}");
        }
        let mut d = s.clone();
        d.dedup();
        assert_eq!(d.len(), s.len());
    }
}

fn pending(user_id: i64) -> Pending {
    Pending {
        token: "t".into(),
        user_id,
        username: "u".into(),
        display_name: "u".into(),
        cookie: Secret::new("c"),
        password: Secret::new("p"),
        at: Instant::now(),
        matches_requested: true,
        already_stored: Some(false),
    }
}

const BDAY: Birthday = Birthday { year: 2001, month: 2, day: 28 };
fn pw() -> Result<Secret> {
    Ok(Secret::new("Generated-1"))
}
fn commit(pw: &str) -> SignupCommit {
    SignupCommit { token: "t".into(), user_id: 7, password: Some(pw.into()) }
}
/// A signup that reached Review for user 7.
fn at_review() -> Signup {
    let s = Signup::default();
    s.set_draft("harborfox_27", Some(BDAY), pw).unwrap();
    s.begin_start(Instant::now(), 1, 2026).unwrap();
    s.captured(pending(7));
    s
}

#[test]
fn birthdays_must_be_real_dates() {
    assert!(valid_birthday(&BDAY, 2026));
    assert!(valid_birthday(&Birthday { year: 2000, month: 2, day: 29 }, 2026), "leap year");
    assert!(!valid_birthday(&Birthday { year: 2001, month: 2, day: 29 }, 2026));
    assert!(!valid_birthday(&Birthday { year: 2001, month: 13, day: 1 }, 2026));
    assert!(!valid_birthday(&Birthday { year: 2001, month: 4, day: 31 }, 2026));
    assert!(!valid_birthday(&Birthday { year: 1899, month: 1, day: 1 }, 2026));
    assert!(!valid_birthday(&Birthday { year: 2027, month: 1, day: 1 }, 2026), "future year");
}

#[test]
fn the_draft_survives_until_start_and_the_password_only_changes_on_request() {
    let s = Signup::default();
    let st = s.status();
    assert_eq!((st.phase, st.has_password), (SignupPhase::Details, false));
    s.set_draft("harborfox_27", Some(BDAY), pw).unwrap();
    // Typing again keeps the password: it isn't remade on every change.
    s.set_draft("harborfox_28", Some(BDAY), || panic!("made again")).unwrap();
    let st = s.status();
    assert_eq!((st.username.as_str(), st.birthday, st.has_password), ("harborfox_28", Some(BDAY), true));
    s.new_password(|| Ok(Secret::new("Other-2"))).unwrap();
    assert_eq!(s.lock().draft.password.as_ref().unwrap().expose(), "Other-2");
}

#[test]
fn start_needs_a_valid_name_birthday_and_password_and_one_window() {
    let s = Signup::default();
    s.set_draft("_bad", Some(BDAY), pw).unwrap();
    assert!(s.begin_start(Instant::now(), 1, 2026).is_err(), "invalid name");
    s.set_draft("harborfox_27", None, pw).unwrap();
    assert!(s.begin_start(Instant::now(), 1, 2026).is_err(), "no birthday");
    s.set_draft("harborfox_27", Some(BDAY), pw).unwrap();
    let (name, password, b) = s.begin_start(Instant::now(), 1, 2026).unwrap();
    assert_eq!((name.as_str(), password.expose(), b), ("harborfox_27", "Generated-1", BDAY));
    assert_eq!(s.status().phase, SignupPhase::Waiting);
    assert!(s.begin_start(Instant::now(), 1, 2026).is_err(), "a second window");
    assert!(s.set_draft("x", None, pw).is_err(), "no edits while Roblox's window is open");
}

#[test]
fn a_closed_window_is_interrupted_not_failed_and_keeps_the_draft() {
    let s = Signup::default();
    s.set_draft("harborfox_27", Some(BDAY), pw).unwrap();
    let t0 = Instant::now();
    s.begin_start(t0, 1, 2026).unwrap();
    let (stop, detail) = stop_of(&AppError::Cancelled, Duration::from_secs(60));
    s.stopped(stop, detail);
    let st = s.status();
    assert_eq!((st.phase, st.stop, st.username.as_str(), st.has_password), (SignupPhase::Interrupted, Some(SignupStop::Closed), "harborfox_27", true));
    assert_eq!(stop_of(&AppError::Invalid("x".into()), crate::webview::LOGIN_TIMEOUT).0, SignupStop::TimedOut);
    assert_eq!(stop_of(&AppError::Network("down".into()), Duration::from_secs(5)).0, SignupStop::Failed);
    // Open again: the cooldown first, then it may.
    assert!(s.begin_start(t0 + Duration::from_secs(5), 1, 2026).is_err(), "cooldown");
    assert!(s.begin_start(t0 + COOLDOWN, 1, 2026).is_ok());
}

#[test]
fn name_lookups_never_say_available() {
    assert_eq!(name_check("harborfox_27", Ok(vec![])), NameCheck::NotFound);
    assert_eq!(name_check("harborfox_27", Ok(vec!["HarborFox_27".into()])), NameCheck::Taken);
    assert_eq!(name_check("harborfox_27", Ok(vec!["someone_else".into()])), NameCheck::Taken, "a past name of another user");
    assert_eq!(name_check("harborfox_27", Err(AppError::RateLimited(40))), NameCheck::RateLimited { seconds: 40 });
    assert_eq!(name_check("harborfox_27", Err(AppError::Network("down".into()))), NameCheck::Failed);
    assert_eq!(name_check("_x", Ok(vec![])), NameCheck::Invalid);
}

#[test]
fn a_failed_save_keeps_the_signup_for_another_try() {
    let s = at_review();
    let save = s.begin_save(&commit("Generated-1"), Instant::now()).unwrap();
    assert_eq!((save.user_id, save.cookie.expose()), (7, "c"));
    assert!(s.status().saving);
    assert!(s.end_save("t", Err(AppError::Storage("disk full".into()))).is_err());
    let st = s.status();
    assert_eq!((st.phase, st.saving), (SignupPhase::Review, false), "still there to retry");
    assert!(s.begin_save(&commit("Generated-1"), Instant::now()).is_ok(), "retry");
    assert_eq!(s.end_save("t", Ok(Some(42))).unwrap(), 42);
    let st = s.status();
    assert_eq!((st.phase, st.saved.unwrap().account_id, st.username.as_str(), st.has_password), (SignupPhase::Saved, 42, "", false), "draft gone");
}

#[test]
fn saves_are_never_concurrent_or_doubled() {
    let s = at_review();
    let _first = s.begin_save(&commit("p"), Instant::now()).unwrap();
    assert!(s.begin_save(&commit("p"), Instant::now()).is_err(), "a second save while one runs");
    assert!(s.cancel(true).is_err(), "no discard mid-save");
    s.end_save("t", Ok(Some(1))).unwrap();
    assert!(s.begin_save(&commit("p"), Instant::now()).is_err(), "nothing left to save twice");
}

#[test]
fn an_already_stored_account_is_refused_and_kept_for_review() {
    let s = at_review();
    s.begin_save(&commit("p"), Instant::now()).unwrap();
    assert!(s.end_save("t", Ok(None)).is_err());
    let st = s.status();
    assert_eq!(st.phase, SignupPhase::Review);
    assert!(st.identity.unwrap().already_stored);
}

#[test]
fn an_edited_or_expired_or_wrong_confirmation_is_checked() {
    let s = at_review();
    assert!(s.begin_save(&SignupCommit { user_id: 8, ..commit("p") }, Instant::now()).is_err(), "another account's id");
    assert!(s.begin_save(&commit("p"), Instant::now() + PENDING_FOR + Duration::from_secs(1)).is_err(), "expired");
    assert!(!s.status().saving, "a refused save leaves nothing marked");
    assert_eq!(s.begin_save(&commit("edited here"), Instant::now()).unwrap().password.expose(), "edited here", "an edited password is what gets saved");
    s.end_save("t", Err(AppError::Storage("x".into()))).unwrap_err();
    let generated = s.begin_save(&SignupCommit { password: None, ..commit("") }, Instant::now()).unwrap();
    assert_eq!(generated.password.expose(), "p", "unchanged: the generated one");
}

#[test]
fn cancel_drops_the_capture_and_optionally_the_draft() {
    let s = at_review();
    s.cancel(true).unwrap();
    let st = s.status();
    assert_eq!((st.phase, st.username.as_str()), (SignupPhase::Details, "harborfox_27"));
    s.cancel(false).unwrap();
    assert_eq!((s.status().username.as_str(), s.status().has_password), ("", false));
}

#[test]
fn the_status_never_carries_secrets() {
    let s = at_review();
    let json = serde_json::to_string(&s.status()).unwrap();
    for secret in ["Generated-1", "\"c\"", "\"p\""] {
        assert!(!json.contains(secret), "{secret} in {json}");
    }
}

#[test]
fn show_password_is_refused_while_locked_also_mid_signup() {
    use crate::{model::VaultMode, vault::Vault};
    // An isolated master-password vault (in memory; nothing is written).
    let (v, rec) = Vault::create().unwrap();
    let rec = v.rewrap(&rec, VaultMode::Master, None, Some("correct horse")).unwrap();
    v.set_mode(rec.mode);
    let draft = Signup::default();
    draft.set_draft("harborfox_27", Some(BDAY), pw).unwrap();
    assert!(draft.password(&v).is_ok());
    let s = at_review();
    assert_eq!(s.password(&v).unwrap(), "p", "the captured signup's password");
    v.lock();
    assert!(matches!(s.password(&v), Err(AppError::Locked)), "locked during review");
    assert!(matches!(draft.password(&v), Err(AppError::Locked)), "locked with a draft");
    assert_eq!(s.status().phase, SignupPhase::Review, "locking keeps the signup");
    v.unlock(&rec, "correct horse").unwrap();
    assert_eq!(s.password(&v).unwrap(), "p");
}

#[test]
fn a_failed_stored_lookup_is_not_checked_never_new() {
    let mut p = pending(7);
    p.already_stored = None;
    let id = p.identity();
    assert!(id.stored_unchecked && !id.already_stored);
    p.already_stored = Some(false);
    assert!(!p.identity().stored_unchecked);
    // A save that finds it stored after all says so.
    let s = at_review();
    s.lock().pending.as_mut().unwrap().already_stored = None;
    let save = s.begin_save(&commit("x"), Instant::now()).unwrap();
    assert!(s.end_save("t", Ok(None)).is_err());
    let id = s.status().identity.unwrap();
    assert!(id.already_stored && !id.stored_unchecked);
    drop(save);
}

/// Audit 2026-11-16: closing or quitting dropped an account that was created but not saved.
#[test]
fn audit_an_unsaved_signup_keeps_the_app_open_and_says_why() {
    use std::cell::{Cell, RefCell};
    let (shown, told) = (Cell::new(0), RefCell::new(Vec::new()));
    let ask = |s: &Signup| s.keeps_app_open(|| shown.set(shown.get() + 1), |m| told.borrow_mut().push(m));
    assert!(!ask(&Signup::default()), "nothing to lose: closing goes ahead");
    assert_eq!((shown.get(), told.borrow().len()), (0, 0), "silently");
    let s = at_review();
    assert!(ask(&s), "a captured account isn't saved");
    assert_eq!(shown.get(), 1, "the window comes back");
    assert!(told.borrow()[0].contains("signup"), "{:?}", told.borrow());
    s.cancel(true).unwrap();
    assert!(!ask(&s), "discarded: closing goes ahead again");
}

#[test]
fn a_restart_waits_for_an_open_or_unsaved_signup() {
    assert!(Signup::default().ensure_idle().is_ok());
    let s = Signup::default();
    s.set_draft("harborfox_27", Some(BDAY), pw).unwrap();
    assert!(s.ensure_idle().is_ok(), "a draft alone isn't worth keeping AltHarbor from restarting");
    s.begin_start(Instant::now(), 1, 2026).unwrap();
    assert!(s.ensure_idle().is_err(), "Roblox's window is open");
    let s = at_review();
    assert!(s.ensure_idle().is_err(), "a captured account isn't saved");
    s.cancel(true).unwrap();
    assert!(s.ensure_idle().is_ok());
}

#[test]
fn the_wrong_account_is_flagged() {
    let mut p = pending(7);
    p.matches_requested = "someone_else".eq_ignore_ascii_case("harborfox_27");
    assert!(!p.identity().matches_requested);
}

#[test]
fn commit_refuses_mismatches() {
    let now = Instant::now();
    let c = |token: &str, user_id, pw: &str| SignupCommit { token: token.into(), user_id, password: Some(pw.into()) };
    assert!(check_commit(None, &c("t", 1, "pw"), now).is_err(), "nothing pending");
    let p = pending(1);
    assert!(check_commit(Some(&p), &c("other", 1, "pw"), now).is_err(), "wrong token");
    assert!(check_commit(Some(&p), &c("t", 2, "pw"), now).unwrap_err().contains("doesn't match"), "another user's identity");
    assert!(check_commit(Some(&p), &c("t", 1, ""), now).is_err(), "empty password");
    assert!(check_commit(Some(&p), &c("t", 1, "edited by the user"), now).is_ok());
    assert!(check_commit(Some(&p), &c("t", 1, "pw"), now + PENDING_FOR + Duration::from_secs(1)).is_err(), "expired");
}

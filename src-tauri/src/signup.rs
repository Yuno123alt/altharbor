//! Signup assistant (AltHarbor): creating a Roblox account through Roblox's own signup page.
//!
//! What it does:
//! - Suggests usernames from a base the user gives and generates a strong password from the
//!   OS CSPRNG (`getrandom`: BCryptGenRandom on Windows).
//! - Opens the official signup page (`webview::capture_signup`) with those two put into empty
//!   fields. The user enters accurate profile information (birthday and the rest) and does every
//!   captcha, email, phone or other verification themself. Nothing here solves, skips or
//!   automates verification, rotates proxies or submits the form.
//! - Once Roblox sets a session cookie, asks Roblox who it belongs to (bounded retries on rate
//!   limits) and holds the result as a pending signup. Nothing is saved yet.
//! - `commit` saves only after the user confirmed that identity and the password they actually
//!   used (edited or not). It refuses a pending signup that is gone or another user's, and never
//!   overwrites a stored account: one database transaction inserts the account and its password
//!   (both vault-encrypted) or writes nothing.
//!
//! One signup at a time; a new one may start `COOLDOWN` after the previous start. A pending
//! signup expires after `PENDING_FOR`. Secrets are `Secret` (zeroized, never Debug-printed).

use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, State};
use ts_rs::TS;

use crate::App;
use crate::error::{AppError, Result};
use crate::model::{AccountStatus, AccountSummary};
use crate::storage::NewAccount;
use crate::vault::Secret;

/// Between two signup windows.
const COOLDOWN: Duration = Duration::from_secs(30);
/// How long a captured, unconfirmed signup is kept.
const PENDING_FOR: Duration = Duration::from_secs(30 * 60);
/// Identity checks on a rate limit, at most.
const IDENTITY_TRIES: u32 = 3;
pub const PASSWORD_LEN: usize = 20;

const LOWER: &[u8] = b"abcdefghijkmnpqrstuvwxyz";
const UPPER: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZ";
const DIGITS: &[u8] = b"23456789";
const SYMBOLS: &[u8] = b"!#$%*+-=?@_";

/// AAD of an account's stored password.
pub fn password_aad(user_id: i64) -> Vec<u8> {
    format!("altharbor.password.{user_id}").into_bytes()
}

fn random_bytes(n: usize) -> Result<Vec<u8>> {
    let mut b = vec![0u8; n];
    getrandom::fill(&mut b).map_err(|e| AppError::Internal(format!("OS random number generator failed: {e}")))?;
    Ok(b)
}

/// An unbiased index below `n` (rejection sampling over one random byte at a time).
fn pick(n: usize, next: &mut impl FnMut() -> Result<u8>) -> Result<usize> {
    debug_assert!(n > 0 && n <= 256);
    let limit = 256 - (256 % n);
    loop {
        let b = next()? as usize;
        if b < limit {
            return Ok(b % n);
        }
    }
}

/// A byte source over the CSPRNG, refilled in blocks.
fn csprng() -> impl FnMut() -> Result<u8> {
    let mut buf: Vec<u8> = Vec::new();
    move || {
        if buf.is_empty() {
            buf = random_bytes(64)?;
        }
        Ok(buf.pop().unwrap_or(0))
    }
}

/// `len` characters with at least one of each class, shuffled (pure given `next`).
pub fn password_from(len: usize, next: &mut impl FnMut() -> Result<u8>) -> Result<String> {
    let len = len.clamp(12, 64);
    let classes: [&[u8]; 4] = [LOWER, UPPER, DIGITS, SYMBOLS];
    let all: Vec<u8> = classes.concat();
    let mut out: Vec<u8> = Vec::with_capacity(len);
    for c in classes {
        out.push(c[pick(c.len(), next)?]);
    }
    while out.len() < len {
        out.push(all[pick(all.len(), next)?]);
    }
    // Fisher-Yates, so the guaranteed classes aren't always first.
    for i in (1..out.len()).rev() {
        let j = pick(i + 1, next)?;
        out.swap(i, j);
    }
    Ok(String::from_utf8(out).expect("ASCII"))
}

pub fn generate_password() -> Result<Secret> {
    Ok(Secret::new(password_from(PASSWORD_LEN, &mut csprng())?))
}

/// Roblox's username rules: 3-20 characters, letters, digits and at most one underscore, which
/// may not start or end it (pure).
pub fn valid_username(u: &str) -> bool {
    (3..=20).contains(&u.len())
        && u.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
        && u.bytes().filter(|&b| b == b'_').count() <= 1
        && !u.starts_with('_')
        && !u.ends_with('_')
}

/// Up to `n` distinct valid names: the cleaned base with random digits (pure given `next`).
pub fn suggestions_from(base: &str, n: usize, next: &mut impl FnMut() -> Result<u8>) -> Result<Vec<String>> {
    let mut clean: String = base.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '_').collect();
    while clean.contains("__") {
        clean = clean.replace("__", "_");
    }
    let mut clean = clean.trim_matches('_').to_owned();
    // At most one underscore: keep the first.
    if let Some(i) = clean.find('_') {
        let (head, tail) = clean.split_at(i + 1);
        clean = format!("{head}{}", tail.replace('_', ""));
    }
    if clean.len() < 3 {
        clean = format!("Player{clean}");
    }
    clean.truncate(14);
    let clean = clean.trim_end_matches('_').to_owned();
    let mut out = Vec::new();
    let mut guard = 0;
    while out.len() < n.min(10) && guard < 200 {
        guard += 1;
        let digits = 2 + pick(5, next)?;
        let mut name = clean.clone();
        for _ in 0..digits {
            name.push((b'0' + pick(10, next)? as u8) as char);
        }
        name.truncate(20);
        if valid_username(&name) && !out.contains(&name) {
            out.push(name);
        }
    }
    Ok(out)
}

struct Pending {
    token: String,
    user_id: i64,
    username: String,
    display_name: String,
    cookie: Secret,
    password: Secret,
    at: Instant,
}

#[derive(Default)]
pub struct Signup {
    state: Mutex<SignupState>,
}

#[derive(Default)]
struct SignupState {
    /// A signup window is open.
    open: bool,
    last_start: Option<Instant>,
    pending: Option<Pending>,
}

impl Signup {
    fn lock(&self) -> std::sync::MutexGuard<'_, SignupState> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Drops the pending signup (its cookie and password are zeroized on drop).
    fn forget(&self) {
        self.lock().pending = None;
    }
}

/// What the user confirms before anything is saved.
#[derive(Serialize, TS, Clone, Debug)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct SignupIdentity {
    pub token: String,
    pub user_id: i64,
    pub username: String,
    pub display_name: String,
    /// The name Roblox reports is the one the assistant suggested (case-insensitive).
    pub matches_requested: bool,
    /// This user id is stored already: commit will refuse (nothing is overwritten).
    pub already_stored: bool,
}

#[derive(Deserialize, TS, Clone, Debug)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct SignupCommit {
    pub token: String,
    /// The user id the user confirmed on screen.
    pub user_id: i64,
    /// The password actually used on the signup page.
    pub password: String,
}

/// Checks the commit against the pending signup (pure).
fn check_commit(p: Option<&Pending>, c: &SignupCommit, now: Instant) -> std::result::Result<(), String> {
    let Some(p) = p else { return Err("No signup is waiting to be saved. Start again.".into()) };
    if p.token != c.token {
        return Err("This confirmation belongs to another signup. Start again.".into());
    }
    if now.duration_since(p.at) > PENDING_FOR {
        return Err("This signup waited too long and was discarded. Sign in to the account instead.".into());
    }
    if p.user_id != c.user_id {
        return Err("The confirmed account doesn't match the one Roblox signed in. Nothing was saved.".into());
    }
    let len = c.password.chars().count();
    if len == 0 || len > 256 {
        return Err("Enter the password you used: 1 to 256 characters.".into());
    }
    Ok(())
}

#[tauri::command]
pub fn signup_suggest(base: String) -> Result<Vec<String>> {
    suggestions_from(&base, 5, &mut csprng())
}

/// Opens the signup page and waits (up to 15 minutes) until Roblox signs the new account in,
/// then reports its identity. Saves nothing.
#[tauri::command]
pub async fn signup_start(app: AppHandle, s: State<'_, App>, username: String) -> Result<SignupIdentity> {
    if s.vault.is_locked() {
        return Err(AppError::Locked);
    }
    let username = username.trim().to_owned();
    if !valid_username(&username) {
        return Err(AppError::Invalid("Use 3 to 20 letters or digits, with at most one underscore not at the start or end.".into()));
    }
    {
        let mut st = s.signup.lock();
        if st.open {
            return Err(AppError::Invalid("A signup window is already open.".into()));
        }
        if let Some(left) = st.last_start.and_then(|t| COOLDOWN.checked_sub(t.elapsed())) {
            return Err(AppError::Invalid(format!("Wait {} s before opening another signup window.", left.as_secs() + 1)));
        }
        st.open = true;
        st.last_start = Some(Instant::now());
        st.pending = None;
    }
    let password = match generate_password() {
        Ok(p) => p,
        Err(e) => {
            s.signup.lock().open = false;
            return Err(e);
        }
    };
    let fill = crate::webview::LoginFill { username: username.clone(), password: Secret::new(password.expose()) };
    log::info!("signup: window opened");
    let captured = crate::webview::capture_signup(&app, &s.data_dir, &fill).await;
    s.signup.lock().open = false;
    let cookie = captured.inspect_err(|e| log::info!("signup: ended without an account: {e}"))?;
    // Who did Roblox just sign in? Rate limits are waited out a few times, never hammered.
    let mut tries = 0;
    let (user, rotated) = loop {
        tries += 1;
        match s.api.authenticated_user(0, &cookie).await {
            Ok(x) => break x,
            Err(AppError::RateLimited(secs)) if tries < IDENTITY_TRIES => {
                log::info!("signup: identity check rate-limited, waiting {secs} s (try {tries})");
                tokio::time::sleep(Duration::from_secs(secs.clamp(2, 60))).await;
            }
            Err(e) => return Err(e),
        }
    };
    let cookie = rotated.unwrap_or(cookie);
    let already_stored = s.db.account_id_for_user(user.id)?.is_some();
    let token = uuid::Uuid::new_v4().to_string();
    let identity = SignupIdentity {
        token: token.clone(),
        user_id: user.id,
        username: user.name.clone(),
        display_name: user.display_name.clone(),
        matches_requested: user.name.eq_ignore_ascii_case(&username),
        already_stored,
    };
    s.signup.lock().pending = Some(Pending { token, user_id: user.id, username: user.name, display_name: user.display_name, cookie, password, at: Instant::now() });
    log::info!("signup: captured user {} (awaiting confirmation)", identity.user_id);
    Ok(identity)
}

/// The generated password, for the confirmation dialog (shown on the user's request only).
#[tauri::command]
pub fn signup_generated_password(s: State<'_, App>, token: String) -> Result<String> {
    let st = s.signup.lock();
    match st.pending.as_ref() {
        Some(p) if p.token == token => Ok(p.password.expose().to_owned()),
        _ => Err(AppError::NotFound),
    }
}

/// Saves the confirmed account and password atomically; refuses to overwrite.
#[tauri::command]
pub async fn signup_commit(app: AppHandle, s: State<'_, App>, commit: SignupCommit) -> Result<AccountSummary> {
    if s.vault.is_locked() {
        return Err(AppError::Locked);
    }
    let pending = {
        let mut st = s.signup.lock();
        check_commit(st.pending.as_ref(), &commit, Instant::now()).map_err(AppError::Invalid)?;
        st.pending.take().expect("checked above")
    };
    let cookie_blob = s.vault.encrypt(&crate::vault::cookie_aad(pending.user_id), pending.cookie.expose().as_bytes())?;
    let pw_blob = s.vault.encrypt(&password_aad(pending.user_id), commit.password.as_bytes())?;
    let new = NewAccount {
        user_id: pending.user_id,
        username: &pending.username,
        display_name: &pending.display_name,
        cookie: &cookie_blob,
        status: AccountStatus::Valid,
        checked_at: Some(crate::commands::now_ms()),
    };
    match s.db.insert_new_account(&new, &pw_blob)? {
        Some(id) => {
            log::info!("signup: account {id} saved (user {})", pending.user_id);
            crate::commands::accounts_changed(&app);
            s.db.account(id)
        }
        None => {
            // Put it back: the user may want to see the identity again; nothing was written.
            s.signup.lock().pending = Some(pending);
            Err(AppError::Invalid("That Roblox account is already stored. It was not overwritten.".into()))
        }
    }
}

/// Closes an open signup window and discards anything pending.
#[tauri::command]
pub fn signup_cancel(app: AppHandle, s: State<'_, App>) {
    crate::webview::close_login(&app);
    s.signup.forget();
    log::info!("signup: cancelled");
}

#[cfg(test)]
mod tests {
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
        }
    }

    #[test]
    fn commit_refuses_mismatches() {
        let now = Instant::now();
        let c = |token: &str, user_id, pw: &str| SignupCommit { token: token.into(), user_id, password: pw.into() };
        assert!(check_commit(None, &c("t", 1, "pw"), now).is_err(), "nothing pending");
        let p = pending(1);
        assert!(check_commit(Some(&p), &c("other", 1, "pw"), now).is_err(), "wrong token");
        assert!(check_commit(Some(&p), &c("t", 2, "pw"), now).unwrap_err().contains("doesn't match"), "another user's identity");
        assert!(check_commit(Some(&p), &c("t", 1, ""), now).is_err(), "empty password");
        assert!(check_commit(Some(&p), &c("t", 1, "edited by the user"), now).is_ok());
        assert!(check_commit(Some(&p), &c("t", 1, "pw"), now + PENDING_FOR + Duration::from_secs(1)).is_err(), "expired");
    }
}

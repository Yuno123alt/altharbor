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
use tauri::{AppHandle, Emitter, State};
use ts_rs::TS;

use crate::App;
use crate::error::{AppError, Result};
use crate::model::{AccountStatus, AccountSummary};
use crate::storage::NewAccount;
use crate::vault::Secret;

#[cfg(test)]
mod tests;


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

/// A date of birth the user entered (memory only; it goes into Roblox's form and nowhere else).
#[derive(Serialize, Deserialize, TS, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct Birthday {
    pub year: u16,
    /// 1-12.
    pub month: u8,
    pub day: u8,
}

/// A real calendar date between 1900 and `this_year` (pure). Roblox decides what age it accepts.
pub fn valid_birthday(b: &Birthday, this_year: u16) -> bool {
    let leap = (b.year.is_multiple_of(4) && !b.year.is_multiple_of(100)) || b.year.is_multiple_of(400);
    let days = match b.month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if leap => 29,
        2 => 28,
        _ => return false,
    };
    (1900..=this_year).contains(&b.year) && (1..=days).contains(&b.day)
}

/// This year, as an upper bound for a birth year (a day off at a year's end at most).
fn this_year() -> u16 {
    let days = crate::commands::now_ms() / 86_400_000;
    (1970 + days * 400 / 146_097) as u16
}

/// What the user prepared in step 1: kept in memory while AltHarbor runs, never written anywhere.
#[derive(Default)]
struct Draft {
    username: String,
    birthday: Option<Birthday>,
    password: Option<Secret>,
}

struct Pending {
    token: String,
    user_id: i64,
    username: String,
    display_name: String,
    cookie: Secret,
    password: Secret,
    at: Instant,
    matches_requested: bool,
    /// None: the lookup failed, so it isn't known (a save still never overwrites).
    already_stored: Option<bool>,
}

impl Pending {
    fn identity(&self) -> SignupIdentity {
        SignupIdentity {
            token: self.token.clone(),
            user_id: self.user_id,
            username: self.username.clone(),
            display_name: self.display_name.clone(),
            matches_requested: self.matches_requested,
            already_stored: self.already_stored == Some(true),
            stored_unchecked: self.already_stored.is_none(),
        }
    }
}

/// Where the signup stands; the page shows the step that goes with it.
#[derive(Serialize, TS, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub enum SignupPhase {
    /// Step 1: the draft.
    Details,
    /// Roblox's window is open, waiting for the user there.
    Waiting,
    /// Roblox's window ended without AltHarbor seeing a new account (`stop` says how).
    Interrupted,
    /// Roblox signed an account in: confirm and save.
    Review,
    /// Saved in the vault.
    Saved,
}

/// How Roblox's window ended without a captured account.
#[derive(Serialize, TS, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub enum SignupStop {
    /// The user closed it (or Cancel did).
    Closed,
    /// It stayed open the whole time limit.
    TimedOut,
    /// Something else went wrong (`stopDetail`).
    Failed,
}

#[derive(Serialize, TS, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct SavedSignup {
    pub account_id: i64,
    pub username: String,
}

/// Everything the page needs to show the current step, also after navigating away and back.
/// No password: that is revealed only on request (`signup_password`).
#[derive(Serialize, TS, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct SignupStatus {
    pub phase: SignupPhase,
    pub username: String,
    pub birthday: Option<Birthday>,
    pub has_password: bool,
    /// Unix ms Roblox's window opened.
    pub waiting_since: Option<i64>,
    pub stop: Option<SignupStop>,
    pub stop_detail: Option<String>,
    pub identity: Option<SignupIdentity>,
    /// Seconds the captured signup is still kept.
    pub keep_secs: Option<u64>,
    pub saving: bool,
    pub saved: Option<SavedSignup>,
}

#[derive(Default)]
pub struct Signup {
    state: Mutex<SignupState>,
}

#[derive(Default)]
struct SignupState {
    /// Roblox's window is open.
    open: bool,
    last_start: Option<Instant>,
    waiting_since: Option<i64>,
    draft: Draft,
    stop: Option<(SignupStop, Option<String>)>,
    pending: Option<Pending>,
    /// A save is in progress: a second one, Cancel and Discard wait for it.
    saving: bool,
    saved: Option<SavedSignup>,
}

/// What a save writes, copied out of the pending signup, which stays put until the save succeeds.
struct ToSave {
    user_id: i64,
    username: String,
    display_name: String,
    cookie: Secret,
    password: Secret,
}

impl Signup {
    fn lock(&self) -> std::sync::MutexGuard<'_, SignupState> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn status_at(&self, now: Instant) -> SignupStatus {
        let st = self.lock();
        let phase = if st.saved.is_some() {
            SignupPhase::Saved
        } else if st.pending.is_some() {
            SignupPhase::Review
        } else if st.open {
            SignupPhase::Waiting
        } else if st.stop.is_some() {
            SignupPhase::Interrupted
        } else {
            SignupPhase::Details
        };
        SignupStatus {
            phase,
            username: st.draft.username.clone(),
            birthday: st.draft.birthday,
            has_password: st.draft.password.is_some(),
            waiting_since: if st.open { st.waiting_since } else { None },
            stop: st.stop.as_ref().map(|s| s.0),
            stop_detail: st.stop.as_ref().and_then(|s| s.1.clone()),
            identity: st.pending.as_ref().map(Pending::identity),
            keep_secs: st.pending.as_ref().map(|p| PENDING_FOR.saturating_sub(now.duration_since(p.at)).as_secs()),
            saving: st.saving,
            saved: st.saved.clone(),
        }
    }

    pub fn status(&self) -> SignupStatus {
        self.status_at(Instant::now())
    }

    /// Refuses a restart or quit (data-folder move, AltHarbor update) while Roblox's window is
    /// open or a captured account isn't saved: both live in memory only and would be lost.
    pub fn ensure_idle(&self) -> Result<()> {
        Self::busy(&self.lock())
    }

    /// Closing the window or quitting while Roblox's window is open or a captured account isn't
    /// saved would lose it: true keeps AltHarbor open, after `show` (the window) and `tell` (why).
    pub fn keeps_app_open(&self, show: impl FnOnce(), tell: impl FnOnce(String)) -> bool {
        let Err(e) = self.ensure_idle() else { return false };
        show();
        tell(e.to_string());
        true
    }

    fn busy(st: &SignupState) -> Result<()> {
        if st.open || st.pending.is_some() || st.saving {
            return Err(AppError::Invalid(tr!("Finish or cancel the signup in progress first.")));
        }
        Ok(())
    }

    /// Keeps the user's username and birthday; makes a password the first time.
    fn set_draft(&self, username: &str, birthday: Option<Birthday>, new_password: impl FnOnce() -> Result<Secret>) -> Result<()> {
        let mut st = self.lock();
        Self::busy(&st)?;
        st.saved = None;
        st.draft.username = username.trim().chars().take(20).collect();
        st.draft.birthday = birthday;
        if st.draft.password.is_none() {
            st.draft.password = Some(new_password()?);
        }
        Ok(())
    }

    fn new_password(&self, new_password: impl FnOnce() -> Result<Secret>) -> Result<()> {
        let mut st = self.lock();
        Self::busy(&st)?;
        st.draft.password = Some(new_password()?);
        Ok(())
    }

    /// Takes the window slot for a start; what it fills in.
    fn begin_start(&self, now: Instant, wall_ms: i64, year: u16) -> Result<(String, Secret, Birthday)> {
        let mut st = self.lock();
        if st.open {
            return Err(AppError::Invalid(tr!("Roblox's signup window is already open.")));
        }
        if st.pending.is_some() || st.saving {
            return Err(AppError::Invalid(tr!("Save or discard the account Roblox signed in first.")));
        }
        if let Some(left) = st.last_start.and_then(|t| COOLDOWN.checked_sub(now.duration_since(t))).filter(|d| !d.is_zero()) {
            return Err(AppError::Invalid(tr!("Wait {seconds} s before opening Roblox's page again.", seconds = left.as_secs() + 1)));
        }
        let d = &st.draft;
        if !valid_username(&d.username) {
            return Err(AppError::Invalid(tr!("Use 3 to 20 letters or digits, with at most one underscore not at the start or end.")));
        }
        let Some(birthday) = d.birthday.filter(|b| valid_birthday(b, year)) else {
            return Err(AppError::Invalid(tr!("Enter your date of birth.")));
        };
        let Some(password) = d.password.as_ref().map(|p| Secret::new(p.expose())) else {
            return Err(AppError::Invalid(tr!("Make a password first.")));
        };
        let username = d.username.clone();
        st.open = true;
        st.last_start = Some(now);
        st.waiting_since = Some(wall_ms);
        st.stop = None;
        st.saved = None;
        Ok((username, password, birthday))
    }

    /// Roblox's window ended without an account.
    fn stopped(&self, stop: SignupStop, detail: Option<String>) {
        let mut st = self.lock();
        st.open = false;
        st.stop = Some((stop, detail));
    }

    /// Roblox signed an account in; held until the user saves or discards it.
    fn captured(&self, p: Pending) {
        let mut st = self.lock();
        st.open = false;
        st.stop = None;
        st.pending = Some(p);
    }

    /// Checks the confirmation and marks a save in progress; the pending signup stays until it succeeds.
    fn begin_save(&self, c: &SignupCommit, now: Instant) -> Result<ToSave> {
        let mut st = self.lock();
        if st.saving {
            return Err(AppError::Invalid(tr!("This account is being saved already.")));
        }
        check_commit(st.pending.as_ref(), c, now).map_err(AppError::Invalid)?;
        let p = st.pending.as_ref().expect("checked above");
        let password = Secret::new(c.password.as_deref().unwrap_or(p.password.expose()));
        let save = ToSave { user_id: p.user_id, username: p.username.clone(), display_name: p.display_name.clone(), cookie: Secret::new(p.cookie.expose()), password };
        st.saving = true;
        Ok(save)
    }

    /// Ends a save: on success the signup is over (draft and pending gone); otherwise everything
    /// stays for another try, and an already stored account is said so.
    fn end_save(&self, token: &str, outcome: Result<Option<i64>>) -> Result<i64> {
        let mut st = self.lock();
        st.saving = false;
        match outcome {
            Ok(Some(id)) => {
                let username = st.pending.take().filter(|p| p.token == token).map(|p| p.username).unwrap_or_default();
                st.draft = Draft::default();
                st.stop = None;
                st.saved = Some(SavedSignup { account_id: id, username });
                Ok(id)
            }
            Ok(None) => {
                if let Some(p) = st.pending.as_mut() {
                    p.already_stored = Some(true);
                }
                Err(AppError::Invalid(tr!("This Roblox account is already in AltHarbor. It wasn't saved again or overwritten.")))
            }
            Err(e) => Err(e),
        }
    }

    /// The password to show: the captured signup's, else the draft's. Like Start and Save, nothing
    /// secret leaves while the vault is locked, also when it locked during a signup.
    fn password(&self, vault: &crate::vault::Vault) -> Result<String> {
        if vault.is_locked() {
            return Err(AppError::Locked);
        }
        let st = self.lock();
        st.pending.as_ref().map(|p| &p.password).or(st.draft.password.as_ref()).map(|p| p.expose().to_owned()).ok_or(AppError::NotFound)
    }

    /// Cancel / Discard: a captured signup is dropped (the caller closes the window);
    /// `keep_draft` keeps the name, birthday and password for another try.
    fn cancel(&self, keep_draft: bool) -> Result<()> {
        let mut st = self.lock();
        if st.saving {
            return Err(AppError::Invalid(tr!("Wait for the save to finish.")));
        }
        st.pending = None;
        st.stop = None;
        st.saved = None;
        if !keep_draft {
            st.draft = Draft::default();
        }
        Ok(())
    }
}

/// What the user confirms before anything is saved.
#[derive(Serialize, TS, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct SignupIdentity {
    pub token: String,
    pub user_id: i64,
    pub username: String,
    pub display_name: String,
    /// The name Roblox reports is the one the user chose (case-insensitive).
    pub matches_requested: bool,
    /// This user id is stored already: a save will refuse (nothing is overwritten).
    pub already_stored: bool,
    /// The check whether it is stored failed: not known either way, never "new". A save still
    /// refuses a stored account.
    pub stored_unchecked: bool,
}

#[derive(Deserialize, TS, Clone, Debug)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct SignupCommit {
    pub token: String,
    /// The user id the user confirmed on screen.
    pub user_id: i64,
    /// The password to save when the user changed it here (it must be the one used on Roblox's
    /// page; this changes only what AltHarbor saves). None: the generated one.
    #[ts(optional)]
    pub password: Option<String>,
}

/// Checks the commit against the pending signup (pure).
fn check_commit(p: Option<&Pending>, c: &SignupCommit, now: Instant) -> std::result::Result<(), String> {
    let Some(p) = p else { return Err(tr!("No signup is waiting to be saved. Start again.")) };
    if p.token != c.token {
        return Err(tr!("This confirmation belongs to another signup. Start again."));
    }
    if now.duration_since(p.at) > PENDING_FOR {
        return Err(tr!("This signup waited too long and was discarded. The account exists on Roblox: add it with Sign in."));
    }
    if p.user_id != c.user_id {
        return Err(tr!("The confirmed account doesn't match the one Roblox signed in. Nothing was saved."));
    }
    if let Some(pw) = &c.password {
        let len = pw.chars().count();
        if len == 0 || len > 256 {
            return Err(tr!("Enter the password you used: 1 to 256 characters."));
        }
    }
    Ok(())
}

/// The result of a username lookup. Never "available": Roblox decides on its own page.
#[derive(Serialize, TS, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase", tag = "kind")]
#[ts(export)]
pub enum NameCheck {
    /// Invalid by Roblox's rules; not looked up.
    Invalid,
    /// A Roblox user has (or had) this name.
    Taken,
    /// No Roblox user has this name now. Roblox may still refuse it.
    NotFound,
    /// Roblox is limiting lookups.
    RateLimited { seconds: u64 },
    /// The lookup failed (network); Roblox's page checks the name too.
    Failed,
}

/// From the users-by-name answer (pure). It matches past names too, so any user returned means taken.
fn name_check(name: &str, found: Result<Vec<String>>) -> NameCheck {
    if !valid_username(name) {
        return NameCheck::Invalid;
    }
    match found {
        Ok(names) if names.is_empty() => NameCheck::NotFound,
        Ok(_) => NameCheck::Taken,
        Err(AppError::RateLimited(s)) => NameCheck::RateLimited { seconds: s.max(1) },
        Err(_) => NameCheck::Failed,
    }
}

/// How the window ending maps to what the page says (pure). `elapsed`: how long it was open.
fn stop_of(e: &AppError, elapsed: Duration) -> (SignupStop, Option<String>) {
    match e {
        AppError::Cancelled => (SignupStop::Closed, None),
        _ if elapsed >= crate::webview::LOGIN_TIMEOUT => (SignupStop::TimedOut, None),
        other => (SignupStop::Failed, Some(other.to_string())),
    }
}

fn changed(app: &AppHandle, s: &App) {
    let _ = app.emit("signup://status", s.signup.status());
}

#[tauri::command]
pub fn signup_suggest(base: String) -> Result<Vec<String>> {
    suggestions_from(&base, 5, &mut csprng())
}

#[tauri::command]
pub fn signup_status(s: State<'_, App>) -> SignupStatus {
    s.signup.status()
}

/// Keeps the step-1 details (and makes a password the first time).
#[tauri::command]
pub fn signup_draft(app: AppHandle, s: State<'_, App>, username: String, birthday: Option<Birthday>) -> Result<SignupStatus> {
    s.signup.set_draft(&username, birthday, generate_password)?;
    changed(&app, &s);
    Ok(s.signup.status())
}

#[tauri::command]
pub fn signup_new_password(app: AppHandle, s: State<'_, App>) -> Result<SignupStatus> {
    s.signup.new_password(generate_password)?;
    changed(&app, &s);
    Ok(s.signup.status())
}

/// The password on request (Show): the captured signup's, else the draft's.
#[tauri::command]
pub fn signup_password(s: State<'_, App>) -> Result<String> {
    s.signup.password(&s.vault)
}

/// Looks the name up on Roblox. "Not found" never means available: Roblox decides on its page.
#[tauri::command]
pub async fn signup_check_name(s: State<'_, App>, username: String) -> Result<NameCheck> {
    let name = username.trim().to_owned();
    if !valid_username(&name) {
        return Ok(NameCheck::Invalid);
    }
    let found = s.api.users_by_name(std::slice::from_ref(&name)).await.map(|v| v.into_iter().map(|u| u.name).collect());
    Ok(name_check(&name, found))
}

/// Opens Roblox's signup page with the draft filled in and waits (up to 15 minutes) for Roblox to
/// sign the new account in, then holds its identity for review. Saves nothing. Progress goes out
/// as `signup://status`, so the page can be left and come back to.
#[tauri::command]
pub async fn signup_start(app: AppHandle, s: State<'_, App>) -> Result<SignupStatus> {
    if s.vault.is_locked() {
        return Err(AppError::Locked);
    }
    let (username, password, birthday) = s.signup.begin_start(Instant::now(), crate::commands::now_ms(), this_year())?;
    changed(&app, &s);
    let opened = Instant::now();
    log::info!("signup: window opened");
    let fill = crate::webview::SignupFill { username: username.clone(), password, birthday: (birthday.year, birthday.month, birthday.day) };
    let cookie = match crate::webview::capture_signup(&app, &s.data_dir, &fill).await {
        Ok(c) => c,
        Err(e) => {
            log::info!("signup: window ended without an account ({})", e.kind());
            let (stop, detail) = stop_of(&e, opened.elapsed());
            s.signup.stopped(stop, detail);
            changed(&app, &s);
            return Ok(s.signup.status());
        }
    };
    // Who did Roblox just sign in? Rate limits are waited out a few times, never hammered.
    let mut tries = 0;
    let identity = loop {
        tries += 1;
        match s.api.authenticated_user(0, &cookie).await {
            Ok(x) => break Ok(x),
            Err(AppError::RateLimited(secs)) if tries < IDENTITY_TRIES => {
                log::info!("signup: identity check rate-limited, waiting {secs} s (try {tries})");
                tokio::time::sleep(Duration::from_secs(secs.clamp(2, 60))).await;
            }
            Err(e) => break Err(e),
        }
    };
    let (user, rotated) = match identity {
        Ok(x) => x,
        Err(e) => {
            s.signup.stopped(SignupStop::Failed, Some(tr!("Roblox created a session, but AltHarbor couldn't check whose it is: {why}", why = e)));
            changed(&app, &s);
            return Ok(s.signup.status());
        }
    };
    let cookie = rotated.unwrap_or(cookie);
    // Never `?` here: the window slot is still taken and the new account would be lost. A failed
    // lookup only loses the early warning; the save itself refuses a stored account.
    let already_stored = match s.db.account_id_for_user(user.id) {
        Ok(id) => Some(id.is_some()),
        Err(e) => {
            log::warn!("signup: couldn't check whether user {} is stored ({})", user.id, e.kind());
            None
        }
    };
    let password = s.signup.lock().draft.password.as_ref().map(|p| Secret::new(p.expose())).unwrap_or_else(|| Secret::new(""));
    let p = Pending {
        token: uuid::Uuid::new_v4().to_string(),
        user_id: user.id,
        matches_requested: user.name.eq_ignore_ascii_case(&username),
        username: user.name,
        display_name: user.display_name,
        cookie,
        password,
        at: Instant::now(),
        already_stored,
    };
    log::info!("signup: captured user {} (awaiting confirmation)", p.user_id);
    s.signup.captured(p);
    changed(&app, &s);
    Ok(s.signup.status())
}

/// How many of Roblox's signup fields the page has filled (counts only); None when it can't tell.
#[tauri::command]
pub async fn signup_fill_report(app: AppHandle) -> Option<crate::webview::FillReport> {
    crate::webview::fill_report(&app).await
}

/// Brings Roblox's signup window to the front.
#[tauri::command]
pub fn signup_show_window(app: AppHandle) {
    crate::webview::focus_login(&app);
}

/// Saves the confirmed account and password atomically through the vault; never overwrites.
/// A failed save keeps the signup for another try.
#[tauri::command]
pub async fn signup_commit(app: AppHandle, s: State<'_, App>, commit: SignupCommit) -> Result<AccountSummary> {
    if s.vault.is_locked() {
        return Err(AppError::Locked);
    }
    let save = s.signup.begin_save(&commit, Instant::now())?;
    changed(&app, &s);
    let outcome = (|| {
        let cookie_blob = s.vault.encrypt(&crate::vault::cookie_aad(save.user_id), save.cookie.expose().as_bytes())?;
        let pw_blob = s.vault.encrypt(&password_aad(save.user_id), save.password.expose().as_bytes())?;
        let new = NewAccount {
            user_id: save.user_id,
            username: &save.username,
            display_name: &save.display_name,
            cookie: &cookie_blob,
            status: AccountStatus::Valid,
            checked_at: Some(crate::commands::now_ms()),
        };
        s.db.insert_new_account(&new, &pw_blob)
    })();
    if let Err(e) = &outcome {
        log::warn!("signup: saving user {} failed, kept for another try ({})", save.user_id, e.kind());
    }
    let id = s.signup.end_save(&commit.token, outcome);
    changed(&app, &s);
    let id = id?;
    log::info!("signup: account {id} saved (user {})", save.user_id);
    crate::commands::accounts_changed(&app);
    s.db.account(id)
}

/// Cancel, Back and Discard (`keepDraft`: the same name and password stay) or start over ("Create
/// another"): closes Roblox's window and drops a captured, unsaved signup. Cancel while Roblox's
/// window is open lands on Interrupted, not the details: the start task records the window closing
/// after this, and that page's recovery steps stay right if the user already submitted on Roblox.
#[tauri::command]
pub fn signup_cancel(app: AppHandle, s: State<'_, App>, keep_draft: bool) -> Result<SignupStatus> {
    s.signup.cancel(keep_draft)?;
    crate::webview::close_login(&app);
    log::info!("signup: cancelled");
    changed(&app, &s);
    Ok(s.signup.status())
}

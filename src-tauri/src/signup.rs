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
}

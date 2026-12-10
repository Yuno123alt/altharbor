//! AltHarbor's own updates (Roblox's are `launcher::update`): the app-facing state machine and
//! commands. The parts are in `update`.
//!
//! **Channel:** `CHANNEL` names AltHarbor's private releases repository and release key (public
//! half only). Set it to None to switch updates off: every entry point (`check`, `download`, `install`, the token commands and the start-up
//! loop) refuses at `configured` before any network or file access. The upstream project's release
//! address, key and installer are gone on purpose: its releases never install over AltHarbor.
//!
//! With a channel:
//! 1. **Check** (automatic every 6 hours while `settings.self_update` is on, or Check now): the
//!    latest release's signed manifest is fetched with the token and verified; only a strictly
//!    newer version is offered. Nothing else downloads.
//! 2. **Download** (only when you ask): streamed with progress and cancel, capped at the signed
//!    size, then size, SHA-256 and the exe's own version resource are checked before it is staged.
//! 3. **Install and restart** (only when you ask): refused while Roblox clients run (AltHarbor
//!    never closes them; checked again right before), or while a launch, batch, auto-rejoin, Roblox
//!    install or unsaved signup runs. Then the hold goes on, the staged file is re-checked, the
//!    database snapshot is taken under the hold, the old version's watchdog copy is started and
//!    AltHarbor quits; the watchdog switches the exe and judges the new version's health.

use std::cell::RefCell;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager};

use crate::App;
use crate::error::{AppError, Result};
use crate::model::AppUpdate;
use crate::update::channel::{self, Endpoints, Repo, Token};
use crate::update::manifest::{self, Manifest, Notes, Trust, Verified};
use crate::update::swap::{self, Journal, Phase, RealFs};
use crate::update::{crypto, hold, watchdog};

#[cfg(test)]
mod tests;


pub const UPDATE_EVENT: &str = "app://update";
pub const STATE_EVENT: &str = "app://update-state";
const CURRENT: &str = env!("CARGO_PKG_VERSION");
const CHECK_EVERY: Duration = Duration::from_secs(6 * 60 * 60);
const TEMP_PREFIX: &str = "altharbor-update-";
/// What the inherited updater left in %TEMP%: still swept at start.
const OLD_TEMP_PREFIX: &str = "roalt-update-";
pub const MANIFEST_ASSET: &str = "altharbor-manifest.json";
pub const SIGNATURE_ASSET: &str = "altharbor-manifest.json.sig";

/// Where AltHarbor's own releases come from and the key they must be signed with.
pub struct Channel {
    pub repo: Repo,
    /// The release signing key: P-256, uncompressed X‖Y, 128 hex digits. Its private half is
    /// never in this repository, the app, or any log.
    pub public_key: &'static str,
    pub key_id: &'static str,
    pub name: &'static str,
    /// Only a test channel accepts test keys.
    pub allow_test_key: bool,
}

/// AltHarbor's private release channel (2026-11-15): the release repository and the public half
/// of the release signing key. Nothing is fetched until you save a read-only token in Settings ›
/// About, and nothing downloads or installs without your click. With `None`, every update entry
/// point refuses (`configured`) before any network or file access.
const CHANNEL: Option<&Channel> = Some(&Channel {
    repo: Repo { owner: "Yuno123alt", name: "altharbor-releases" },
    public_key: "542471c52f1222593d27853a3c8752dfe4b08ab4cace320dc6c0907972a7387fcccb9e40dc570dafee66fb68f6b3cead303b780d6be2e7ca69afe897ec0d5c0d",
    key_id: "ah-3a28ddcea20fe36b",
    name: "stable",
    allow_test_key: false,
});

fn configured(ch: Option<&Channel>) -> Result<&Channel> {
    ch.ok_or_else(|| {
        AppError::Invalid(tr!("AltHarbor updates aren't set up yet: there is no AltHarbor release channel or signing key. Nothing was downloaded or run."))
    })
}

/// What the update dialog shows.
#[derive(Serialize, Clone, Debug, PartialEq)]
#[serde(tag = "state", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum UpdateState {
    NotConfigured,
    NoToken,
    Idle,
    Checking,
    UpToDate,
    Available { version: String, notes: Notes, size: u64 },
    Downloading { version: String, done: u64, total: u64 },
    /// `install_on_quit`: automatic installation is on and not postponed, so quitting installs it.
    Ready { version: String, notes: Notes, roblox_clients: usize, install_on_quit: bool },
    Installing { version: String },
    Failed { why: String },
}

/// A newer release that verified, and where its exe is.
#[derive(Clone, Debug, PartialEq)]
pub struct Found {
    pub manifest: Manifest,
    pub exe_asset: u64,
}

pub struct SelfUpdater {
    available: Mutex<Option<String>>,
    state: Mutex<UpdateState>,
    found: Mutex<Option<Found>>,
    cancel: Arc<AtomicBool>,
    /// A check, download or install is running.
    busy: AtomicBool,
    /// The UI has painted (`update_ui_mounted`); the first automatic check waits for it.
    ui_ready: AtomicBool,
    ui_notify: tokio::sync::Notify,
    /// Postpone: the downloaded update isn't installed when AltHarbor quits this time.
    postponed: AtomicBool,
}

impl Default for SelfUpdater {
    fn default() -> Self {
        Self::new()
    }
}

impl SelfUpdater {
    pub fn new() -> Self {
        SelfUpdater {
            available: Mutex::new(None),
            state: Mutex::new(if CHANNEL.is_none() { state_after(&crate::update::journal_path(), UpdateState::NotConfigured) } else { initial_state() }),
            found: Mutex::new(None),
            cancel: Arc::new(AtomicBool::new(false)),
            busy: AtomicBool::new(false),
            ui_ready: AtomicBool::new(false),
            ui_notify: tokio::sync::Notify::new(),
            postponed: AtomicBool::new(false),
        }
    }

    /// AltHarbor is quitting for its own update (Roblox's auto-update waits for this).
    pub fn installing(&self) -> bool {
        matches!(*lock(&self.state), UpdateState::Installing { .. })
    }
}

/// After a rollback the old version says why, once.
fn initial_state() -> UpdateState {
    state_after(&crate::update::journal_path(), UpdateState::Idle)
}

/// `otherwise`, or the rollback message when the last switch was rolled back.
fn state_after(journal: &Path, otherwise: UpdateState) -> UpdateState {
    match swap::load(journal) {
        Ok(Some(j)) if j.phase == Phase::RolledBack && j.new_version != CURRENT => UpdateState::Failed {
            why: tr!(
                "AltHarbor {new} couldn't start, so you're back on {old}. Nothing you saved was lost. ({why})",
                new = j.new_version,
                old = j.old_version,
                why = j.outcome.unwrap_or_default()
            ),
        },
        _ => otherwise,
    }
}

/// Clears `flag` when dropped.
fn scopeguard_flag(flag: &'static AtomicBool) -> impl Drop {
    struct Clear(&'static AtomicBool);
    impl Drop for Clear {
        fn drop(&mut self) {
            self.0.store(false, Ordering::SeqCst);
        }
    }
    Clear(flag)
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn token_path() -> PathBuf {
    crate::update::updates_dir().join("update-token.bin")
}

fn staging_dir() -> PathBuf {
    crate::update::updates_dir().join("staging")
}

fn trust<'a>(ch: &'a Channel, public: &'a [u8; 64], current_schema: i64) -> Trust<'a> {
    Trust { public, key_id: ch.key_id, channel: ch.name, allow_test_key: ch.allow_test_key, current_version: CURRENT, current_schema }
}

fn public_key(ch: &Channel) -> Result<[u8; 64]> {
    crypto::unhex::<64>(ch.public_key).ok_or_else(|| {
        AppError::Invalid(tr!("AltHarbor updates aren't set up yet: there is no AltHarbor release channel or signing key. Nothing was downloaded or run."))
    })
}

fn set_state(app: &AppHandle, st: UpdateState) {
    *lock(&app.state::<App>().self_update.state) = st.clone();
    let _ = app.emit(STATE_EVENT, st);
}

/// Checks are on and so is automatic installation (both read now, never cached).
fn auto_on(s: &App) -> bool {
    s.db.settings().is_ok_and(|v| v.self_update && v.auto_install)
}

/// The last switch to `version` failed and was rolled back on this PC: AltHarbor doesn't try it
/// again by itself (it is still offered, and Install still works), or every quit would repeat it.
fn rolled_back(version: &str) -> bool {
    matches!(swap::load(&crate::update::journal_path()), Ok(Some(j)) if j.phase == Phase::RolledBack && j.new_version == version)
}

/// "Ready" for `version`, with the Roblox count and whether quitting installs it as they are now.
fn ready(s: &App, version: &str, notes: &Notes) -> UpdateState {
    let install_on_quit = auto_on(s) && !s.self_update.postponed.load(Ordering::SeqCst) && !rolled_back(version);
    UpdateState::Ready { version: version.into(), notes: notes.clone(), roblox_clients: roblox_clients(), install_on_quit }
}

pub fn state(s: &App) -> UpdateState {
    lock(&s.self_update.state).clone()
}

/// This build's version and the newer one found last (no network).
pub fn status(s: &App) -> AppUpdate {
    AppUpdate { current: CURRENT.into(), available: lock(&s.self_update.available).clone() }
}

/// The latest release on `repo`: its signed manifest verified; the exe asset named and sized as
/// the manifest says. None when nothing newer is signed.
pub async fn find(http: &reqwest::Client, ep: &Endpoints, repo: Repo, token: &Token, t: &Trust<'_>) -> Result<Option<Found>> {
    let assets = channel::latest(http, ep, repo, token).await?;
    let one = |name: &str| assets.iter().find(|a| a.name == name);
    let (Some(m), Some(sig)) = (one(MANIFEST_ASSET), one(SIGNATURE_ASSET)) else {
        log::warn!("update: the latest release has no signed manifest");
        return Err(AppError::Invalid(tr!("The latest release has no signed AltHarbor release information, so it was ignored. Nothing was downloaded.")));
    };
    let sig = channel::small_asset(http, ep, repo, token, sig.id, manifest::MAX_SIG).await?;
    let bytes = channel::small_asset(http, ep, repo, token, m.id, manifest::MAX_MANIFEST).await?;
    let manifest = match manifest::verify(&bytes, &sig, t)? {
        Verified::NotNewer(v) => {
            log::info!("update: latest signed release is {v}; this is {CURRENT}");
            return Ok(None);
        }
        Verified::Newer(m) => m,
    };
    let exe = one(&manifest.file_name).filter(|a| a.size == manifest.size).ok_or_else(|| {
        AppError::Invalid(tr!("The latest release's file doesn't match its signed release information, so it was ignored. Nothing was downloaded."))
    })?;
    Ok(Some(Found { exe_asset: exe.id, manifest }))
}

fn begin(s: &App) -> Result<BusyGuard<'_>> {
    s.self_update
        .busy
        .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
        .map_err(|_| AppError::Busy(tr!("An AltHarbor update step is already running.")))?;
    Ok(BusyGuard(&s.self_update.busy))
}

struct BusyGuard<'a>(&'a AtomicBool);
impl Drop for BusyGuard<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

fn token() -> Result<Token> {
    channel::load_token(&token_path())?.ok_or_else(|| AppError::Invalid(tr!("Add your update token first (Settings, About).")))
}

/// Asks the channel now; refused (no network) while there is none.
pub async fn check(app: &AppHandle) -> Result<AppUpdate> {
    let ch = configured(CHANNEL)?;
    let s = app.state::<App>();
    let _busy = begin(&s)?;
    let key = public_key(ch)?;
    // Test builds only (`update-e2e`): a local release folder answers instead of GitHub.
    #[cfg(feature = "update-e2e")]
    let local = e2e::offer_dir();
    #[cfg(not(feature = "update-e2e"))]
    let local: Option<PathBuf> = None;
    let token = match local {
        Some(_) => None,
        None => match token() {
            Ok(t) => Some(t),
            Err(e) => {
                set_state(app, UpdateState::NoToken);
                return Err(e);
            }
        },
    };
    let schema = s.db.schema()?;
    let prior = lock(&s.self_update.state).clone();
    if announces_checking(&prior) {
        set_state(app, UpdateState::Checking);
    }
    let result = match (&local, &token) {
        #[cfg(feature = "update-e2e")]
        (Some(dir), _) => e2e::offered(dir, schema),
        (_, Some(token)) => {
            let ep = Endpoints::github();
            find(&channel::client(&ep)?, &ep, ch.repo, token, &trust(ch, &key, schema)).await
        }
        _ => Ok(None),
    };
    match &result {
        Ok(Some(f)) => {
            *lock(&s.self_update.available) = Some(f.manifest.version.clone());
            *lock(&s.self_update.found) = Some(f.clone());
            if keeps_ready(&prior, &f.manifest.version) {
                set_state(app, prior);
            } else {
                set_state(app, UpdateState::Available { version: f.manifest.version.clone(), notes: f.manifest.notes.clone(), size: f.manifest.size });
            }
        }
        Ok(None) => {
            *lock(&s.self_update.available) = None;
            set_state(app, UpdateState::UpToDate);
        }
        // An offer on screen stays; the caller (Check now) still gets the error.
        Err(e) if announces_checking(&prior) => set_state(app, UpdateState::Failed { why: e.to_string() }),
        Err(_) => {}
    }
    result.map(|_| status(&s))
}

/// Downloads the release found by `check` in the background (progress in `app://update-state`).
pub async fn download(app: &AppHandle) -> Result<()> {
    let ch = configured(CHANNEL)?;
    let s = app.state::<App>();
    let found = lock(&s.self_update.found).clone().ok_or_else(|| AppError::Invalid(tr!("Check for updates first.")))?;
    // Test builds only (`update-e2e`): the local release folder's exe instead of GitHub's.
    #[cfg(feature = "update-e2e")]
    let local = e2e::offer_dir();
    #[cfg(not(feature = "update-e2e"))]
    let local: Option<PathBuf> = None;
    let token = if local.is_some() { None } else { Some(token()?) };
    let busy = begin(&s)?;
    std::mem::forget(busy);
    s.self_update.cancel.store(false, Ordering::SeqCst);
    let app = app.clone();
    let repo = ch.repo;
    tauri::async_runtime::spawn(async move {
        let s = app.state::<App>();
        let m = found.manifest.clone();
        let staging = staging_dir();
        let result = async {
            std::fs::create_dir_all(&staging)?;
            let partial = staging.join(format!("{}.partial", m.file_name));
            let staged = staging.join(&m.file_name);
            let ep = Endpoints::github();
            let http = channel::client(&ep)?;
            let version = m.version.clone();
            let last = Mutex::new(std::time::Instant::now() - Duration::from_secs(1));
            let progress = |done: u64, total: u64| {
                let mut l = lock(&last);
                if l.elapsed() >= Duration::from_millis(200) || done == total {
                    *l = std::time::Instant::now();
                    set_state(&app, UpdateState::Downloading { version: version.clone(), done, total });
                }
            };
            match (&local, &token) {
                (Some(dir), _) => {
                    std::fs::copy(dir.join(&m.file_name), &partial)?;
                    progress(m.size, m.size);
                }
                (None, Some(token)) => channel::download(&http, &ep, repo, token, found.exe_asset, m.size, &partial, &progress, &s.self_update.cancel).await?,
                (None, None) => return Err(AppError::Internal("no update token".into())),
            }
            let (p, st, mm) = (partial.clone(), staged.clone(), m.clone());
            crate::launcher::update::blocking(move || channel::stage(&p, &st, &mm)).await
        }
        .await;
        s.self_update.busy.store(false, Ordering::SeqCst);
        match result {
            Ok(()) => {
                set_state(&app, ready(&s, &m.version, &m.notes));
                watch_roblox(app.clone());
            }
            Err(AppError::Cancelled) => {
                set_state(&app, UpdateState::Available { version: m.version.clone(), notes: m.notes.clone(), size: m.size });
            }
            Err(e) => set_state(&app, UpdateState::Failed { why: e.to_string() }),
        }
    });
    Ok(())
}

pub fn cancel(app: &AppHandle) {
    app.state::<App>().self_update.cancel.store(true, Ordering::SeqCst);
}

/// Running Roblox clients, plus Roblox's own installer or launcher if it runs.
fn roblox_clients() -> usize {
    crate::instances::process::roblox_processes().len() + usize::from(crate::instances::process::installer_running())
}

/// While "Ready", keeps the Roblox client count current so the dialog can enable Install.
fn watch_roblox(app: AppHandle) {
    static WATCHING: AtomicBool = AtomicBool::new(false);
    if WATCHING.swap(true, Ordering::SeqCst) {
        return;
    }
    tauri::async_runtime::spawn(async move {
        let _done = scopeguard_flag(&WATCHING);
        loop {
            tokio::time::sleep(Duration::from_secs(3)).await;
            let st = state(&app.state::<App>());
            let UpdateState::Ready { version, notes, roblox_clients: was, install_on_quit } = st else { return };
            let now = roblox_clients();
            if now != was {
                set_state(&app, UpdateState::Ready { version, notes, roblox_clients: now, install_on_quit });
            }
        }
    });
}

/// What an install does outside itself, so tests can see every step it reaches.
pub trait InstallIo {
    /// Refused while a launch, batch, auto-rejoin, Roblox install or unsaved signup runs.
    fn idle(&self) -> Result<()>;
    fn roblox_clients(&self) -> usize;
    fn schema(&self) -> Result<i64>;
    /// The database snapshot; the database stays locked from then on.
    fn snapshot(&self, to: &Path) -> Result<()>;
    fn start_watchdog(&self, watchdog_exe: &Path, journal: &Path) -> Result<()>;
}

/// Where the install's files go.
pub struct Places {
    pub exe: PathBuf,
    pub updates: PathBuf,
    pub db: PathBuf,
    /// Installed as AltHarbor quits: the new version starts hidden and quits once healthy.
    pub quiet: bool,
}

/// Steps 1–2 of the switch, in the old version. On success the watchdog runs and the caller quits.
/// On any refusal or error the hold is released and nothing is left changed.
pub fn begin_install(found: &Found, staged: &Path, places: &Places, io: &dyn InstallIo) -> Result<Journal> {
    let m = &found.manifest;
    let waiting = |n: usize| AppError::Wait(trn!(n as u64, "Close the Roblox client first: AltHarbor never closes them for you.", "Close the {n} Roblox clients first: AltHarbor never closes them for you."));
    // Before the hold, so a refusal changes nothing.
    let n = io.roblox_clients();
    if n > 0 {
        return Err(waiting(n));
    }
    if !hold::begin_installing() {
        return Err(AppError::Busy(tr!("An AltHarbor update step is already running.")));
    }
    let result = (|| {
        // With the hold on: a launch starting now is either refused by it or seen here.
        io.idle()?;
        let n = io.roblox_clients();
        if n > 0 {
            return Err(waiting(n));
        }
        drop(channel::check_file(staged, m)?);
        let run = uuid::Uuid::new_v4().to_string();
        let mut j = Journal {
            format: swap::JOURNAL_FORMAT.into(),
            run,
            phase: Phase::Prepared,
            old_version: CURRENT.into(),
            new_version: m.version.clone(),
            old_schema: io.schema()?,
            exe: places.exe.clone(),
            staged: staged.to_owned(),
            staged_sha256: crypto::hex(&m.sha256),
            staged_size: m.size,
            db: places.db.clone(),
            snapshot: places.updates.join(format!("roalt.db.pre-{}", m.version)),
            watchdog_exe: places.updates.join(format!("watchdog-{CURRENT}.exe")),
            old_pid: std::process::id(),
            new_pid: None,
            restore_db: false,
            outcome: None,
            quiet: places.quiet,
        };
        let jpath = places.updates.join("journal.json");
        if let Ok(Some(old)) = swap::load(&jpath)
            && !old.finished()
        {
            return Err(AppError::Invalid(tr!("An earlier AltHarbor update hasn't finished. Restart AltHarbor first.")));
        }
        let snap = j.snapshot.clone();
        let prepared = swap::prepare(&jpath, &mut j, &RealFs, &mut || io.snapshot(&snap)).and_then(|()| io.start_watchdog(&j.watchdog_exe, &jpath));
        if let Err(e) = prepared {
            // Nothing was moved: the exe is untouched. Record it as undone.
            let _ = swap::rollback(&jpath, &mut j, &RealFs, &e.to_string());
            return Err(e);
        }
        Ok(j)
    })();
    if result.is_err() {
        hold::end_installing();
    }
    result
}

struct RealInstall<'a> {
    s: &'a App,
    held: RefCell<Option<MutexGuard<'a, rusqlite::Connection>>>,
}

impl InstallIo for RealInstall<'_> {
    fn idle(&self) -> Result<()> {
        idle(self.s)
    }
    fn roblox_clients(&self) -> usize {
        roblox_clients()
    }
    fn schema(&self) -> Result<i64> {
        self.s.db.schema()
    }
    fn snapshot(&self, to: &Path) -> Result<()> {
        let (guard, _) = self.s.db.snapshot_and_hold(to)?;
        *self.held.borrow_mut() = Some(guard);
        Ok(())
    }
    fn start_watchdog(&self, watchdog_exe: &Path, journal: &Path) -> Result<()> {
        const DETACHED_PROCESS: u32 = 0x0000_0008;
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        std::process::Command::new(watchdog_exe)
            .arg(watchdog::ARG)
            .arg(journal)
            .creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP)
            .spawn()
            .map(drop)
            .map_err(|e| AppError::Internal(tr!("AltHarbor couldn't start its update helper ({why}). Nothing was changed.", why = e)))
    }
}

/// Install and restart: refused before anything else while no channel is set up.
pub async fn install(app: &AppHandle) -> Result<()> {
    let _ch = configured(CHANNEL)?;
    install_found(app, false).await
}

/// The install after the channel check: from the release `check` found. `quiet`: at quit.
async fn install_found(app: &AppHandle, quiet: bool) -> Result<()> {
    let s = app.state::<App>();
    let found = lock(&s.self_update.found).clone().ok_or_else(|| AppError::Invalid(tr!("Check for updates first.")))?;
    let _busy = begin(&s)?;
    let staged = staging_dir().join(&found.manifest.file_name);
    let db = s.data_dir.join(crate::DB_FILE);
    let places = Places { exe: std::env::current_exe()?, updates: crate::update::updates_dir(), db, quiet };
    let io = RealInstall { s: &s, held: RefCell::new(None) };
    match begin_install(&found, &staged, &places, &io) {
        Ok(j) => {
            set_state(app, UpdateState::Installing { version: j.new_version.clone() });
            log::info!("update: watchdog started for {}; quitting for the switch", j.new_version);
            // The database stays locked (`held`) until the process is gone: nothing can be written
            // after the snapshot. No graceful shutdown (it could wait on that lock).
            std::process::exit(0);
        }
        Err(e) => {
            drop(io);
            log::warn!("update: install refused or failed: {e}");
            match e {
                AppError::Wait(_) | AppError::Busy(_) => set_state(app, ready(&s, &found.manifest.version, &found.manifest.notes)),
                _ => set_state(app, UpdateState::Failed { why: e.to_string() }),
            }
            Err(e)
        }
    }
}

/// Refused while a launch, batch, auto-rejoin, Roblox install or unsaved signup runs.
fn idle(s: &App) -> Result<()> {
    if crate::launcher::bulk::launch_in_flight(&s.bulk, &s.tracker) {
        return Err(AppError::Invalid(tr!("Wait for the running launch, batch or auto-rejoin to finish, then update AltHarbor.")));
    }
    if s.update.installing() {
        return Err(AppError::Invalid(tr!("Wait for Roblox's installer to finish, then update AltHarbor.")));
    }
    s.signup.ensure_idle()
}

/// Postpone (`true`) skips installing the downloaded update when AltHarbor quits this time;
/// `false` lets the next Quit install it again.
pub fn postpone(app: &AppHandle, postponed: bool) {
    let s = app.state::<App>();
    s.self_update.postponed.store(postponed, Ordering::SeqCst);
    if let UpdateState::Ready { version, notes, .. } = state(&s) {
        set_state(app, ready(&s, &version, &notes));
    }
}

/// Why quitting now leaves the downloaded update for later, or None when it may install.
/// Only an explicit Quit asks: closing to the tray never gets here.
fn quit_defer(state: &UpdateState, auto: bool, postponed: bool, failed_before: bool, roblox: usize, idle: &Result<()>) -> Option<&'static str> {
    if !matches!(state, UpdateState::Ready { .. }) {
        return Some("no downloaded update");
    }
    if failed_before {
        return Some("this version rolled back before");
    }
    if !auto {
        return Some("automatic installation is off");
    }
    if postponed {
        return Some("postponed");
    }
    if roblox > 0 {
        return Some("Roblox is running");
    }
    if idle.is_err() {
        return Some("a launch, batch, Roblox install or signup is running");
    }
    None
}

/// AltHarbor is quitting: true when it installs the downloaded update instead (it exits itself;
/// the new version starts hidden, checks it works and quits). False: quit as usual.
/// `before` runs first: what quitting does anyway (the install exits without the Exit event).
pub fn install_at_quit(app: &AppHandle, before: impl FnOnce()) -> bool {
    let s = app.state::<App>();
    if CHANNEL.is_none() || s.self_update.busy.load(Ordering::SeqCst) {
        return false;
    }
    let st = state(&s);
    let failed_before = matches!(&st, UpdateState::Ready { version, .. } if rolled_back(version));
    if let Some(why) = quit_defer(&st, auto_on(&s), s.self_update.postponed.load(Ordering::SeqCst), failed_before, roblox_clients(), &idle(&s)) {
        if matches!(st, UpdateState::Ready { .. }) {
            log::info!("update: not installing at quit ({why}); it waits for a later quit");
        }
        return false;
    }
    log::info!("update: installing at quit");
    before();
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        // On success the process exits inside; on a refusal it quits as asked.
        if let Err(e) = install_found(&app, true).await {
            log::warn!("update: install at quit didn't run ({e}); quitting");
        }
        app.exit(0);
    });
    true
}

/// Automatic installation switched: on starts downloading what is already offered; either way a
/// downloaded update's "installs on quit" follows it.
pub fn auto_switched(app: &AppHandle) {
    let s = app.state::<App>();
    if let UpdateState::Ready { version, notes, .. } = state(&s) {
        set_state(app, ready(&s, &version, &notes));
    }
    let app = app.clone();
    tauri::async_runtime::spawn(async move { auto_download(&app).await });
}

/// After a check AltHarbor ran by itself: with automatic installation on, an offered release
/// downloads and verifies in the background (the dialog shows its progress, then "ready").
async fn auto_download(app: &AppHandle) {
    let s = app.state::<App>();
    let UpdateState::Available { version, .. } = state(&s) else { return };
    if !auto_on(&s) {
        return;
    }
    if rolled_back(&version) {
        log::info!("update: {version} rolled back on this PC before; offered only, not downloaded by itself");
        return;
    }
    if let Err(e) = download(app).await {
        log::info!("AltHarbor automatic download didn't start: {e}");
    }
}

pub fn token_set(text: &str) -> Result<()> {
    configured(CHANNEL)?;
    channel::save_token(&token_path(), &Token::parse(text)?)
}

pub fn token_clear() -> Result<()> {
    configured(CHANNEL)?;
    channel::clear_token(&token_path())
}

/// After the switch changed: off forgets (and hides) what was found, on checks at once.
pub fn switched(app: &AppHandle, on: bool) {
    if !on {
        let s = app.state::<App>();
        *lock(&s.self_update.available) = None;
        let _ = app.emit(UPDATE_EVENT, status(&s));
        // Checks off stops automatic installation too: a downloaded update no longer installs on quit.
        if let UpdateState::Ready { version, notes, .. } = state(&s) {
            set_state(app, ready(&s, &version, &notes));
        }
        return;
    }
    if CHANNEL.is_none() {
        return;
    }
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        match check(&app).await {
            Ok(u) => {
                let _ = app.emit(UPDATE_EVENT, &u);
                auto_download(&app).await;
            }
            Err(e) => log::info!("AltHarbor update check failed: {e}"),
        }
    });
}

/// Deletes what earlier updates left in %TEMP%, then checks at start and every 6 hours while
/// `settings.self_update` is on. Only checks: downloading and installing always wait for you.
/// How long the first automatic check waits for the UI to paint before it goes ahead anyway.
const UI_WAIT: Duration = Duration::from_secs(120);

/// The UI has painted (`update_ui_mounted`): the first automatic check may run.
pub fn ui_mounted(app: &AppHandle) {
    let s = app.state::<App>();
    s.self_update.ui_ready.store(true, Ordering::SeqCst);
    s.self_update.ui_notify.notify_waiters();
}

/// True once `flag` is set, or false when `limit` passes first.
async fn wait_for_ui(flag: &AtomicBool, notify: &tokio::sync::Notify, limit: Duration) -> bool {
    tokio::time::timeout(limit, async {
        loop {
            // Registered before the flag is read, so a signal in between still wakes it.
            let woken = notify.notified();
            if flag.load(Ordering::SeqCst) {
                return;
            }
            woken.await;
        }
    })
    .await
    .is_ok()
}

/// A check AltHarbor runs by itself leaves a download, a downloaded update and an install alone.
fn background_should_check(state: &UpdateState) -> bool {
    !matches!(state, UpdateState::Checking | UpdateState::Downloading { .. } | UpdateState::Ready { .. } | UpdateState::Installing { .. })
}

/// An offer on screen (available or downloaded) stays while its release is asked again: showing
/// "checking" instead would close and reopen the update dialog.
fn announces_checking(prior: &UpdateState) -> bool {
    !matches!(prior, UpdateState::Available { .. } | UpdateState::Ready { .. })
}

/// The release found is the one already downloaded: keep it ready.
fn keeps_ready(prior: &UpdateState, found_version: &str) -> bool {
    matches!(prior, UpdateState::Ready { version, .. } if version == found_version)
}

pub fn spawn(app: AppHandle) {
    tauri::async_runtime::spawn(async move {
        tauri::async_runtime::spawn_blocking(sweep);
        if CHANNEL.is_none() {
            log::info!("AltHarbor updates: no release channel set up; not checking");
            return;
        }
        {
            let s = app.state::<App>();
            if !wait_for_ui(&s.self_update.ui_ready, &s.self_update.ui_notify, UI_WAIT).await {
                log::info!("AltHarbor update check: the window hasn't painted after {} s; checking anyway", UI_WAIT.as_secs());
            }
        }
        loop {
            let on = app
                .state::<App>()
                .db
                .settings()
                .inspect_err(|e| log::warn!("update check skipped, settings unreadable: {e}"))
                .is_ok_and(|v| v.self_update);
            let idle = background_should_check(&lock(&app.state::<App>().self_update.state));
            #[cfg(feature = "update-e2e")]
            let local = e2e::offer_dir().is_some();
            #[cfg(not(feature = "update-e2e"))]
            let local = false;
            if on && idle && (local || channel::load_token(&token_path()).is_ok_and(|t| t.is_some())) {
                match check(&app).await {
                    Ok(u) if u.available.is_some() => {
                        let _ = app.emit(UPDATE_EVENT, &u);
                        auto_download(&app).await;
                    }
                    Ok(_) => {}
                    Err(e) => log::info!("AltHarbor update check failed: {e}"),
                }
            }
            tokio::time::sleep(CHECK_EVERY).await;
        }
    });
}

fn sweep() {
    let Ok(dirs) = std::fs::read_dir(std::env::temp_dir()) else { return };
    for d in dirs.flatten().filter(|d| {
        let name = d.file_name().to_string_lossy().into_owned();
        name.starts_with(TEMP_PREFIX) || name.starts_with(OLD_TEMP_PREFIX)
    }) {
        if let Err(e) = std::fs::remove_dir_all(d.path()) {
            log::info!("could not delete {}: {e}", d.path().display());
        }
    }
}

/// Local end-to-end tests of the real exes (`--features update-e2e` builds only; inert without
/// the environment). They use their own test channel and key, never `CHANNEL`.
#[cfg(feature = "update-e2e")]
pub mod e2e {
    use super::*;

    /// The old version, after its UI mounted: once per release folder, verifies the release there
    /// (throwaway key), stages it as a download would, and runs the real install.
    pub fn after_mount(app: &AppHandle) {
        if crate::update::probation::active() {
            return;
        }
        let Ok(dir) = std::env::var("ALTHARBOR_E2E_RELEASE_DIR") else { return };
        let dir = PathBuf::from(dir);
        if std::fs::File::create_new(dir.join("triggered")).is_err() {
            return;
        }
        let app = app.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_secs(2));
            if let Err(e) = run(&app, &dir) {
                log::error!("e2e install: {e}");
                let _ = std::fs::write(dir.join("install-error.txt"), e.to_string());
            }
        });
    }

    fn run(app: &AppHandle, dir: &Path) -> Result<()> {
        let s = app.state::<App>();
        if let Ok(pw) = std::env::var("ALTHARBOR_E2E_MASTER_PASSWORD") {
            let rec = s.db.vault_record()?.ok_or_else(|| AppError::Internal("no vault".into()))?;
            let new = s.vault.rewrap(&rec, crate::model::VaultMode::Master, None, Some(&pw))?;
            s.db.save_vault_record(&new)?;
            s.vault.set_mode(crate::model::VaultMode::Master);
            log::info!("e2e: vault switched to master-password mode");
        }
        let read = |n: &str| std::fs::read(dir.join(n));
        let public = crypto::unhex::<64>(String::from_utf8_lossy(&read("public.txt")?).trim()).ok_or(AppError::Crypto)?;
        let key_id = String::from_utf8_lossy(&read("key_id.txt")?).trim().to_owned();
        let t = Trust { public: &public, key_id: &key_id, channel: "stable", allow_test_key: true, current_version: CURRENT, current_schema: s.db.schema()? };
        let Verified::Newer(m) = manifest::verify(&read(MANIFEST_ASSET)?, &read(SIGNATURE_ASSET)?, &t)? else {
            return Err(AppError::Invalid("e2e release is not newer".into()));
        };
        std::fs::create_dir_all(staging_dir())?;
        let staged = staging_dir().join(&m.file_name);
        crate::update::fsx::copy_flushed(&dir.join(&m.file_name), &staged)?;
        log::info!("e2e: release {} verified and staged; installing", m.version);
        *lock(&s.self_update.found) = Some(Found { manifest: m, exe_asset: 0 });
        tauri::async_runtime::block_on(install_found(app, false))
    }

    /// `ALTHARBOR_E2E_OFFER_DIR`: a signed release folder (throwaway key; `public.txt`, `key_id.txt`,
    /// manifest and signature) that checks find instead of asking GitHub, for testing the offer.
    pub fn offer_dir() -> Option<PathBuf> {
        std::env::var_os("ALTHARBOR_E2E_OFFER_DIR").map(PathBuf::from)
    }

    /// The release in `dir`, verified as a check would (signature, key, newer version, schema).
    pub fn offered(dir: &Path, schema: i64) -> Result<Option<Found>> {
        let read = |n: &str| std::fs::read(dir.join(n));
        let public = crypto::unhex::<64>(String::from_utf8_lossy(&read("public.txt")?).trim()).ok_or(AppError::Crypto)?;
        let key_id = String::from_utf8_lossy(&read("key_id.txt")?).trim().to_owned();
        let t = Trust { public: &public, key_id: &key_id, channel: "stable", allow_test_key: true, current_version: CURRENT, current_schema: schema };
        Ok(match manifest::verify(&read(MANIFEST_ASSET)?, &read(SIGNATURE_ASSET)?, &t)? {
            Verified::Newer(m) => Some(Found { manifest: m, exe_asset: 0 }),
            Verified::NotNewer(_) => None,
        })
    }

    /// The new version in probation: "ready" after `ALTHARBOR_E2E_READY_DELAY_MS` (heartbeats go on),
    /// so the hold can be probed from outside. True when it took over sending "ready".
    pub fn delay_ready() -> bool {
        let Some(ms) = std::env::var("ALTHARBOR_E2E_READY_DELAY_MS").ok().and_then(|v| v.parse::<u64>().ok()) else { return false };
        if !crate::update::probation::active() {
            return false;
        }
        log::info!("e2e: ready delayed {ms} ms");
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(ms));
            crate::update::probation::ready();
        });
        true
    }

    /// The new version in probation with `ALTHARBOR_E2E_FAULT=1`: migrates one step further (as a
    /// newer schema would), then fails its start-up.
    pub fn fault_after_database(db: &crate::storage::Db) {
        if !crate::update::probation::active() || std::env::var("ALTHARBOR_E2E_FAULT").as_deref() != Ok("1") {
            return;
        }
        let _ = db.e2e_bump_schema();
        log::error!("e2e: failing start-up on purpose after migrating");
        crate::update::probation::error("e2e fault");
        std::process::exit(3);
    }
}

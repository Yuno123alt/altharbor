//! Launching, the client and data folder, notices, bulk launches.

use super::*;

// ---------- launching ----------

/// Local only: what pasted text points at.
#[tauri::command]
pub fn target_parse(input: String) -> ParsedInput {
    crate::launcher::target::parse(&input)
}

/// A Roblox username (current or previous) → the user.
#[tauri::command]
pub async fn user_lookup(s: State<'_, App>, name: String) -> Result<UserRef> {
    let name = name.trim().trim_start_matches('@').to_owned();
    if name.is_empty() {
        return Err(AppError::Invalid(tr!("Type a Roblox username.")));
    }
    let found = s.api.users_by_name(std::slice::from_ref(&name)).await?;
    let u = found.into_iter().next().ok_or_else(|| AppError::Invalid(tr!("No Roblox user is called \"{name}\".", name = name)))?;
    Ok(UserRef { user_id: u.id, username: u.name, display_name: u.display_name })
}

/// Launches one account and starts following its client. `favourite_id` marks that
/// favourite as used; `fps_cap` is this launch's own (`launch_fps`).
#[tauri::command]
pub async fn launch(
    app: AppHandle,
    s: State<'_, App>,
    account_id: i64,
    target: LaunchTarget,
    favourite_id: Option<i64>,
    fps_cap: Option<u32>,
) -> Result<LaunchInfo> {
    let fps_cap = launch_fps(fps_cap)?;
    // Launches go strictly one at a time.
    let _single = s.bulk.begin_single_launch()?;
    // Cancel (`launch_cancel`) ends this launch's wait for its launch delay, before its client starts.
    let asked = s.bulk.single_cancels();
    let cancelled = || s.bulk.single_cancels() != asked;
    let gate = Gate { entry: crate::instances::admission::Entry::Manual, cancelled: &cancelled, paused: &quiet };
    match launch_tracked(&app, &s, account_id, target, favourite_id, None, fps_cap, true, gate).await {
        Ok((info, _)) => Ok(info),
        Err(AppError::Invalid(_)) if cancelled() => Err(AppError::Cancelled),
        Err(e) => Err(e),
    }
}

/// Cancel on the launch queue of Play or Home: the launch waiting out its launch delay stops (a
/// client already starting is not closed; Stop all does that).
#[tauri::command]
pub fn launch_cancel(s: State<'_, App>) {
    s.bulk.cancel_single();
}

/// Why launches are refused while `roblox_install` runs.
pub(crate) fn installing() -> String {
    tr!("Roblox is being installed. Launch again once it is done.")
}

/// One launch as every caller does it: the launch cooldown (`Bulk::cooldown`: waits until the
/// launch delay, `delay_ms` or else the setting's, less its 1 s jitter has passed since the
/// previous launch; a launch that fails before its client starts gives its slot back); stopped
/// by Kill all (`Bulk::kill`) while waiting, and a client started meanwhile is closed; the multi-instance
/// lock first (it has to be held before this client starts, or the next one replaces it), and
/// so the shared login files while protection is on; a dead or challenged cookie recorded on
/// the account; the client tracked; the favourite marked as used. An account whose client is
/// still running is refused (a second client would sign it out of the first).
/// `hold`: refuse when an update would close running clients (a relaunch that already checked
/// that before closing its client doesn't ask again). `gate`: what the resource launch gate does to
/// this launch (`admission::admit`), looked at after the cooldown, right before the client starts.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn launch_tracked(
    app: &AppHandle,
    s: &App,
    account_id: i64,
    target: LaunchTarget,
    favourite_id: Option<i64>,
    delay_ms: Option<u32>,
    fps_cap: Option<u32>,
    hold: bool,
    gate: Gate<'_>,
) -> Result<(LaunchInfo, Instance)> {
    let kills = s.bulk.kills();
    let killed = || AppError::Invalid(tr!("Launch cancelled by Stop all."));
    // Claimed until the client is tracked, so a launch from another path (rejoin, tray,
    // batch) can't start the same account meanwhile.
    let Some(_claim) = s.tracker.claim(account_id) else {
        let name = s.db.account(account_id).map(|a| crate::launcher::bulk::name_of(&a)).ok().filter(|n| !n.is_empty());
        let name = name.unwrap_or_else(|| tr!("This account"));
        return Err(AppError::Busy(tr!("{name} is already running. Close its client first.", name = name)));
    };
    if let Some(why) = crate::network::blocked(s) {
        return Err(AppError::Wait(why));
    }
    let v = s.db.settings()?;
    // Cooldown, then the resource gate, then the install and update holds, then the gate once more.
    // A wait for resources parks (`Bulk::park`) without the launch guard, so updates, installs and
    // memory restarts aren't held up for as long as it lasts; the holds are looked at after it.
    let (slot, _busy) = loop {
        let gap = s.bulk.launch_gap(delay_ms.unwrap_or(v.launch_delay_ms), Instant::now());
        let (wait, slot) = s.bulk.cooldown(gap);
        if !wait.is_zero() {
            log::debug!("launch of account {account_id} waits {wait:?} (launch gap {gap:?})");
        }
        // Stop all and a cancelled batch end the wait at once; a cancelled batch is then told so by `admit`.
        crate::launcher::bulk::wait_cooldown(wait, || s.bulk.kills() != kills || (gate.cancelled)()).await;
        if s.bulk.kills() != kills {
            s.bulk.release(slot);
            return Err(killed());
        }
        // Pressure may have built up during the cooldown: looked at now, before the client starts.
        let mut parked = None;
        let room = crate::instances::admission::admit(
            gate.entry,
            || s.pressure.launch_gate().or_else(|| crate::instances::admission::startup_hold_now(s, gate.entry)),
            || s.bulk.kills() != kills || (gate.cancelled)(),
            |why| {
                parked.get_or_insert_with(|| s.bulk.park());
                log::info!("launch of account {account_id} ({:?}) paused: {why}", gate.entry);
                (gate.paused)(why);
            },
            crate::instances::admission::ADMIT_TICK,
        )
        .await;
        drop(parked);
        match room {
            crate::instances::admission::Room::Free => {
                let busy = s.bulk.begin_launch();
                // After `busy`: an install starting now sees this launch, one already running is seen here.
                if s.update.installing() {
                    s.bulk.release(slot);
                    return Err(AppError::Wait(installing()));
                }
                // AltHarbor's own update hold, seen the same way.
                if let Some(why) = crate::update::hold::refusal() {
                    s.bulk.release(slot);
                    return Err(AppError::Wait(why));
                }
                if hold {
                    if let Some(why) = crate::launcher::update::update_hold(s, 0).await {
                        s.bulk.release(slot);
                        return Err(AppError::Wait(why));
                    }
                    // The hold may have found Roblox's update isn't rolled out here: the warnings go.
                    crate::launcher::update::publish(app);
                }
                // The holds took a moment: pressure that built up meanwhile is caught here too.
                match s.pressure.launch_gate().or_else(|| crate::instances::admission::startup_hold_now(s, gate.entry)) {
                    None => break (slot, busy),
                    Some(why) if !gate.entry.waits() => {
                        s.bulk.release(slot);
                        return Err(AppError::Wait(crate::instances::admission::refused_message(&why)));
                    }
                    Some(_) => s.bulk.release(slot),
                }
            }
            // A fresh cooldown and a fresh look: other launches may have gone meanwhile.
            crate::instances::admission::Room::Waited => {
                s.bulk.release(slot);
                log::info!("launch of account {account_id}: resources recovered");
            }
            crate::instances::admission::Room::Refused(why) => {
                s.bulk.release(slot);
                return Err(AppError::Wait(crate::instances::admission::refused_message(&why)));
            }
            crate::instances::admission::Room::Cancelled => {
                s.bulk.release(slot);
                return Err(if s.bulk.kills() != kills { killed() } else { AppError::Invalid(tr!("Cancelled")) });
            }
        }
    };
    retake_multi(s, &v);
    // Holds the shared files until the client is tracked (the poll releases them when idle).
    let launching = s.multi.launching(v.multi_instance && v.protect_shared_login);
    let info = match crate::launcher::launch(s, account_id, &target, fps_cap, &|| s.bulk.kills() != kills).await {
        Ok(info) => info,
        Err(e) => {
            log::warn!("launch failed for account {account_id}: {e}");
            s.bulk.release(slot);
            if e.is_forbidden() {
                s.bulk.refused();
            }
            record_cookie_error(app, s, account_id, &e)?;
            return Err(e);
        }
    };
    let instance = s.tracker.register(&info, target);
    drop(launching);
    instances_changed(app);
    // Kill all pressed while the ticket was fetched: this client goes too.
    if s.bulk.kills() != kills {
        if let Some((pid, started)) = s.tracker.mark_closing(&instance.id) {
            match tauri::async_runtime::spawn_blocking(move || {
                crate::instances::process::close(pid, started, true, Duration::ZERO)
            })
            .await
            {
                Ok(Ok(())) => {}
                Ok(Err(e)) => {
                    log::warn!("could not close client {pid} started during kill all: {e}");
                    // Not confirmed closed: followed on as running, not left "closing" for good.
                    s.tracker.close_unconfirmed(pid);
                }
                Err(e) => log::warn!("close of client {pid} started during kill all failed: {e}"),
            }
        }
        return Err(killed());
    }
    if let Some(f) = favourite_id
        && let Err(e) = s.db.touch_favourite(f, now_ms())
    {
        log::debug!("could not touch favourite {f}: {e}");
    }
    Ok((info, instance))
}

/// What a launch does while the resource launch gate is closed (`admission::admit`): where it comes
/// from, what else cancels a wait (Stop all always does), and who hears once that it paused.
#[derive(Clone, Copy)]
pub(crate) struct Gate<'a> {
    pub entry: crate::instances::admission::Entry,
    pub cancelled: &'a (dyn Fn() -> bool + Sync),
    pub paused: &'a (dyn Fn(&str) + Sync),
}

pub(super) fn never() -> bool {
    false
}
fn quiet(_: &str) {}

impl Gate<'static> {
    /// Cancelled only by Stop all; a pause is logged only (an entry that doesn't wait is refused instead).
    pub fn plain(entry: crate::instances::admission::Entry) -> Self {
        Gate { entry, cancelled: &never, paused: &quiet }
    }
}

// ---------- M7: client, data folder, notices ----------

/// Shows a message to the user (a toast; the window may be hidden in the tray).
pub fn notice(app: &AppHandle, error: bool, message: impl Into<String>) {
    let message = message.into();
    if error {
        log::warn!("notice: {message}");
    } else {
        log::info!("notice: {message}");
    }
    let _ = app.emit("app://notice", Notice { error, message });
}

/// The Roblox client AltHarbor would start (`launcher::client::find`; not installed → path None),
/// its version and Roblox's latest (`launcher::update`).
#[tauri::command]
pub fn roblox_client(app: AppHandle) -> RobloxClient {
    crate::launcher::update::publish(&app)
}

/// Downloads Roblox's installer, checks it is signed by Roblox Corporation and runs it
/// (`launcher::update::install`); progress on `roblox://install`. Refused while a client runs.
#[tauri::command]
pub async fn roblox_install(app: AppHandle) -> Result<RobloxClient> {
    crate::launcher::update::install(&app).await
}

/// AltHarbor's version and the newer release the last check found (no network).
#[tauri::command]
pub fn self_update_status(s: State<'_, App>) -> AppUpdate {
    crate::self_update::status(&s)
}

/// Home's News tab: AltHarbor's releases, the DevForum and Roblox's newsroom (`news`).
#[tauri::command]
pub async fn news() -> crate::model::News {
    crate::news::fetch().await
}

/// Pings AltHarbor's online counter and returns how many people use AltHarbor now and how many accounts
/// they're playing (`online`). None, and nothing sent, while `settings.online_count` is off or the
/// settings can't be read.
#[tauri::command]
pub async fn online_ping(s: State<'_, App>) -> Result<Option<crate::online::Online>> {
    if !s.db.settings().is_ok_and(|v| v.online_count) {
        return Ok(None);
    }
    Ok(crate::online::ping(s.tracker.clients().len()).await)
}

/// Asks AltHarbor's release channel now (Check now), whatever `settings.self_update` says.
/// Refused, with no network, when no channel is set up (`self_update::CHANNEL` is None).
#[tauri::command]
pub async fn self_update_check(app: AppHandle) -> Result<AppUpdate> {
    crate::self_update::check(&app).await
}

/// Install and restart (`self_update::install`): waits for Roblox clients to close, then hands the
/// switch to the old version's watchdog and quits. Refused before any network or file access while
/// no channel is set up: upstream RoALT's releases never install.
#[tauri::command]
pub async fn self_update_install(app: AppHandle) -> Result<()> {
    crate::self_update::install(&app).await
}

/// Downloads the release the last check found, in the background (`app://update-state`).
#[tauri::command]
pub async fn self_update_download(app: AppHandle) -> Result<()> {
    crate::self_update::download(&app).await
}

/// Asks Roblox's status page now (Settings > About > Check). Only when pressed: nothing polls it.
#[tauri::command]
pub async fn roblox_status_check() -> Result<crate::model::RobloxStatus> {
    crate::roblox_status::check().await
}

/// Skip (`true`) or restore (`false`) installing the downloaded update when AltHarbor quits.
#[tauri::command]
pub fn self_update_postpone(app: AppHandle, postponed: bool) {
    crate::self_update::postpone(&app, postponed);
}

/// Stops a running update download; the partial file is deleted.
#[tauri::command]
pub fn self_update_cancel(app: AppHandle) {
    crate::self_update::cancel(&app);
}

/// Where the update stands (`self_update::UpdateState`).
#[tauri::command]
pub fn self_update_state(s: State<'_, App>) -> crate::self_update::UpdateState {
    crate::self_update::state(&s)
}

/// Stores the release channel's read-only token, DPAPI-wrapped, apart from the account vault.
#[tauri::command]
pub fn self_update_token_set(token: String) -> Result<()> {
    crate::self_update::token_set(&token)
}

/// Forgets the release channel's token.
#[tauri::command]
pub fn self_update_token_clear() -> Result<()> {
    crate::self_update::token_clear()
}

/// The UI has mounted: in a supervised start after an update, the "ready" health signal.
#[tauri::command]
pub fn update_ui_mounted(app: AppHandle) {
    log::info!("ui mounted (version {}, probation {})", app.package_info().version, crate::update::probation::active());
    crate::self_update::ui_mounted(&app);
    #[cfg(feature = "update-e2e")]
    {
        crate::self_update::e2e::after_mount(&app);
        if crate::self_update::e2e::delay_ready() {
            return;
        }
    }
    crate::update::probation::ready();
}

/// Where the data lives now (see `main::data_dir`).
#[tauri::command]
pub fn data_dir_info(s: State<'_, App>) -> DataDir {
    DataDir {
        path: s.data_dir.display().to_string(),
        default: crate::same_dir(&s.data_dir, &crate::default_dir()),
        overridden: crate::data_dir_overridden(),
    }
}

/// Opens the data folder in Explorer (opener plugin, Rust side: no capability needed).
#[tauri::command]
pub fn data_dir_open(app: AppHandle, s: State<'_, App>) -> Result<()> {
    use tauri_plugin_opener::OpenerExt;
    app.opener().open_path(s.data_dir.display().to_string(), None::<&str>).map_err(|e| AppError::Internal(e.to_string()))
}

/// Opens AltHarbor's own log folder (data folder\logs) in Explorer.
#[tauri::command]
pub fn logs_open(app: AppHandle, s: State<'_, App>) -> Result<()> {
    use tauri_plugin_opener::OpenerExt;
    let dir = s.data_dir.join("logs");
    std::fs::create_dir_all(&dir)?;
    app.opener().open_path(dir.display().to_string(), None::<&str>).map_err(|e| AppError::Internal(e.to_string()))
}

/// The last `lines` lines of the log (`crate::log_file`) (at most 10 000): the Debug tab's history.
#[tauri::command]
pub async fn debug_tail(s: State<'_, App>, lines: u32) -> Result<Vec<String>> {
    let path = crate::log_file(&s.data_dir);
    blocking(move || tail(&path, lines.min(10_000) as usize)).await?
}

/// The last `n` lines of a text file, read from its last 4 MB (pure but for the read).
pub(super) fn tail(path: &Path, n: usize) -> Result<Vec<String>> {
    use std::io::{Read, Seek, SeekFrom};
    const WINDOW: u64 = 4 << 20;
    let mut f = match std::fs::File::open(path) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e.into()),
    };
    let len = f.metadata()?.len();
    f.seek(SeekFrom::Start(len.saturating_sub(WINDOW)))?;
    let mut buf = Vec::new();
    f.read_to_end(&mut buf)?;
    let text = String::from_utf8_lossy(&buf);
    let all: Vec<&str> = text.lines().collect();
    // A window that starts mid-file starts mid-line: drop that partial first line.
    let skip = usize::from(len > WINDOW && !all.is_empty());
    let all = &all[skip..];
    Ok(all[all.len().saturating_sub(n)..].iter().map(|l| crate::diagnostics::safe_text(l)).collect())
}

#[tauri::command]
pub fn debug_copy_text(text: String) -> String {
    crate::diagnostics::safe_text(&text)
}

/// A line from the UI (uncaught errors, failed invokes) into the log, target "ui".
#[tauri::command]
pub fn debug_log(level: String, message: String) {
    let level = match level.as_str() {
        "error" => log::Level::Error,
        "warn" => log::Level::Warn,
        "info" => log::Level::Info,
        _ => log::Level::Debug,
    };
    let mut message = crate::diagnostics::safe_text(&message);
    if message.len() > 4096 {
        let mut end = 4096;
        while !message.is_char_boundary(end) {
            end -= 1;
        }
        message.truncate(end);
    }
    log::log!(target: "ui", level, "{message}");
}

/// Deletes Roblox client logs over a day old or 50 MB now (`logwatch::clean`), never a running
/// client's.
#[tauri::command]
pub async fn logs_clean(s: State<'_, App>) -> Result<LogsCleaned> {
    let Some(dir) = crate::instances::logwatch::logs_dir() else {
        log::debug!("logs clean: no Roblox logs folder");
        return Ok(LogsCleaned::default());
    };
    let keep = s.tracker.live_logs();
    blocking(move || crate::instances::logwatch::clean(&dir, &keep)).await
}

/// "Reset Roblox browser data": `webview::reset_profiles`; false while a Roblox window is open.
#[tauri::command]
pub async fn browser_data_reset(app: AppHandle, s: State<'_, App>) -> Result<bool> {
    let dir = s.data_dir.clone();
    blocking(move || webview::reset_profiles(&app, &dir)).await
}

const BACKGROUND_KEY: &str = "background";
const BACKGROUND_MAX: u64 = 8 * 1024 * 1024;

/// PNG, JPEG, WebP or GIF, by its first bytes (pure).
pub(super) fn is_image(b: &[u8]) -> bool {
    b.starts_with(&[0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a])
        || b.starts_with(&[0xff, 0xd8, 0xff])
        || b.starts_with(b"GIF8")
        || (b.len() >= 12 && b.starts_with(b"RIFF") && &b[8..12] == b"WEBP")
}

/// Keeps a copy of the picked image (up to 8 MB) in the database as the window's background.
#[tauri::command]
pub async fn background_set(s: State<'_, App>, path: String) -> Result<()> {
    let bytes = blocking(move || -> Result<Vec<u8>> {
        if std::fs::metadata(&path)?.len() > BACKGROUND_MAX {
            return Err(AppError::Invalid(tr!("Pick an image of 8 MB or less.")));
        }
        Ok(std::fs::read(&path)?)
    })
    .await??;
    if !is_image(&bytes) {
        return Err(AppError::Invalid(tr!("Pick a PNG, JPEG, WebP or GIF image.")));
    }
    s.db.set_setting_value(BACKGROUND_KEY, Some(&crate::discord::hex(&bytes)))
}

#[tauri::command]
pub fn background_clear(s: State<'_, App>) -> Result<()> {
    s.db.set_setting_value(BACKGROUND_KEY, None)
}

/// The background image's bytes; empty when none is set.
#[tauri::command]
pub async fn background_get(s: State<'_, App>) -> Result<tauri::ipc::Response> {
    let bytes = s
        .db
        .setting_value(BACKGROUND_KEY)?
        .and_then(|h| {
            let b = crate::discord::unhex(&h);
            if b.is_none() {
                log::warn!("stored background isn't valid hex; showing none");
            }
            b
        })
        .unwrap_or_default();
    Ok(tauri::ipc::Response::new(bytes))
}

/// Seconds until the shutdown (pure): `in_secs`, else until `at_ms` (rounded up); 1 minute to 7 days.
pub(super) fn shutdown_secs(at_ms: Option<i64>, in_secs: Option<u32>, now_ms: i64) -> Result<u32> {
    let secs = match (in_secs, at_ms) {
        (Some(s), _) => i64::from(s),
        (None, Some(at)) => (at - now_ms + 999).div_euclid(1000),
        (None, None) => return Err(AppError::Invalid(tr!("Pick when to shut down."))),
    };
    if !(60..=7 * 24 * 3600).contains(&secs) {
        return Err(AppError::Invalid(tr!("The shutdown must be 1 minute to 7 days from now.")));
    }
    Ok(secs as u32)
}

/// Runs System32\shutdown.exe without a window: its exit code and what it printed.
fn shutdown_exe(args: &[&str]) -> Result<(i32, String)> {
    use std::os::windows::process::CommandExt;
    let root = std::env::var_os("SystemRoot").map(std::path::PathBuf::from).unwrap_or_else(|| r"C:\Windows".into());
    let out = std::process::Command::new(root.join(r"System32\shutdown.exe")).args(args).creation_flags(0x0800_0000).output()?;
    let text = String::from_utf8_lossy(&out.stderr).trim().to_owned();
    let code = out.status.code().unwrap_or(-1);
    if code != 0 {
        log::warn!("shutdown.exe {} exited {code}: {}", args.join(" "), text.chars().take(300).collect::<String>());
    }
    Ok((code, text))
}

/// The settings-table row with the scheduled shutdown's deadline (Unix ms), so AltHarbor still knows
/// it (and can cancel it) after a restart; Windows keeps the timer either way.
const SHUTDOWN_KEY: &str = "shutdown_at";

/// The deadline of a shutdown scheduled before AltHarbor restarted, if it is still ahead (at start).
pub fn pending_shutdown(db: &crate::storage::Db) -> Option<i64> {
    let v = db.setting_value(SHUTDOWN_KEY).inspect_err(|e| log::warn!("could not read the scheduled shutdown: {e}")).ok().flatten()?;
    v.parse::<i64>().inspect_err(|e| log::warn!("scheduled shutdown deadline {v:?} unreadable: {e}")).ok().filter(|&at| at > now_ms())
}

/// Tells Windows to shut down in `in_secs` or at `at_ms` (`shutdown /s /t`, no admin rights;
/// Windows then force-closes every app). Replaces one AltHarbor scheduled. `close_clients`: AltHarbor's
/// clients are asked to close 30 s before (while AltHarbor keeps running). Returns the deadline
/// (Unix ms), stored (`SHUTDOWN_KEY`) until it is called off or passes.
#[tauri::command]
pub fn shutdown_schedule(app: AppHandle, s: State<'_, App>, at_ms: Option<i64>, in_secs: Option<u32>, close_clients: bool) -> Result<Option<i64>> {
    let secs = shutdown_secs(at_ms, in_secs, now_ms())?;
    let mut at = s.shutdown.lock().unwrap_or_else(|e| e.into_inner());
    if at.take().is_some() {
        shutdown_exe(&["/a"])?;
    }
    let (code, text) = shutdown_exe(&["/s", "/t", &secs.to_string()])?;
    if code != 0 {
        // 1190: a shutdown is already scheduled (by another app or by hand).
        return Err(AppError::Invalid(tr!("Windows wouldn't schedule the shutdown: {text}", text = text)));
    }
    let deadline = now_ms() + i64::from(secs) * 1000;
    *at = Some(deadline);
    if let Err(e) = s.db.set_setting_value(SHUTDOWN_KEY, Some(&deadline.to_string())) {
        log::warn!("the shutdown's deadline wasn't stored: {e}");
    }
    log::info!("shutdown scheduled in {secs} s");
    if close_clients {
        tauri::async_runtime::spawn(async move {
            tokio::time::sleep(Duration::from_secs(u64::from(secs.saturating_sub(30)))).await;
            let s = app.state::<App>();
            if *s.shutdown.lock().unwrap_or_else(|e| e.into_inner()) == Some(deadline)
                && let Err(e) = close_running(&s, false).await
            {
                log::warn!("could not close the clients before the shutdown: {e}");
            }
        });
    }
    Ok(Some(deadline))
}

/// Calls off the shutdown AltHarbor scheduled (`shutdown /a`).
#[tauri::command]
pub fn shutdown_cancel(s: State<'_, App>) -> Result<Option<i64>> {
    let mut at = s.shutdown.lock().unwrap_or_else(|e| e.into_inner());
    if at.is_some() {
        // 1116: none is scheduled any more (called off outside AltHarbor).
        let (code, text) = shutdown_exe(&["/a"])?;
        if code != 0 && code != 1116 {
            return Err(AppError::Invalid(tr!("Windows wouldn't call off the shutdown: {text}", text = text)));
        }
        log::info!("shutdown called off");
    }
    *at = None;
    s.db.set_setting_value(SHUTDOWN_KEY, None)?;
    Ok(None)
}

/// When the shutdown AltHarbor scheduled is due (Unix ms); None when there is none.
#[tauri::command]
pub fn shutdown_status(s: State<'_, App>) -> Option<i64> {
    *s.shutdown.lock().unwrap_or_else(|e| e.into_inner())
}

/// Copies the database into `path` (a new folder or one without a roalt.db; not the current
/// folder or inside it) with SQLite's `VACUUM INTO` (consistent while open), records it in
/// `%LOCALAPPDATA%\AltHarbor\location.json` as `{"dataDir": path, "movedFrom": current}` and
/// restarts AltHarbor, all with the database locked so no write lands in the old copy after the
/// copy. The next start deletes the old folder's roalt.db, roalt.db-wal and roalt.db-shm once
/// the new database opened, and drops `movedFrom`. Returns only on failure, after deleting the
/// database files it may have left in `path`. Refused for test runs (`ROALT_DATA_DIR`), when
/// `path` already has a roalt.db, while a signup is open or unsaved, and while a launch, batch or auto-rejoin runs (the restart
/// would cut it off). Async: the copy can take a moment.
#[tauri::command]
pub async fn data_dir_move(app: AppHandle, s: State<'_, App>, path: String) -> Result<()> {
    if crate::data_dir_overridden() {
        return Err(AppError::Invalid(tr!("A test run's data folder (ROALT_DATA_DIR) can't be moved.")));
    }
    if crate::launcher::bulk::launch_in_flight(&s.bulk, &s.tracker) {
        return Err(AppError::Invalid(tr!("Wait for the running launch, batch or auto-rejoin to finish, then move the data folder.")));
    }
    // Their browser profiles stay in the old folder, which nothing sweeps after the move.
    if crate::webview::browsing(&app) {
        return Err(AppError::Invalid(tr!("Close the sign-in and Roblox browser windows first, then move the data folder.")));
    }
    s.signup.ensure_idle()?;
    let target = crate::move_target(&s.data_dir, &path)?;
    // Only a folder that holds nothing of anyone's: this removes what it inherits for all inside.
    let empty = std::fs::read_dir(&target).map_or(true, |mut d| d.next().is_none());
    std::fs::create_dir_all(&target)?;
    if empty {
        crate::restrict_to_user(&target);
    }
    // In the copy: the exit handler still writes, but to the old database, the next start deletes.
    s.tracker.persist(&s.db, true);
    let now = now_ms();
    if let Err(e) = s.db.add_playtime(&s.tracker.take_playtime(now, true), now) {
        log::warn!("could not record playtime before the move: {e}");
    }
    let location = crate::Location { data_dir: target.clone(), moved_from: Some(s.data_dir.clone()) };
    let failed = s.db.copy_to(&target.join(crate::DB_FILE), || crate::write_location(&location).map_err(AppError::from));
    if failed.is_ok() {
        // An export's 10-minute timer dies with the restart, and the next start sweeps only the new
        // folder: a cookie file left in the old one would stay there for good.
        crate::cookie_export::sweep(&s.data_dir);
        // Not inside copy_to: a restart waits for the exit handler, which needs the database's lock.
        log::info!("database copied to {}; restarting to use it", target.display());
        app.request_restart();
        return Ok(());
    }
    // A half-written copy would make a retry to the same folder refused.
    for f in crate::DB_FILES {
        if let Err(e) = std::fs::remove_file(target.join(f))
            && e.kind() != std::io::ErrorKind::NotFound
        {
            log::debug!("could not delete the half-written {f}: {e}");
        }
    }
    failed
}

// ---------- bulk ----------

/// Starts a batch in the background (see `launcher::bulk::start`); returns its id.
#[tauri::command]
pub fn bulk_launch(app: AppHandle, request: BulkRequest) -> Result<String> {
    crate::launcher::bulk::start(app, request)
}

/// Stops the running batch after its current step.
#[tauri::command]
pub fn bulk_cancel(s: State<'_, App>, batch_id: String) -> Result<()> {
    s.bulk.cancel(&batch_id)
}

/// The running or last batch (None before the first), for a view that opens later.
#[tauri::command]
pub fn bulk_current(s: State<'_, App>) -> Option<BulkProgress> {
    s.bulk.current()
}

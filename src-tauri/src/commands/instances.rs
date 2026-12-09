//! Running instances: sessions, limits, AFK, multi-instance, performance.

use super::*;

// ---------- instances ----------

pub fn instances_changed(app: &AppHandle) {
    let _ = app.emit("instances://changed", ());
    crate::tray::refresh(app);
}

#[tauri::command]
pub fn instances_list(s: State<'_, App>) -> Vec<Instance> {
    s.tracker.list()
}

/// Asks one client to close (graceful unless `force`); not treated as an unexpected exit.
#[tauri::command]
pub async fn instance_close(s: State<'_, App>, id: String, force: bool) -> Result<()> {
    close_owned_instance(&s, &id, force).await
}

/// Closes one client this manager started (by its tracked id: PID + start time), never another.
pub(crate) async fn close_owned_instance(s: &App, id: &str, force: bool) -> Result<()> {
    let id = id.to_owned();
    s.tracker.get(&id).ok_or(AppError::NotFound)?;
    // Closed by the user: a relaunch waiting on it is over.
    s.tracker.end_relaunch(&id);
    // Its process already gone: the next poll ends the entry.
    let Some(target) = s.tracker.mark_closing(&id) else { return Ok(()) };
    let r = close_all(vec![target], force, grace(s)).await?.pop().unwrap_or(Ok(()));
    if r.is_err() {
        s.tracker.clear_closing(&id);
    }
    r
}

/// Moves a playing account's client to `target` (asked first in the UI): its client is closed, then
/// the account launches again. Into the same game it was in (no particular server), it hops to the
/// smallest other public server (`bulk::smallest_other`), or as Roblox matches it when there is
/// none; into the very server it is in, refused. The launch is checked before anything is closed,
/// so a refused one keeps the client. `fps_cap`: this launch's own, else the old client's.
#[tauri::command]
pub async fn instance_move(
    app: AppHandle,
    s: State<'_, App>,
    id: String,
    target: LaunchTarget,
    favourite_id: Option<i64>,
    fps_cap: Option<u32>,
) -> Result<LaunchInfo> {
    let fps_cap = launch_fps(fps_cap)?;
    let _single = s.bulk.begin_single_launch()?;
    let kills = s.bulk.kills();
    let inst = s.tracker.get(&id).ok_or(AppError::NotFound)?;
    // Before the old client closes, so a refusal keeps it: under resource pressure it is never closed for a
    // launch that would have to wait, and `launch_tracked` refuses the holds later, too late.
    if let Some(r) = crate::instances::admission::precheck(&s, crate::instances::admission::Entry::Move) {
        return Err(AppError::Wait(r.not_started()));
    }
    let target = hop_target(&s, &inst, target).await?;
    if let Some(why) = crate::launcher::update::update_hold(&s, 1).await {
        return Err(AppError::Wait(why));
    }
    crate::launcher::launch_check(&s, inst.account_id, &target).await?;
    s.tracker.end_relaunch(&id);
    if let Some(pid) = s.tracker.mark_closing(&id) {
        if let Err(e) = close_all(vec![pid], false, grace(&s)).await?.pop().unwrap_or(Ok(())) {
            s.tracker.clear_closing(&id);
            return Err(e);
        }
        // Still live in the tracker until its next poll ends it, and a launch then is refused.
        let deadline = Instant::now() + Duration::from_secs(5);
        while s.tracker.get(&id).is_some_and(|i| i.state != InstanceState::Exited) && Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
    }
    // Kill all pressed while the old client closed: no new one.
    if s.bulk.kills() != kills {
        return Err(AppError::Invalid(tr!("Launch cancelled by Stop all.")));
    }
    log::info!("moving account {} from instance {id}", inst.account_id);
    // Its old client is gone: should pressure build up since the check above, it waits (Stop all cancels).
    let told = |why: &str| notice(&app, false, tr!("Moving this account waits for resources: {why}", why = why));
    let gate = Gate { entry: crate::instances::admission::Entry::Move, cancelled: &never, paused: &told };
    Ok(launch_tracked(&app, &s, inst.account_id, target, favourite_id, None, fps_cap.or(inst.fps_cap), false, gate).await?.0)
}

/// Where `instance_move` sends `inst`: the smallest other public server when `target` is the game
/// it is in; the target itself otherwise (and when the client hasn't reached a server yet).
async fn hop_target(s: &App, inst: &Instance, target: LaunchTarget) -> Result<LaunchTarget> {
    let (Some(place), Some(job)) = (inst.place_id, inst.job_id.as_deref()) else { return Ok(target) };
    let cookie = crate::launcher::account_cookie(s, inst.account_id)?;
    let (join, _) = crate::launcher::resolve(&s.api, inst.account_id, &cookie, &target).await?;
    match join {
        crate::launcher::Join::Job { job_id, .. } if job_id.eq_ignore_ascii_case(job) => {
            Err(AppError::Invalid(tr!("This account is already in that server.")))
        }
        crate::launcher::Join::Game { place_id, launch_data: None } if place_id == place => {
            let servers = crate::launcher::bulk::server_page(&s.api, inst.account_id, &cookie, place, crate::model::ServerOrder::OccupancyAsc).await?;
            Ok(crate::launcher::bulk::smallest_other(&servers, job).map_or(target, |job_id| LaunchTarget::Server { place_id, job_id }))
        }
        _ => Ok(target),
    }
}

/// How long a closed client gets before it is terminated (`settings.close_grace_s`).
fn grace(s: &App) -> Duration {
    Duration::from_secs(u64::from(
        s.db.settings().inspect_err(|e| log::debug!("could not read settings, close grace 5 s: {e}")).map_or(5, |v| v.close_grace_s),
    ))
}

/// Closes the processes at once (each `process::close` waits up to `grace`), so the whole
/// thing takes one grace period, not one per client. Results in input order.
async fn close_all(targets: Vec<(u32, Option<u64>)>, force: bool, grace: Duration) -> Result<Vec<Result<()>>> {
    tauri::async_runtime::spawn_blocking(move || {
        std::thread::scope(|sc| {
            let jobs: Vec<_> = targets
                .into_iter()
                .map(|(pid, t0)| sc.spawn(move || crate::instances::process::close(pid, t0, force, grace)))
                .collect();
            jobs.into_iter()
                .map(|j| j.join().unwrap_or_else(|_| Err(AppError::Internal("close panicked".into()))))
                .collect()
        })
    })
    .await
    .map_err(|e| AppError::Internal(e.to_string()))
}

#[tauri::command]
pub async fn instances_close_all(s: State<'_, App>, force: bool) -> Result<()> {
    close_running(&s, force).await
}

/// Asks every running client to close (also the tray's "Close all clients").
pub(crate) async fn close_running(s: &App, force: bool) -> Result<()> {
    s.tracker.cancel_relaunches();
    let running: Vec<Instance> = s.tracker.list().into_iter().filter(|i| i.state != InstanceState::Exited).collect();
    let (ids, targets): (Vec<String>, Vec<_>) =
        running.into_iter().filter_map(|i| Some((i.id.clone(), s.tracker.mark_closing(&i.id)?))).unzip();
    for (id, r) in ids.iter().zip(close_all(targets, force, grace(s)).await?) {
        if let Err(e) = r {
            log::warn!("could not close Roblox client of instance {id}: {e}");
            s.tracker.clear_closing(id);
        }
    }
    Ok(())
}

/// Logical processors (for auto-spread; affinity masks cover at most 64).
pub fn cores() -> u32 {
    std::thread::available_parallelism().map_or(1, |n| n.get() as u32)
}

/// A launch's own FPS cap: None or 0 for none (the account's or the default applies), else
/// `launcher::client_settings::RANGE`.
pub(crate) fn launch_fps(f: Option<u32>) -> Result<Option<u32>> {
    let f = f.filter(|&f| f != 0);
    if let Some(f) = f {
        check_fps(f)?;
    }
    Ok(f)
}

/// An FPS cap the user can set: 0 (none, or the default for an account) or `launcher::client_settings::RANGE`.
pub(super) fn check_fps(f: u32) -> Result<()> {
    if f != 0 && !crate::launcher::client_settings::RANGE.contains(&f) {
        return Err(AppError::Invalid(tr!("The FPS cap must be 0 (off) or 5 to 360.")));
    }
    Ok(())
}

/// Limits the user can set: a CPU cap of 1-100 %, a trim every 0-1440 minutes, at least one core.
pub(super) fn check_limits(l: &Limits) -> Result<()> {
    if l.cpu_cap.is_some_and(|c| !(1..=100).contains(&c)) {
        return Err(AppError::Invalid(tr!("The CPU limit must be between 1 and 100 %.")));
    }
    if l.trim_every_min.is_some_and(|m| m > 24 * 60) {
        return Err(AppError::Invalid(tr!("Trimming can be at most once a day apart.")));
    }
    if l.affinity == Some(0) {
        return Err(AppError::Invalid(tr!("Pick at least one CPU core.")));
    }
    Ok(())
}

/// Sets one client's own limits (CPU cap, efficiency mode, trim interval, cores); they win
/// over the adaptive manager's and fill in the defaults (`limits::plan`). A client still behind
/// its bootstrapper gets them once it is found.
#[tauri::command]
pub async fn instance_set_limits(app: AppHandle, s: State<'_, App>, id: String, limits: Limits) -> Result<()> {
    check_limits(&limits)?;
    let (prev, client) = s.tracker.set_limits(&id, limits).ok_or(AppError::NotFound)?;
    instances_changed(&app);
    if client.is_none() {
        return Ok(());
    }
    let app2 = app.clone();
    let r = tauri::async_runtime::spawn_blocking(move || {
        let s = app2.state::<App>();
        let v = s.db.settings().unwrap_or_else(|e| {
            log::warn!("could not read settings for the limits of {id}; using defaults: {e}");
            Default::default()
        });
        let held = s.tracker.throttle(v.mem_throttle.mb).0;
        let plan = crate::instances::limits::plan_now(&s, &v, &s.tracker.clients(), &held);
        match plan.into_iter().find(|c| c.0 == id) {
            Some((_, pid, t0, l)) => s.limiter.apply(&id, pid, t0, l).map_err(|e| (id, e)),
            None => Ok(()),
        }
    })
    .await
    .map_err(|e| AppError::Internal(e.to_string()))?;
    if let Err((id, e)) = r {
        s.tracker.set_limits(&id, prev);
        instances_changed(&app);
        return Err(e);
    }
    Ok(())
}

/// AFK's state for the AFK page: running, action, interval, each account's switch and state, the next
/// action and recent results (`instances::afk`); `afk://status` carries the same on every change.
#[tauri::command]
pub fn afk_status(s: State<'_, App>) -> crate::model::AfkStatus {
    crate::instances::afk::status(&s)
}

/// Keep PC awake as it is now (`instances::awake`); `keep-awake://status` carries every change.
#[tauri::command]
pub fn keep_awake_status(s: State<'_, App>) -> crate::model::KeepAwakeStatus {
    s.awake.status()
}

/// Starts AFK for this session: refused unless an account with Use AFK on has a client in a game.
/// Starting while running changes nothing.
#[tauri::command]
pub fn afk_start(app: AppHandle, s: State<'_, App>) -> Result<crate::model::AfkStatus> {
    let v = s.db.settings()?.anti_afk;
    let clients = crate::instances::afk::clients(&s);
    s.afk.start(crate::instances::afk::eligible(&clients, &v).len()).map_err(AppError::Invalid)?;
    log::info!("anti-AFK started ({:?}, every {} min)", v.action, v.interval_min);
    crate::instances::afk::publish(&app);
    Ok(crate::instances::afk::status(&s))
}

/// Stops AFK: pending waits end and nothing more is sent.
#[tauri::command]
pub fn afk_stop(app: AppHandle, s: State<'_, App>) -> crate::model::AfkStatus {
    s.afk.stop();
    log::info!("anti-AFK stopped");
    crate::instances::afk::publish(&app);
    crate::instances::afk::status(&s)
}

/// Turns Use AFK on or off for one account (kept by its Roblox user id). Off cancels what was pending
/// for it; the running schedule is planned afresh, once.
#[tauri::command]
pub fn afk_set_account(app: AppHandle, s: State<'_, App>, account_id: i64, on: bool) -> Result<crate::model::AfkStatus> {
    let user_id = s.db.account(account_id)?.user_id;
    let mut v = s.db.settings()?;
    v.anti_afk.user_ids.retain(|&u| u != user_id);
    if on {
        v.anti_afk.user_ids.push(user_id);
    }
    s.db.save_settings(&v)?;
    s.afk.changed();
    crate::instances::afk::publish(&app);
    Ok(crate::instances::afk::status(&s))
}

/// Opts one running client in or out of anti-AFK.
#[tauri::command]
pub fn instance_set_anti_afk(app: AppHandle, s: State<'_, App>, id: String, enabled: bool) -> Result<()> {
    if !s.tracker.set_anti_afk(&id, enabled) {
        return Err(AppError::NotFound);
    }
    instances_changed(&app);
    Ok(())
}

/// Pages one client's working set out now ("Trim now").
#[tauri::command]
pub async fn instance_trim(app: AppHandle, s: State<'_, App>, id: String) -> Result<(u64, u64)> {
    s.tracker.get(&id).ok_or(AppError::NotFound)?;
    let (_, pid, t0, _) = s
        .tracker
        .clients()
        .into_iter()
        .find(|c| c.0 == id)
        .ok_or_else(|| AppError::Invalid(tr!("That client hasn't started yet, or has closed.")))?;
    tauri::async_runtime::spawn_blocking(move || app.state::<App>().limiter.logged_trim("by hand", pid, t0))
        .await
        .map_err(|e| AppError::Internal(e.to_string()))?
}

/// The pid of the running client `id` once it is known to be the client itself (None while
/// only its bootstrapper is seen); NotFound when there is no such instance.
fn client_pid(s: &App, id: &str) -> Result<Option<u32>> {
    s.tracker.get(id).ok_or(AppError::NotFound)?;
    Ok(s.tracker.clients().into_iter().find(|c| c.0 == id).map(|c| c.1))
}

fn not_started() -> AppError {
    AppError::Invalid(tr!("That client hasn't started yet, or has closed."))
}

pub(super) async fn blocking<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> Result<T> {
    tauri::async_runtime::spawn_blocking(f).await.map_err(|e| AppError::Internal(e.to_string()))
}

/// One client's preview as raw bytes, at most `max_w` (16..=1280) pixels wide: a 24-byte header
/// (`window::Preview::to_bytes`), then the picture's RGBA unless `known` is its number already.
/// Answers at once with the newest picture there is.
#[tauri::command]
pub async fn instance_thumbnail(s: State<'_, App>, id: String, max_w: u32, known: u32) -> Result<tauri::ipc::Response> {
    let pid = client_pid(&s, &id)?;
    let preview = blocking(move || crate::instances::window::preview(pid, max_w.clamp(16, 1280))).await?;
    Ok(tauri::ipc::Response::new(preview.to_bytes(known)))
}

/// Brings one client's window to the front, hides or restores it.
#[tauri::command]
pub async fn instance_show(s: State<'_, App>, id: String, what: crate::instances::window::Show) -> Result<()> {
    let pid = client_pid(&s, &id)?.ok_or_else(not_started)?;
    blocking(move || crate::instances::window::show(pid, what)).await?
}

/// Hides or restores every running client's window (focus is for one client).
#[tauri::command]
pub async fn instances_show_all(s: State<'_, App>, what: crate::instances::window::Show) -> Result<()> {
    if what == crate::instances::window::Show::Focus {
        return Err(AppError::Invalid(tr!("Only one client can be in front.")));
    }
    let pids: Vec<u32> = s.tracker.clients().into_iter().map(|c| c.1).collect();
    // One without a window yet has nothing to show or hide.
    blocking(move || crate::instances::window::show_all(&pids, what)).await
}

/// Makes one client's window small (`window::MICRO` client area) or puts it back as it was.
/// Returns the client area it got: Roblox may keep it bigger than asked.
#[tauri::command]
pub async fn instance_micro(app: AppHandle, s: State<'_, App>, id: String, on: bool, size: Option<(u32, u32)>) -> Result<(u32, u32)> {
    let pid = client_pid(&s, &id)?.ok_or_else(not_started)?;
    let id2 = id.clone();
    let v = s.db.settings()?;
    let wanted = size.unwrap_or((v.micro_width, v.micro_height));
    check_window_size(wanted)?;
    let size = blocking(move || crate::instances::window::micro(&id2, pid, on, wanted)).await??;
    s.tracker.set_micro(&id, on.then_some(wanted));
    instances_changed(&app);
    Ok(size)
}

/// A size a window can be given: small enough for lots of clients, none of it zero.
pub(super) fn check_window_size((w, h): (u32, u32)) -> Result<()> {
    if !(16..=7680).contains(&w) || !(16..=4320).contains(&h) {
        return Err(AppError::Invalid(tr!("A window can be 16 to 7680 pixels wide and 16 to 4320 high.")));
    }
    Ok(())
}

/// Lays every running client's window out in a grid on the monitor AltHarbor is on, `micro`-sized
/// or as big as all fit (`window::tile`; hidden and minimized ones are left alone). How many it laid out.
#[tauri::command]
pub async fn instances_tile(app: AppHandle, s: State<'_, App>, micro: bool) -> Result<usize> {
    let v = s.db.settings()?;
    let layout_on = v.window_layout != WindowLayout::Off;
    // With a window layout on, the accounts the user plays stay out of it here too: they take no cell.
    let played = if layout_on { s.db.full_quality_accounts().unwrap_or_default() } else { Vec::new() };
    let account_of = |id: &str| s.tracker.get(id).map(|i| i.account_id);
    let clients: Vec<(String, u32)> =
        s.tracker.clients().into_iter().filter(|c| !account_of(&c.0).is_some_and(|a| played.contains(&a))).map(|c| (c.0, c.1)).collect();
    // As a number: a window handle can't cross threads.
    let near = app.get_webview_window("main").and_then(|w| w.hwnd().ok()).map_or(0, |h| h.0 as isize);
    let size = micro.then_some((v.micro_width, v.micro_height));
    // A re-layout still placing stops: Tile places every window now.
    s.tracker.layout_gen.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let cells = blocking(move || {
        crate::instances::window::tile(&clients, windows::Win32::Foundation::HWND(near as *mut _), size)
    })
    .await?;
    for (id, placed) in &cells {
        if let Some(small) = placed {
            s.tracker.set_micro(id, *small);
        }
    }
    if layout_on {
        // This cell order is the layout's now (a failed cell keeps its client's slot, so the rest
        // stay matched): later clients go after these, not over them.
        s.tracker.set_slots(cells.iter().filter_map(|(id, _)| account_of(id)).collect(), !micro && v.window_layout == WindowLayout::Fit);
        // Clients Tile left alone (minimized, still loading) keep a slot, after these. The count
        // then differs from the grid's, so the next Fit arrival lays every window out again.
        let mut rest: Vec<i64> = s
            .tracker
            .list()
            .into_iter()
            .filter(|i| i.state != crate::model::InstanceState::Exited && !played.contains(&i.account_id))
            .map(|i| i.account_id)
            .collect();
        // A running batch's accounts not started yet keep their list order too.
        for a in s.tracker.pending_slots() {
            if !played.contains(&a) && !rest.contains(&a) {
                rest.push(a);
            }
        }
        s.tracker.reserve_slots(&rest, false);
    }
    instances_changed(&app);
    Ok(cells.iter().filter(|c| c.1.is_some()).count())
}

/// How long the layout preview stays on screen.
const PREVIEW_FOR: Duration = Duration::from_secs(6);
/// Bumped by each preview: an older one's timer leaves a newer window alone.
static PREVIEW_ROUND: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Draws the window layout's spots for launching `account_ids` (in list order) over AltHarbor's monitor
/// for a few seconds: numbered (launch order) with the account's name, spots of clients already
/// running marked `running` (the caller's translated word). The same slots and cells a launch gets
/// (`Tracker::preview_slots`, `window::slot_rect`). The window is see-through and click-through,
/// takes no focus and has no IPC: what it draws comes in with it.
#[tauri::command]
pub async fn layout_preview(app: AppHandle, s: State<'_, App>, account_ids: Vec<i64>, running: String) -> Result<()> {
    use std::sync::atomic::Ordering;
    use tauri::{PhysicalPosition, PhysicalSize};
    let v = s.db.settings()?;
    if v.window_layout == WindowLayout::Off {
        return Err(AppError::Invalid(tr!("Pick Fit or Tiny to see where the windows go.")));
    }
    let accounts = s.db.accounts()?;
    // As in a launch: the accounts the user plays keep their window (but still launch in their turn).
    let ids: Vec<i64> = account_ids.iter().copied().filter(|id| accounts.iter().any(|a| a.id == *id && !a.full_quality)).collect();
    let main = app.get_webview_window("main").ok_or(AppError::Internal("no main window".into()))?;
    let area = crate::instances::window::work_area(main.hwnd()?).ok_or(AppError::Internal("monitor unreadable".into()))?;
    let (slots, live) = s.tracker.preview_slots(&ids);
    let frame = crate::instances::frame_size(s.tracker.clients().iter().map(|c| c.1));
    let name = |id: i64| accounts.iter().find(|a| a.id == id).map(crate::launcher::bulk::name_of).unwrap_or_default();
    let cells: Vec<serde_json::Value> = slots
        .iter()
        .enumerate()
        .filter_map(|(slot, &account)| {
            let ((x, y, w, h), _) = crate::instances::window::slot_rect(v.window_layout, slot, slots.len(), area, frame, (v.micro_width, v.micro_height))?;
            // The place in the real launch order, which counts full-quality accounts too.
            let order = ids.contains(&account).then(|| account_ids.iter().position(|&a| a == account).map(|i| i + 1)).flatten();
            // Physical px from the monitor's work area: the page scales them by its own DPI.
            Some(serde_json::json!({ "x": x - area.0, "y": y - area.1, "w": w, "h": h, "order": order, "name": name(account), "running": order.is_none() && live.contains(&account) }))
        })
        .collect();
    if cells.is_empty() {
        return Err(AppError::Invalid(tr!("Pick accounts to see where their windows go.")));
    }
    let data = serde_json::json!({ "cells": cells, "running": running });
    close_layout_previews(&app);
    // A label of its own: a destroyed window's label stays taken until the event loop has ended it.
    let label = format!("{PREVIEW}-{}", PREVIEW_ROUND.fetch_add(1, Ordering::Relaxed) + 1);
    // In before the page's own scripts: it renders this instead of the app.
    let mut builder = WebviewWindowBuilder::new(&app, &label, WebviewUrl::App("index.html".into()));
    if let Some(args) = crate::cdp_args() {
        builder = builder.additional_browser_args(&args);
    }
    let w = builder
        .initialization_script(format!("window.__ROALT_LAYOUT_PREVIEW__ = {data};"))
        .title("AltHarbor")
        // The main window's WebView2 profile: none of its own outside AltHarbor's data folder.
        .data_directory(s.data_dir.join("webview"))
        .decorations(false)
        .transparent(true)
        .shadow(false)
        .always_on_top(true)
        .skip_taskbar(true)
        .focused(false)
        // Never the foreground window: AltHarbor keeps the keyboard.
        .focusable(false)
        .resizable(false)
        .visible(false)
        // Only once the page is in (and see-through): before, it would cover the screen in the app's background.
        .on_page_load(|w, p| {
            if p.event() == tauri::webview::PageLoadEvent::Finished {
                let _ = w.show();
            }
        })
        .build()?;
    // Gone after its time whatever happens below.
    let timer = (app.clone(), label);
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(PREVIEW_FOR).await;
        if let Some(w) = timer.0.get_webview_window(&timer.1) {
            let _ = w.destroy();
        }
    });
    // Not placed or not click-through: never shown (it would sit over the screen taking clicks).
    let placed = w
        .set_position(PhysicalPosition::new(area.0, area.1))
        .and_then(|()| w.set_size(PhysicalSize::new(area.2.max(1) as u32, area.3.max(1) as u32)))
        .and_then(|()| w.set_ignore_cursor_events(true));
    if let Err(e) = placed {
        let _ = w.destroy();
        return Err(e.into());
    }
    Ok(())
}

/// Layout preview windows' labels start so (no capability: `capabilities/main.json` is for "main" only).
const PREVIEW: &str = "layout-preview";

/// "Stop preview": the layout preview goes before its time.
#[tauri::command]
pub fn layout_preview_stop(app: AppHandle) {
    close_layout_previews(&app);
}

/// Ends every layout preview on screen (a new one replaces it; AltHarbor's window closing ends it too).
pub fn close_layout_previews(app: &AppHandle) {
    for (label, w) in app.webview_windows() {
        if label.starts_with(PREVIEW) {
            let _ = w.destroy();
        }
    }
}

/// CPU, memory and IO of each running client (sampled at most every 2 s).
#[tauri::command]
pub async fn instances_metrics(app: AppHandle) -> Result<Vec<ClientMetrics>> {
    tauri::async_runtime::spawn_blocking(move || {
        let s = app.state::<App>();
        s.metrics.sample(&s.tracker.clients())
    })
    .await
    .map_err(|e| AppError::Internal(e.to_string()))
}

/// When the bandwidth policy was last applied (the boot it was applied in, as fetched_at).
const QOS_KEY: &str = "qos:applied";

pub(crate) fn bandwidth(s: &App) -> Result<BandwidthStatus> {
    let kbps = s.db.settings()?.bandwidth_kbps;
    let now = now_ms();
    let boot = crate::instances::qos::boot_ms(now);
    let applied = s.db.cache_get(QOS_KEY, i64::MAX / 2, now)?.is_some_and(|(_, at)| crate::instances::qos::applied_this_boot(at, boot));
    Ok(BandwidthStatus { kbps, active: kbps > 0 && applied })
}

/// The Roblox bandwidth limit and whether it is in force (no admin rights needed).
#[tauri::command]
pub fn bandwidth_status(s: State<'_, App>) -> Result<BandwidthStatus> {
    bandwidth(&s)
}

/// Sets the outbound limit for all Roblox clients (kbit/s; 0 removes it) as a Windows QoS
/// policy: Windows asks for admin rights first (`instances::qos::apply`). Saved only once set.
#[tauri::command]
pub async fn bandwidth_apply(s: State<'_, App>, kbps: u32) -> Result<BandwidthStatus> {
    crate::instances::qos::script(kbps)?;
    tauri::async_runtime::spawn_blocking(move || crate::instances::qos::apply(kbps))
        .await
        .map_err(|e| AppError::Internal(e.to_string()))??;
    let mut v = s.db.settings()?;
    v.bandwidth_kbps = kbps;
    s.db.save_settings(&v)?;
    s.db.cache_put(QOS_KEY, "", crate::instances::qos::boot_ms(now_ms()))?;
    bandwidth(&s)
}

/// How busy the whole PC is, for the verdict on Home.
#[tauri::command]
pub async fn system_usage(app: AppHandle) -> Result<Option<crate::model::SystemUsage>> {
    tauri::async_runtime::spawn_blocking(move || app.state::<App>().metrics.system())
        .await
        .map_err(|e| AppError::Internal(e.to_string()))
}

/// Stops trying to bring this client back (the user's "Stop trying").
#[tauri::command]
pub fn instance_stop_relaunch(app: AppHandle, s: State<'_, App>, id: String) {
    s.tracker.end_relaunch(&id);
    // Its task ends now, so that it can't take over from one started by a later trouble.
    crate::instances::rejoin::retry_now();
    instances_changed(&app);
}

/// Relaunches waiting to try again do so now (the user's "Try now").
#[tauri::command]
pub fn instances_retry_relaunch() {
    crate::instances::rejoin::retry_now();
}

#[tauri::command]
pub fn instances_clear_ended(app: AppHandle, s: State<'_, App>) {
    s.tracker.clear_ended();
    instances_changed(&app);
}

/// Off the main thread: while the lock is wanted but not held, the status may read the system's
/// handle table (`Multi::status`), and the UI asks every 5 s.
#[tauri::command]
pub async fn multi_instance_status(app: AppHandle) -> Result<MultiInstanceStatus> {
    tauri::async_runtime::spawn_blocking(move || {
        let s = app.state::<App>();
        let v = s.db.settings()?;
        retake_multi(&s, &v);
        Ok(s.multi.status(v.multi_instance, v.protect_shared_login))
    })
    .await
    .map_err(|e| AppError::Internal(e.to_string()))?
}

/// Takes the lock when it is wanted but not held and Roblox has since closed (no-op otherwise).
pub(crate) fn retake_multi(s: &App, v: &Settings) {
    if v.multi_instance && !s.multi.is_active() && s.multi.enable().is_ok() {
        protect_running(s, v);
    }
}

/// Locks the shared login files at once when protection is on and clients already run
/// (AltHarbor's, or ones from before a restart).
pub(super) fn protect_running(s: &App, v: &Settings) {
    if v.protect_shared_login && (s.multi.in_flight() || s.tracker.any_running() || s.multi.has_survivors()) {
        s.multi.lock_shared();
    }
}

/// Turns multi-instance on or off (saved). Turning it on while Roblox runs saves the setting
/// but reports why the lock isn't held yet; it is taken once Roblox has closed (status check,
/// next launch, next start) or after `roblox_close_all`.
#[tauri::command]
pub async fn multi_instance_set(app: AppHandle, enabled: bool) -> Result<MultiInstanceStatus> {
    // Off the main thread, as `multi_instance_status`.
    tauri::async_runtime::spawn_blocking(move || {
        let s = app.state::<App>();
        let mut v = s.db.settings()?;
        v.multi_instance = enabled;
        s.db.save_settings(&v)?;
        if enabled {
            match s.multi.enable() {
                Ok(()) => protect_running(&s, &v),
                Err(e) => log::info!("multi-instance not active yet: {e}"),
            }
        } else {
            s.multi.disable();
        }
        Ok(s.multi.status(v.multi_instance, v.protect_shared_login))
    })
    .await
    .map_err(|e| AppError::Internal(e.to_string()))?
}

/// Takes the multi-instance lock from the running Roblox (the UI asks first): closes Roblox's
/// singleton event inside each client (`Multi::take_over`); the clients keep running.
#[tauri::command]
pub async fn multi_instance_take_over(app: AppHandle) -> Result<MultiInstanceStatus> {
    tauri::async_runtime::spawn_blocking(move || {
        let s = app.state::<App>();
        let v = s.db.settings()?;
        if !v.multi_instance {
            return Err(AppError::Invalid(tr!("Turn on multi-instance first.")));
        }
        s.multi.take_over()?;
        protect_running(&s, &v);
        Ok(s.multi.status(v.multi_instance, v.protect_shared_login))
    })
    .await
    .map_err(|e| AppError::Internal(e.to_string()))?
}

/// Closes every Roblox client, tracked or not (including Roblox's tray process), then takes
/// the multi-instance lock if it is enabled.
#[tauri::command]
pub async fn roblox_close_all(s: State<'_, App>, force: bool) -> Result<MultiInstanceStatus> {
    close_roblox(&s, force).await
}

/// Panic button (sidebar, tray "Kill all Roblox"): the running batch stops after its current
/// step, every client counts as closed by the user (no rejoin or restart follows, also for ones
/// waiting their turn), and every Roblox process is terminated at once, tracked or not.
#[tauri::command]
pub async fn panic_kill(s: State<'_, App>) -> Result<MultiInstanceStatus> {
    kill_all(&s).await
}

/// Makes `key` the system-wide panic hotkey (Kill all) in place of `old`; "" for none. A key
/// Windows won't give (another app holds it) is an error, and `old` stays (if it was registered:
/// one refused at start is tried again when saved unchanged).
pub fn set_panic_hotkey(app: &AppHandle, old: &str, key: &str) -> Result<()> {
    use tauri_plugin_global_shortcut::GlobalShortcutExt;
    let parse = parse_hotkey;
    let new = if key.is_empty() { None } else { Some(parse(key)?) };
    let gs = app.global_shortcut();
    let old = parse(old).ok().filter(|&o| gs.is_registered(o));
    if new == old {
        return Ok(());
    }
    if let Some(o) = old
        && let Err(e) = gs.unregister(o)
    {
        log::warn!("could not unregister the old panic hotkey: {e}");
    }
    if let Some(n) = new
        && let Err(e) = gs.register(n)
    {
        if let Some(o) = old
            && let Err(e) = gs.register(o)
        {
            log::warn!("could not re-register the old panic hotkey; none is bound: {e}");
        }
        log::warn!("could not register the panic hotkey {key}: {e}");
        return Err(AppError::Invalid(tr!("Windows wouldn't give AltHarbor {key}: another app probably uses it. Pick another.", key = key)));
    }
    Ok(())
}

/// A hotkey as Windows takes it (the panic hotkey).
pub(crate) fn parse_hotkey(k: &str) -> Result<tauri_plugin_global_shortcut::Shortcut> {
    k.parse().map_err(|_| AppError::Invalid(tr!("\"{k}\" isn't a key combination, like Ctrl+Shift+F12.", k = k.chars().take(32).collect::<String>())))
}

pub(crate) async fn kill_all(s: &App) -> Result<MultiInstanceStatus> {
    log::info!("kill all Roblox");
    s.bulk.kill();
    s.tracker.mark_all_closing();
    // First, so that the list of clients taken next has anything they just started.
    for r in close_all(s.tracker.bootstrappers(), true, Duration::ZERO).await? {
        if let Err(e) = r {
            log::warn!("could not close a bootstrapper: {e}");
        }
    }
    close_roblox(s, true).await
}

/// Every Roblox process Windows lists and every followed client it doesn't (`Tracker::close_targets`).
/// A close that can't be confirmed is said (an error, after the rest is done), and that client is
/// followed on as running rather than left "closing" for good.
async fn close_roblox(s: &App, force: bool) -> Result<MultiInstanceStatus> {
    s.tracker.cancel_relaunches();
    let targets = s.tracker.close_targets(&crate::instances::process::roblox_processes());
    let mut failed = 0;
    for ((pid, _), r) in targets.iter().zip(close_all(targets.clone(), force, grace(s)).await?) {
        if let Err(e) = r {
            log::warn!("could not close Roblox process {pid}: {e}");
            s.tracker.close_unconfirmed(*pid);
            failed += 1;
        }
    }
    let v = s.db.settings()?;
    retake_multi(s, &v);
    if failed > 0 {
        return Err(AppError::Internal(tr!("Some Roblox clients couldn't be closed. They are still running and AltHarbor still follows them.")));
    }
    Ok(s.multi.status(v.multi_instance, v.protect_shared_login))
}

/// Closes clients that appeared after their Close was asked (`Tracker::take_closes`): by pid and
/// start time, as any other. One that can't be closed is said and followed on.
pub(crate) fn close_late(app: &AppHandle, targets: Vec<(u32, Option<u64>)>) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let s = app.state::<App>();
        let results = match close_all(targets.clone(), false, grace(&s)).await {
            Ok(r) => r,
            Err(e) => vec![Err(e)],
        };
        for ((pid, _), r) in targets.iter().zip(results) {
            if let Err(e) = r {
                log::warn!("could not close Roblox process {pid} that appeared after its close was asked: {e}");
                s.tracker.close_unconfirmed(*pid);
                notice(&app, true, e.to_string());
            }
        }
        instances_changed(&app);
    });
}

/// Clients that crashed, were disconnected or hung, newest first (the last 200).
/// What a diagnostics report reads: the header now, the logs named for a background thread.
fn diagnostics_sources(s: &App) -> Result<crate::diagnostics::Sources> {
    use windows::Win32::System::Registry::HKEY_LOCAL_MACHINE;
    let reg = |value| crate::launcher::client::reg_string(HKEY_LOCAL_MACHINE, r"SOFTWARE\Microsoft\Windows NT\CurrentVersion", Some(value)).unwrap_or_default();
    let v = s.db.settings()?;
    // Whether the lock is held and, when it isn't, why: what multi-instance reports turn on.
    let multi = s.multi.status(v.multi_instance, v.protect_shared_login);
    let head = format!(
        "AltHarbor {} on {} {} (build {})\nMulti-instance: {}, lock held: {}{}\nPerformance: {}\n",
        env!("CARGO_PKG_VERSION"),
        reg("ProductName"),
        reg("DisplayVersion"),
        reg("CurrentBuildNumber"),
        v.multi_instance,
        multi.active,
        multi.message.map(|m| format!(" ({m}; blocked by {:?})", multi.blocked_by)).unwrap_or_default(),
        crate::performance::of(&v, None, now_ms()),
    );
    let mut names: Vec<String> = s.db.accounts()?.into_iter().flat_map(|a| [a.username, a.display_name, a.alias]).collect();
    names.extend(s.db.favourites()?.into_iter().map(|f| f.name));
    let mut roblox_logs = s.tracker.live_logs();
    for crash in s.db.crashes()?.iter().filter(|c| c.has_log).take(5) {
        if let Ok(path) = s.db.crash_log(crash.id) {
            let path = std::path::PathBuf::from(path);
            if !roblox_logs.contains(&path) {
                roblox_logs.push(path);
            }
        }
    }
    roblox_logs.truncate(5);
    Ok(crate::diagnostics::Sources { head, app_log: crate::log_file(&s.data_dir), roblox_logs, names })
}

#[tauri::command]
pub async fn diagnostics_text(s: State<'_, App>) -> Result<String> {
    let src = diagnostics_sources(&s)?;
    blocking(move || crate::diagnostics::report(&src, crate::diagnostics::FOR_CLIPBOARD)).await
}

#[tauri::command]
pub async fn diagnostics_save(s: State<'_, App>, path: String) -> Result<()> {
    let src = diagnostics_sources(&s)?;
    let text = blocking(move || crate::diagnostics::report(&src, crate::diagnostics::FOR_FILE)).await?;
    crate::vault::backup::write_atomic(Path::new(&path), text.as_bytes())
}

#[tauri::command(async)]
pub fn server_history(s: State<'_, App>, account_id: i64) -> Result<Vec<crate::model::ServerVisit>> {
    s.db.servers(account_id)
}

#[tauri::command(async)]
pub fn crashes_list(s: State<'_, App>) -> Result<Vec<Crash>> {
    s.db.crashes()
}

/// Opens a recorded crash's client log in the default app (opener plugin, Rust side). The path
/// comes from the database, never from the UI.
#[tauri::command]
pub fn crash_open_log(app: AppHandle, s: State<'_, App>, id: i64) -> Result<()> {
    use tauri_plugin_opener::OpenerExt;
    let path = s.db.crash_log(id)?;
    if !Path::new(&path).is_file() {
        return Err(AppError::Invalid(tr!("That client log is gone; Roblox deletes old logs.")));
    }
    app.opener().open_path(path, None::<&str>).map_err(|e| AppError::Internal(e.to_string()))
}

pub(super) const FAVOURITE_AAD: &[u8] = b"roalt.favourite";

pub(crate) fn favourite_of(s: &App, row: crate::storage::FavouriteRow) -> Result<Favourite> {
    let json = s.vault.decrypt(FAVOURITE_AAD, &row.target)?;
    let target = serde_json::from_slice(&json).map_err(|e| {
        log::warn!("favourite {} target unreadable: {:?} at {}:{}", row.id, e.classify(), e.line(), e.column());
        AppError::Crypto
    })?;
    Ok(Favourite {
        id: row.id,
        name: row.name,
        target,
        account_ids: row.account_ids,
        in_tray: row.in_tray,
        sort_order: row.sort_order,
        last_used_at: row.last_used_at,
    })
}

#[tauri::command(async)]
pub fn favourites_list(s: State<'_, App>) -> Result<Vec<Favourite>> {
    s.db.favourites()?.into_iter().map(|r| favourite_of(&s, r)).collect()
}

#[tauri::command]
pub fn favourite_save(app: AppHandle, s: State<'_, App>, input: FavouriteInput) -> Result<Favourite> {
    not_too_many(&input.account_ids)?;
    let json = zeroize::Zeroizing::new(serde_json::to_vec(&input.target).map_err(|e| AppError::Internal(e.to_string()))?);
    let blob = s.vault.encrypt(FAVOURITE_AAD, &json)?;
    let id = s.db.save_favourite(input.id, &input.name, &blob, &input.account_ids, input.in_tray)?;
    crate::tray::refresh(&app);
    let row = s.db.favourites()?.into_iter().find(|f| f.id == id).ok_or(AppError::NotFound)?;
    favourite_of(&s, row)
}

#[tauri::command]
pub fn favourite_remove(app: AppHandle, s: State<'_, App>, id: i64) -> Result<()> {
    unlocked(&s)?;
    s.db.remove_favourite(id)?;
    crate::tray::refresh(&app);
    Ok(())
}

#[tauri::command]
pub fn favourites_reorder(app: AppHandle, s: State<'_, App>, ids: Vec<i64>) -> Result<()> {
    unlocked(&s)?;
    not_too_many(&ids)?;
    s.db.reorder_favourites(&ids)?;
    crate::tray::refresh(&app);
    Ok(())
}

fn presence_kind(s: Option<&str>) -> PresenceKind {
    match s {
        Some("InGame") => PresenceKind::InGame,
        Some("Online") => PresenceKind::Online,
        Some("InStudio") => PresenceKind::Studio,
        Some("Offline") => PresenceKind::Offline,
        None => PresenceKind::Unknown,
        Some(other) => {
            log::debug!("unrecognised friend presence {other:?}");
            PresenceKind::Unknown
        }
    }
}

/// Who `account_id` can join: its friends online on Roblox, then the other stored accounts
/// with a valid cookie (each asked about itself). Asked when the picker opens, not polled.
#[tauri::command]
pub async fn join_candidates(app: AppHandle, s: State<'_, App>, account_id: i64) -> Result<Vec<JoinCandidate>> {
    let me = s.db.account(account_id)?;
    let cookie = stored_cookie(&s, account_id)?;
    // Friends are optional: a transient failure still offers the other stored accounts.
    let friends = match s.api.friends_online(account_id, &cookie, me.user_id).await {
        Ok(f) => f,
        Err(e) if record_cookie_error(&app, &s, account_id, &e)? => return Err(e),
        Err(e) => {
            log::info!("friends online for account {account_id} failed: {e}");
            Vec::new()
        }
    };
    let mut out: Vec<JoinCandidate> = friends
        .into_iter()
        .map(|f| {
            let p = f.presence.unwrap_or_default();
            JoinCandidate {
                user_id: f.id,
                username: f.name,
                display_name: f.display_name,
                account_id: None,
                presence: Presence {
                    kind: presence_kind(p.user_presence_type.as_deref()),
                    last_location: p.last_location,
                    place_id: p.place_id,
                    root_place_id: p.root_place_id,
                    universe_id: p.universe_id,
                    game_id: p.game_instance_id,
                },
            }
        })
        .collect();
    for a in s.db.accounts()?.into_iter().filter(|a| a.id != account_id && a.status == AccountStatus::Valid) {
        let c = match stored_cookie(&s, a.id) {
            Ok(c) => c,
            Err(e) => {
                log::debug!("join candidates: cookie of account {} unusable: {e}", a.id);
                continue;
            }
        };
        let Ok(rows) = s.api.presence(a.id, &c, &[a.user_id]).await else { continue };
        let Some(p) = rows.into_iter().find(|p| p.user_id == a.user_id) else { continue };
        out.retain(|f| f.user_id != a.user_id);
        out.push(JoinCandidate {
            user_id: a.user_id,
            username: a.username,
            display_name: a.display_name,
            account_id: Some(a.id),
            presence: presence_of(p),
        });
    }
    Ok(out)
}

/// Every account's time in each place, the most played first (Browse's Playtime).
#[tauri::command(async)]
pub fn playtime_list(s: State<'_, App>) -> Result<Vec<PlaytimeRow>> {
    s.db.playtime()
}

/// Locks the vault; Browse closes first (it holds a live roblox.com session). Its close stores the
/// cookie Roblox may have rotated there, which needs the vault unlocked. Always in the background:
/// Browse may be opening at that very moment, and its close can't run on the main thread or a
/// runtime worker.
pub fn lock_vault(app: &AppHandle) {
    let app = app.clone();
    tauri::async_runtime::spawn_blocking(move || lock_vault_now(&app));
}

/// `lock_vault`, blocking until locked (never on the main thread or a runtime worker). The vault
/// locks before Browse can open again: a `browse_open` waiting meanwhile then finds it locked.
pub(super) fn lock_vault_now(app: &AppHandle) {
    crate::browse::close_then(app, || app.state::<App>().vault.lock());
    let _ = app.emit("vault://locked", ());
    crate::tray::refresh(app);
}

/// The shared resource monitor: system, manager (main + WebView2), clients, gate, advice, history.
#[tauri::command]
pub fn resources_status(s: State<'_, App>) -> crate::instances::pressure::PressureStatus {
    let policy = s.pressure.policy(&s);
    s.pressure.status(policy)
}

#[tauri::command]
pub fn resources_policy_set(s: State<'_, App>, policy: crate::instances::pressure::PressurePolicy) -> Result<crate::instances::pressure::PressureStatus> {
    s.pressure.set_policy(&s, policy)?;
    let policy = s.pressure.policy(&s);
    Ok(s.pressure.status(policy))
}

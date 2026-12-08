//! Window layout for the clients: the frame size and the placements.

use super::*;

/// One window for the layout: (instance id, pid, window rect, client size the tiny sweep keeps).
type Place = (String, u32, super::super::window::Rect, Option<(u32, u32)>);

/// The frame size to lay windows out with (Roblox windows share a style): measured on the first of
/// `pids` that isn't minimized; with none to measure, the last one measured, at first a titled
/// window's at the system DPI (`window::default_frame`).
pub fn frame_size(pids: impl IntoIterator<Item = u32>) -> (i32, i32) {
    static LAST_FRAME: Mutex<Option<(i32, i32)>> = Mutex::new(None);
    let mut last = LAST_FRAME.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(f) = pids.into_iter().find_map(super::super::window::frame_of) {
        *last = Some(f);
    }
    *last.get_or_insert_with(super::super::window::default_frame)
}

/// The window-layout placements, on AltHarbor's monitor: for `arrived` (instance id, pid, account; its
/// slot reserved now if need be) first, then, when the Fit grid's size changed, every other client
/// already placed and not minimized. With the re-layout generation they belong to.
pub(super) fn plan_layout(app: &AppHandle, s: &crate::App, v: &crate::model::Settings, arrived: Option<(&str, u32, i64)>) -> (Vec<Place>, usize) {
    let layout = v.window_layout;
    // Anything else placed windows since: the next Fit arrival lays the whole grid out again.
    if layout != WindowLayout::Fit {
        s.tracker.fit_n.store(0, Ordering::Relaxed);
    }
    let round = s.tracker.layout_gen.load(Ordering::Relaxed);
    let Some(area) = (layout != WindowLayout::Off)
        .then(|| app.get_webview_window("main").and_then(|w| w.hwnd().ok()).and_then(super::super::window::work_area))
        .flatten()
    else {
        return (Vec::new(), round);
    };
    // Minimized ones stay so (the user may have minimized it as it came up): placing would bring them
    // back on screen. They keep their slot.
    let visible = |pid| matches!(process::main_window(pid), Some((_, false)));
    let mut list: Vec<(String, u32, usize)> = arrived
        .map(|(id, pid, account)| (id.to_owned(), pid, s.tracker.slot_of(account).0))
        .filter(|c| visible(c.1))
        .into_iter()
        .collect();
    let n = s.tracker.slots().len();
    let mut round = round;
    if layout == WindowLayout::Fit && s.tracker.fit_n.swap(n, Ordering::Relaxed) != n {
        round = s.tracker.layout_gen.fetch_add(1, Ordering::Relaxed) + 1;
        let first = arrived.map(|a| a.0.to_owned());
        // The accounts the user plays keep their window (a slot can come from readopt or Tile).
        let played = s.db.full_quality_accounts().unwrap_or_default();
        list.extend(
            s.tracker
                .slotted()
                .into_iter()
                .filter(|o| Some(&o.0) != first.as_ref() && !played.contains(&o.3) && visible(o.1))
                .map(|(id, pid, slot, _)| (id, pid, slot)),
        );
    }
    let frame = frame_size(list.iter().map(|c| c.1));
    let micro = (v.micro_width, v.micro_height);
    let places = list.into_iter().filter_map(|(id, pid, slot)| super::super::window::slot_rect(layout, slot, n, area, frame, micro).map(|(r, small)| (id, pid, r, small))).collect();
    (places, round)
}

/// Puts `places` in place, in order, then marks each `micro` as its placement made it (after, so a
/// failed one isn't left marked small). Once a newer re-layout started, this one stops after the
/// first `keep` (that newer one has the rest). Waits for the clients: not on the poll's thread.
pub(super) fn do_places(app: &AppHandle, places: Vec<Place>, keep: usize, round: usize) {
    let s = app.state::<crate::App>();
    for (i, (id, pid, rect, small)) in places.into_iter().enumerate() {
        if i >= keep && s.tracker.layout_gen.load(Ordering::Relaxed) != round {
            break;
        }
        match super::super::window::place(&id, pid, rect, small) {
            Ok(()) => {
                s.tracker.set_micro(&id, small);
            }
            Err(e) => log::debug!("instance {id}: not placed in the window layout: {e}"),
        }
    }
}

/// A batch is over: its accounts that never started give their slots up, and a Fit grid that
/// shrank because of that is laid out again.
pub fn layout_batch_done(app: &AppHandle) {
    let s = app.state::<crate::App>();
    s.tracker.end_batch_slots();
    let Ok(v) = s.db.settings() else { return };
    let (places, round) = plan_layout(app, &s, &v, None);
    if !places.is_empty() {
        let app = app.clone();
        tauri::async_runtime::spawn_blocking(move || do_places(&app, places, 0, round));
    }
}

/// Gives each of `accounts` a layout slot in `slots` (account ids by slot), in order: a slot it has
/// it keeps; else the lowest one whose account isn't `live` and isn't asked for now; else a new
/// one at the end. Then free slots at the end are dropped, so the count follows what runs (pure).
pub fn reserve(slots: &mut Vec<i64>, accounts: &[i64], live: &dyn Fn(i64) -> bool) {
    let free = |a: i64| !live(a) && !accounts.contains(&a);
    for &a in accounts {
        if slots.contains(&a) {
            continue;
        }
        match slots.iter().position(|&s| free(s)) {
            Some(i) => slots[i] = a,
            None => slots.push(a),
        }
    }
    while slots.last().is_some_and(|&s| free(s)) {
        slots.pop();
    }
}

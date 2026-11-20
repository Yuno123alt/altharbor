//! The start-up splash. The main window opens small (440 × 300, centered on where it will end
//! up) while the UI plays the logo animation (`src/features/splash`); `splash_done` then grows it
//! to the size and place window-state restored, and maximizes it if it was. With
//! `Settings.skip_splash` it opens there at once.

use std::sync::Mutex;
use std::thread::sleep;
use std::time::{Duration, Instant};

use tauri::{AppHandle, LogicalSize, Manager, PhysicalPosition, PhysicalSize, WebviewWindow};
use tauri_plugin_window_state::{StateFlags, WindowExt};
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::WindowsAndMessaging::{SWP_NOACTIVATE, SWP_NOZORDER, SetWindowPos};

const SPLASH: (f64, f64) = (440.0, 300.0);
pub const DEFAULT: (f64, f64) = (1280.0, 800.0);
pub const MIN: (f64, f64) = (960.0, 600.0);
const GROW: Duration = Duration::from_millis(550);
const FRAME: Duration = Duration::from_millis(16);
/// The UI never called `splash_done` (it failed to load): grow anyway.
const FALLBACK: Duration = Duration::from_secs(10);

/// Outer rect, physical px.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Rect {
    x: i32,
    y: i32,
    w: i32,
    h: i32,
}

struct Target {
    rect: Rect,
    maximized: bool,
}

/// Where the window goes when the splash ends; None once it has.
#[derive(Default)]
pub struct Pending(Mutex<Option<Target>>);

/// Restores the saved window state (the plugin skips "main" at start), remembers it, shrinks the
/// hidden window to the splash size centered on it and shows it; `skip`: shows it as it will stay.
pub fn start(app: &AppHandle, w: &WebviewWindow, skip: bool) -> tauri::Result<()> {
    w.restore_state(StateFlags::all() - StateFlags::VISIBLE)?;
    let maximized = w.is_maximized()?;
    if maximized {
        w.unmaximize()?;
    }
    let scale = w.scale_factor()?;
    let (pos, size) = (w.outer_position()?, w.outer_size()?);
    let restored = Rect { x: pos.x, y: pos.y, w: size.width as i32, h: size.height as i32 };
    let monitor = w.current_monitor()?.or(w.primary_monitor()?);
    let rect = target_rect(restored, scale, monitor.as_ref().map(area), maximized);
    if skip {
        w.set_size(PhysicalSize::new(rect.w as u32, rect.h as u32))?;
        w.set_position(PhysicalPosition::new(rect.x, rect.y))?;
        settle(w, maximized);
        w.show()?;
        let _ = w.set_focus();
        return Ok(());
    }
    let s = centered(rect, (SPLASH.0 * scale) as i32, (SPLASH.1 * scale) as i32);
    w.set_size(PhysicalSize::new(s.w as u32, s.h as u32))?;
    w.set_position(PhysicalPosition::new(s.x, s.y))?;
    *app.state::<Pending>().0.lock().unwrap() = Some(Target { rect, maximized });
    w.show()?;
    let _ = w.set_focus();
    let handle = app.clone();
    std::thread::spawn(move || {
        sleep(FALLBACK);
        grow(&handle, true);
    });
    Ok(())
}

/// Where the window ends up (pure): the restored rect, or the default size when it is smaller than
/// the minimum, kept inside the work area so its title bar stays reachable (window-state saves
/// physical px, so a size saved at one display scale can be too large at another); the whole work
/// area when maximized.
fn target_rect(restored: Rect, scale: f64, area: Option<Rect>, maximized: bool) -> Rect {
    if maximized && let Some(a) = area {
        return a;
    }
    let mut rect = restored;
    // A state saved while the splash was up (closed during it) is no size to grow to.
    if f64::from(rect.w) < MIN.0 * scale || f64::from(rect.h) < MIN.1 * scale {
        let (w, h) = ((DEFAULT.0 * scale) as i32, (DEFAULT.1 * scale) as i32);
        rect = match area {
            Some(a) => centered(a, w, h),
            None => Rect { w, h, ..rect },
        };
    }
    match area {
        Some(a) => fit(rect, a),
        None => rect,
    }
}

/// `r` moved, and shrunk only if larger, to lie inside `a`.
fn fit(r: Rect, a: Rect) -> Rect {
    let (w, h) = (r.w.min(a.w), r.h.min(a.h));
    Rect { x: r.x.clamp(a.x, a.x + a.w - w), y: r.y.clamp(a.y, a.y + a.h - h), w, h }
}

/// A `w` × `h` rect centered on `on`.
fn centered(on: Rect, w: i32, h: i32) -> Rect {
    Rect { x: on.x + (on.w - w) / 2, y: on.y + (on.h - h) / 2, w, h }
}

/// The monitor's work area (without the taskbar).
fn area(m: &tauri::Monitor) -> Rect {
    let a = m.work_area();
    Rect { x: a.position.x, y: a.position.y, w: a.size.width as i32, h: a.size.height as i32 }
}

/// `a` to `b` at `t` (0..=1), eased in and out.
fn lerp(a: Rect, b: Rect, t: f64) -> Rect {
    let e = if t < 0.5 { 4.0 * t * t * t } else { 1.0 - (-2.0 * t + 2.0).powi(3) / 2.0 };
    let m = |p: i32, q: i32| p + (f64::from(q - p) * e).round() as i32;
    Rect { x: m(a.x, b.x), y: m(a.y, b.y), w: m(a.w, b.w), h: m(a.h, b.h) }
}

/// Grows the window from where it is to the target; once (later calls do nothing).
/// `fallback`: called by the timer, not the UI.
fn grow(app: &AppHandle, fallback: bool) {
    let Some(target) = app.state::<Pending>().0.lock().unwrap().take() else { return };
    if fallback {
        log::warn!("splash: the UI never called splash_done; growing the window anyway");
    }
    let Some(w) = app.get_webview_window("main") else {
        log::warn!("splash: main window missing at grow");
        return;
    };
    let from = match (w.outer_position(), w.outer_size()) {
        (Ok(p), Ok(s)) => Rect { x: p.x, y: p.y, w: s.width as i32, h: s.height as i32 },
        (p, s) => {
            log::debug!("splash: window rect unreadable ({:?}, {:?})", p.err(), s.err());
            target.rect
        }
    };
    // Tauri's HWND comes from its own `windows` version.
    let hwnd = w.hwnd().map(|h| HWND(h.0 as _)).inspect_err(|e| log::debug!("splash: no hwnd: {e}"));
    if let Ok(hwnd) = hwnd {
        let start = Instant::now();
        loop {
            let t = (start.elapsed().as_secs_f64() / GROW.as_secs_f64()).min(1.0);
            let r = lerp(from, target.rect, t);
            // SAFETY: moves and sizes our own top-level window; one call per frame so position and
            // size change together.
            let _ = unsafe { SetWindowPos(hwnd, None, r.x, r.y, r.w, r.h, SWP_NOZORDER | SWP_NOACTIVATE) };
            if t >= 1.0 {
                break;
            }
            sleep(FRAME);
        }
    } else {
        let r = target.rect;
        if let Err(e) = w.set_size(PhysicalSize::new(r.w as u32, r.h as u32)) {
            log::warn!("splash: could not size the window: {e}");
        }
        if let Err(e) = w.set_position(PhysicalPosition::new(r.x, r.y)) {
            log::warn!("splash: could not place the window: {e}");
        }
    }
    settle(&w, target.maximized);
}

/// The window at its final size: from here it has its minimum, and is maximized if it was.
fn settle(w: &WebviewWindow, maximized: bool) {
    if let Err(e) = w.set_min_size(Some(LogicalSize::new(MIN.0, MIN.1))) {
        log::warn!("splash: could not set the minimum size: {e}");
    }
    if maximized
        && let Err(e) = w.maximize()
    {
        log::warn!("splash: could not maximize the window: {e}");
    }
}

/// The UI's animation reached the grow: the window grows into the app. Resolves once it has.
#[tauri::command]
pub async fn splash_done(app: AppHandle) {
    if let Err(e) = tauri::async_runtime::spawn_blocking(move || grow(&app, false)).await {
        log::warn!("splash: grow failed: {e}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grows_from_the_splash_to_the_target() {
        let a = Rect { x: 740, y: 390, w: 440, h: 300 };
        let b = Rect { x: 320, y: 140, w: 1280, h: 800 };
        assert_eq!(lerp(a, b, 0.0), a);
        assert_eq!(lerp(a, b, 1.0), b);
        assert_eq!(lerp(a, b, 0.5), Rect { x: 530, y: 265, w: 860, h: 550 });
        // Centered on the target, as the grow starts.
        assert_eq!(centered(b, 440, 300), a);
    }

    /// A 1920 × 1200 screen with a hidden taskbar, the work area of the failed run.
    const SCREEN: Rect = Rect { x: 0, y: 0, w: 1920, h: 1200 };

    fn inside(r: Rect, a: Rect) -> bool {
        r.x >= a.x && r.y >= a.y && r.x + r.w <= a.x + a.w && r.y + r.h <= a.y + a.h
    }

    #[test]
    fn a_state_saved_at_125_percent_fits_the_screen_at_200_percent() {
        // The failed run: 1472 × 923 at (23, 14), saved at 125 %, restored at 200 %, where it is
        // under the minimum, so the default size is used: 2560 × 1600 at (-320, -200) before the fix.
        let saved = Rect { x: 23, y: 14, w: 1472, h: 923 };
        let r = target_rect(saved, 2.0, Some(SCREEN), false);
        assert!(inside(r, SCREEN), "the title bar and footer stay on the screen: {r:?}");
        assert_eq!(r, SCREEN, "the default size is larger than this screen, so it fills it");
    }

    #[test]
    fn a_valid_saved_position_is_kept() {
        // The same state at the scale it was saved at: on the screen, at least the minimum size.
        let saved = Rect { x: 23, y: 14, w: 1472, h: 923 };
        assert_eq!(target_rect(saved, 1.25, Some(SCREEN), false), saved);
        // A window that fits but hangs off an edge is moved back on, keeping its size.
        let off = Rect { x: -300, y: -40, w: 1472, h: 923 };
        assert_eq!(target_rect(off, 1.25, Some(SCREEN), false), Rect { x: 0, y: 0, w: 1472, h: 923 });
        // A second monitor to the right: a position there is kept.
        let right = Rect { x: 1920, y: 0, w: 2560, h: 1440 };
        let there = Rect { x: 2100, y: 100, w: 1600, h: 1000 };
        assert_eq!(target_rect(there, 1.0, Some(right), false), there);
    }

    #[test]
    fn maximized_fills_the_work_area() {
        let saved = Rect { x: -9, y: -9, w: 1928, h: 1216 };
        assert_eq!(target_rect(saved, 2.0, Some(SCREEN), true), SCREEN);
    }
}

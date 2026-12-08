//! The Windows desktop: windows, focus and input.

use super::*;

// ---------- Windows ----------

/// Windows itself.
pub(super) struct Real;

fn hwnd(w: Win) -> HWND {
    HWND(w as *mut core::ffi::c_void)
}

impl Desk for Real {
    fn last_input(&self) -> Option<u32> {
        last_input()
    }
    fn idle_ms(&self) -> u32 {
        let Some(t) = last_input() else {
            log::warn!("anti-AFK: GetLastInputInfo failed: {}", std::io::Error::last_os_error());
            return 0;
        };
        // SAFETY: no arguments; the tick count wraps the same way dwTime does.
        unsafe { GetTickCount() }.wrapping_sub(t)
    }
    fn same_process(&self, pid: u32, started: u64) -> bool {
        use windows::Win32::System::Threading::{PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE};
        process::open(pid, PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE).and_then(|h| process::started(*h)) == Some(started)
    }
    fn window(&self, pid: u32) -> Option<(Win, bool)> {
        process::main_window(pid).map(|(h, min)| (h.0 as Win, min))
    }
    fn owner(&self, w: Win) -> Option<u32> {
        let mut pid = 0u32;
        // SAFETY: reads a window's owner into a local; a gone window gives 0.
        unsafe { GetWindowThreadProcessId(hwnd(w), Some(&raw mut pid)) };
        (pid != 0).then_some(pid)
    }
    fn is_window(&self, w: Win) -> bool {
        // SAFETY: only asks whether the handle is a window.
        unsafe { IsWindow(Some(hwnd(w))) }.as_bool()
    }
    fn minimized(&self, w: Win) -> bool {
        // SAFETY: reads one window's state.
        unsafe { IsIconic(hwnd(w)) }.as_bool()
    }
    fn foreground(&self) -> Win {
        // SAFETY: reads which window is in front.
        unsafe { GetForegroundWindow() }.0 as Win
    }
    fn to_front(&mut self, w: Win) -> bool {
        let before = front_process();
        let (ok, trace) = to_front_traced(hwnd(w));
        if ok {
            log::debug!("anti-AFK: focus switch to the client: {trace} (in front before: {before})");
        } else {
            log::info!("anti-AFK: the client didn't come to the front: {trace} (in front before: {before}, after: {})", front_process());
        }
        ok
    }
    fn key(&mut self, scan: u16, up: bool) -> bool {
        let flags = if up { KEYEVENTF_SCANCODE | KEYEVENTF_KEYUP } else { KEYEVENTF_SCANCODE };
        key(VIRTUAL_KEY(0), scan, flags)
    }
    fn wheel(&mut self, delta: i32) -> bool {
        let input = INPUT {
            r#type: INPUT_MOUSE,
            Anonymous: INPUT_0 { mi: MOUSEINPUT { mouseData: delta as u32, dwFlags: MOUSEEVENTF_WHEEL, ..Default::default() } },
        };
        // SAFETY: one fully initialised mouse INPUT and its size, as SendInput requires.
        let sent = unsafe { SendInput(&[input], size_of::<INPUT>() as i32) } == 1;
        if !sent {
            log::warn!("anti-AFK: SendInput sent no scroll: {}", std::io::Error::last_os_error());
        }
        sent
    }
    fn cursor(&self) -> Option<(i32, i32)> {
        let mut p = POINT::default();
        // SAFETY: writes the cursor position into a local.
        unsafe { GetCursorPos(&mut p) }.is_ok().then_some((p.x, p.y))
    }
    fn set_cursor(&mut self, at: (i32, i32)) -> bool {
        // SAFETY: moves the cursor; no other state.
        unsafe { SetCursorPos(at.0, at.1) }.is_ok()
    }
    fn window_at(&self, at: (i32, i32)) -> Win {
        // SAFETY: reads the window at a point and its top-level ancestor.
        unsafe { GetAncestor(WindowFromPoint(POINT { x: at.0, y: at.1 }), GA_ROOT) }.0 as Win
    }
    fn center(&self, w: Win) -> Option<(i32, i32)> {
        let mut r = RECT::default();
        // SAFETY: reads the client rectangle into a local; a gone window fails.
        unsafe { GetClientRect(hwnd(w), &mut r) }.ok()?;
        let mut p = POINT { x: (r.right - r.left) / 2, y: (r.bottom - r.top) / 2 };
        // SAFETY: converts a local point to screen coordinates.
        unsafe { ClientToScreen(hwnd(w), &mut p) }.as_bool().then_some((p.x, p.y))
    }
    fn pause(&mut self, d: Duration) {
        std::thread::sleep(d);
    }
}

/// Tick count of the last keyboard or mouse input anywhere in the session (ours included);
/// None if it can't be read.
fn last_input() -> Option<u32> {
    let mut li = LASTINPUTINFO { cbSize: size_of::<LASTINPUTINFO>() as u32, dwTime: 0 };
    // SAFETY: `li` is a local with cbSize set, as GetLastInputInfo requires.
    unsafe { GetLastInputInfo(&mut li) }.as_bool().then_some(li.dwTime)
}

/// Brings `hwnd` to the front: plainly; else attached to the input of the window in front
/// (whose thread may hand the focus over); else after a zero-movement mouse input, which makes
/// this process the last input source and so lifts Windows' foreground lock without any window
/// reacting (an ALT tap would open menus).
pub(in crate::instances) fn to_front(hwnd: HWND) -> bool {
    to_front_traced(hwnd).0
}

/// `to_front`, plus what each attempt returned and whether the window was in front right after it.
/// Observations only: Windows doesn't say why a switch didn't happen, so the trace doesn't either.
fn to_front_traced(hwnd: HWND) -> (bool, String) {
    // SAFETY: reads which window is in front.
    let front = || unsafe { GetForegroundWindow() } == hwnd;
    let mut trace = Vec::new();
    // SAFETY: a window-manager call on a top-level window handle; one that is gone just fails.
    let ok = unsafe { SetForegroundWindow(hwnd) }.as_bool();
    let now = front();
    trace.push(format!("SetForegroundWindow returned {ok}, in front: {now}"));
    if ok && now {
        return (true, trace.join("; "));
    }
    // SAFETY: attaches this thread's input to the foreground window's thread only for these
    // calls and detaches it again; both thread ids are live (ours, the window's owner).
    let attached = unsafe {
        let fg_thread = GetWindowThreadProcessId(GetForegroundWindow(), None);
        let me = GetCurrentThreadId();
        if fg_thread == 0 || fg_thread == me {
            None
        } else if AttachThreadInput(me, fg_thread, true).as_bool() {
            let _ = BringWindowToTop(hwnd);
            let _ = SetForegroundWindow(hwnd);
            let _ = AttachThreadInput(me, fg_thread, false);
            Some(true)
        } else {
            Some(false)
        }
    };
    let now = front();
    trace.push(match attached {
        None => format!("input attach not tried (no other window thread), in front: {now}"),
        Some(a) => format!("AttachThreadInput returned {a}, in front: {now}"),
    });
    if now {
        return (true, trace.join("; "));
    }
    let nudge = INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 { mi: MOUSEINPUT { dx: 0, dy: 0, dwFlags: MOUSEEVENTF_MOVE, ..Default::default() } },
    };
    // SAFETY: one fully initialised mouse INPUT and its size, as SendInput requires.
    let sent = unsafe { SendInput(&[nudge], size_of::<INPUT>() as i32) } == 1;
    // SAFETY: as the first SetForegroundWindow.
    let ok = unsafe { SetForegroundWindow(hwnd) }.as_bool();
    let now = front();
    trace.push(format!("zero-move input sent: {sent}, SetForegroundWindow returned {ok}, in front: {now}"));
    (now, trace.join("; "))
}

/// The executable of the process whose window is in front (no title), for the focus log.
fn front_process() -> String {
    let mut pid = 0u32;
    // SAFETY: reads the foreground window's owner into a local.
    unsafe { GetWindowThreadProcessId(GetForegroundWindow(), Some(&raw mut pid)) };
    process::exe_name(pid).unwrap_or_else(|| "unknown".into())
}

/// One key event through `SendInput`; false when Windows took none.
fn key(vk: VIRTUAL_KEY, scan: u16, flags: KEYBD_EVENT_FLAGS) -> bool {
    let input = INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: vk, wScan: scan, dwFlags: flags, time: 0, dwExtraInfo: 0 } },
    };
    // SAFETY: one fully initialised keyboard INPUT and its size, as SendInput requires.
    let sent = unsafe { SendInput(&[input], size_of::<INPUT>() as i32) } == 1;
    if !sent {
        log::warn!("anti-AFK: SendInput sent no key: {}", std::io::Error::last_os_error());
    }
    sent
}

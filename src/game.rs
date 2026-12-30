//! Find the PoE1 window (owner: shell builder).
//! PoE1 and PoE2 share exe names; the PoE1 window = class "POEWindowClass" + title exactly "Path of Exile".
//! Never touches the game: only looks up its window.

use crate::types::Rect;
use windows::core::w;
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::UI::WindowsAndMessaging::{FindWindowW, GetForegroundWindow, GetWindowRect};

/// Raw HWND value of the PoE1 window, if it exists.
pub fn find_poe_window() -> Option<isize> {
    unsafe { FindWindowW(w!("POEWindowClass"), w!("Path of Exile")) }
        .ok()
        .filter(|h| !h.is_invalid())
        .map(|h| h.0 as isize)
}

/// True if `hwnd` is the foreground window.
pub fn is_foreground(hwnd: isize) -> bool {
    hwnd != 0 && unsafe { GetForegroundWindow() } == HWND(hwnd as *mut _)
}

/// Signature of a WinEvent callback (hook, event, hwnd, id_object, id_child, thread, time).
pub type WinEventProc = unsafe extern "system" fn(isize, u32, isize, i32, i32, u32, u32);

// declared by hand: the windows crate feature for it (Win32_UI_Accessibility) is not enabled in Cargo.toml
#[link(name = "user32")]
extern "system" {
    fn SetWinEventHook(min: u32, max: u32, hmod: isize, cb: Option<WinEventProc>, pid: u32, tid: u32, flags: u32) -> isize;
}

const EVENT_SYSTEM_FOREGROUND: u32 = 0x0003;
const WINEVENT_OUTOFCONTEXT: u32 = 0x0000;

/// Call `cb` on THIS thread (through its message loop) each time any window becomes the foreground window.
/// Out of context: nothing is loaded into other processes or the game. False if the hook could not be set.
pub fn watch_foreground(cb: WinEventProc) -> bool {
    unsafe { SetWinEventHook(EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_FOREGROUND, 0, Some(cb), 0, 0, WINEVENT_OUTOFCONTEXT) != 0 }
}

/// Window rect in SCREEN coords (physical px; the process is DPI aware). None if the window is gone.
pub fn window_rect(hwnd: isize) -> Option<Rect> {
    let mut r = RECT::default();
    unsafe { GetWindowRect(HWND(hwnd as *mut _), &mut r) }.ok()?;
    Some(Rect::new(r.left, r.top, r.right - r.left, r.bottom - r.top))
}

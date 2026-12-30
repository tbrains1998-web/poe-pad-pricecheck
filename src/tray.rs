//! Tray icon + menu (owner: shell builder).
//! Plain Shell_NotifyIconW on the app's hidden window; callback message WM_TRAY.
//! After an Explorer restart the icon is gone: the app re-adds it on the "TaskbarCreated" message
//! (`taskbar_created_msg`).

use crate::types::{AppError, Result};
use std::sync::atomic::{AtomicBool, Ordering};
use windows::core::w;
use windows::Win32::Foundation::{HWND, LPARAM, POINT, WPARAM};
use windows::Win32::UI::Shell::{
    Shell_NotifyIconW, NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_TIP, NIIF_INFO, NIM_ADD, NIM_DELETE, NIM_MODIFY,
    NOTIFYICONDATAW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, DestroyMenu, GetCursorPos, LoadIconW, PostMessageW, RegisterWindowMessageW,
    SetForegroundWindow, TrackPopupMenu, IDI_APPLICATION, MENU_ITEM_FLAGS, MF_CHECKED, MF_SEPARATOR, MF_STRING,
    TPM_NONOTIFY, TPM_RETURNCMD, TPM_RIGHTBUTTON, WM_APP, WM_NULL,
};

pub const WM_TRAY: u32 = WM_APP + 1;
const TRAY_ID: u32 = 1;

// CONTRACT-ISSUE: CONTRACTS.md lists TrayCmd { Quit, OpenLog, SendF13In5s, OpenConfig }; the task asks for a
// "Save last capture" toggle, so SaveLastCapture was added (only app.rs uses TrayCmd).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayCmd {
    Quit,
    OpenLog,
    SendF13In5s,
    OpenConfig,
    SaveLastCapture,
    /// v4: open the helper window without the panel check (mouse / keyboard players; it stays until closed).
    JewelFinder,
}

/// Tick shown next to "Save last capture" in the menu. Set by the app.
static SAVE_CHECKED: AtomicBool = AtomicBool::new(false);

pub fn set_save_capture_checked(on: bool) {
    SAVE_CHECKED.store(on, Ordering::Relaxed);
}

/// Message id Explorer broadcasts when the taskbar is (re)created; 0 if it could not be registered.
pub fn taskbar_created_msg() -> u32 {
    unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) }
}

fn nid(hwnd: isize) -> NOTIFYICONDATAW {
    NOTIFYICONDATAW {
        cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: HWND(hwnd as *mut _),
        uID: TRAY_ID,
        ..Default::default()
    }
}

/// Copy `s` into a fixed UTF-16 buffer, cut to fit, always zero-terminated.
fn fill(dst: &mut [u16], s: &str) {
    let n = dst.len().saturating_sub(1);
    let mut i = 0;
    for c in s.encode_utf16().take(n) {
        dst[i] = c;
        i += 1;
    }
    dst[i..].iter_mut().for_each(|d| *d = 0);
}

pub fn add(hwnd: isize, tip: &str) -> Result<()> {
    let mut n = nid(hwnd);
    n.uFlags = NIF_ICON | NIF_MESSAGE | NIF_TIP;
    n.uCallbackMessage = WM_TRAY;
    n.hIcon = unsafe { LoadIconW(None, IDI_APPLICATION) }?;
    fill(&mut n.szTip, tip);
    if unsafe { Shell_NotifyIconW(NIM_ADD, &n) }.as_bool() {
        Ok(())
    } else {
        Err(AppError::Other("Shell_NotifyIconW(NIM_ADD) failed".into()))
    }
}

pub fn remove(hwnd: isize) {
    let n = nid(hwnd);
    let _ = unsafe { Shell_NotifyIconW(NIM_DELETE, &n) };
}

/// Windows notification bubble from the tray icon. Best effort (Focus Assist may hide it).
pub fn balloon(hwnd: isize, title: &str, text: &str) {
    let mut n = nid(hwnd);
    n.uFlags = NIF_INFO;
    n.dwInfoFlags = NIIF_INFO;
    fill(&mut n.szInfoTitle, title);
    fill(&mut n.szInfo, text);
    if !unsafe { Shell_NotifyIconW(NIM_MODIFY, &n) }.as_bool() {
        crate::log::write("tray balloon could not be shown");
    }
}

/// Show the menu at the cursor and wait for a pick. Runs a nested message loop:
/// the caller must not hold borrows of shared UI state while calling this.
pub fn show_menu(hwnd: isize) -> Option<TrayCmd> {
    unsafe {
        let menu = CreatePopupMenu().ok()?;
        let check = if SAVE_CHECKED.load(Ordering::Relaxed) { MF_CHECKED } else { MENU_ITEM_FLAGS(0) };
        let _ = AppendMenuW(menu, MF_STRING, 6, w!("Jewel finder"));
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
        let _ = AppendMenuW(menu, MF_STRING, 3, w!("Send F13 in 5 s (open the Steam key picker first)"));
        let _ = AppendMenuW(menu, MF_STRING | check, 5, w!("Save last capture (for bug reports)"));
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
        let _ = AppendMenuW(menu, MF_STRING, 2, w!("Open log"));
        let _ = AppendMenuW(menu, MF_STRING, 4, w!("Open config"));
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
        let _ = AppendMenuW(menu, MF_STRING, 1, w!("Quit"));
        let mut pt = POINT::default();
        let _ = GetCursorPos(&mut pt);
        let h = HWND(hwnd as *mut _);
        // needed so the menu closes when the user clicks elsewhere (documented TrackPopupMenu quirk)
        let _ = SetForegroundWindow(h);
        let cmd = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON, pt.x, pt.y, None, h, None).0;
        // second half of the same quirk: lets the menu close properly next time
        let _ = PostMessageW(Some(h), WM_NULL, WPARAM(0), LPARAM(0));
        let _ = DestroyMenu(menu);
        match cmd {
            1 => Some(TrayCmd::Quit),
            2 => Some(TrayCmd::OpenLog),
            3 => Some(TrayCmd::SendF13In5s),
            4 => Some(TrayCmd::OpenConfig),
            5 => Some(TrayCmd::SaveLastCapture),
            6 => Some(TrayCmd::JewelFinder),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn fill_cuts_and_terminates() {
        let mut b = [7u16; 4];
        super::fill(&mut b, "abcdef");
        assert_eq!(b, [97, 98, 99, 0]);
        super::fill(&mut b, "");
        assert_eq!(b, [0; 4]);
    }
}

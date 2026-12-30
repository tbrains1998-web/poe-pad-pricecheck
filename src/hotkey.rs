//! Global trigger key (owner: shell builder).
//! RegisterHotKey + MOD_NOREPEAT, no keyboard hook. Registered only while the PoE1 window is the
//! foreground window (app.rs), so the key keeps working normally in every other app.

use crate::types::{AppError, Result};
use std::time::Duration;
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    MapVirtualKeyW, RegisterHotKey, SendInput, UnregisterHotKey, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT,
    KEYEVENTF_KEYUP, MAPVK_VK_TO_VSC, MOD_NOREPEAT, VIRTUAL_KEY,
};

pub const HOTKEY_ID: i32 = 1;
pub const VK_F13: u32 = 0x7C;

/// WM_HOTKEY with wParam == HOTKEY_ID goes to `hwnd`. Error 1409 = another app owns the key.
pub fn register(hwnd: isize, vk: u32) -> Result<()> {
    unsafe { RegisterHotKey(Some(HWND(hwnd as *mut _)), HOTKEY_ID, MOD_NOREPEAT, vk) }
        .map_err(|e| {
            let why = if e.code() == windows::core::HRESULT::from_win32(1409) { " (another app already uses this key)" } else { "" };
            AppError::Other(format!("RegisterHotKey(vk 0x{vk:X}) failed{why}: {e}"))
        })
}

pub fn unregister(hwnd: isize) {
    let _ = unsafe { UnregisterHotKey(Some(HWND(hwnd as *mut _)), HOTKEY_ID) };
}

/// Tray "Send F13 in 5 s": press+release `vk` once after `delay`, on its own thread
/// (for Steam's key picker). The caller must unregister its own hotkey first, or it eats the key.
pub fn send_key_later(vk: u32, delay: Duration) {
    std::thread::spawn(move || {
        std::thread::sleep(delay);
        let scan = unsafe { MapVirtualKeyW(vk, MAPVK_VK_TO_VSC) } as u16;
        let key = |up: bool| INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: VIRTUAL_KEY(vk as u16),
                    wScan: scan,
                    dwFlags: if up { KEYEVENTF_KEYUP } else { Default::default() },
                    time: 0,
                    dwExtraInfo: 0,
                },
            },
        };
        let sent = unsafe { SendInput(&[key(false), key(true)], std::mem::size_of::<INPUT>() as i32) };
        crate::log::write(format!("sent key vk 0x{vk:X} ({sent} of 2 events)"));
    });
}

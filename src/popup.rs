//! Price popup (owner: shell builder). Recipe: recon/input-popup.md section 4.
//! WS_POPUP + WS_EX_TOPMOST|NOACTIVATE|TOOLWINDOW|LAYERED|TRANSPARENT, SW_SHOWNOACTIVATE, MA_NOACTIVATE,
//! HTTRANSPARENT: never takes focus, clicks go through. Never SetForegroundWindow/SetFocus.
//! GDI text; font size follows the DPI of the monitor the popup goes to. Auto-hide timer.
//! Lives on the UI thread (one popup per thread: its text is in a thread-local). Its window proc only touches
//! that thread-local, never the app's UI state (app.rs holds a RefCell borrow while calling show/hide).

use crate::types::{AppError, Rarity, Rect, Result};
use std::cell::RefCell;
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{GetLastError, COLORREF, ERROR_CLASS_ALREADY_EXISTS, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, CreateFontW, CreateSolidBrush, DeleteObject, DrawTextW, EndPaint, FillRect, GetDC, GetMonitorInfoW,
    InvalidateRect, MonitorFromPoint, MonitorFromRect, ReleaseDC, SelectObject, SetBkMode, SetTextColor,
    CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS, DEFAULT_CHARSET, DRAW_TEXT_FORMAT, DT_CALCRECT, DT_END_ELLIPSIS, DT_LEFT,
    DT_NOPREFIX, DT_SINGLELINE, FW_BOLD, FW_NORMAL, HDC, HFONT, HGDIOBJ, MONITORINFO, MONITOR_DEFAULTTONEAREST,
    MONITOR_DEFAULTTOPRIMARY, OUT_DEFAULT_PRECIS, PAINTSTRUCT, TRANSPARENT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, KillTimer, RegisterClassW, SetLayeredWindowAttributes, SetTimer, SetWindowPos,
    ShowWindow, HTTRANSPARENT, HWND_TOPMOST, LWA_ALPHA, MA_NOACTIVATE, SWP_NOACTIVATE, SWP_SHOWWINDOW, SW_HIDE,
    SW_SHOWNOACTIVATE, WM_DPICHANGED, WM_ERASEBKGND, WM_MOUSEACTIVATE, WM_NCHITTEST, WM_PAINT, WM_TIMER, WNDCLASSW,
    WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
};

const TIMER_HIDE: usize = 1;
const ALPHA: u8 = 238;
const BG: COLORREF = rgb(18, 16, 14);
const BORDER: COLORREF = rgb(120, 100, 60);
const TEXT: COLORREF = rgb(225, 225, 225);
/// Sizes in px at 96 dpi.
const TITLE_PX: i32 = 22;
const LINE_PX: i32 = 19;
const PAD_PX: i32 = 10;
const GAP_PX: i32 = 8;

const fn rgb(r: u8, g: u8, b: u8) -> COLORREF {
    COLORREF(r as u32 | (g as u32) << 8 | (b as u32) << 16)
}

/// Title colour per rarity (PoE's own colours, a bit brighter for the dark box).
fn rarity_colour(r: Rarity) -> COLORREF {
    match r {
        Rarity::Normal => rgb(210, 210, 210),
        Rarity::Magic => rgb(136, 136, 255),
        Rarity::Rare => rgb(255, 255, 119),
        Rarity::Unique => rgb(215, 125, 55),
        Rarity::Gem => rgb(27, 190, 180),
        Rarity::Currency => rgb(200, 185, 150),
        Rarity::DivinationCard => rgb(120, 200, 255),
        Rarity::Unknown => rgb(235, 235, 235),
    }
}

struct Content {
    title: Vec<u16>,
    lines: Vec<Vec<u16>>,
    colour: COLORREF,
    dpi: u32,
    title_font: HFONT,
    line_font: HFONT,
    title_h: i32,
    line_h: i32,
}

impl Default for Content {
    fn default() -> Self {
        Content { title: Vec::new(), lines: Vec::new(), colour: TEXT, dpi: 0, title_font: HFONT::default(), line_font: HFONT::default(), title_h: 0, line_h: 0 }
    }
}

thread_local! {
    static CONTENT: RefCell<Content> = RefCell::new(Content::default());
}

pub struct Popup {
    hwnd: isize,
}

fn px(v: i32, dpi: u32) -> i32 {
    (v as i64 * dpi as i64 / 96) as i32
}

fn font(height: i32, bold: bool) -> HFONT {
    unsafe {
        CreateFontW(
            -height,
            0,
            0,
            0,
            if bold { FW_BOLD.0 as i32 } else { FW_NORMAL.0 as i32 },
            0,
            0,
            0,
            DEFAULT_CHARSET,
            OUT_DEFAULT_PRECIS,
            CLIP_DEFAULT_PRECIS,
            CLEARTYPE_QUALITY,
            0,
            w!("Segoe UI"),
        )
    }
}

fn delete_font(f: HFONT) {
    if !f.is_invalid() {
        let _ = unsafe { DeleteObject(HGDIOBJ(f.0)) };
    }
}

/// Width of one line of text in `font`.
fn text_width(dc: HDC, font: HFONT, text: &[u16]) -> i32 {
    if text.is_empty() {
        return 0;
    }
    let mut buf = text.to_vec();
    let mut r = RECT::default();
    unsafe {
        let old = SelectObject(dc, HGDIOBJ(font.0));
        DrawTextW(dc, &mut buf, &mut r, DT_CALCRECT | DT_SINGLELINE | DT_NOPREFIX);
        SelectObject(dc, old);
    }
    r.right - r.left
}

/// Monitor rect (SCREEN coords) + effective DPI for a point/rect; primary monitor when `near` is None.
pub(crate) fn monitor_for(near: Option<Rect>) -> (Rect, u32) {
    unsafe {
        let hmon = match near {
            Some(n) => {
                let r = RECT { left: n.x, top: n.y, right: n.right().max(n.x + 1), bottom: n.bottom().max(n.y + 1) };
                MonitorFromRect(&r, MONITOR_DEFAULTTONEAREST)
            }
            None => MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY),
        };
        let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        let mon = if GetMonitorInfoW(hmon, &mut mi).as_bool() {
            let m = mi.rcMonitor;
            Rect::new(m.left, m.top, m.right - m.left, m.bottom - m.top)
        } else {
            Rect::new(0, 0, 1920, 1080)
        };
        let (mut dx, mut dy) = (96u32, 96u32);
        let dpi = if GetDpiForMonitor(hmon, MDT_EFFECTIVE_DPI, &mut dx, &mut dy).is_ok() && dx > 0 { dx } else { 96 };
        (mon, dpi)
    }
}

/// Top-left of a `w` x `h` popup: right of `near` (SCREEN coords), left of it if there is no room, centred on
/// `mon` without `near`. Always clamped inside `mon`.
pub(crate) fn place(near: Option<Rect>, w: i32, h: i32, mon: Rect, gap: i32) -> (i32, i32) {
    let (x, y) = match near {
        Some(n) => {
            let x = if n.right() + gap + w <= mon.right() {
                n.right() + gap
            } else if n.x - gap - w >= mon.x {
                n.x - gap - w
            } else {
                mon.right() - w
            };
            (x, n.y)
        }
        None => (mon.x + (mon.w - w) / 2, mon.y + (mon.h - h) / 2),
    };
    (x.clamp(mon.x, (mon.right() - w).max(mon.x)), y.clamp(mon.y, (mon.bottom() - h).max(mon.y)))
}

impl Popup {
    /// Register class + create the hidden popup window. Called once on the UI thread.
    pub fn create() -> Result<Popup> {
        let hinst = unsafe { GetModuleHandleW(None) }?;
        let class = w!("PoePadPriceCheckPopup");
        let wc = WNDCLASSW { lpfnWndProc: Some(wndproc), hInstance: hinst.into(), lpszClassName: class, ..Default::default() };
        if unsafe { RegisterClassW(&wc) } == 0 && unsafe { GetLastError() } != ERROR_CLASS_ALREADY_EXISTS {
            return Err(AppError::Other("RegisterClassW(popup) failed".into()));
        }
        let ex = WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_LAYERED | WS_EX_TRANSPARENT;
        let hwnd = unsafe { CreateWindowExW(ex, class, PCWSTR::null(), WS_POPUP, 0, 0, 1, 1, None, None, Some(hinst.into()), None) }?;
        unsafe { SetLayeredWindowAttributes(hwnd, COLORREF(0), ALPHA, LWA_ALPHA) }?;
        Ok(Popup { hwnd: hwnd.0 as isize })
    }

    /// Show `title` + `lines` next to `near` (SCREEN coords, e.g. the item box plate), or centred on the
    /// primary monitor if None. Hides itself after `seconds`. A new show replaces the old one + restarts the timer.
    pub fn show(&mut self, title: &str, lines: &[String], near: Option<Rect>, seconds: u32) {
        self.show_rarity(title, lines, near, seconds, Rarity::Unknown);
    }

    /// `show` with the title coloured by `rarity`.
    // CONTRACT-ISSUE: PriceResult carries no rarity, so `show` cannot colour the title; app.rs passes the
    // parsed item's rarity through this extra method.
    pub fn show_rarity(&mut self, title: &str, lines: &[String], near: Option<Rect>, seconds: u32, rarity: Rarity) {
        if self.hwnd == 0 {
            return;
        }
        let hwnd = HWND(self.hwnd as *mut _);
        let (mon, dpi) = monitor_for(near);
        let size = CONTENT.with(|c| {
            let Ok(mut c) = c.try_borrow_mut() else { return None };
            if c.dpi != dpi || c.title_font.is_invalid() {
                delete_font(c.title_font);
                delete_font(c.line_font);
                c.title_font = font(px(TITLE_PX, dpi), true);
                c.line_font = font(px(LINE_PX, dpi), false);
                c.dpi = dpi;
                c.title_h = px(TITLE_PX * 13 / 10, dpi);
                c.line_h = px(LINE_PX * 13 / 10, dpi);
            }
            c.title = title.encode_utf16().collect();
            c.lines = lines.iter().map(|l| l.encode_utf16().collect()).collect();
            c.colour = rarity_colour(rarity);
            let dc = unsafe { GetDC(None) };
            let mut tw = text_width(dc, c.title_font, &c.title);
            for l in &c.lines {
                tw = tw.max(text_width(dc, c.line_font, l));
            }
            unsafe { ReleaseDC(None, dc) };
            let pad = px(PAD_PX, dpi);
            // very long lines are cut with "..." instead of making a screen-wide box
            let w = (tw + 2 * pad).clamp(px(160, dpi), (mon.w / 3).max(px(160, dpi)));
            let h = 2 * pad + c.title_h + px(4, dpi) + c.line_h * c.lines.len() as i32;
            Some((w, h))
        });
        let Some((w, h)) = size else { return };
        let (x, y) = place(near, w, h, mon, px(GAP_PX, dpi));
        unsafe {
            let _ = SetWindowPos(hwnd, Some(HWND_TOPMOST), x, y, w, h, SWP_NOACTIVATE | SWP_SHOWWINDOW);
            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            let _ = InvalidateRect(Some(hwnd), None, false);
            SetTimer(Some(hwnd), TIMER_HIDE, seconds.max(1).saturating_mul(1000), None);
        }
    }

    pub fn hide(&mut self) {
        if self.hwnd != 0 {
            hide_window(HWND(self.hwnd as *mut _));
        }
    }
}

fn hide_window(hwnd: HWND) {
    unsafe {
        let _ = KillTimer(Some(hwnd), TIMER_HIDE);
        let _ = ShowWindow(hwnd, SW_HIDE);
    }
}

/// DrawTextW for one line; skips empty text and empty rects (DrawTextW + DT_END_ELLIPSIS misbehaves on those).
fn draw_line(dc: HDC, text: &[u16], r: &mut RECT, fmt: DRAW_TEXT_FORMAT) {
    if text.is_empty() || r.right <= r.left || r.bottom <= r.top {
        return;
    }
    let mut buf = text.to_vec();
    unsafe { DrawTextW(dc, &mut buf, r, fmt) };
}

fn paint(hwnd: HWND) {
    let mut ps = PAINTSTRUCT::default();
    let dc = unsafe { BeginPaint(hwnd, &mut ps) };
    CONTENT.with(|c| {
        let Ok(c) = c.try_borrow() else { return };
        let mut rc = RECT::default();
        unsafe {
            let _ = windows::Win32::UI::WindowsAndMessaging::GetClientRect(hwnd, &mut rc);
            let bg = CreateSolidBrush(BG);
            FillRect(dc, &rc, bg);
            let border = CreateSolidBrush(BORDER);
            windows::Win32::Graphics::Gdi::FrameRect(dc, &rc, border);
            // nothing shown yet (Windows can paint the hidden window once): no fonts, no text
            if c.dpi == 0 || c.title_font.is_invalid() || c.line_font.is_invalid() {
                let _ = DeleteObject(HGDIOBJ(bg.0));
                let _ = DeleteObject(HGDIOBJ(border.0));
                return;
            }
            SetBkMode(dc, TRANSPARENT);
            let pad = px(PAD_PX, c.dpi);
            let fmt: DRAW_TEXT_FORMAT = DT_LEFT | DT_SINGLELINE | DT_NOPREFIX | DT_END_ELLIPSIS;
            let old = SelectObject(dc, HGDIOBJ(c.title_font.0));
            SetTextColor(dc, c.colour);
            let mut r = RECT { left: pad, top: pad, right: rc.right - pad, bottom: pad + c.title_h };
            draw_line(dc, &c.title, &mut r, fmt);
            // thin line under the title
            let line_y = pad + c.title_h + px(1, c.dpi);
            let sep = RECT { left: pad, top: line_y, right: rc.right - pad, bottom: line_y + px(1, c.dpi).max(1) };
            FillRect(dc, &sep, border);
            SelectObject(dc, HGDIOBJ(c.line_font.0));
            SetTextColor(dc, TEXT);
            let mut y = pad + c.title_h + px(4, c.dpi);
            for l in &c.lines {
                let mut r = RECT { left: pad, top: y, right: rc.right - pad, bottom: y + c.line_h };
                draw_line(dc, l, &mut r, fmt);
                y += c.line_h;
            }
            SelectObject(dc, old);
            let _ = DeleteObject(HGDIOBJ(bg.0));
            let _ = DeleteObject(HGDIOBJ(border.0));
        }
    });
    unsafe {
        let _ = EndPaint(hwnd, &ps);
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_PAINT => {
            paint(hwnd);
            LRESULT(0)
        }
        WM_ERASEBKGND => LRESULT(1),
        WM_TIMER if wp.0 == TIMER_HIDE => {
            hide_window(hwnd);
            LRESULT(0)
        }
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        WM_NCHITTEST => LRESULT(HTTRANSPARENT as isize),
        // size is set by show() for the target monitor's DPI; do not let a monitor change resize it
        WM_DPICHANGED => LRESULT(0),
        _ => unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MON: Rect = Rect { x: -2560, y: 0, w: 2560, h: 1440 };

    #[test]
    fn right_of_box_when_room() {
        let near = Rect::new(-2000, 300, 400, 60);
        assert_eq!(place(Some(near), 300, 200, MON, 8), (-1592, 300));
    }

    #[test]
    fn left_of_box_when_no_room_right() {
        let near = Rect::new(-500, 300, 400, 60); // right edge at -100
        assert_eq!(place(Some(near), 300, 200, MON, 8), (-808, 300));
    }

    #[test]
    fn clamped_inside_monitor() {
        // box as wide as the monitor: no side fits -> pinned to the right edge
        let near = Rect::new(-2560, 1400, 2560, 60);
        assert_eq!(place(Some(near), 300, 200, MON, 8), (-300, 1240));
        // above the monitor
        assert_eq!(place(Some(Rect::new(-2000, -500, 10, 10)), 300, 200, MON, 8).1, 0);
        // popup bigger than the monitor: top-left stays on screen
        assert_eq!(place(None, 4000, 2000, MON, 8), (-2560, 0));
        assert_eq!(place(None, 560, 440, MON, 8), (-1560, 500));
    }

    /// Windows painted the hidden popup once before any show(); empty text + no fonts crashed the app (user32 AV).
    #[test]
    fn paint_before_first_show_is_safe() {
        let p = Popup::create().expect("popup");
        let h = HWND(p.hwnd as *mut _);
        unsafe {
            windows::Win32::UI::WindowsAndMessaging::SendMessageW(h, WM_PAINT, None, None);
            let _ = windows::Win32::UI::WindowsAndMessaging::DestroyWindow(h);
        }
    }

    #[test]
    fn dpi_scaling() {
        assert_eq!(px(TITLE_PX, 96), 22);
        assert_eq!(px(TITLE_PX, 120), 27);
        assert_eq!(px(LINE_PX, 192), 38);
    }

    /// Visual check, run by hand: `cargo test --lib popup -- --ignored --nocapture`.
    /// Shows the popup on the first NON-primary monitor (the second display), checks the foreground window does
    /// not change, saves a screenshot of it to POEPC_SHOT (or temp), then checks it auto-hides.
    #[test]
    #[ignore]
    fn visual_on_second_display() {
        use windows::core::BOOL;
        use windows::Win32::Graphics::Gdi::{
            BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, DeleteDC, EnumDisplayMonitors, GetDIBits, BITMAPINFO,
            BITMAPINFOHEADER, CAPTUREBLT, DIB_RGB_COLORS, HMONITOR, SRCCOPY,
        };
        use windows::Win32::UI::WindowsAndMessaging::{
            DispatchMessageW, GetForegroundWindow, GetWindowRect, IsWindowVisible, PeekMessageW, TranslateMessage, MSG,
            PM_REMOVE,
        };
        let _ = unsafe {
            windows::Win32::UI::HiDpi::SetProcessDpiAwarenessContext(windows::Win32::UI::HiDpi::DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2)
        };
        unsafe extern "system" fn each(h: HMONITOR, _: HDC, _: *mut RECT, data: LPARAM) -> BOOL {
            let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
            if unsafe { GetMonitorInfoW(h, &mut mi) }.as_bool() && mi.dwFlags & 1 == 0 {
                unsafe { *(data.0 as *mut Option<RECT>) = Some(mi.rcMonitor) };
                return BOOL(0);
            }
            BOOL(1)
        }
        let mut second: Option<RECT> = None;
        let _ = unsafe { EnumDisplayMonitors(None, None, Some(each), LPARAM(&mut second as *mut _ as isize)) };
        let Some(m) = second else {
            eprintln!("no second display: skipped");
            return;
        };
        eprintln!("second display: {m:?}");
        let pump = |ms: u64| {
            let end = std::time::Instant::now() + std::time::Duration::from_millis(ms);
            while std::time::Instant::now() < end {
                let mut msg = MSG::default();
                while unsafe { PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE) }.as_bool() {
                    unsafe {
                        let _ = TranslateMessage(&msg);
                        DispatchMessageW(&msg);
                    }
                }
                std::thread::sleep(std::time::Duration::from_millis(15));
            }
        };
        let fg_before = unsafe { GetForegroundWindow() };
        let mut p = Popup::create().expect("popup");
        let hwnd = HWND(p.hwnd as *mut _);
        // "working" first, then the result replaces it (like a key press)
        let near = Rect::new(m.left + 600, m.top + 300, 500, 70);
        p.show("Price check", &["working...".to_string()], Some(near), 30);
        pump(300);
        let lines = vec!["~ 9.7 div (12 listed)".to_string(), "6-link: 14 div".to_string(), "low confidence: only 3 listed".to_string()];
        p.show_rarity("HEADHUNTER LEATHER BELT", &lines, Some(near), 3, Rarity::Unique);
        pump(700);
        let fg_after = unsafe { GetForegroundWindow() };
        assert!(unsafe { IsWindowVisible(hwnd) }.as_bool(), "popup should be visible");
        assert_eq!(fg_before, fg_after, "foreground window changed");
        let mut r = RECT::default();
        unsafe { GetWindowRect(hwnd, &mut r) }.unwrap();
        eprintln!("popup rect {r:?}, near {near:?}");
        assert!(r.left >= m.left && r.right <= m.right && r.top >= m.top && r.bottom <= m.bottom, "inside second display");
        assert_eq!(r.left, near.right() + px(GAP_PX, CONTENT.with(|c| c.borrow().dpi)));
        // screenshot of the popup area (+ margin) for a look
        let (x, y, w, h) = (r.left - 20, r.top - 20, r.right - r.left + 40, r.bottom - r.top + 40);
        unsafe {
            let sdc = GetDC(None);
            let mdc = CreateCompatibleDC(Some(sdc));
            let bmp = CreateCompatibleBitmap(sdc, w, h);
            let old = SelectObject(mdc, HGDIOBJ(bmp.0));
            BitBlt(mdc, 0, 0, w, h, Some(sdc), x, y, SRCCOPY | CAPTUREBLT).unwrap();
            SelectObject(mdc, old);
            let mut bi = BITMAPINFO::default();
            bi.bmiHeader = BITMAPINFOHEADER { biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32, biWidth: w, biHeight: -h, biPlanes: 1, biBitCount: 32, ..Default::default() };
            let mut buf = vec![0u8; (w * h * 4) as usize];
            GetDIBits(mdc, bmp, 0, h as u32, Some(buf.as_mut_ptr() as *mut _), &mut bi, DIB_RGB_COLORS);
            for px in buf.chunks_exact_mut(4) {
                px.swap(0, 2);
                px[3] = 255;
            }
            let out = std::env::var_os("POEPC_SHOT").map(std::path::PathBuf::from).unwrap_or_else(|| std::env::temp_dir().join("poepc-popup.png"));
            image::save_buffer(&out, &buf, w as u32, h as u32, image::ExtendedColorType::Rgba8).unwrap();
            eprintln!("screenshot: {}", out.display());
            let _ = DeleteObject(HGDIOBJ(bmp.0));
            let _ = DeleteDC(mdc);
            ReleaseDC(None, sdc);
        }
        pump(3000);
        assert!(!unsafe { IsWindowVisible(hwnd) }.as_bool(), "popup should auto-hide");
        assert_eq!(fg_before, unsafe { GetForegroundWindow() }, "foreground window changed after hide");
        eprintln!("foreground unchanged: {fg_before:?}");
    }
}

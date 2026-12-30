//! Helper window (owner: B6, HIGH). Drawing is helper_view.rs (B5).
//! Never takes focus (B55), but takes MOUSE clicks (unlike the rare window): WS_EX_TOPMOST|NOACTIVATE|TOOLWINDOW|
//! LAYERED, NO WS_EX_TRANSPARENT; WM_NCHITTEST -> HTCLIENT, WM_MOUSEACTIVATE -> MA_NOACTIVATE, SW_SHOWNOACTIVATE,
//! never SetForegroundWindow / SetFocus. The window proc touches no app state: it posts WM_APP_HELPER_MOUSE to
//! `notify_hwnd` (app.rs maps it with `mouse_event` and calls HelperModel::mouse). Keep a test like rare_window.rs
//! `window_never_activates` (NOACTIVATE + MA_NOACTIVATE; here HTCLIENT and no TRANSPARENT).
//!
//! WM_APP_HELPER_MOUSE packing (both ends here): WPARAM low 16 bits = kind (MOUSE_MOVE / MOUSE_CLICK / MOUSE_BACK /
//! MOUSE_WHEEL), high 16 bits = wheel delta (i16, WHEEL_DELTA 120 per notch, + = away from the user);
//! LPARAM = the client x / y of the message (signed low / high word, window px).

use crate::icons::Icons;
use crate::jewel::TreeData;
use crate::log;
use crate::types::{AppError, Rect, Result};
use crate::ui::helper_model::{HelperModel, MouseEvent};
use crate::ui::helper_view::HelperView;
use windows::core::w;
use windows::Win32::Foundation::{GetLastError, ERROR_CLASS_ALREADY_EXISTS, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, GetWindowLongPtrW, PostMessageW, RegisterClassW, SetWindowLongPtrW, SetWindowPos,
    ShowWindow, GWLP_USERDATA, HTCLIENT, HWND_TOPMOST, MA_NOACTIVATE, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SW_HIDE,
    SW_SHOWNOACTIVATE, WINDOW_EX_STYLE, WM_APP, WM_DPICHANGED,
    WM_LBUTTONUP, WM_MOUSEACTIVATE, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_NCHITTEST, WM_RBUTTONUP, WNDCLASSW, WS_EX_LAYERED, WS_EX_NOACTIVATE,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};

/// Helper window -> main window: one mouse message (packing: file header).
pub const WM_APP_HELPER_MOUSE: u32 = WM_APP + 8;

const MOUSE_MOVE: usize = 1;
const MOUSE_CLICK: usize = 2;
const MOUSE_BACK: usize = 3;
const MOUSE_WHEEL: usize = 4;

/// Never activated, but clickable (no WS_EX_TRANSPARENT).
const EX_STYLE: WINDOW_EX_STYLE = WINDOW_EX_STYLE(WS_EX_TOPMOST.0 | WS_EX_NOACTIVATE.0 | WS_EX_TOOLWINDOW.0 | WS_EX_LAYERED.0);

pub struct HelperWindow {
    hwnd: isize,
    open: bool,
    view: HelperView,
    near: Option<Rect>,
    /// SCREEN y the window top must stay at or below (the game's top menu bar; app.rs sets it per open).
    top_limit: Option<i32>,
}

/// New top y when a drawn window (SCREEN rect) starts above `limit`; None = it may stay where it is.
pub(crate) fn keep_below(r: Rect, limit: Option<i32>) -> Option<i32> {
    limit.filter(|&l| r.y < l)
}

fn h(v: isize) -> HWND {
    HWND(v as *mut _)
}

impl HelperWindow {
    /// Register the class + create the hidden window (UI thread, once). Mouse messages go to `notify_hwnd`.
    pub fn create(notify_hwnd: isize) -> Result<HelperWindow> {
        let hinst = unsafe { GetModuleHandleW(None) }?;
        let class = w!("PoePadPriceCheckHelper");
        let wc = WNDCLASSW { lpfnWndProc: Some(wndproc), hInstance: hinst.into(), lpszClassName: class, ..Default::default() };
        if unsafe { RegisterClassW(&wc) } == 0 && unsafe { GetLastError() } != ERROR_CLASS_ALREADY_EXISTS {
            return Err(AppError::Other("RegisterClassW(helper window) failed".into()));
        }
        let hwnd = unsafe { CreateWindowExW(EX_STYLE, class, w!("PoE helper"), WS_POPUP, 0, 0, 1, 1, None, None, Some(hinst.into()), None) }?;
        // the window proc reads the target of its mouse messages from here (no app state in the proc)
        unsafe { SetWindowLongPtrW(hwnd, GWLP_USERDATA, notify_hwnd) };
        // B70 (user 2026-11-17): never WDA_EXCLUDEFROMCAPTURE: with it the user saw an empty box. The window shows in
        // captures like the rare window; the B57 mask in app.rs blacks it out in our own checks.
        Ok(HelperWindow { hwnd: hwnd.0 as isize, open: false, view: HelperView::new(), near: None, top_limit: None })
    }

    /// The window top never goes above this SCREEN y (None = no limit). Used by the next open / render.
    pub(crate) fn set_top_limit(&mut self, y: Option<i32>) {
        self.top_limit = y;
    }

    /// Draw, then move the window down if it was placed above `top_limit` (a too-tall window clamped up).
    fn draw(&mut self, model: &HelperModel, tree: Option<&TreeData>, icons: &mut Icons) -> Result<()> {
        let r = self.view.draw(self.hwnd, model, tree, icons, self.near)?;
        if let Some(y) = keep_below(r, self.top_limit) {
            unsafe { SetWindowPos(h(self.hwnd), None, r.x, y, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE) }?;
        }
        Ok(())
    }

    /// Draw + show without activation near `near` (SCREEN coords). false = draw failed (window stays hidden).
    pub fn open(&mut self, model: &HelperModel, tree: Option<&TreeData>, icons: &mut Icons, near: Option<Rect>) -> bool {
        if self.hwnd == 0 {
            return false;
        }
        self.near = near;
        if let Err(e) = self.draw(model, tree, icons) {
            log::write(format!("helper window: draw failed: {e}"));
            self.close();
            return false;
        }
        unsafe {
            let _ = SetWindowPos(h(self.hwnd), Some(HWND_TOPMOST), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
            let _ = ShowWindow(h(self.hwnd), SW_SHOWNOACTIVATE);
        }
        self.open = true;
        true
    }

    /// Redraw in place (after a model change / icon download).
    pub fn render(&mut self, model: &HelperModel, tree: Option<&TreeData>, icons: &mut Icons) {
        if !self.open {
            return;
        }
        if let Err(e) = self.draw(model, tree, icons) {
            log::write(format!("helper window: redraw failed: {e}"));
        }
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    /// Hide (it never had the foreground, so the foreground does not change).
    pub fn close(&mut self) {
        self.open = false;
        if self.hwnd != 0 {
            unsafe {
                let _ = ShowWindow(h(self.hwnd), SW_HIDE);
            }
        }
    }

    /// Window-relative pixel -> row / socket index (HelperView::hit of the last draw).
    pub fn hit(&self, x: i32, y: i32) -> Option<usize> {
        self.view.hit(x, y)
    }

    /// A WM_APP_HELPER_MOUSE (WPARAM, LPARAM) -> the model's mouse event (rows from `hit`). None = nothing there.
    pub fn mouse_event(&self, wp: usize, lp: isize) -> Option<MouseEvent> {
        match unpack(wp, lp)? {
            Mouse::Move(x, y) => self.hit(x, y).map(MouseEvent::Hover),
            Mouse::Click(x, y) => self.hit(x, y).map(MouseEvent::Click),
            Mouse::Back => Some(MouseEvent::Back),
            Mouse::Wheel(rows) => Some(MouseEvent::Wheel(rows)),
        }
    }
}

/// A decoded WM_APP_HELPER_MOUSE.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Mouse {
    Move(i32, i32),
    Click(i32, i32),
    Back,
    /// Rows, + = down.
    Wheel(i32),
}

/// Window message -> WM_APP_HELPER_MOUSE (WPARAM, LPARAM). None = not a mouse message we forward.
fn pack(msg: u32, wp: usize, lp: isize) -> Option<(usize, isize)> {
    let kind = match msg {
        WM_MOUSEMOVE => MOUSE_MOVE,
        WM_LBUTTONUP => MOUSE_CLICK,
        WM_RBUTTONUP => MOUSE_BACK,
        WM_MOUSEWHEEL => return Some((MOUSE_WHEEL | (wp & 0xFFFF_0000), 0)),
        _ => return None,
    };
    Some((kind, lp))
}

fn unpack(wp: usize, lp: isize) -> Option<Mouse> {
    let (x, y) = ((lp & 0xFFFF) as u16 as i16 as i32, ((lp >> 16) & 0xFFFF) as u16 as i16 as i32);
    Some(match wp & 0xFFFF {
        MOUSE_MOVE => Mouse::Move(x, y),
        MOUSE_CLICK => Mouse::Click(x, y),
        MOUSE_BACK => Mouse::Back,
        MOUSE_WHEEL => {
            let delta = ((wp >> 16) & 0xFFFF) as u16 as i16 as i32;
            // one row per notch (at least one for small touchpad deltas); wheel away from the user = up
            Mouse::Wheel(-delta.signum() * (delta.abs() / 120).max(1))
        }
        _ => return None,
    })
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        WM_NCHITTEST => LRESULT(HTCLIENT as isize),
        WM_DPICHANGED => LRESULT(0),
        _ => {
            if let Some((pw, pl)) = pack(msg, wp.0, lp.0) {
                let notify = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) };
                if notify != 0 {
                    let _ = unsafe { PostMessageW(Some(h(notify)), WM_APP_HELPER_MOUSE, WPARAM(pw), LPARAM(pl)) };
                }
                if matches!(pw & 0xFFFF, MOUSE_CLICK | MOUSE_BACK | MOUSE_WHEEL) {
                    return LRESULT(0);
                }
            }
            unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::UI::WindowsAndMessaging::{DestroyWindow, GetWindowDisplayAffinity, IsWindowVisible, GWL_EXSTYLE, WDA_NONE, WS_EX_TRANSPARENT};

    // B55 for the helper: never activatable, but clickable (no TRANSPARENT, HTCLIENT)
    #[test]
    fn v4_helper_window_never_activates_but_takes_clicks() {
        let mut hw = HelperWindow::create(0).expect("helper window");
        let ex = unsafe { GetWindowLongPtrW(h(hw.hwnd), GWL_EXSTYLE) } as u32;
        for (name, bit) in [("NOACTIVATE", WS_EX_NOACTIVATE.0), ("TOPMOST", WS_EX_TOPMOST.0), ("TOOLWINDOW", WS_EX_TOOLWINDOW.0), ("LAYERED", WS_EX_LAYERED.0)] {
            assert!(ex & bit != 0, "WS_EX_{name} missing (ex 0x{ex:X})");
        }
        assert_eq!(ex & WS_EX_TRANSPARENT.0, 0, "helper must take mouse clicks (no WS_EX_TRANSPARENT)");
        unsafe {
            assert_eq!(wndproc(h(hw.hwnd), WM_MOUSEACTIVATE, WPARAM(0), LPARAM(0)).0, MA_NOACTIVATE as isize);
            assert_eq!(wndproc(h(hw.hwnd), WM_NCHITTEST, WPARAM(0), LPARAM(0)).0, HTCLIENT as isize);
        }
        hw.close();
        assert!(!hw.is_open());
        assert!(!unsafe { IsWindowVisible(h(hw.hwnd)) }.as_bool());
        // B70: never hidden from captures (with WDA_EXCLUDEFROMCAPTURE the user saw an empty box)
        let mut aff = 0u32;
        unsafe { GetWindowDisplayAffinity(h(hw.hwnd), &mut aff) }.expect("GetWindowDisplayAffinity");
        assert_eq!(aff, WDA_NONE.0, "helper window must not be hidden from captures");
        unsafe {
            let _ = DestroyWindow(h(hw.hwnd));
        }
    }

    #[test]
    fn v4_window_stays_below_the_top_limit() {
        let r = Rect::new(100, 50, 400, 900);
        assert_eq!(keep_below(r, Some(120)), Some(120), "clamped up into the top bar: moved down");
        assert_eq!(keep_below(r, Some(50)), None, "at the limit: stays");
        assert_eq!(keep_below(r, None), None, "no limit");
    }

    /// B70: the helper window is in our captures now, so the B57 mask must black it out: a shown helper window
    /// (offscreen, never activated) is in app.rs `own_window_rects`, a hidden one is not.
    #[test]
    fn b70_shown_helper_window_is_in_the_b57_mask() {
        let hw = HelperWindow::create(0).expect("helper window");
        let r = Rect::new(-30000, -29000, 60, 50);
        unsafe { SetWindowPos(h(hw.hwnd), None, r.x, r.y, r.w, r.h, SWP_NOZORDER | SWP_NOACTIVATE) }.expect("move");
        assert!(!crate::app::own_window_rects().contains(&r), "hidden window must not be masked");
        unsafe {
            let _ = ShowWindow(h(hw.hwnd), SW_SHOWNOACTIVATE);
        }
        assert!(crate::app::own_window_rects().contains(&r), "shown helper window not masked: {:?}", crate::app::own_window_rects());
        unsafe {
            let _ = DestroyWindow(h(hw.hwnd));
        }
    }

    #[test]
    fn v4_mouse_messages_round_trip() {
        let xy = |x: i16, y: i16| ((y as u16 as isize) << 16) | x as u16 as isize;
        let (wp, lp) = pack(WM_MOUSEMOVE, 0, xy(12, 340)).unwrap();
        assert_eq!(unpack(wp, lp), Some(Mouse::Move(12, 340)));
        let (wp, lp) = pack(WM_LBUTTONUP, 0, xy(-3, 7)).unwrap();
        assert_eq!(unpack(wp, lp), Some(Mouse::Click(-3, 7)), "signed words");
        let (wp, lp) = pack(WM_RBUTTONUP, 0, xy(1, 1)).unwrap();
        assert_eq!(unpack(wp, lp), Some(Mouse::Back));
        let wheel = |d: i16| pack(WM_MOUSEWHEEL, (d as u16 as usize) << 16, 0).and_then(|(w, l)| unpack(w, l));
        assert_eq!(wheel(-120), Some(Mouse::Wheel(1)), "towards the user = down");
        assert_eq!(wheel(240), Some(Mouse::Wheel(-2)));
        assert_eq!(wheel(30), Some(Mouse::Wheel(-1)), "small touchpad step still moves");
        assert_eq!(pack(WM_NCHITTEST, 0, 0), None);
        assert_eq!(unpack(99, 0), None);
    }

    /// Opens the real window (placeholder menu) on the SECOND display only (skips when there is none): never takes
    /// the foreground, a row is hit-testable, close hides it. By hand:
    /// `cargo test --release --lib ui::helper_window -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn v4_opens_without_focus_on_second_display() {
        use crate::ui::draw::testutil;
        use windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow;
        let Some(mon) = testutil::second_display() else {
            eprintln!("no second display: skipped");
            return;
        };
        let fg = unsafe { GetForegroundWindow() };
        let mut hw = HelperWindow::create(0).expect("helper window");
        let mut icons = Icons::new(&std::env::temp_dir().join("poepc-helper-window-test"), || {});
        let m = HelperModel::new(vec![], vec![], "Covens");
        assert!(hw.open(&m, None, &mut icons, Some(Rect::new(mon.left + 150, mon.top + 120, 400, 60))));
        testutil::pump(400);
        assert!(unsafe { IsWindowVisible(h(hw.hwnd)) }.as_bool());
        assert_eq!(unsafe { GetForegroundWindow() }, fg, "foreground window changed on open");
        let first_row = (0..400).find_map(|y| hw.hit(40, y));
        assert_eq!(first_row, Some(0), "menu row 0 is clickable");
        hw.render(&m, None, &mut icons);
        hw.close();
        testutil::pump(100);
        assert!(!unsafe { IsWindowVisible(h(hw.hwnd)) }.as_bool());
        assert_eq!(unsafe { GetForegroundWindow() }, fg, "foreground window changed on close");
        unsafe {
            let _ = DestroyWindow(h(hw.hwnd));
        }
    }

    // nothing drawn yet: no row under the mouse, but Back / Wheel always count
    #[test]
    fn v4_mouse_event_without_a_draw() {
        let hw = HelperWindow::create(0).expect("helper window");
        assert_eq!(hw.mouse_event(MOUSE_CLICK, 0), None);
        assert_eq!(hw.mouse_event(MOUSE_BACK, 0), Some(MouseEvent::Back));
        assert_eq!(hw.mouse_event(MOUSE_WHEEL | ((-120i16 as u16 as usize) << 16), 0), Some(MouseEvent::Wheel(1)));
        unsafe {
            let _ = DestroyWindow(h(hw.hwnd));
        }
    }
}

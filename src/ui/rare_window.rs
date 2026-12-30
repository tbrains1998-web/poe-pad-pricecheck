//! Interactive rare window (owner: interact, HIGH). Drawing is rare_view.rs (render).
//! B55: the window must NEVER take the foreground (while it did, Steam switched the controller to its Desktop
//! layout and SDL saw no buttons). So, like the quick popup: WS_EX_TOPMOST|NOACTIVATE|TOOLWINDOW|LAYERED|TRANSPARENT,
//! SW_SHOWNOACTIVATE, MA_NOACTIVATE, HTTRANSPARENT. PoE stays the foreground window; pad.rs reads the controller
//! through SDL and app.rs drives the model. Keys and clicks go to PoE as usual (click-through).

use crate::icons::Icons;
use crate::log;
use crate::types::{AppError, Rect, Result};
use crate::ui::rare_view::RareView;
use crate::v2types::RareModel;
use windows::core::w;
use windows::Win32::Foundation::{GetLastError, ERROR_CLASS_ALREADY_EXISTS, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, RegisterClassW, SetWindowPos, ShowWindow, HTTRANSPARENT, HWND_TOPMOST, MA_NOACTIVATE,
    SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SW_HIDE, SW_SHOWNOACTIVATE, WM_DPICHANGED, WM_MOUSEACTIVATE, WM_NCHITTEST,
    WNDCLASSW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
};

/// Extended styles of the window: never activated, click-through.
const EX_STYLE: windows::Win32::UI::WindowsAndMessaging::WINDOW_EX_STYLE =
    windows::Win32::UI::WindowsAndMessaging::WINDOW_EX_STYLE(WS_EX_TOPMOST.0 | WS_EX_NOACTIVATE.0 | WS_EX_TOOLWINDOW.0 | WS_EX_LAYERED.0 | WS_EX_TRANSPARENT.0);

pub struct RareWindow {
    hwnd: isize,
    open: bool,
    view: RareView,
    /// Where the window was opened (render keeps it there).
    near: Option<Rect>,
}

fn h(v: isize) -> HWND {
    HWND(v as *mut _)
}

impl RareWindow {
    /// Register the class + create the hidden window (UI thread, once).
    pub fn create() -> Result<RareWindow> {
        let hinst = unsafe { GetModuleHandleW(None) }?;
        let class = w!("PoePadPriceCheckRare");
        let wc = WNDCLASSW { lpfnWndProc: Some(wndproc), hInstance: hinst.into(), lpszClassName: class, ..Default::default() };
        if unsafe { RegisterClassW(&wc) } == 0 && unsafe { GetLastError() } != ERROR_CLASS_ALREADY_EXISTS {
            return Err(AppError::Other("RegisterClassW(rare window) failed".into()));
        }
        let hwnd = unsafe { CreateWindowExW(EX_STYLE, class, w!("Price check"), WS_POPUP, 0, 0, 1, 1, None, None, Some(hinst.into()), None) }?;
        Ok(RareWindow { hwnd: hwnd.0 as isize, open: false, view: RareView::new(), near: None })
    }

    /// Draw `model` and show the window next to `near` without activating it. false = draw failed (hidden).
    pub fn open(&mut self, model: &RareModel, icons: &mut Icons, near: Option<Rect>) -> bool {
        if self.hwnd == 0 {
            return false;
        }
        self.near = near;
        if let Err(e) = self.view.draw(self.hwnd, model, icons, near) {
            log::write(format!("rare window: draw failed: {e}"));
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

    /// Redraw after a model change (same place).
    pub fn render(&mut self, model: &RareModel, icons: &mut Icons) {
        if !self.open {
            return;
        }
        if let Err(e) = self.view.draw(self.hwnd, model, icons, self.near) {
            log::write(format!("rare window: redraw failed: {e}"));
        }
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    /// Hide. The window was never active, so the foreground does not change.
    pub fn close(&mut self) {
        self.open = false;
        if self.hwnd != 0 {
            unsafe {
                let _ = ShowWindow(h(self.hwnd), SW_HIDE);
            }
        }
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        WM_NCHITTEST => LRESULT(HTTRANSPARENT as isize),
        // draw() sizes and places the window for the monitor's DPI
        WM_DPICHANGED => LRESULT(0),
        _ => unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::UI::WindowsAndMessaging::{DestroyWindow, GetForegroundWindow, GetWindowLongPtrW, IsWindowVisible, GWL_EXSTYLE};

    // B55: never activatable, click-through; closing a never-shown window is harmless
    #[test]
    fn window_never_activates() {
        let mut rw = RareWindow::create().expect("rare window");
        let ex = unsafe { GetWindowLongPtrW(h(rw.hwnd), GWL_EXSTYLE) } as u32;
        for (name, bit) in [("NOACTIVATE", WS_EX_NOACTIVATE.0), ("TOPMOST", WS_EX_TOPMOST.0), ("TOOLWINDOW", WS_EX_TOOLWINDOW.0), ("LAYERED", WS_EX_LAYERED.0), ("TRANSPARENT", WS_EX_TRANSPARENT.0)] {
            assert!(ex & bit != 0, "WS_EX_{name} missing (ex 0x{ex:X})");
        }
        unsafe {
            assert_eq!(wndproc(h(rw.hwnd), WM_MOUSEACTIVATE, WPARAM(0), LPARAM(0)).0, MA_NOACTIVATE as isize);
            assert_eq!(wndproc(h(rw.hwnd), WM_NCHITTEST, WPARAM(0), LPARAM(0)).0, HTTRANSPARENT as isize);
        }
        rw.close();
        assert!(!rw.is_open());
        assert!(!unsafe { IsWindowVisible(h(rw.hwnd)) }.as_bool());
        unsafe {
            let _ = DestroyWindow(h(rw.hwnd));
        }
    }

    /// Opens the real window on the SECOND display only (skips when there is none) and checks the foreground
    /// window never changes. Run by hand: `cargo test --lib ui::rare_window -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn opens_without_focus_on_second_display() {
        use crate::ui::draw::testutil;
        let Some(mon) = testutil::second_display() else {
            eprintln!("no second display: skipped");
            return;
        };
        let fg = unsafe { GetForegroundWindow() };
        let mut rw = RareWindow::create().expect("rare window");
        let mut icons = Icons::new(&std::env::temp_dir().join("poepc-rare-window-test"), || {});
        let m = RareModel { title: "TEST".into(), status: "searching...".into(), ..Default::default() };
        assert!(rw.open(&m, &mut icons, Some(Rect::new(mon.left + 150, mon.top + 120, 400, 60))));
        testutil::pump(400);
        assert!(unsafe { IsWindowVisible(h(rw.hwnd)) }.as_bool());
        assert_ne!(unsafe { GetForegroundWindow() }, h(rw.hwnd), "rare window became foreground");
        assert_eq!(unsafe { GetForegroundWindow() }, fg, "foreground window changed on open");
        rw.render(&RareModel { focus: 1, ..m }, &mut icons);
        rw.close();
        testutil::pump(100);
        assert!(!unsafe { IsWindowVisible(h(rw.hwnd)) }.as_bool());
        assert_eq!(unsafe { GetForegroundWindow() }, fg, "foreground window changed on close");
        unsafe {
            let _ = DestroyWindow(h(rw.hwnd));
        }
    }
}

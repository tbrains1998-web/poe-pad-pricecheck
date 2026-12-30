//! Screen capture (owner: vision builder).
//! Plan: Windows.Graphics.Capture of the monitor that holds the PoE window, borderless
//! (RequestAccessAsync(Borderless) once + SetIsBorderRequired(false)), cursor off, one short session per press.
//! Keep the D3D11 device in `Capturer` (creating it costs ~260 ms). Fallback: DXGI duplication (skip the black
//! first frame). Working reference code: recon/scratch/captest/src/main.rs (wgc_session, wgc_frame, read_texture).
//! Runs on the worker thread (MTA, RoInitialize done by app).

use crate::types::{AppError, Frame, Rect, Result};
use std::time::{Duration, Instant};
use windows::core::Interface;
use windows::Graphics::Capture::{
    Direct3D11CaptureFramePool, GraphicsCaptureAccess, GraphicsCaptureAccessKind, GraphicsCaptureItem, GraphicsCaptureSession,
};
use windows::Graphics::DirectX::Direct3D11::IDirect3DDevice;
use windows::Graphics::DirectX::DirectXPixelFormat;
use windows::Win32::Foundation::{HMODULE, HWND, POINT, RECT};
use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_HARDWARE;
use windows::Win32::Graphics::Direct3D11::{
    D3D11CreateDevice, ID3D11Device, ID3D11DeviceContext, ID3D11Texture2D, D3D11_CPU_ACCESS_READ, D3D11_CREATE_DEVICE_BGRA_SUPPORT,
    D3D11_MAPPED_SUBRESOURCE, D3D11_MAP_READ, D3D11_SDK_VERSION, D3D11_TEXTURE2D_DESC, D3D11_USAGE_STAGING,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_B8G8R8A8_UNORM_SRGB};
use windows::Win32::Graphics::Dxgi::{IDXGIDevice, IDXGIOutput1, DXGI_OUTDUPL_FRAME_INFO};
use windows::Win32::Graphics::Gdi::{ClientToScreen, GetMonitorInfoW, MonitorFromWindow, HMONITOR, MONITORINFO, MONITOR_DEFAULTTONEAREST};
use windows::Win32::UI::WindowsAndMessaging::GetClientRect;
use windows::Win32::System::WinRT::Direct3D11::{CreateDirect3D11DeviceFromDXGIDevice, IDirect3DDxgiInterfaceAccess};
use windows::Win32::System::WinRT::Graphics::Capture::IGraphicsCaptureItemInterop;

fn cap_err(what: &str) -> impl Fn(windows::core::Error) -> AppError + '_ {
    move |e| AppError::Capture(format!("{what}: {e}"))
}

/// Holds the long-lived D3D11 device etc. Builders add private fields.
pub struct Capturer {
    dev: ID3D11Device,
    ctx: ID3D11DeviceContext,
    /// WinRT wrapper of `dev` for the capture frame pool.
    d3d: IDirect3DDevice,
    wgc_supported: bool,
}

fn create_device() -> Result<(ID3D11Device, ID3D11DeviceContext, IDirect3DDevice)> {
    let (mut dev, mut ctx) = (None, None);
    unsafe {
        D3D11CreateDevice(
            None,
            D3D_DRIVER_TYPE_HARDWARE,
            HMODULE::default(),
            D3D11_CREATE_DEVICE_BGRA_SUPPORT,
            None,
            D3D11_SDK_VERSION,
            Some(&mut dev),
            None,
            Some(&mut ctx),
        )
        .map_err(cap_err("D3D11 device"))?;
    }
    let (Some(dev), Some(ctx)) = (dev, ctx) else {
        return Err(AppError::Capture("D3D11 device: no device returned".into()));
    };
    let dxgi: IDXGIDevice = dev.cast().map_err(cap_err("DXGI device"))?;
    let insp = unsafe { CreateDirect3D11DeviceFromDXGIDevice(&dxgi) }.map_err(cap_err("WinRT D3D device"))?;
    let d3d: IDirect3DDevice = insp.cast().map_err(cap_err("WinRT D3D device"))?;
    Ok((dev, ctx, d3d))
}

impl Capturer {
    /// Create device + check capture access. Called once on the worker thread.
    pub fn new() -> Result<Capturer> {
        let (dev, ctx, d3d) = create_device()?;
        let wgc_supported = GraphicsCaptureSession::IsSupported().unwrap_or(false);
        if wgc_supported {
            // once: lets SetIsBorderRequired(false) work (no yellow border); unpackaged exe gets Allowed, no prompt
            match GraphicsCaptureAccess::RequestAccessAsync(GraphicsCaptureAccessKind::Borderless).and_then(|op| op.join()) {
                Ok(s) => crate::log::write(format!("capture: borderless access {s:?}")),
                Err(e) => crate::log::write(format!("capture: borderless access request failed ({e}); a border may show")),
            }
        }
        Ok(Capturer { dev, ctx, d3d, wgc_supported })
    }

    /// Capture the monitor that contains window `hwnd` (raw HWND value), cut down to the game's client area
    /// (whole monitor for full screen, or if the client rect can't be read). BGRA frame; screen_x/screen_y =
    /// virtual-desktop position of its pixel (0,0) (physical px, DPI aware). The detector scales from its height.
    pub fn capture_monitor_of(&mut self, hwnd: isize) -> Result<Frame> {
        let hmon = unsafe { MonitorFromWindow(HWND(hwnd as *mut _), MONITOR_DEFAULTTONEAREST) };
        if hmon.is_invalid() {
            return Err(AppError::Capture("no monitor for the game window".into()));
        }
        let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        if !unsafe { GetMonitorInfoW(hmon, &mut mi) }.as_bool() {
            return Err(AppError::Capture("GetMonitorInfo failed".into()));
        }
        let (sx, sy) = (mi.rcMonitor.left, mi.rcMonitor.top);
        let first = self.grab(hmon);
        let res = match first {
            Ok(f) => Ok(f),
            Err(e) if unsafe { self.dev.GetDeviceRemovedReason() }.is_err() => {
                // driver reset / update: make a new device once and try again
                crate::log::write(format!("capture: D3D device lost ({e}), recreating"));
                let (dev, ctx, d3d) = create_device()?;
                (self.dev, self.ctx, self.d3d) = (dev, ctx, d3d);
                self.grab(hmon)
            }
            Err(e) => Err(e),
        };
        let (w, h, bgra) = res?;
        let frame = Frame { width: w, height: h, bgra, screen_x: sx, screen_y: sy };
        Ok(crop_to_client(frame, client_rect_screen(HWND(hwnd as *mut _))))
    }

    /// WGC first, DXGI duplication if that fails.
    fn grab(&self, hmon: HMONITOR) -> Result<(u32, u32, Vec<u8>)> {
        let wgc_err = if self.wgc_supported {
            match self.wgc(hmon) {
                Ok(f) => return Ok(f),
                Err(e) => e,
            }
        } else {
            AppError::Capture("Windows.Graphics.Capture not supported".into())
        };
        self.dxgi(hmon).map_err(|e| AppError::Capture(format!("{wgc_err}; fallback {e}")))
    }

    fn wgc(&self, hmon: HMONITOR) -> Result<(u32, u32, Vec<u8>)> {
        let interop = windows::core::factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>().map_err(cap_err("WGC"))?;
        let item: GraphicsCaptureItem = unsafe { interop.CreateForMonitor(hmon) }.map_err(cap_err("WGC item"))?;
        let size = item.Size().map_err(cap_err("WGC item size"))?;
        let pool = Direct3D11CaptureFramePool::CreateFreeThreaded(&self.d3d, DirectXPixelFormat::B8G8R8A8UIntNormalized, 1, size)
            .map_err(cap_err("WGC frame pool"))?;
        let res = (|| {
            let session = pool.CreateCaptureSession(&item).map_err(cap_err("WGC session"))?;
            // both can fail on older Windows builds: then a border / cursor may show, capture still works
            let _ = session.SetIsBorderRequired(false);
            let _ = session.SetIsCursorCaptureEnabled(false);
            session.StartCapture().map_err(cap_err("WGC start"))?;
            let t = Instant::now();
            let out = loop {
                if let Ok(f) = pool.TryGetNextFrame() {
                    let tex = f
                        .Surface()
                        .and_then(|s| s.cast::<IDirect3DDxgiInterfaceAccess>())
                        .and_then(|a| unsafe { a.GetInterface::<ID3D11Texture2D>() })
                        .map_err(cap_err("WGC surface"));
                    let r = tex.and_then(|t| self.read_texture(&t));
                    let _ = f.Close();
                    break r;
                }
                if t.elapsed() > Duration::from_secs(1) {
                    break Err(AppError::Capture("WGC: no frame within 1 s".into()));
                }
                std::thread::sleep(Duration::from_millis(1));
            };
            let _ = session.Close();
            out
        })();
        let _ = pool.Close();
        res
    }

    fn dxgi(&self, hmon: HMONITOR) -> Result<(u32, u32, Vec<u8>)> {
        let output = unsafe {
            let adapter = self.dev.cast::<IDXGIDevice>().and_then(|d| d.GetAdapter()).map_err(cap_err("DXGI adapter"))?;
            let mut i = 0;
            loop {
                let Ok(o) = adapter.EnumOutputs(i) else {
                    return Err(AppError::Capture("DXGI: the monitor is not on the capture GPU".into()));
                };
                if o.GetDesc().map(|d| d.Monitor == hmon).unwrap_or(false) {
                    break o.cast::<IDXGIOutput1>().map_err(cap_err("DXGI output"))?;
                }
                i += 1;
            }
        };
        let dup = unsafe { output.DuplicateOutput(&self.dev) }.map_err(cap_err("DXGI duplicate"))?;
        // the first frame after DuplicateOutput is often all black: take the first non-black one
        let mut last = None;
        for _ in 0..5 {
            let mut info = DXGI_OUTDUPL_FRAME_INFO::default();
            let mut res = None;
            match unsafe { dup.AcquireNextFrame(200, &mut info, &mut res) } {
                Ok(()) => {}
                // timeout after a black frame = the screen did not change: give what we have
                Err(_) if last.is_some() => break,
                Err(e) => return Err(AppError::Capture(format!("DXGI frame: {e}"))),
            }
            let r = res
                .ok_or_else(|| AppError::Capture("DXGI: empty frame".into()))
                .and_then(|r| r.cast::<ID3D11Texture2D>().map_err(cap_err("DXGI texture")))
                .and_then(|t| self.read_texture(&t));
            let _ = unsafe { dup.ReleaseFrame() };
            let f = r?;
            if !all_black(&f.2) {
                return Ok(f);
            }
            last = Some(f);
        }
        last.ok_or_else(|| AppError::Capture("DXGI: no frame".into()))
    }

    /// GPU texture -> tightly packed BGRA8 bytes.
    fn read_texture(&self, tex: &ID3D11Texture2D) -> Result<(u32, u32, Vec<u8>)> {
        unsafe {
            let mut desc = D3D11_TEXTURE2D_DESC::default();
            tex.GetDesc(&mut desc);
            if desc.Format != DXGI_FORMAT_B8G8R8A8_UNORM && desc.Format != DXGI_FORMAT_B8G8R8A8_UNORM_SRGB {
                return Err(AppError::Capture(format!("unexpected pixel format {:?} (HDR desktop?)", desc.Format)));
            }
            if desc.Width == 0 || desc.Height == 0 {
                return Err(AppError::Capture("empty texture".into()));
            }
            desc.Usage = D3D11_USAGE_STAGING;
            desc.BindFlags = 0;
            desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ.0 as u32;
            desc.MiscFlags = 0;
            desc.MipLevels = 1;
            desc.ArraySize = 1;
            let mut st = None;
            self.dev.CreateTexture2D(&desc, None, Some(&mut st)).map_err(cap_err("staging texture"))?;
            let st = st.ok_or_else(|| AppError::Capture("staging texture: none".into()))?;
            self.ctx.CopyResource(&st, tex);
            let mut m = D3D11_MAPPED_SUBRESOURCE::default();
            self.ctx.Map(&st, 0, D3D11_MAP_READ, 0, Some(&mut m)).map_err(cap_err("map texture"))?;
            let (w, h, pitch) = (desc.Width as usize, desc.Height as usize, m.RowPitch as usize);
            let mut out = vec![0u8; w * h * 4];
            let ok = !m.pData.is_null() && pitch >= w * 4;
            if ok {
                for y in 0..h {
                    let src = std::slice::from_raw_parts((m.pData as *const u8).add(y * pitch), w * 4);
                    out[y * w * 4..(y + 1) * w * 4].copy_from_slice(src);
                }
            }
            self.ctx.Unmap(&st, 0);
            if !ok {
                return Err(AppError::Capture("mapped texture has no data".into()));
            }
            Ok((desc.Width, desc.Height, out))
        }
    }
}

/// Client area of `hwnd` in SCREEN px (physical: the process is per-monitor DPI aware v2). None if it can't be read.
pub(crate) fn client_rect_screen(hwnd: HWND) -> Option<Rect> {
    let mut rc = RECT::default();
    unsafe { GetClientRect(hwnd, &mut rc) }.ok()?;
    let mut p = POINT { x: 0, y: 0 };
    if !unsafe { ClientToScreen(hwnd, &mut p) }.as_bool() {
        return None;
    }
    Some(Rect::new(p.x, p.y, rc.right - rc.left, rc.bottom - rc.top))
}

/// Cut a monitor frame down to the game client rect `client` (SCREEN coords): frame coords become game coords,
/// screen_x/y follow the cut. Unchanged when `client` is None or does not overlap the frame (minimised: -32000).
/// B34: parts of the client that are off this monitor come out black, so the frame is always the full client
/// size (the detector takes its scale from the frame height).
fn crop_to_client(frame: Frame, client: Option<Rect>) -> Frame {
    let Some(c) = client else { return frame };
    let r = c.offset(-frame.screen_x, -frame.screen_y);
    let (x0, y0) = (r.x.max(0), r.y.max(0));
    let (x1, y1) = (r.right().min(frame.width as i32), r.bottom().min(frame.height as i32));
    if x1 <= x0 || y1 <= y0 || (r.x, r.y, r.w, r.h) == (0, 0, frame.width as i32, frame.height as i32) {
        return frame;
    }
    let vis = frame.crop(&Rect::new(x0, y0, x1 - x0, y1 - y0));
    if (vis.width, vis.height) == (r.w as u32, r.h as u32) {
        return vis;
    }
    let (w, h) = (r.w as usize, r.h as usize);
    let (dx, dy, row) = ((x0 - r.x) as usize, (y0 - r.y) as usize, vis.width as usize * 4);
    let mut bgra = vec![0u8; w * h * 4];
    for y in 0..vis.height as usize {
        let d = ((dy + y) * w + dx) * 4;
        bgra[d..d + row].copy_from_slice(&vis.bgra[y * row..(y + 1) * row]);
    }
    Frame { width: w as u32, height: h as u32, bgra, screen_x: c.x, screen_y: c.y }
}

fn all_black(bgra: &[u8]) -> bool {
    bgra.chunks_exact(4).step_by(97).all(|p| p[0] == 0 && p[1] == 0 && p[2] == 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::detect::tests::{game_in_frame, one_line_img, sample_img, CUT};

    /// B9: PoE windowed 1600x900 on a 2560x1440 monitor (left of the primary, so negative screen x).
    /// Capture cuts the frame to the client rect; the plates (2-line and 1-line) come out at the right SCREEN rect.
    #[test]
    fn windowed_game_on_bigger_monitor() {
        let (mon_x, gx, gy) = (-2560, 480, 270);
        let s = 900.0 / 819.0;
        for (img, bottom) in [(sample_img(), 84.0), (one_line_img(), (84 - CUT.1) as f32)] {
            let mut f = game_in_frame(&img, 1600, 900, 2560, 1440, gx as u32, gy as u32);
            f.screen_x = mon_x;
            let client = Rect::new(mon_x + gx, gy, 1600, 900);
            let g = crop_to_client(f, Some(client));
            assert_eq!((g.width, g.height, g.screen_x, g.screen_y), (1600, 900, mon_x + gx, gy));
            let b = crate::detect::find_item_box(&g).unwrap_or_else(|| panic!("plate not found in windowed game, bottom {bottom}"));
            let p = b.plate.offset(g.screen_x, g.screen_y);
            let near = |got: i32, want: f32, tol: f32, what: &str| assert!((got as f32 - want).abs() <= tol, "{what}: {got} want {want} ({p:?})");
            near(p.x, (mon_x + gx) as f32 + 286.0 * s, 6.0 * s, "left");
            near(p.right(), (mon_x + gx) as f32 + 663.0 * s, 6.0 * s, "right");
            near(p.y, gy as f32 + 41.0 * s, 4.0 * s, "top");
            near(p.bottom(), gy as f32 + bottom * s, 4.0 * s, "bottom");
        }
    }

    #[test]
    fn crop_to_client_edge_cases() {
        let mk = || Frame { width: 100, height: 50, bgra: vec![7; 100 * 50 * 4], screen_x: 1000, screen_y: 0 };
        let same = |f: &Frame| (f.width, f.height, f.screen_x, f.screen_y);
        assert_eq!(same(&crop_to_client(mk(), None)), (100, 50, 1000, 0));
        assert_eq!(same(&crop_to_client(mk(), Some(Rect::new(-32000, -32000, 160, 28)))), (100, 50, 1000, 0)); // minimised
        assert_eq!(same(&crop_to_client(mk(), Some(Rect::new(1000, 0, 0, 0)))), (100, 50, 1000, 0)); // empty
        // B34: client bigger than / hanging off the monitor keeps its full size, the off-monitor part is black
        let g = crop_to_client(mk(), Some(Rect::new(990, -5, 200, 200)));
        assert_eq!(same(&g), (200, 200, 990, -5));
        assert_eq!(&g.bgra[0..4], &[0, 0, 0, 0]);
        assert_eq!(&g.bgra[(5 * 200 + 10) * 4..(5 * 200 + 11) * 4], &[7, 7, 7, 7]);
        let g = crop_to_client(mk(), Some(Rect::new(1090, 40, 50, 50)));
        assert_eq!(same(&g), (50, 50, 1090, 40));
        assert_eq!(g.bgra.len(), 50 * 50 * 4);
        assert_eq!(&g.bgra[(9 * 50 + 9) * 4..(9 * 50 + 10) * 4], &[7, 7, 7, 7]);
        assert_eq!(&g.bgra[(10 * 50) * 4..(10 * 50 + 1) * 4], &[0, 0, 0, 0]);
        // inside the monitor: plain crop
        assert_eq!(same(&crop_to_client(mk(), Some(Rect::new(1010, 10, 20, 20)))), (20, 20, 1010, 10));
    }

    /// B34: a 1600x900 client with its bottom 300 px below the monitor still scales from 900, not 600.
    #[test]
    fn client_hanging_off_the_bottom_keeps_scale() {
        let (gx, gy) = (480u32, 1440 - 600);
        let s = 900.0 / 819.0;
        let f = game_in_frame(&sample_img(), 1600, 900, 2560, 1440, gx, gy);
        let g = crop_to_client(f, Some(Rect::new(gx as i32, gy as i32, 1600, 900)));
        assert_eq!((g.width, g.height, g.screen_x, g.screen_y), (1600, 900, gx as i32, gy as i32));
        let b = crate::detect::find_item_box(&g).expect("plate not found");
        assert!((b.plate.y as f32 - 41.0 * s).abs() <= 4.0 * s && (b.plate.bottom() as f32 - 84.0 * s).abs() <= 4.0 * s, "{:?}", b.plate);
    }

    #[test]
    fn black_check() {
        assert!(all_black(&[0, 0, 0, 255, 0, 0, 0, 0]));
        assert!(!all_black(&[0, 0, 1, 255]));
        assert!(all_black(&[]));
    }

    /// Captures the primary desktop once (WGC, then DXGI directly). Nothing is saved.
    /// cargo test --lib capture -- --ignored --nocapture
    #[test]
    #[ignore]
    fn capture_desktop_once() {
        let _ = unsafe { windows::Win32::System::WinRT::RoInitialize(windows::Win32::System::WinRT::RO_INIT_MULTITHREADED) };
        let _ = unsafe {
            windows::Win32::UI::HiDpi::SetProcessDpiAwarenessContext(windows::Win32::UI::HiDpi::DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2)
        };
        let t = Instant::now();
        let mut c = Capturer::new().expect("capturer");
        println!("new: {:?}", t.elapsed());
        let desk = unsafe { windows::Win32::UI::WindowsAndMessaging::GetDesktopWindow() }.0 as isize;
        for i in 0..2 {
            let t = Instant::now();
            let f = c.capture_monitor_of(desk).expect("capture");
            println!("WGC/auto {i}: {f:?} in {:?}, black {}", t.elapsed(), all_black(&f.bgra));
            assert_eq!(f.bgra.len(), (f.width * f.height * 4) as usize);
            assert!(!all_black(&f.bgra));
        }
        let hmon = unsafe { MonitorFromWindow(HWND(desk as *mut _), MONITOR_DEFAULTTONEAREST) };
        let t = Instant::now();
        let (w, h, b) = c.dxgi(hmon).expect("dxgi");
        println!("DXGI: {w}x{h} in {:?}, black {}", t.elapsed(), all_black(&b));
        let _ = c.capture_monitor_of(0x1234_5678); // bogus hwnd: must not panic (nearest monitor or error)
    }
}

#![windows_subsystem = "windows"]
//! Entry point (owner: foundation; body may be refined by the shell builder).

use poe_pad_pricecheck::{app, config, log, Config};
use windows::core::w;
use windows::Win32::Foundation::{GetLastError, ERROR_ALREADY_EXISTS};
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::HiDpi::{SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2};

fn main() {
    // first thing: otherwise every rect is scaled by the display scaling (125% here)
    let _ = unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };

    let dir = config::data_dir();
    let _ = std::fs::create_dir_all(&dir);
    log::init(&dir);
    // no console (windows subsystem): send panic text to the log instead of nowhere
    std::panic::set_hook(Box::new(|info| log::write(format!("panic: {info}"))));

    // single instance: a second copy would fight over the hotkey (error 1409)
    let _mutex = match unsafe { CreateMutexW(None, true, w!("Local\\PoePadPriceCheck.SingleInstance")) } {
        Ok(h) if unsafe { GetLastError() } != ERROR_ALREADY_EXISTS => h,
        _ => {
            log::write("another copy is already running; exiting");
            return;
        }
    };

    log::write(format!("start v{} (data dir {})", env!("CARGO_PKG_VERSION"), dir.display()));
    let cfg = Config::load(&dir);
    std::process::exit(app::run(cfg, dir));
}

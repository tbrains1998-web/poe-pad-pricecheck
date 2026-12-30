//! Controller trigger: hold a pad button (default B) for half a second (owner: shell builder).
//!
//! The Steam Controller (2nd gen) is invisible to XInput while Steam Input runs, but SDL 3 with HIDAPI sees it.
//! SDL3.dll is loaded at run time (next to the exe, else the SC2Xbox copy). No SDL3.dll = log once, the
//! keyboard hotkey keeps working. Reads the buttons and sends nothing to the game. While PoE1 runs and the pad
//! is open, SDL's Steam Controller driver keeps the controller's own mouse mode ("lizard mode") off, like Steam
//! does; nothing else is sent to the controller. SDL only runs while PoE1 runs (SDL_Quit when it closes).
//! Constants and signatures checked against pysdl3 0.9.11b1 (SDL 3.4.8) in the SC2Xbox venv.
//!
//! v2 nav mode (owner: interact): while the rare window is open (`set_nav_mode(true)`), hold-B never fires;
//! instead B and the L2/R2 triggers make gestures (`NavGestures`) that go to `on_nav`. PoE stays the foreground
//! window and also gets these presses, so only buttons that do nothing in PoE's inventory are used (user: B, L2,
//! R2). A button already held when nav mode starts (the B held to open the window) only counts after a release.

use std::ffi::{c_char, c_int, c_void, CStr};
use crate::v2types::NavEvent;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use windows::core::{HSTRING, PCSTR};
use windows::Win32::Foundation::HMODULE;
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};

/// SDL_GamepadButton values (SDL_gamepad.h). B = EAST.
const BUTTONS: &[(&str, c_int)] = &[
    ("A", 0),
    ("B", 1),
    ("X", 2),
    ("Y", 3),
    ("BACK", 4),
    ("START", 6),
    ("LS", 7),
    ("RS", 8),
    ("LB", 9),
    ("RB", 10),
    ("DPAD_UP", 11),
    ("DPAD_DOWN", 12),
    ("DPAD_LEFT", 13),
    ("DPAD_RIGHT", 14),
];

/// SDL_GamepadAxis (SDL_gamepad.h; pysdl3: INVALID = -1, LEFTX 0 .. LEFT_TRIGGER 4, RIGHT_TRIGGER 5).
/// Triggers read 0..32767 (SDL_GetGamepadAxis returns Sint16).
const SDL_AXIS_LEFT_TRIGGER: c_int = 4;
const SDL_AXIS_RIGHT_TRIGGER: c_int = 5;

const SDL_INIT_GAMEPAD: u32 = 0x0000_2000;
const SDL_INIT_EVENTS: u32 = 0x0000_4000;
const SDL_EVENT_FIRST: u32 = 0;
const SDL_EVENT_LAST: u32 = 0xFFFF;

const POLL: Duration = Duration::from_millis(30);
const RETRY: Duration = Duration::from_secs(2);
/// Valve's USB vendor id.
const VALVE: u16 = 0x28DE;
/// 2nd-gen Steam Controller (wired, BLE, dongles).
const SC2: std::ops::RangeInclusive<u16> = 0x1302..=0x1305;
/// Nav mode on (rare window open). Set by app.rs on the UI thread, read by the pad thread.
static NAV_MODE: AtomicBool = AtomicBool::new(false);
/// A 2nd-gen Steam Controller is open (the rare window can be driven).
static PAD_READY: AtomicBool = AtomicBool::new(false);
/// Nav event lines (max 20 per second).
static NAV_LOG: std::sync::Mutex<crate::log::Limit> = std::sync::Mutex::new(crate::log::Limit::new());

/// SDL button code of B (the only button used in nav mode).
pub const NAV_B: i32 = 1;
/// Trigger counts as pressed above this (axis 0..32767) ...
pub const TRIGGER_ON: i16 = 16000;
/// ... and as released again at or below this (hysteresis: a trigger resting near the line does not flicker).
pub const TRIGGER_OFF: i16 = 8000;
/// L2/R2 held this long = change min (else, released earlier, a tap = move).
pub const TRIGGER_HOLD: Duration = Duration::from_millis(400);
/// While L2/R2 stay held after that: one more min step this often.
pub const TRIGGER_REPEAT: Duration = Duration::from_millis(150);
/// B held this long = close (else a tap = press).
pub const B_HOLD: Duration = Duration::from_millis(600);

pub fn set_nav_mode(on: bool) {
    if NAV_MODE.swap(on, Ordering::SeqCst) != on {
        crate::log::write(format!("pad: nav mode {} (pad ready {})", if on { "on" } else { "off" }, pad_ready()));
    }
}

pub fn nav_mode() -> bool {
    NAV_MODE.load(Ordering::SeqCst)
}

/// True while the Steam Controller is open (else the rare window could not be driven: app uses the quick popup).
pub fn pad_ready() -> bool {
    PAD_READY.load(Ordering::SeqCst)
}

/// One button: a release before `hold` = `tap`; held `hold` = `held` once, then again every `repeat` (if any).
/// Starts disarmed: a button already down when it is made only counts after it was seen up.
struct Gesture {
    tap: NavEvent,
    held: NavEvent,
    hold: Duration,
    repeat: Option<Duration>,
    armed: bool,
    since: Option<Instant>,
    /// The held event fired for this press (no tap on release); next repeat time.
    fired: Option<Instant>,
}

impl Gesture {
    fn new(tap: NavEvent, held: NavEvent, hold: Duration, repeat: Option<Duration>) -> Gesture {
        Gesture { tap, held, hold, repeat, armed: false, since: None, fired: None }
    }

    fn update(&mut self, down: bool, now: Instant) -> Option<NavEvent> {
        if !down {
            let tap = self.armed && self.since.is_some() && self.fired.is_none();
            self.armed = true;
            self.since = None;
            self.fired = None;
            return tap.then_some(self.tap);
        }
        if !self.armed {
            return None;
        }
        let since = *self.since.get_or_insert(now);
        match (self.fired, self.repeat) {
            (None, _) if now.saturating_duration_since(since) >= self.hold => {
                self.fired = Some(now + self.repeat.unwrap_or_default());
                Some(self.held)
            }
            (Some(next), Some(r)) if now >= next => {
                self.fired = Some(now + r);
                Some(self.held)
            }
            _ => None,
        }
    }
}

/// Nav-mode gestures from B and the two trigger axes (pure; the pad thread feeds it every poll):
/// R2 tap = Down, L2 tap = Up, R2 / L2 held = RaiseMin / LowerMin (repeats), B tap = Press, B held = Close (once).
pub struct NavGestures {
    r2: Gesture,
    l2: Gesture,
    b: Gesture,
    r2_down: bool,
    l2_down: bool,
}

impl NavGestures {
    pub fn new() -> NavGestures {
        let t = |tap, held| Gesture::new(tap, held, TRIGGER_HOLD, Some(TRIGGER_REPEAT));
        NavGestures {
            r2: t(NavEvent::Down, NavEvent::RaiseMin),
            l2: t(NavEvent::Up, NavEvent::LowerMin),
            b: Gesture::new(NavEvent::Press, NavEvent::Close, B_HOLD, None),
            r2_down: false,
            l2_down: false,
        }
    }

    /// Feed this poll: B down, R2 and L2 axis values (0..32767). Returns the events (order R2, L2, B).
    pub fn update(&mut self, b: bool, r2: i16, l2: i16, now: Instant) -> Vec<NavEvent> {
        self.r2_down = trigger_down(self.r2_down, r2);
        self.l2_down = trigger_down(self.l2_down, l2);
        [self.r2.update(self.r2_down, now), self.l2.update(self.l2_down, now), self.b.update(b, now)].into_iter().flatten().collect()
    }
}

impl Default for NavGestures {
    fn default() -> Self {
        NavGestures::new()
    }
}

/// Trigger state with hysteresis (on above TRIGGER_ON, off at or below TRIGGER_OFF).
fn trigger_down(was: bool, v: i16) -> bool {
    if was {
        v > TRIGGER_OFF
    } else {
        v > TRIGGER_ON
    }
}

const FALLBACK_DLL: &str = r"D:\Games\SC2Xbox\.venv\Lib\site-packages\sdl3\bin\SDL3.dll";

/// "B", "lb", "dpad_down", "DPAD DOWN" -> SDL button code. Case, spaces and '-' do not matter.
pub fn button_from_name(name: &str) -> Option<i32> {
    let n: String = name.trim().to_uppercase().replace([' ', '-'], "_");
    BUTTONS.iter().find(|(k, _)| *k == n).map(|&(_, c)| c)
}

/// Pad settings from config.json ("pad_enabled", "pad_button", "pad_hold_ms").
#[derive(Debug, Clone, PartialEq)]
pub struct PadConfig {
    pub enabled: bool,
    /// Name as written in the config (for the log).
    pub button_name: String,
    /// SDL_GamepadButton code.
    pub button: i32,
    pub hold_ms: u32,
}

impl Default for PadConfig {
    fn default() -> Self {
        PadConfig { enabled: true, button_name: "B".into(), button: 1, hold_ms: 500 }
    }
}

/// Fires ONCE when the button has been down for `hold`; again only after a release. A short tap never fires.
pub struct Hold {
    hold: Duration,
    down_since: Option<Instant>,
    fired: bool,
}

impl Hold {
    pub fn new(hold_ms: u32) -> Self {
        Hold { hold: Duration::from_millis(hold_ms as u64), down_since: None, fired: false }
    }

    /// Feed the button state each poll. True = fire now.
    pub fn update(&mut self, down: bool, now: Instant) -> bool {
        if !down {
            self.down_since = None;
            self.fired = false;
            return false;
        }
        let since = *self.down_since.get_or_insert(now);
        if !self.fired && now.saturating_duration_since(since) >= self.hold {
            self.fired = true;
            return true;
        }
        false
    }

    /// After a reconnect or PoE restart: a button that is still held must not fire; a release re-arms.
    pub fn reset(&mut self) {
        self.down_since = None;
        self.fired = true;
    }
}

/// A gamepad SDL sees (not opened).
#[derive(Debug, Clone, PartialEq)]
pub struct PadInfo {
    pub id: u32,
    pub vendor: u16,
    pub product: u16,
    pub name: String,
}

/// Some(0) = 2nd-gen Steam Controller; None = never use (every other pad, the original SC and other Valve pads too).
fn rank(vendor: u16, product: u16) -> Option<u8> {
    (vendor == VALVE && SC2.contains(&product)).then_some(0)
}

/// The pad to read: the first 2nd-gen Steam Controller in SDL's list. None = none connected.
pub fn pick_pad(pads: &[PadInfo]) -> Option<&PadInfo> {
    pads.iter().find(|p| rank(p.vendor, p.product).is_some())
}

/// The SDL3 functions we use (all SDLCALL = C on x64).
struct Sdl {
    set_hint: unsafe extern "C" fn(*const c_char, *const c_char) -> bool,
    init: unsafe extern "C" fn(u32) -> bool,
    quit: unsafe extern "C" fn(),
    get_error: unsafe extern "C" fn() -> *const c_char,
    pump_events: unsafe extern "C" fn(),
    flush_events: unsafe extern "C" fn(u32, u32),
    update_gamepads: unsafe extern "C" fn(),
    get_gamepads: unsafe extern "C" fn(*mut c_int) -> *mut u32,
    get_gamepad_name_for_id: unsafe extern "C" fn(u32) -> *const c_char,
    get_gamepad_vendor_for_id: unsafe extern "C" fn(u32) -> u16,
    get_gamepad_product_for_id: unsafe extern "C" fn(u32) -> u16,
    open_gamepad: unsafe extern "C" fn(u32) -> *mut c_void,
    get_gamepad_name: unsafe extern "C" fn(*mut c_void) -> *const c_char,
    gamepad_connected: unsafe extern "C" fn(*mut c_void) -> bool,
    get_gamepad_button: unsafe extern "C" fn(*mut c_void, c_int) -> bool,
    get_gamepad_axis: unsafe extern "C" fn(*mut c_void, c_int) -> i16,
    close_gamepad: unsafe extern "C" fn(*mut c_void),
    free: unsafe extern "C" fn(*mut c_void),
}

fn dll_candidates() -> Vec<PathBuf> {
    let mut v = Vec::new();
    if let Some(dir) = std::env::current_exe().ok().and_then(|p| p.parent().map(|d| d.to_path_buf())) {
        v.push(dir.join("SDL3.dll"));
    }
    v.push(PathBuf::from(FALLBACK_DLL));
    v
}

fn text(p: *const c_char) -> String {
    if p.is_null() {
        return String::new();
    }
    unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned()
}

impl Sdl {
    /// Load SDL3.dll (exe folder first). Err = where it looked / what was missing.
    fn load() -> Result<Sdl, String> {
        let tried = dll_candidates();
        let Some((lib, path)) = tried.iter().find_map(|p| {
            if !p.is_file() {
                return None;
            }
            unsafe { LoadLibraryW(&HSTRING::from(p.as_os_str())) }.ok().map(|h| (h, p.clone()))
        }) else {
            return Err(format!("SDL3.dll not found (looked in {})", tried.iter().map(|p| p.display().to_string()).collect::<Vec<_>>().join(", ")));
        };
        crate::log::write(format!("pad: loaded {}", path.display()));
        unsafe fn sym<T: Copy>(lib: HMODULE, name: &str) -> Result<T, String> {
            let c = format!("{name}\0");
            let f = GetProcAddress(lib, PCSTR(c.as_ptr())).ok_or_else(|| format!("SDL3.dll has no {name}"))?;
            Ok(std::mem::transmute_copy(&f))
        }
        unsafe {
            Ok(Sdl {
                set_hint: sym(lib, "SDL_SetHint")?,
                init: sym(lib, "SDL_Init")?,
                quit: sym(lib, "SDL_Quit")?,
                get_error: sym(lib, "SDL_GetError")?,
                pump_events: sym(lib, "SDL_PumpEvents")?,
                flush_events: sym(lib, "SDL_FlushEvents")?,
                update_gamepads: sym(lib, "SDL_UpdateGamepads")?,
                get_gamepads: sym(lib, "SDL_GetGamepads")?,
                get_gamepad_name_for_id: sym(lib, "SDL_GetGamepadNameForID")?,
                get_gamepad_vendor_for_id: sym(lib, "SDL_GetGamepadVendorForID")?,
                get_gamepad_product_for_id: sym(lib, "SDL_GetGamepadProductForID")?,
                open_gamepad: sym(lib, "SDL_OpenGamepad")?,
                get_gamepad_name: sym(lib, "SDL_GetGamepadName")?,
                gamepad_connected: sym(lib, "SDL_GamepadConnected")?,
                get_gamepad_button: sym(lib, "SDL_GetGamepadButton")?,
                get_gamepad_axis: sym(lib, "SDL_GetGamepadAxis")?,
                close_gamepad: sym(lib, "SDL_CloseGamepad")?,
                free: sym(lib, "SDL_free")?,
            })
        }
    }

    /// Hints + SDL_Init(GAMEPAD | EVENTS). Must run on the thread that polls. Hints are set again on every
    /// start because SDL_Quit forgets them.
    fn start(&self) -> Result<(), String> {
        unsafe {
            for (k, v) in LEAN_HINTS {
                (self.set_hint)(k.as_ptr(), v.as_ptr());
            }
            if !(self.init)(SDL_INIT_GAMEPAD | SDL_INIT_EVENTS) {
                return Err(format!("SDL_Init failed: {}", text((self.get_error)())));
            }
        }
        Ok(())
    }

    /// Read new device state. Events are thrown away (we only read button state; the queue must not fill up).
    fn update(&self) {
        unsafe {
            (self.pump_events)();
            (self.update_gamepads)();
            (self.flush_events)(SDL_EVENT_FIRST, SDL_EVENT_LAST);
        }
    }

    /// Gamepads SDL sees now.
    fn list(&self) -> Vec<PadInfo> {
        let mut n: c_int = 0;
        let ids = unsafe { (self.get_gamepads)(&mut n) };
        if ids.is_null() {
            return Vec::new();
        }
        let out = (0..n.max(0) as usize)
            .map(|i| {
                let id = unsafe { *ids.add(i) };
                unsafe {
                    PadInfo {
                        id,
                        vendor: (self.get_gamepad_vendor_for_id)(id),
                        product: (self.get_gamepad_product_for_id)(id),
                        name: text((self.get_gamepad_name_for_id)(id)),
                    }
                }
            })
            .collect();
        unsafe { (self.free)(ids.cast()) };
        out
    }

    /// Open this gamepad. Returns the handle and its name.
    fn open(&self, p: &PadInfo) -> Option<(*mut c_void, String)> {
        let gp = unsafe { (self.open_gamepad)(p.id) };
        (!gp.is_null()).then(|| (gp, text(unsafe { (self.get_gamepad_name)(gp) })))
    }
}

/// Before SDL_Init (names checked in SDL3.dll 3.4.8 and pysdl3): HIDAPI with only the Steam drivers (the
/// 2nd-gen controller's driver follows SDL_JOYSTICK_HIDAPI_STEAM; 3.4.8 has no own hint for it), every other
/// backend off. Like SC2Xbox: with all backends on, SDL keeps polling every pad slot and games stutter.
const LEAN_HINTS: &[(&CStr, &CStr)] = &[
    (c"SDL_JOYSTICK_HIDAPI", c"0"),
    (c"SDL_JOYSTICK_HIDAPI_STEAM", c"1"),
    (c"SDL_XINPUT_ENABLED", c"0"),
    (c"SDL_JOYSTICK_RAWINPUT", c"0"),
    (c"SDL_JOYSTICK_WGI", c"0"),
    (c"SDL_JOYSTICK_DIRECTINPUT", c"0"),
    (c"SDL_JOYSTICK_GAMEINPUT", c"0"),
    // the game has focus, not us
    (c"SDL_JOYSTICK_ALLOW_BACKGROUND_EVENTS", c"1"),
];

/// v4 (owner: B6): "hold R2 or L2 for MENU_HOLD" outside nav mode opens the helper menu. One hold for either
/// trigger (TRIGGER_ON / TRIGGER_OFF hysteresis per trigger); fires once, again only after both are released;
/// `reset()` = a trigger still held never fires (call it wherever `hold.reset()` is called).
pub const MENU_HOLD: Duration = Duration::from_millis(1000);

pub struct MenuHold {
    hold: Hold,
    r2: bool,
    l2: bool,
}

impl MenuHold {
    pub fn new() -> MenuHold {
        MenuHold { hold: Hold::new(MENU_HOLD.as_millis() as u32), r2: false, l2: false }
    }

    /// Feed both trigger axes each poll. true = open the menu now.
    pub fn update(&mut self, r2: i16, l2: i16, now: Instant) -> bool {
        self.r2 = trigger_down(self.r2, r2);
        self.l2 = trigger_down(self.l2, l2);
        self.hold.update(self.r2 || self.l2, now)
    }

    pub fn reset(&mut self) {
        self.hold.reset();
    }
}

/// What one poll asks for (foreground checks are done by the caller).
#[derive(Debug, Default, PartialEq)]
struct Step {
    /// Hold-B price check.
    fire: bool,
    /// Hold R2/L2: open the helper menu.
    menu: bool,
    /// Nav-mode gestures.
    nav: Vec<NavEvent>,
}

/// Per-poll button logic of the pad thread (pure, tested): hold-B + menu hold outside nav mode, gestures in it.
struct Poll {
    hold: Hold,
    menu: MenuHold,
    gestures: NavGestures,
    was_nav: bool,
}

impl Poll {
    fn new(hold_ms: u32) -> Poll {
        Poll { hold: Hold::new(hold_ms), menu: MenuHold::new(), gestures: NavGestures::new(), was_nav: false }
    }

    /// Reconnect / PoE restart: buttons still held must not fire.
    fn reset(&mut self) {
        self.hold.reset();
        self.menu.reset();
    }

    /// `b` = the price-check button outside nav mode, NAV_B in nav mode.
    fn step(&mut self, nav: bool, b: bool, r2: i16, l2: i16, now: Instant) -> Step {
        if nav != self.was_nav {
            // entering: a held B / trigger counts only after a release; leaving (window closed): a still-held B or
            // trigger must not price check / re-open the menu at once
            self.gestures = NavGestures::new();
            self.reset();
            self.was_nav = nav;
        }
        if nav {
            return Step { nav: self.gestures.update(b, r2, l2, now), ..Step::default() };
        }
        Step { fire: self.hold.update(b, now), menu: self.menu.update(r2, l2, now), nav: Vec::new() }
    }
}

impl Default for MenuHold {
    fn default() -> Self {
        MenuHold::new()
    }
}

/// Start the pad thread. `on_fire` runs on that thread when the button was held long enough while the PoE1
/// window is the foreground window (not in nav mode). `on_nav` gets the nav-mode presses. `on_menu` (v4): R2/L2
/// held MENU_HOLD outside nav mode while PoE1 is in front (the app then checks that the inventory/stash is open).
/// Does nothing when the pad is off in the config.
pub fn start(cfg: PadConfig, on_fire: impl Fn() + Send + 'static, on_nav: impl Fn(NavEvent) + Send + 'static, on_menu: impl Fn() + Send + 'static) {
    if !cfg.enabled {
        crate::log::write("pad: off in config (pad_enabled = false)");
        return;
    }
    std::thread::spawn(move || {
        let sdl = match Sdl::load() {
            Ok(s) => s,
            Err(e) => {
                crate::log::write(format!("pad: not available, keyboard key only ({e})"));
                return;
            }
        };
        crate::log::write(format!("pad: ready, hold {} for {} ms to price check", cfg.button_name, cfg.hold_ms));
        let mut poll = Poll::new(cfg.hold_ms);
        let mut sdl_on = false;
        let mut start_error = String::new();
        // open pad: handle
        let mut pad: Option<*mut c_void> = None;
        let mut next_try = Instant::now();
        let mut told_none = false;
        loop {
            // SDL only runs while PoE1 runs; shut down (devices, its hidden window, its threads) otherwise
            if crate::game::find_poe_window().is_none() {
                if sdl_on {
                    if let Some(gp) = pad.take() {
                        unsafe { (sdl.close_gamepad)(gp) };
                    }
                    unsafe { (sdl.quit)() };
                    sdl_on = false;
                    PAD_READY.store(false, Ordering::SeqCst);
                    crate::log::write("pad: SDL closed (PoE1 not running)");
                }
                poll.reset();
                std::thread::sleep(RETRY);
                continue;
            }
            if !sdl_on {
                match sdl.start() {
                    Ok(()) => {
                        sdl_on = true;
                        start_error.clear();
                        told_none = false;
                        next_try = Instant::now();
                    }
                    Err(e) => {
                        // tried again every 2 s, told once until the error changes
                        if e != start_error {
                            crate::log::write(format!("pad: {e} (trying again every 2 s)"));
                            start_error = e;
                        }
                        std::thread::sleep(RETRY);
                        continue;
                    }
                }
            }
            sdl.update();
            let now = Instant::now();
            if let Some(gp) = pad {
                if !unsafe { (sdl.gamepad_connected)(gp) } {
                    unsafe { (sdl.close_gamepad)(gp) };
                    pad = None;
                    PAD_READY.store(false, Ordering::SeqCst);
                    poll.reset();
                    told_none = false;
                    crate::log::write("pad: controller disconnected, looking again every 2 s");
                }
            }
            if pad.is_none() && now >= next_try {
                next_try = now + RETRY;
                let list = sdl.list();
                match pick_pad(&list) {
                    Some(p) => {
                        if let Some((gp, name)) = sdl.open(p) {
                            poll.reset();
                            crate::log::write(format!("pad: using \"{name}\" ({:04X}:{:04X})", p.vendor, p.product));
                            pad = Some(gp);
                            PAD_READY.store(true, Ordering::SeqCst);
                        }
                    }
                    None if !told_none => {
                        let seen: Vec<String> = list.iter().map(|p| format!("{} {:04X}:{:04X}", p.name, p.vendor, p.product)).collect();
                        let seen = if seen.is_empty() { "nothing".to_string() } else { seen.join(", ") };
                        crate::log::write(format!("pad: no 2nd-gen Steam Controller found yet (looking every 2 s; SDL sees: {seen})"));
                        told_none = true;
                    }
                    None => {}
                }
            }
            if let Some(gp) = pad {
                let button = |c: i32| unsafe { (sdl.get_gamepad_button)(gp, c) };
                let axis = |a: c_int| unsafe { (sdl.get_gamepad_axis)(gp, a) };
                let nav = nav_mode();
                let b = button(if nav { NAV_B } else { cfg.button });
                let step = poll.step(nav, b, axis(SDL_AXIS_RIGHT_TRIGGER), axis(SDL_AXIS_LEFT_TRIGGER), now);
                for ev in step.nav {
                    crate::log::write_limited(&NAV_LOG, 20, || format!("pad: nav event {ev:?}"));
                    on_nav(ev);
                }
                if step.fire || step.menu {
                    if crate::game::find_poe_window().is_some_and(crate::game::is_foreground) {
                        if step.fire {
                            on_fire();
                        }
                        if step.menu {
                            on_menu();
                        }
                    }
                }
            }
            std::thread::sleep(POLL);
        }
    });
}

/// For the runtime check (ignored test): load SDL with the lean hints, list pads. No windows, nothing opened.
pub fn probe() -> Result<Vec<PadInfo>, String> {
    let sdl = Sdl::load()?;
    sdl.start()?;
    // devices show up after the first updates
    for _ in 0..25 {
        sdl.update();
        std::thread::sleep(POLL);
    }
    let pads = sdl.list();
    unsafe { (sdl.quit)() };
    Ok(pads)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ms(t0: Instant, n: u64) -> Instant {
        t0 + Duration::from_millis(n)
    }

    #[test]
    fn short_tap_never_fires() {
        let t0 = Instant::now();
        let mut h = Hold::new(500);
        let fired: Vec<bool> = [0, 20, 200, 480].iter().map(|&t| h.update(true, ms(t0, t))).collect();
        assert!(!fired.contains(&true));
        assert!(!h.update(false, ms(t0, 500)));
        assert!(!h.update(false, ms(t0, 2000)));
    }

    #[test]
    fn hold_fires_once_at_hold_time() {
        let t0 = Instant::now();
        let mut h = Hold::new(500);
        assert!(!h.update(true, t0));
        assert!(!h.update(true, ms(t0, 499)));
        assert!(h.update(true, ms(t0, 500)));
        // long hold: no second fire
        for t in (520..10_000).step_by(20) {
            assert!(!h.update(true, ms(t0, t)), "fired again at {t} ms");
        }
    }

    #[test]
    fn re_press_fires_again_after_release() {
        let t0 = Instant::now();
        let mut h = Hold::new(500);
        h.update(true, t0);
        assert!(h.update(true, ms(t0, 600)));
        assert!(!h.update(false, ms(t0, 700)));
        // new press counts from its own start
        assert!(!h.update(true, ms(t0, 800)));
        assert!(!h.update(true, ms(t0, 1200)));
        assert!(h.update(true, ms(t0, 1300)));
        // tap after that: nothing
        h.update(false, ms(t0, 1400));
        assert!(!h.update(true, ms(t0, 1500)));
        assert!(!h.update(false, ms(t0, 1600)));
    }

    #[test]
    fn reset_forgets_the_press() {
        let t0 = Instant::now();
        let mut h = Hold::new(500);
        h.update(true, t0);
        h.reset();
        // B still held after a reset (reconnect, PoE restart): never fires
        assert!(!h.update(true, ms(t0, 600)));
        assert!(!h.update(true, ms(t0, 5000)), "a held B must not fire after a reset");
        // only a release re-arms it
        assert!(!h.update(false, ms(t0, 5100)));
        assert!(!h.update(true, ms(t0, 5200)));
        assert!(h.update(true, ms(t0, 5700)));
    }

    #[test]
    fn button_names() {
        assert_eq!(button_from_name("B"), Some(1));
        assert_eq!(button_from_name(" b "), Some(1));
        assert_eq!(button_from_name("A"), Some(0));
        assert_eq!(button_from_name("lb"), Some(9));
        assert_eq!(button_from_name("RB"), Some(10));
        assert_eq!(button_from_name("start"), Some(6));
        assert_eq!(button_from_name("dpad_down"), Some(12));
        assert_eq!(button_from_name("DPAD DOWN"), Some(12));
        assert_eq!(button_from_name("dpad-left"), Some(13));
        assert_eq!(button_from_name("Z"), None);
        assert_eq!(button_from_name(""), None);
        assert_eq!(PadConfig::default().button, button_from_name("B").unwrap());
    }

    /// Feed `n` polls of 30 ms from `t` ms with this input; returns all events and the time after.
    fn run(g: &mut NavGestures, t: u64, n: u64, b: bool, r2: i16, l2: i16, t0: Instant) -> (Vec<NavEvent>, u64) {
        let mut out = Vec::new();
        for k in 0..n {
            out.extend(g.update(b, r2, l2, ms(t0, t + k * 30)));
        }
        (out, t + n * 30)
    }

    const FULL: i16 = 32767;

    // B held from the hold-to-open never counts; after a release: tap = Press, hold 600 ms = Close once
    #[test]
    fn nav_b_tap_press_hold_close() {
        let t0 = Instant::now();
        let mut g = NavGestures::new();
        let (ev, t) = run(&mut g, 0, 40, true, 0, 0, t0);
        assert!(ev.is_empty(), "B held from opening (1.2 s): nothing: {ev:?}");
        let (ev, t) = run(&mut g, t, 2, false, 0, 0, t0);
        assert!(ev.is_empty(), "release of the opening B is not a tap: {ev:?}");
        let (ev, t) = run(&mut g, t, 5, true, 0, 0, t0);
        assert!(ev.is_empty(), "tap fires on release, not on press");
        let (ev, t) = run(&mut g, t, 1, false, 0, 0, t0);
        assert_eq!(ev, vec![NavEvent::Press]);
        let (ev, t) = run(&mut g, t, 60, true, 0, 0, t0);
        assert_eq!(ev, vec![NavEvent::Close], "hold: Close once, no repeat");
        let (ev, _) = run(&mut g, t, 2, false, 0, 0, t0);
        assert!(ev.is_empty(), "release after the hold is not a tap");
    }

    #[test]
    fn nav_b_hold_edges() {
        let t0 = Instant::now();
        let mut g = NavGestures::new();
        assert!(g.update(false, 0, 0, t0).is_empty());
        assert!(g.update(true, 0, 0, ms(t0, 10)).is_empty());
        assert!(g.update(true, 0, 0, ms(t0, 609)).is_empty(), "599 ms: not yet");
        assert_eq!(g.update(true, 0, 0, ms(t0, 610)), vec![NavEvent::Close]);
        // 590 ms then release = still a tap
        let mut g = NavGestures::new();
        g.update(false, 0, 0, t0);
        g.update(true, 0, 0, ms(t0, 10));
        assert!(g.update(true, 0, 0, ms(t0, 600)).is_empty());
        assert_eq!(g.update(false, 0, 0, ms(t0, 620)), vec![NavEvent::Press]);
    }

    // R2 / L2: tap (< 400 ms) = Down / Up, hold = RaiseMin / LowerMin at 400 ms then every 150 ms, no tap after
    #[test]
    fn nav_trigger_tap_and_hold_repeat() {
        let t0 = Instant::now();
        let mut g = NavGestures::new();
        let (_, t) = run(&mut g, 0, 1, false, 0, 0, t0);
        let (ev, t) = run(&mut g, t, 5, false, FULL, 0, t0);
        assert!(ev.is_empty());
        let (ev, t) = run(&mut g, t, 1, false, 0, 0, t0);
        assert_eq!(ev, vec![NavEvent::Down], "R2 tap");
        let (ev, t) = run(&mut g, t, 3, false, 0, FULL, t0);
        assert!(ev.is_empty());
        let (ev, t) = run(&mut g, t, 1, false, 0, 0, t0);
        assert_eq!(ev, vec![NavEvent::Up], "L2 tap");
        // hold R2 for 1 s (30 ms polls): first at 400 ms, then every >= 150 ms
        let start = t;
        let mut times = Vec::new();
        for k in 0..34 {
            let now = start + k * 30;
            for e in g.update(false, FULL, 0, ms(t0, now)) {
                assert_eq!(e, NavEvent::RaiseMin);
                times.push(now - start);
            }
        }
        assert_eq!(times.len(), 4, "420, 570, 720, 870 ms: {times:?}");
        assert!(times[0] >= 400 && times[0] < 430, "{times:?}");
        for w in times.windows(2) {
            assert!(w[1] - w[0] >= 150 && w[1] - w[0] < 180, "{times:?}");
        }
        let (ev, t) = run(&mut g, start + 34 * 30, 1, false, 0, 0, t0);
        assert!(ev.is_empty(), "release after a hold is not a tap: {ev:?}");
        let (ev, _) = run(&mut g, t, 15, false, 0, FULL, t0);
        assert_eq!(ev, vec![NavEvent::LowerMin], "L2 hold 450 ms: one LowerMin");
    }

    #[test]
    fn nav_trigger_hysteresis_and_held_at_start() {
        let t0 = Instant::now();
        // a trigger already down when nav mode starts needs a release first
        let mut g = NavGestures::new();
        let (ev, t) = run(&mut g, 0, 20, false, FULL, 0, t0);
        assert!(ev.is_empty(), "{ev:?}");
        let (ev, t) = run(&mut g, t, 1, false, 0, 0, t0);
        assert!(ev.is_empty(), "release of a trigger held from the start: no tap");
        // half pressed: up to TRIGGER_ON never counts
        let (ev, t) = run(&mut g, t, 20, false, TRIGGER_ON, 0, t0);
        assert!(ev.is_empty());
        let (ev, t) = run(&mut g, t, 1, false, 0, 0, t0);
        assert!(ev.is_empty());
        // pressed, then wobbling between OFF and ON stays pressed; a drop to OFF releases
        let (_, t) = run(&mut g, t, 1, false, TRIGGER_ON + 1, 0, t0);
        let (ev, t) = run(&mut g, t, 3, false, TRIGGER_OFF + 1, 0, t0);
        assert!(ev.is_empty(), "still held");
        let (ev, _) = run(&mut g, t, 1, false, TRIGGER_OFF, 0, t0);
        assert_eq!(ev, vec![NavEvent::Down], "one tap, no flicker");
        // both triggers + B at once: order R2, L2, B
        let mut g = NavGestures::new();
        g.update(false, 0, 0, t0);
        g.update(true, FULL, FULL, ms(t0, 30));
        assert_eq!(g.update(false, 0, 0, ms(t0, 60)), vec![NavEvent::Down, NavEvent::Up, NavEvent::Press]);
        assert!(trigger_down(false, TRIGGER_ON + 1) && !trigger_down(false, TRIGGER_ON));
        assert!(trigger_down(true, TRIGGER_OFF + 1) && !trigger_down(true, TRIGGER_OFF));
    }

    #[test]
    fn nav_axis_codes() {
        // SDL_GamepadAxis: LEFTX 0, LEFTY 1, RIGHTX 2, RIGHTY 3, LEFT_TRIGGER 4, RIGHT_TRIGGER 5 (pysdl3 0.9.11b1)
        assert_eq!((SDL_AXIS_LEFT_TRIGGER, SDL_AXIS_RIGHT_TRIGGER), (4, 5));
        assert_eq!(NAV_B, button_from_name("B").unwrap());
    }

    // v4: R2 or L2 held 1 s = menu once; a tap or a half press never; again only after a release
    #[test]
    fn v4_menu_hold_r2_or_l2() {
        let t0 = Instant::now();
        let mut m = MenuHold::new();
        assert!(!(0..20).any(|k| m.update(FULL, 0, ms(t0, k * 30))), "R2 600 ms: nothing");
        assert!(!m.update(0, 0, ms(t0, 630)));
        let fired: Vec<u64> = (0..60).map(|k| 1000 + k * 30).filter(|&t| m.update(FULL, 0, ms(t0, t))).collect();
        assert!(fired.len() == 1 && (2000..2030).contains(&fired[0]), "R2 held: fires once at 1000 ms: {fired:?}");
        assert!(!m.update(0, 0, ms(t0, 3000)));
        let fired: Vec<u64> = (0..40).map(|k| 4000 + k * 30).filter(|&t| m.update(0, FULL, ms(t0, t))).collect();
        assert_eq!(fired.len(), 1, "L2 alone works too");
        m.update(0, 0, ms(t0, 6000));
        assert!(!(0..50).any(|k| m.update(TRIGGER_ON, TRIGGER_ON, ms(t0, 7000 + k * 30))), "half pressed never counts");
        assert_eq!(MENU_HOLD, Duration::from_millis(1000));
    }

    #[test]
    fn v4_menu_hold_reset_needs_a_release() {
        let t0 = Instant::now();
        let mut m = MenuHold::new();
        m.update(FULL, 0, t0);
        m.reset();
        assert!(!(1..100).any(|k| m.update(FULL, 0, ms(t0, k * 30))), "R2 still held after reset: never fires");
        assert!(!m.update(0, 0, ms(t0, 3100)));
        assert!(!m.update(FULL, 0, ms(t0, 3200)));
        assert!(m.update(FULL, 0, ms(t0, 4200)), "after a release a new hold fires");
    }

    /// Feed `n` polls of 30 ms; returns (fires, menus, nav events) and the time after.
    fn polls(p: &mut Poll, t: u64, n: u64, nav: bool, b: bool, r2: i16, l2: i16, t0: Instant) -> (usize, usize, Vec<NavEvent>, u64) {
        let (mut f, mut m, mut ev) = (0, 0, Vec::new());
        for k in 0..n {
            let s = p.step(nav, b, r2, l2, ms(t0, t + k * 30));
            f += s.fire as usize;
            m += s.menu as usize;
            ev.extend(s.nav);
        }
        (f, m, ev, t + n * 30)
    }

    #[test]
    fn v4_poll_menu_only_outside_nav_mode() {
        let t0 = Instant::now();
        let mut p = Poll::new(500);
        let (f, m, ev, t) = polls(&mut p, 0, 40, false, false, FULL, 0, t0);
        assert_eq!((f, m, ev.len()), (0, 1, 0), "R2 held 1.2 s outside nav: menu once");
        // the menu window opened (nav on) while R2 is still held: no gesture from the held trigger, no menu
        let (f, m, ev, t) = polls(&mut p, t, 40, true, false, FULL, 0, t0);
        assert_eq!((f, m), (0, 0));
        assert!(ev.is_empty(), "held R2 is not a nav event: {ev:?}");
        let (_, m, ev, t) = polls(&mut p, t, 1, true, false, 0, 0, t0);
        assert_eq!(m, 0);
        assert!(ev.is_empty(), "release of the opening R2 is no tap: {ev:?}");
        // in nav mode a long R2 hold is RaiseMin, never the menu
        let (_, m, ev, t) = polls(&mut p, t, 40, true, false, FULL, 0, t0);
        assert_eq!(m, 0);
        assert!(ev.iter().all(|e| *e == NavEvent::RaiseMin) && !ev.is_empty(), "{ev:?}");
        // window closed (nav off) with R2 still held: must not re-open at once
        let (_, m, _, t) = polls(&mut p, t, 60, false, false, FULL, 0, t0);
        assert_eq!(m, 0, "R2 held across the close never re-opens");
        let (_, _, _, t) = polls(&mut p, t, 1, false, false, 0, 0, t0);
        let (_, m, _, _) = polls(&mut p, t, 40, false, false, 0, FULL, t0);
        assert_eq!(m, 1, "after a release: L2 hold opens again");
    }

    #[test]
    fn v4_poll_hold_b_still_works() {
        let t0 = Instant::now();
        let mut p = Poll::new(500);
        let (f, m, _, t) = polls(&mut p, 0, 20, false, true, 0, 0, t0);
        assert_eq!((f, m), (1, 0), "hold B 600 ms: price check once");
        let (_, _, _, t) = polls(&mut p, t, 1, false, false, 0, 0, t0);
        // B and R2 held together: both fire (the app keeps only one: busy)
        let (f, m, _, t) = polls(&mut p, t, 40, false, true, FULL, 0, t0);
        assert_eq!((f, m), (1, 1));
        let (_, _, _, t) = polls(&mut p, t, 1, false, false, 0, 0, t0);
        // reconnect while held: nothing fires
        p.step(false, true, FULL, 0, ms(t0, t));
        p.reset();
        let (f, m, _, _) = polls(&mut p, t + 30, 60, false, true, FULL, 0, t0);
        assert_eq!((f, m), (0, 0));
    }

    fn info(id: u32, vendor: u16, product: u16) -> PadInfo {
        PadInfo { id, vendor, product, name: format!("pad {id}") }
    }

    // B40: only the 2nd-gen Steam Controller (28DE:1302-1305) is ever read; every other pad never
    #[test]
    fn picks_the_steam_controller() {
        let vigem = info(1, 0x045E, 0x028E);
        let ds = info(2, 0x054C, 0x0CE6);
        let sc2 = info(3, 0x28DE, 0x1304);
        let deck = info(4, 0x28DE, 0x1205);
        let old = info(5, 0x28DE, 0x1142);
        assert_eq!(pick_pad(&[vigem.clone(), ds.clone(), sc2.clone()]), Some(&sc2));
        assert_eq!(pick_pad(&[deck.clone(), sc2.clone()]), Some(&sc2));
        assert_eq!(pick_pad(&[deck.clone(), vigem.clone()]), None, "another Valve pad is never used");
        assert_eq!(pick_pad(&[vigem, ds, old.clone()]), None, "no 2nd-gen Steam Controller = nothing");
        assert_eq!(pick_pad(&[old]), None);
        assert_eq!(pick_pad(&[]), None);
        for p in 0x1302..=0x1305 {
            assert_eq!(rank(0x28DE, p), Some(0), "{p:X}");
        }
        for p in [0x1102, 0x1142, 0x1205, 0x1301, 0x1306] {
            assert_eq!(rank(0x28DE, p), None, "{p:X}");
        }
        assert_eq!(rank(0x045E, 0x1304), None);
    }

    /// Runtime check: `cargo test --lib pad::tests::sdl_probe -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn sdl_probe() {
        match probe() {
            Ok(pads) => {
                println!("SDL pads: {}", pads.len());
                for p in &pads {
                    println!("  id {}: {} ({:04X}:{:04X})", p.id, p.name, p.vendor, p.product);
                }
                println!("picked: {:?}", pick_pad(&pads).map(|p| &p.name));
            }
            Err(e) => panic!("{e}"),
        }
    }
}

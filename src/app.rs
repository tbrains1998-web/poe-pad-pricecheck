//! App shell: hidden window, message loop, tray, hotkey, worker thread (owner: shell builder).
//!
//! Threads: UI thread (this file's window proc: timer poll, WM_HOTKEY, tray, popup) and ONE worker
//! (capture -> detect -> OCR -> parse -> price; network). Presses while the worker is busy are dropped.
//! The pad thread (pad.rs) only posts WM_APP_PAD; that press then runs like the hotkey, but shows nothing
//! until the worker found an item box for it (then a 3 s pad pause after a no-box press).
//!
//! v2 (owner: interact): the worker answers with a `View`. Rares (config interactive_window, pad ready) open the
//! rare window. It never takes the foreground (B55): PoE stays in front, pad.rs nav mode reads B / L2 / R2 and
//! posts WM_APP_NAV, the model (rare_model.rs) says what to do; "Search again" / sort run as a `JobKind::Search`
//! on the same worker. Close (B held, PoE no longer in front, PoE gone, controller gone): hide + nav off, no focus
//! change. Open failed: quick popup + "could not open the price window". Everything else -> the v2 quick popup.
//!
//! League picker: the League button saves the pick (state.json) and searches again; every job carries the pick and
//! the worker (`Leagues::apply`) moves the pricer to config override > pick (while listed) > auto before it runs.

use crate::capture::Capturer;
use crate::config::config_path;
use crate::icons::Icons;
use crate::jewel::{self, data::TimelessData, Conqueror, Explain, Jewel, JewelInfo, JewelPrice, SeedPrices, TreeData};
use crate::pricing::{self, Pricer};
use crate::ui::helper_model::{HelperAction, HelperJob, HelperModel, HelperResult, MouseEvent};
use crate::ui::helper_window::{HelperWindow, WM_APP_HELPER_MOUSE};
use crate::tray::TrayCmd;
use crate::types::{AppError, Config, Frame, ItemBox, OcrRow, ParsedItem, PriceResult, Rarity, Rect};
use crate::ui::quick::QuickPopup;
use crate::ui::rare_window::RareWindow;
use crate::v2types::{Action, ListingSet, NavEvent, QuickView, RareModel, Sort};
use crate::{detect, game, hotkey, league, log, ocr, parse, tray};
use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};
use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, EnumThreadWindows, GetMessageW, IsWindowVisible, KillTimer, PostMessageW,
    PostQuitMessage, RegisterClassW, SetTimer, TranslateMessage, MSG, SW_SHOWNORMAL, WINDOW_EX_STYLE, WM_APP,
    WM_DESTROY, WM_HOTKEY, WM_LBUTTONUP, WM_RBUTTONUP, WM_TIMER, WNDCLASSW, WS_OVERLAPPEDWINDOW,
};

const WM_APP_DONE: u32 = WM_APP + 2;
/// Pad thread: the pad button was held long enough (PoE1 in front).
const WM_APP_PAD: u32 = WM_APP + 3;
/// Worker: an item box was found for pad press WPARAM (now "working..." may show).
const WM_APP_BOX: u32 = WM_APP + 4;
/// Pad thread, nav mode: one NavEvent (WPARAM = NavEvent::code).
const WM_APP_NAV: u32 = WM_APP + 5;
/// Icons: a background download finished (redraw what is showing).
const WM_APP_ICON: u32 = WM_APP + 6;
/// Pad thread (v4): R2 or L2 held MENU_HOLD outside nav mode (PoE1 in front) -> panel check -> helper menu.
const WM_APP_MENU: u32 = WM_APP + 7;
/// v4 rule 6: shown instead of a crash when the timeless data files are missing.
const DATA_MISSING: &str = "timeless data missing";
/// The only links "Open trade search" may open in the browser.
const TRADE_URL_PREFIX: &str = "https://www.pathofexile.com/trade/";
const NO_WINDOW: &str = "could not open the price window";
/// % of the game client height at the top the helper window stays out of (the menu bar is 15.6%).
const TOP_BAR_PCT: i32 = 16;
const NO_BOX: &str = "No item box found";
const TIMER_POLL: usize = 1;
/// Backup for the foreground event hook (and ends the "Send F13" pause).
const POLL_MS: u32 = 2000;
/// One-shot timer: a press that takes longer than this gets "price lookup slow, try again".
const TIMER_SLOW: usize = 2;
/// B56: while the rare window is open, look for the item box this often (capture + detect, no OCR).
const TIMER_BOX: usize = 3;
const BOX_CHECK_MS: u32 = 1000;
/// Checks in a row without an item box before the rare window closes by itself.
const BOX_MISSES: u8 = 2;
const PRESS_CAP_MS: u32 = 8000;
/// "working..." stays at most this long; the result or the "slow" message replaces it first.
const WORKING_SECS: u32 = PRESS_CAP_MS / 1000 + 2;
const SLOW_TEXT: &str = "price lookup slow, try again";
/// League detection failed (offline at start): try again on a press at most this often.
const LEAGUE_RETRY: Duration = Duration::from_secs(5 * 60);
/// After a pad press that found no item box, pad holds are ignored this long (B is held a lot in fights).
const PAD_COOLDOWN: Duration = Duration::from_secs(3);
const TITLE: &str = "Price check";
const TRAY_TIP: &str = "PoE Pad Price Check";

/// Message id of Explorer's "TaskbarCreated" broadcast (re-add the tray icon). 0 = not registered.
static TASKBAR_CREATED: AtomicU32 = AtomicU32::new(0);

/// A job for the worker.
pub struct Job {
    pub game_hwnd: isize,
    /// Press number, sent back in `Done` (0 for a search job: not a press).
    pub seq: u64,
    /// Started by the pad button (quiet when there is no item box).
    pub from_pad: bool,
    pub kind: JobKind,
    /// League picked with the rare window League button (state.json); the worker checks it on every job.
    pub pick: Option<String>,
    /// B57: SCREEN rects of our own visible windows at job start, blacked out before detect (else our window is
    /// found as an item box). Empty for a search job.
    pub mask: Vec<Rect>,
}

pub enum JobKind {
    /// A key / pad press: capture -> ... -> price. `sort` = remembered sort for a rare window.
    Price { sort: Sort },
    /// Rare window "Search again" / new sort with this model's rows.
    Search(Box<RareModel>),
    /// B56: is the item box still on screen? (capture + detect only). Never sets or clears `busy`.
    BoxCheck,
    /// v4 menu hold: capture -> `detect::panel_open` -> the helper menu model (data loads lazily here).
    /// `check_panel` false = tray "Jewel finder" (no capture, no panel needed).
    Menu { check_panel: bool },
    /// v4: is the Inventory tab still open? Closes the R2/L2 menu window only (like BoxCheck; never sets or clears `busy`).
    PanelCheck,
    /// v4: trade / seed work for the open helper window.
    Helper(HelperJob),
}

/// What the worker found.
pub enum View {
    Quick(QuickView),
    Rare(Box<RareModel>),
    /// Answer of a `JobKind::Search`.
    Listings(ListingSet),
    /// Answer of a `JobKind::BoxCheck`: Some(box found), None = capture failed (does not count).
    BoxCheck(Option<bool>),
    /// Answer of `JobKind::Menu`: the menu model (None = no panel on screen: nothing shown, menu holds paused 3 s)
    /// + the tree for the tree picture.
    Menu(Option<Box<HelperModel>>, Option<Arc<TreeData>>),
    /// A price press on a timeless jewel: the Explain screen (checked before the rare / quick arms) + the short
    /// quick popup used when the window cannot open (PoE not in front, draw failed).
    Jewel(Box<HelperModel>, Option<Arc<TreeData>>, Box<QuickView>),
    /// Answer of `JobKind::Helper` + a status line the worker sets over the model's own (B64: data missing).
    Helper(HelperResult, Option<String>),
    /// Answer of `JobKind::PanelCheck`: Some(panel open), None = capture failed (does not count).
    PanelCheck(Option<bool>),
}

/// Worker answer: what to show and where (SCREEN coords).
pub struct Done {
    pub seq: u64,
    pub view: View,
    pub near: Option<Rect>,
}

struct Ui {
    hwnd: isize,
    cfg: Config,
    data_dir: PathBuf,
    game: Option<isize>,
    hotkey_on: bool,
    /// After "Send F13 in 5 s": keep the hotkey off until then so our own hotkey does not eat the key.
    hotkey_paused_until: Option<Instant>,
    jobs: Sender<Job>,
    done: Receiver<Done>,
    busy: Arc<AtomicBool>,
    /// Tray "Save last capture" toggle, read by the worker on every press.
    save_captures: Arc<AtomicBool>,
    popup: QuickPopup,
    rare: RareWindow,
    /// Model of the open rare window (None = closed).
    model: Option<RareModel>,
    icons: Icons,
    /// Remembered listing sort (state.json).
    sort: Sort,
    /// League picked with the League button (state.json "league_pick"), sent with every job.
    league_pick: Option<String>,
    /// Where the last item box was (SCREEN coords): the "working..." popup goes there.
    last_near: Option<Rect>,
    /// Last hotkey error, so the 2 s poll does not log/balloon the same failure again and again.
    hotkey_error: Option<String>,
    presses: Presses,
    /// B56: misses of the item box check while the rare window is open.
    box_watch: BoxWatch,
    /// A `JobKind::BoxCheck` / `PanelCheck` is on the worker (never two at once).
    box_checking: bool,
    /// v4.2: the item box / Inventory tab went away while in-game steps were shown: the window stays for the user to
    /// copy the steps into the in-game Trade Market, ignores taps (PoE gets them too) and closes only by hold B.
    pinned: bool,
    /// v4 helper window (only one of rare window / helper window is open at a time). `box_watch` / `box_checking`
    /// count its close checks (see `close_check`).
    helper: HelperWindow,
    /// Model of the open helper window (None = closed).
    helper_model: Option<HelperModel>,
    /// Passive tree for the tree picture (loaded on the worker, sent with the first menu / jewel view).
    tree: Option<Arc<TreeData>>,
    /// Menu holds are ignored until then (the last one found no open Inventory tab).
    menu_cool_until: Option<Instant>,
    /// The open helper window is a FREE one (tray "Jewel finder", or a jewel press without a controller): mouse only,
    /// no nav mode, no panel / foreground / pad close rules; price checks and menu holds keep working (B60).
    helper_free: bool,
    /// The menu job on the worker came from the tray (not a pad hold).
    menu_from_tray: bool,
    /// B69: the open helper window came from a jewel press (hold B on a timeless jewel): it closes when the item box
    /// is gone, not on the panel check (the jewel may sit in the stash).
    helper_jewel: bool,
}

/// B56: closes the rare window (and a jewel-press helper window, B69) once the item box is gone `BOX_MISSES` checks in a
/// row (inventory / stash closed), or the menu window once the Inventory tab is closed that often.
#[derive(Default)]
struct BoxWatch {
    misses: u8,
}

impl BoxWatch {
    /// One check result. True = close the window now. A capture error (None) neither counts nor resets.
    fn seen(&mut self, found: Option<bool>) -> bool {
        match found {
            Some(true) => self.misses = 0,
            Some(false) => self.misses = self.misses.saturating_add(1),
            None => {}
        }
        self.misses >= BOX_MISSES
    }
}

/// Which press the UI is waiting for. A result that comes after the "slow" message is dropped
/// (the user was told to try again, and the retry is fast because the caches are filled by then).
/// Pad rule: a pad press shows nothing at all until the worker found an item box for it (B is a combat button).
#[derive(Default)]
struct Presses {
    last: u64,
    waiting: Option<u64>,
    /// The last press came from the pad.
    pad: bool,
    /// The worker found an item box for the last press.
    boxed: bool,
    /// Pad holds are ignored until then (the last pad press found no item box).
    pad_cool_until: Option<Instant>,
}

impl Presses {
    fn start(&mut self, pad: bool) -> u64 {
        self.last += 1;
        self.waiting = Some(self.last);
        self.pad = pad;
        self.boxed = false;
        self.last
    }
    /// Worker found the item box for press `seq`. True = it is the press we wait for ("working..." may show).
    fn box_found(&mut self, seq: u64) -> bool {
        let ours = self.waiting == Some(seq);
        if ours {
            self.boxed = true;
        }
        ours
    }
    /// True = show nothing for the last press (a pad press with no item box).
    fn quiet(&self) -> bool {
        self.pad && !self.boxed
    }
    /// A quiet pad press finished: ignore pad holds for PAD_COOLDOWN.
    fn cool_down(&mut self, now: Instant) {
        self.pad_cool_until = Some(now + PAD_COOLDOWN);
    }
    fn pad_cooling(&self, now: Instant) -> bool {
        self.pad_cool_until.is_some_and(|t| now < t)
    }
    /// True = show this result.
    fn done(&mut self, seq: u64) -> bool {
        let show = self.waiting == Some(seq);
        if show {
            self.waiting = None;
        }
        show
    }
    /// A key press while busy. True = show the busy text: the last press is past its time cap, or it is a quiet
    /// pad press (nothing on screen yet). False = "working..." for the running press is already showing.
    fn key_busy_text(&self) -> bool {
        self.waiting.is_none() || self.quiet()
    }
    /// Time cap hit. True = show the "slow" message (false: the result already came, or a quiet pad press).
    fn timed_out(&mut self) -> bool {
        self.waiting.take().is_some() && !self.quiet()
    }
}

thread_local! {
    static UI: RefCell<Option<Ui>> = const { RefCell::new(None) };
    /// WM_APP_BOX seq, kept outside UI so it is not lost when UI is borrowed (a nested message loop).
    static BOX_MARK: Cell<Option<u64>> = const { Cell::new(None) };
}

/// Apply a stored box mark. True = it was for the press we wait for ("working..." may show).
fn take_box_mark(p: &mut Presses) -> bool {
    BOX_MARK.take().is_some_and(|seq| p.box_found(seq))
}

fn with_ui<R>(f: impl FnOnce(&mut Ui) -> R) -> Option<R> {
    UI.with(|u| u.try_borrow_mut().ok().and_then(|mut g| g.as_mut().map(f)))
}

/// Runs until Quit. Returns the process exit code.
pub fn run(cfg: Config, data_dir: PathBuf) -> i32 {
    match run_inner(cfg, data_dir) {
        Ok(()) => 0,
        Err(e) => {
            log::write(format!("fatal: {e}"));
            1
        }
    }
}

fn run_inner(cfg: Config, data_dir: PathBuf) -> crate::Result<()> {
    let hinst = unsafe { GetModuleHandleW(None) }?;
    let class = w!("PoePadPriceCheckMain");
    let wc = WNDCLASSW { lpfnWndProc: Some(wndproc), hInstance: hinst.into(), lpszClassName: class, ..Default::default() };
    if unsafe { RegisterClassW(&wc) } == 0 {
        return Err(AppError::Other("RegisterClassW failed".into()));
    }
    // never shown; a normal (not message-only) window so the tray icon, hotkey and TaskbarCreated messages arrive
    let hwnd = unsafe {
        CreateWindowExW(WINDOW_EX_STYLE(0), class, w!("PoE Pad Price Check"), WS_OVERLAPPEDWINDOW, 0, 0, 0, 0, None, None, Some(hinst.into()), None)
    }?;
    let hwnd_raw = hwnd.0 as isize;

    let (job_tx, job_rx) = channel::<Job>();
    let (done_tx, done_rx) = channel::<Done>();
    let busy = Arc::new(AtomicBool::new(false));
    let save_captures = Arc::new(AtomicBool::new(cfg.debug_save_captures));
    spawn_worker(job_rx, done_tx, hwnd_raw, cfg.clone(), data_dir.clone(), busy.clone(), save_captures.clone());

    let popup = QuickPopup::create()?;
    let rare = RareWindow::create()?;
    let helper = HelperWindow::create(hwnd_raw)?;
    // B57/B70: all our windows (the helper too) show in captures; the B57 mask blacks them out in our own checks.
    let icons = Icons::new(&data_dir, move || unsafe {
        let _ = PostMessageW(Some(HWND(hwnd_raw as *mut _)), WM_APP_ICON, WPARAM(0), LPARAM(0));
    });
    let sort = crate::config::load_sort(&data_dir);
    let league_pick = crate::config::load_league_pick(&data_dir);
    TASKBAR_CREATED.store(tray::taskbar_created_msg(), Ordering::Relaxed);
    tray::set_save_capture_checked(cfg.debug_save_captures);
    if let Err(e) = tray::add(hwnd_raw, TRAY_TIP) {
        log::write(format!("tray icon failed: {e}"));
    }
    let key = crate::config::key_name(cfg.hotkey_vk).unwrap_or_else(|| format!("vk 0x{:X}", cfg.hotkey_vk));
    let pad_cfg = crate::config::load_pad(&data_dir);
    UI.with(|u| {
        *u.borrow_mut() = Some(Ui {
            hwnd: hwnd_raw,
            cfg,
            data_dir,
            game: None,
            hotkey_on: false,
            hotkey_paused_until: None,
            jobs: job_tx,
            done: done_rx,
            busy,
            save_captures,
            popup,
            rare,
            model: None,
            icons,
            sort,
            league_pick,
            last_near: None,
            hotkey_error: None,
            presses: Presses::default(),
            box_watch: BoxWatch::default(),
            box_checking: false,
            pinned: false,
            helper,
            helper_model: None,
            tree: None,
            menu_cool_until: None,
            helper_free: false,
            helper_jewel: false,
            menu_from_tray: false,
        })
    });
    unsafe { SetTimer(Some(hwnd), TIMER_POLL, POLL_MS, None) };
    // the key is only ours while PoE1 is in front: (un)register at once on alt-tab, the 2 s poll is the backup
    if !game::watch_foreground(on_foreground) {
        log::write("foreground hook failed; using the 2 s poll only");
    }
    with_ui(poll_game);
    let pad_text = if pad_cfg.enabled { format!(", hold pad {} {} ms", pad_cfg.button_name, pad_cfg.hold_ms) } else { String::new() };
    // the pad thread only posts a message; the press itself runs on this thread like the hotkey
    crate::pad::start(
        pad_cfg,
        move || unsafe {
            let _ = PostMessageW(Some(HWND(hwnd_raw as *mut _)), WM_APP_PAD, WPARAM(0), LPARAM(0));
        },
        move |ev: NavEvent| unsafe {
            let _ = PostMessageW(Some(HWND(hwnd_raw as *mut _)), WM_APP_NAV, WPARAM(ev.code()), LPARAM(0));
        },
        move || unsafe {
            let _ = PostMessageW(Some(HWND(hwnd_raw as *mut _)), WM_APP_MENU, WPARAM(0), LPARAM(0));
        },
    );
    log::write(format!("loaded OK (trigger key {key}{pad_text})"));

    let mut msg = MSG::default();
    while unsafe { GetMessageW(&mut msg, None, 0, 0) }.as_bool() {
        unsafe {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
    Ok(())
}

/// Foreground window changed (WinEvent hook, runs on the UI thread from the message loop).
unsafe extern "system" fn on_foreground(_hook: isize, _event: u32, _hwnd: isize, _obj: i32, _child: i32, _thread: u32, _time: u32) {
    // already borrowed (nested loop of the tray menu): the 2 s poll catches up
    with_ui(poll_game);
}

/// The key is registered only while the PoE1 window is the foreground window (RegisterHotKey swallows the
/// key in every app), and not during the "Send F13" pause.
fn want_hotkey(found: Option<isize>, poe_in_front: bool, paused: bool) -> bool {
    found.is_some() && poe_in_front && !paused
}

/// Every 2 s and on each foreground change: (un)register the hotkey as PoE1 comes to the front and leaves.
fn poll_game(ui: &mut Ui) {
    let found = game::find_poe_window();
    if found != ui.game {
        log::write(match found {
            Some(h) => format!("PoE1 window found (0x{h:X})"),
            None => "PoE1 window gone".to_string(),
        });
        ui.game = found;
    }
    let paused = ui.hotkey_paused_until.is_some_and(|t| Instant::now() < t);
    let want = want_hotkey(found, found.is_some_and(game::is_foreground), paused);
    if want && !ui.hotkey_on {
        match hotkey::register(ui.hwnd, ui.cfg.hotkey_vk) {
            Ok(()) => {
                ui.hotkey_on = true;
                ui.hotkey_error = None;
                log::write(format!("hotkey registered (vk 0x{:X})", ui.cfg.hotkey_vk));
            }
            // retried every poll; told once until the error changes
            Err(e) => {
                let e = e.to_string();
                if ui.hotkey_error.as_deref() != Some(e.as_str()) {
                    log::write(&e);
                    tray::balloon(ui.hwnd, "Price check key not working", "Another app uses the trigger key. Pick another key in the config (tray menu).");
                    ui.hotkey_error = Some(e);
                }
            }
        }
    } else if !want && ui.hotkey_on {
        hotkey::unregister(ui.hwnd);
        ui.hotkey_on = false;
        log::write("hotkey unregistered");
    }
    if found.is_none() {
        ui.popup.hide();
    }
    if ui.rare.is_open() {
        // the window belongs to PoE: alt-tab, PoE closed or the controller unplugged -> close it
        if let Some(why) = rare_close_reason(found.is_some(), found.is_some_and(game::is_foreground), crate::pad::pad_ready()) {
            close_rare(ui, why);
        }
    }
    if pad_helper(ui) {
        // same rules for the helper window (v4 rule 3); a free one stays until the user closes it
        if let Some(why) = rare_close_reason(found.is_some(), found.is_some_and(game::is_foreground), crate::pad::pad_ready()) {
            close_helper(ui, why);
        }
    }
}

/// Keyboard hotkey (from_pad false) or pad hold (true): same price check.
fn on_trigger(ui: &mut Ui, from_pad: bool) {
    let Some(game_hwnd) = ui.game else { return };
    if ui.rare.is_open() || pad_helper(ui) {
        // hold-B price checks stay off while the rare / pad helper window is open (a free one lets them through)
        if !from_pad {
            log::write(if ui.rare.is_open() { "hotkey ignored: rare window open" } else { "hotkey ignored: helper window open" });
        }
        return;
    }
    if !game::is_foreground(game_hwnd) {
        log::write("key ignored: PoE1 is not the foreground window");
        return;
    }
    if from_pad && ui.presses.pad_cooling(Instant::now()) {
        log::write("pad hold ignored: the last pad press found no item box (3 s pause)");
        return;
    }
    let near = working_spot(ui.last_near, game::window_rect(game_hwnd));
    if ui.busy.swap(true, Ordering::SeqCst) {
        log::write("key ignored: still busy with the last press");
        // key: never silent (busy text after the time cap, or while a quiet pad press with nothing on screen runs;
        // otherwise "working..." is already showing). pad: no item box for this press, so nothing
        if !from_pad && ui.presses.key_busy_text() {
            ui.popup.show_text(TITLE, &["still busy with the slow lookup,".to_string(), "try again in a few seconds".to_string()], near, ui.cfg.popup_seconds);
        }
        return;
    }
    let seq = ui.presses.start(from_pad);
    // B57: rects before and after "working..." (the old popup may still be on the captured frame)
    let mut mask = own_window_rects();
    if !from_pad {
        show_working(ui, near);
        mask.extend(own_window_rects());
    }
    if ui.jobs.send(Job { game_hwnd, seq, from_pad, kind: JobKind::Price { sort: ui.sort }, pick: ui.league_pick.clone(), mask }).is_err() {
        ui.busy.store(false, Ordering::SeqCst);
        ui.presses.done(seq);
        log::write("worker is gone");
        if !from_pad {
            ui.popup.show_text(TITLE, &["Internal error (see log)".to_string()], None, ui.cfg.popup_seconds);
        }
        return;
    }
    // "working..." was shown above for a key press (pad: once the box is found, WM_APP_BOX); the result replaces it
    unsafe { SetTimer(Some(HWND(ui.hwnd as *mut _)), TIMER_SLOW, PRESS_CAP_MS, None) };
}

/// B57: SCREEN rects of this (UI) thread's visible top-level windows: the rare window, the helper window (B70: no
/// longer hidden from captures), the quick popup and the v1 text popup when showing. The hidden main window is never
/// visible. Each check blacks these out, so our own window is never read as game screen.
pub(crate) fn own_window_rects() -> Vec<Rect> {
    unsafe extern "system" fn each(h: HWND, lp: LPARAM) -> windows::core::BOOL {
        let out = unsafe { &mut *(lp.0 as *mut Vec<Rect>) };
        if unsafe { IsWindowVisible(h) }.as_bool() {
            if let Some(r) = game::window_rect(h.0 as isize).filter(|r| r.w > 0 && r.h > 0) {
                out.push(r);
            }
        }
        true.into()
    }
    let mut out: Vec<Rect> = Vec::new();
    let _ = unsafe { EnumThreadWindows(GetCurrentThreadId(), Some(each), LPARAM(&mut out as *mut Vec<Rect> as isize)) };
    out
}

fn show_working(ui: &mut Ui, near: Option<Rect>) {
    ui.popup.show_text(TITLE, &["working...".to_string()], near, WORKING_SECS);
}

/// Time cap of a press reached: tell the user instead of leaving them waiting. The worker finishes the
/// lookup on its own (each web request has its own timeout), clears `busy`, and its late result is dropped.
fn on_slow(ui: &mut Ui) {
    let _ = unsafe { KillTimer(Some(HWND(ui.hwnd as *mut _)), TIMER_SLOW) };
    if ui.presses.timed_out() {
        log::write(format!("press over {} s: told the user to try again", PRESS_CAP_MS / 1000));
        let near = working_spot(ui.last_near, ui.game.and_then(game::window_rect));
        ui.popup.show_text(TITLE, &[SLOW_TEXT.to_string()], near, ui.cfg.popup_seconds);
    }
}

/// Why an open rare window must close now (None = keep it). Checked on every foreground change + every 2 s.
fn rare_close_reason(poe_found: bool, poe_in_front: bool, pad_ready: bool) -> Option<&'static str> {
    if !poe_found {
        Some("PoE1 closed")
    } else if !poe_in_front {
        Some("PoE1 is no longer the foreground window")
    } else if !pad_ready {
        Some("controller gone")
    } else {
        None
    }
}

/// A rare model came back: open the rare window (needs the pad, the config switch and PoE in front), else the
/// quick popup.
fn show_rare(ui: &mut Ui, m: RareModel, near: Option<Rect>) {
    let in_front = ui.game.is_some_and(game::is_foreground);
    let try_window = ui.cfg.interactive_window && crate::pad::pad_ready();
    let tried = in_front && try_window;
    let opened = tried && ui.rare.open(&m, &mut ui.icons, near);
    if opened {
        // one window at a time: a free helper window gives way (before nav mode / the box timer go on)
        if ui.helper.is_open() {
            close_helper(ui, "rare window opened");
        }
        crate::pad::set_nav_mode(true);
        log::write("rare window open (PoE keeps the foreground)");
        ui.box_watch = BoxWatch::default();
        ui.pinned = false;
        unsafe { SetTimer(Some(HWND(ui.hwnd as *mut _)), TIMER_BOX, BOX_CHECK_MS, None) };
        ui.popup.hide();
        ui.model = Some(m);
        return;
    }
    let mut v = QuickView::from_rare(&m);
    match not_opened_line(tried) {
        Some(line) => {
            log::write(format!("rare window not opened ({line}); quick popup instead"));
            v.lines.push(line.to_string());
        }
        None => log::write("rare window not opened (no controller ready or PoE not in front); quick popup instead"),
    }
    ui.popup.show(&v, &mut ui.icons, near, ui.cfg.popup_seconds);
}

/// spec-3: the "could not open" line only when open() was really tried (PoE in front + pad ready + config on) and failed;
/// a missing pad (pad off, no SDL3.dll, keyboard-only user) gets no such line.
fn not_opened_line(tried: bool) -> Option<&'static str> {
    tried.then_some(NO_WINDOW)
}

/// Close the rare window (hide only: it never had the foreground) and leave nav mode.
fn close_rare(ui: &mut Ui, why: &str) {
    let _ = unsafe { KillTimer(Some(HWND(ui.hwnd as *mut _)), TIMER_BOX) };
    // M1: a check still out is answered later and ignored (window closed); never let the flag stick
    ui.box_checking = false;
    ui.pinned = false;
    ui.rare.close();
    crate::pad::set_nav_mode(false);
    ui.model = None;
    log::write(format!("rare window closed: {why}"));
}

/// Which check closes the open controller window (B69).
#[derive(Debug, PartialEq, Clone, Copy)]
enum CloseCheck {
    /// Item box gone `BOX_MISSES` checks in a row: the rare window and a jewel-press helper window (inventory or stash).
    Box,
    /// Inventory tab closed: the R2/L2 menu window only.
    Panel,
}

/// B69: the close check for what is open now. None = nothing open, or a free helper window (no close rules, B60).
fn close_check(rare_open: bool, pad_helper: bool, helper_jewel: bool) -> Option<CloseCheck> {
    if rare_open || (pad_helper && helper_jewel) {
        Some(CloseCheck::Box)
    } else {
        pad_helper.then_some(CloseCheck::Panel)
    }
}

fn ui_close_check(ui: &Ui) -> Option<CloseCheck> {
    if ui.pinned {
        return None;
    }
    close_check(ui.rare.is_open(), pad_helper(ui), ui.helper_jewel)
}

/// v4.2: a window showing in-game Trade Market steps is PINNED (see Ui.pinned) instead of closed when the item box /
/// Inventory tab goes away, so the user can type the steps into the in-game market.
fn pin(ui: &mut Ui) {
    ui.pinned = true;
    ui.box_watch = BoxWatch::default();
    log::write("window pinned: in-game steps stay until B is held");
}

fn steps_shown(ui: &Ui) -> bool {
    use crate::ui::helper_model::Screen;
    let rare = ui.rare.is_open() && ui.model.as_ref().is_some_and(|m| m.steps);
    let helper = pad_helper(ui)
        && ui.helper_model.as_ref().is_some_and(|m| match m.screen() {
            Screen::Result => true,
            Screen::SeedList => !m.hits.is_empty(),
            Screen::Explain => m.explain.as_ref().is_some_and(|e| e.info.is_some()),
            _ => false,
        });
    rare || helper
}

/// B56 timer tick: one close check (see `close_check`) on the worker, only while a controller window is open and no
/// other job runs.
fn on_box_timer(ui: &mut Ui) {
    let Some(check) = ui_close_check(ui) else { return };
    if ui.box_checking || ui.busy.load(Ordering::SeqCst) {
        return;
    }
    let Some(game_hwnd) = ui.game else { return };
    // B70: both checks mask our windows; the menu window keeps off the grid and the top bar the panel check reads
    let kind = match check {
        CloseCheck::Box => JobKind::BoxCheck,
        CloseCheck::Panel => JobKind::PanelCheck,
    };
    let mask = own_window_rects();
    // `busy` stays clear: a "Search again" pressed now just queues behind this short check
    if ui.jobs.send(Job { game_hwnd, seq: 0, from_pad: false, kind, pick: None, mask }).is_ok() {
        ui.box_checking = true;
    }
}

/// Worker side of a panel check: Some(Inventory tab open), None = capture not possible right now.
/// `mask` (B57) blacks out our own windows; the helper window is placed off the grid and below the top bar (B70).
/// `keep`: the menu is already open, so the lower keep-open bar applies (a tooltip can hide most of the grid).
fn panel_on_screen(game_hwnd: isize, capturer: &mut Option<Capturer>, keep: bool, mask: &[Rect]) -> Option<bool> {
    let mut frame = ensure(capturer, Capturer::new).ok()?.capture_monitor_of(game_hwnd).ok()?;
    detect::mask_screen_rects(&mut frame, mask);
    Some(if keep { detect::panel_still_open(&frame) } else { detect::panel_open(&frame) })
}

/// Menu hold (R2/L2 held 1 s, PoE1 in front, pad thread checked that): ask the worker for a panel check + the menu.
fn on_menu(ui: &mut Ui) {
    let Some(game_hwnd) = ui.game else { return };
    // a free helper window lets the menu hold through (the pad menu replaces it, B60)
    if ui.rare.is_open() || pad_helper(ui) || !game::is_foreground(game_hwnd) {
        return;
    }
    if ui.menu_cool_until.is_some_and(|t| Instant::now() < t) {
        log::write("menu hold ignored: the last one found no open Inventory tab (3 s pause)");
        return;
    }
    if ui.busy.swap(true, Ordering::SeqCst) {
        log::write("menu hold ignored: still busy with the last press");
        return;
    }
    ui.menu_from_tray = false;
    if ui.jobs.send(Job { game_hwnd, seq: 0, from_pad: false, kind: JobKind::Menu { check_panel: true }, pick: ui.league_pick.clone(), mask: own_window_rects() }).is_err() {
        ui.busy.store(false, Ordering::SeqCst);
        log::write("worker is gone");
    }
}

/// Tray "Jewel finder": the helper menu without the panel check (mouse / keyboard players, also without PoE).
fn on_tray_jewel_finder(ui: &mut Ui) {
    if ui.helper.is_open() {
        // already open (pad menu): keep it open from now on, as a free (mouse) window
        if !ui.helper_free {
            make_free(ui);
        }
        return;
    }
    if ui.busy.swap(true, Ordering::SeqCst) {
        tray::balloon(ui.hwnd, "Still busy", "The app is still busy with the last lookup. Try again in a moment.");
        return;
    }
    ui.menu_from_tray = true;
    let job = Job { game_hwnd: ui.game.unwrap_or(0), seq: 0, from_pad: false, kind: JobKind::Menu { check_panel: false }, pick: ui.league_pick.clone(), mask: Vec::new() };
    if ui.jobs.send(job).is_err() {
        ui.busy.store(false, Ordering::SeqCst);
        ui.menu_from_tray = false;
        log::write("worker is gone");
    }
}

/// Worker answer to a menu hold.
fn on_menu_done(ui: &mut Ui, m: Option<Box<HelperModel>>, tree: Option<Arc<TreeData>>) {
    let from_tray = std::mem::take(&mut ui.menu_from_tray);
    let Some(m) = m else {
        // v4 rule 2: no panel (R2/L2 are skill buttons in a fight) -> nothing shown, menu holds paused
        if !from_tray {
            ui.menu_cool_until = Some(Instant::now() + PAD_COOLDOWN);
        }
        return;
    };
    if pad_helper(ui) || (!from_tray && (!ui.game.is_some_and(game::is_foreground) || ui.rare.is_open())) {
        log::write("helper menu not opened: PoE1 not in front or another window is open");
        return;
    }
    // no game window: centred on the primary monitor. A free window open now is replaced.
    let near = ui.game.and_then(game_client).map(menu_near);
    open_helper(ui, *m, tree, near, from_tray, false);
}

/// A price press on a timeless jewel: the Explain screen in the helper window when PoE is in front (controller:
/// nav mode; none: a free mouse window, B62), else the short quick popup `quick` (window could not open).
fn show_jewel(ui: &mut Ui, m: HelperModel, tree: Option<Arc<TreeData>>, quick: QuickView, near: Option<Rect>) {
    if let Some(free) = jewel_window(ui.game.is_some_and(game::is_foreground), crate::pad::pad_ready()) {
        if open_helper(ui, m, tree, near, free, true) {
            return;
        }
    }
    ui.popup.show(&quick, &mut ui.icons, near, ui.cfg.popup_seconds);
}

/// B62: how a jewel press opens the Explain window. None = not at all (PoE not in front: quick popup);
/// Some(free): free = no controller, so a mouse-only window (no nav mode; PoE keeps the keyboard).
fn jewel_window(poe_in_front: bool, pad_ready: bool) -> Option<bool> {
    poe_in_front.then_some(!pad_ready)
}

/// B60: an open helper window that owns the controller (nav mode, close rules, blocks presses). A free one does not.
fn pad_helper(ui: &Ui) -> bool {
    owns_pad(ui.helper.is_open(), ui.helper_free)
}

fn owns_pad(open: bool, free: bool) -> bool {
    open && !free
}

/// The open (pad) helper window becomes a free one: nav mode off, no close checks (B60).
fn make_free(ui: &mut Ui) {
    let _ = unsafe { KillTimer(Some(HWND(ui.hwnd as *mut _)), TIMER_BOX) };
    ui.box_checking = false;
    ui.pinned = false;
    crate::pad::set_nav_mode(false);
    ui.helper_free = true;
    log::write("helper window: now a free window (mouse only)");
}

/// Show the helper window (never takes focus). `free` false: nav mode on + close checks (controller window);
/// true: mouse only, no nav mode, no close checks (B60). `jewel`: opened by a jewel press, so the close check is the
/// item box, not the panel (B69). Replaces an open helper window. false = draw failed.
fn open_helper(ui: &mut Ui, m: HelperModel, tree: Option<Arc<TreeData>>, near: Option<Rect>, free: bool, jewel: bool) -> bool {
    if tree.is_some() {
        ui.tree = tree;
    }
    if ui.rare.is_open() {
        close_rare(ui, "helper window opened");
    }
    let limit = top_bar_limit(ui.game.and_then(game_client));
    ui.helper.set_top_limit(limit);
    if !ui.helper.open(&m, ui.tree.as_deref(), &mut ui.icons, helper_near(near, limit)) {
        log::write("helper window not opened (draw failed)");
        return false;
    }
    crate::pad::set_nav_mode(!free);
    ui.box_watch = BoxWatch::default();
    ui.pinned = false;
    ui.helper_free = free;
    ui.helper_jewel = jewel;
    if free {
        let _ = unsafe { KillTimer(Some(HWND(ui.hwnd as *mut _)), TIMER_BOX) };
        ui.box_checking = false;
    } else {
        unsafe { SetTimer(Some(HWND(ui.hwnd as *mut _)), TIMER_BOX, BOX_CHECK_MS, None) };
    }
    ui.popup.hide();
    log::write(format!("helper window open: {:?}, {} (PoE keeps the foreground)", m.screen(), if free { "free, mouse only" } else { "controller" }));
    ui.helper_model = Some(m);
    true
}

/// Top part of the game client the helper window never covers: PoE's menu bar with the lit tab (the panel check
/// rows end at 127/819 = 15.5% of the client height). `game` = the CLIENT rect (B75, `game_client`). SCREEN y,
/// None = no game window.
fn top_bar_limit(game: Option<Rect>) -> Option<i32> {
    game.map(|g| g.y + g.h * TOP_BAR_PCT / 100)
}

/// B75: the game's CLIENT rect (SCREEN px): what the panel check captures. The outer window rect has the title bar
/// and borders of a windowed game, so a bar limit from it sat 20-30 px too high. None = no window.
fn game_client(hwnd: isize) -> Option<Rect> {
    crate::capture::client_rect_screen(HWND(hwnd as *mut _))
}

/// Inventory grid right end as a part of the client height (detect.rs GRID: last line 155.5 + 12 x 42.5 = 665.5
/// of 819 px, + ~5.5 px the side samples reach past it).
// shortcut: copies detect.rs GRID numbers (private there); keep the two in step
const GRID_RIGHT: f32 = 671.0 / 819.0;

/// SCREEN x right of what the panel check reads of the grid, for the client `g`. A 16:9 UI centred on a wider
/// client is moved right by half the extra width (detect.rs grid_best tries both; this is the right one of the two).
fn grid_right(g: Rect) -> i32 {
    let extra = (g.w as f32 - g.h as f32 * 16.0 / 9.0).max(0.0) / 2.0;
    g.x + (extra + GRID_RIGHT * g.h as f32).ceil() as i32
}

/// B70/B75: where the R2/L2 menu window opens, for the game client `g`. place() puts the window right of this rect:
/// right of the game centre or of the inventory grid, whichever is further right. The rect starts at the client's
/// left edge, so with no room on the right the window never goes left over the grid (only left of the whole game,
/// or against the monitor's right edge). Narrow screens (4:3, 16:10: the grid ends past the centre) open it right
/// under the top bar, so a window too wide for the room right of the grid covers fewer grid rows.
fn menu_near(g: Rect) -> Rect {
    let (centre, grid) = (g.x + g.w / 2, grid_right(g));
    let y = if grid > centre { top_bar_limit(Some(g)).unwrap_or(g.y) } else { g.y + g.h / 3 };
    Rect::new(g.x, y, centre.max(grid) - g.x, 0)
}

/// `near` moved down to the top-bar limit (the window is placed right of `near`, at its y).
fn helper_near(near: Option<Rect>, limit: Option<i32>) -> Option<Rect> {
    match (near, limit) {
        (Some(n), Some(l)) if n.y < l => Some(Rect { y: l, ..n }),
        _ => near,
    }
}

/// Close the helper window (hide only) and leave nav mode.
fn close_helper(ui: &mut Ui, why: &str) {
    let _ = unsafe { KillTimer(Some(HWND(ui.hwnd as *mut _)), TIMER_BOX) };
    ui.box_checking = false;
    ui.pinned = false;
    ui.helper.close();
    crate::pad::set_nav_mode(false);
    ui.helper_model = None;
    ui.helper_free = false;
    ui.helper_jewel = false;
    log::write(format!("helper window closed: {why}"));
}

fn render_helper(ui: &mut Ui) {
    if let Some(m) = ui.helper_model.as_ref() {
        ui.helper.render(m, ui.tree.as_deref(), &mut ui.icons);
    }
}

/// Do what the helper model asked for.
fn helper_action(ui: &mut Ui, a: HelperAction) {
    match a {
        HelperAction::None => {}
        HelperAction::Redraw => render_helper(ui),
        HelperAction::Close => close_helper(ui, "closed by the user"),
        HelperAction::Search(job) => start_helper_job(ui, job),
        HelperAction::OpenTrade(url) => {
            // the browser takes the foreground, so poll_game closes the window ("no longer the foreground window")
            if trade_url_ok(&url) {
                log::write("helper: trade search opened in the browser");
                unsafe { ShellExecuteW(None, w!("open"), &HSTRING::from(url.as_str()), PCWSTR::null(), PCWSTR::null(), SW_SHOWNORMAL) };
            } else {
                log::write("helper: not a trade search link, not opened");
            }
        }
    }
}

/// Only official trade search links are ever opened.
fn trade_url_ok(url: &str) -> bool {
    url.starts_with(TRADE_URL_PREFIX) && !url.chars().any(char::is_whitespace)
}

/// One helper job on the worker (max 1 search per user action). Busy worker -> status text only.
fn start_helper_job(ui: &mut Ui, job: HelperJob) {
    let status = if ui.busy.swap(true, Ordering::SeqCst) {
        Some("still busy, try again in a moment")
    } else if ui.jobs.send(Job { game_hwnd: ui.game.unwrap_or(0), seq: 0, from_pad: false, kind: JobKind::Helper(job), pick: ui.league_pick.clone(), mask: Vec::new() }).is_err() {
        ui.busy.store(false, Ordering::SeqCst);
        Some("Internal error (see log)")
    } else {
        None
    };
    if let (Some(s), Some(m)) = (status, ui.helper_model.as_mut()) {
        // the job never ran: the model must not wait for an answer
        m.busy = false;
        m.pending = None;
        m.status = s.to_string();
    }
    render_helper(ui);
}

/// Helper window mouse message (WM_APP_HELPER_MOUSE).
fn on_helper_mouse(ui: &mut Ui, wp: usize, lp: isize) {
    if !ui.helper.is_open() {
        return;
    }
    let Some(ev) = ui.helper.mouse_event(wp, lp) else { return };
    let Some(m) = ui.helper_model.as_mut() else { return };
    let a = m.mouse(ev);
    if !matches!(ev, MouseEvent::Hover(_)) {
        log::write_limited(&NAV_LOG, 20, || format!("ui: helper mouse {ev:?} -> {a:?}"));
    }
    helper_action(ui, a);
}

/// Worker side of a box check: Some(item box on screen), None = capture not possible right now.
fn box_on_screen(game_hwnd: isize, capturer: &mut Option<Capturer>, mask: &[Rect]) -> Option<bool> {
    let mut frame = ensure(capturer, Capturer::new).ok()?.capture_monitor_of(game_hwnd).ok()?;
    detect::mask_screen_rects(&mut frame, mask);
    Some(detect::find_item_box(&frame).is_some())
}

/// Nav lines in the log (max 20 per second).
static NAV_LOG: std::sync::Mutex<log::Limit> = std::sync::Mutex::new(log::Limit::new());

/// One controller step in the rare window or the helper window.
fn on_nav(ui: &mut Ui, ev: NavEvent) {
    if ui.pinned {
        // pinned steps window: taps also reach PoE (market / fight), so only hold B does anything: close
        if ev == NavEvent::Close {
            if ui.rare.is_open() {
                close_rare(ui, "B held (steps)");
            } else {
                close_helper(ui, "B held (steps)");
            }
        }
        return;
    }
    if pad_helper(ui) {
        let Some(m) = ui.helper_model.as_mut() else { return };
        let a = m.apply(ev);
        log::write_limited(&NAV_LOG, 20, || format!("ui: helper nav {ev:?} -> {a:?}"));
        helper_action(ui, a);
        return;
    }
    let Some(m) = ui.model.as_mut().filter(|_| ui.rare.is_open()) else {
        log::write_limited(&NAV_LOG, 20, || format!("ui: nav {ev:?} ignored: rare window not open"));
        return;
    };
    let action = m.apply(ev);
    log::write_limited(&NAV_LOG, 20, || format!("ui: nav {ev:?} -> {action:?}"));
    match action {
        Action::None => {}
        Action::Redraw => ui.rare.render(m, &mut ui.icons),
        Action::Close => close_rare(ui, "B held"),
        a @ (Action::Search | Action::ToggleSort | Action::ChangeLeague) => {
            if a == Action::ToggleSort {
                ui.sort = m.sort;
                if let Err(e) = crate::config::save_sort(&ui.data_dir, ui.sort) {
                    log::write(format!("could not save the sort: {e}"));
                }
            }
            if a == Action::ChangeLeague {
                // used for every price from now on (the search below and the next presses)
                ui.league_pick = Some(m.league.clone());
                log::write(format!("league picked: {}", m.league));
                if let Err(e) = crate::config::save_league_pick(&ui.data_dir, &m.league) {
                    log::write(format!("could not save the league: {e}"));
                }
            }
            start_search(ui);
        }
    }
}

/// "Search again" on the worker (1 search + fetches). Busy worker -> status text only.
fn start_search(ui: &mut Ui) {
    let Some(m) = ui.model.as_mut() else { return };
    if ui.busy.swap(true, Ordering::SeqCst) {
        m.status = "still busy, try again in a moment".to_string();
    } else {
        let job = Job { game_hwnd: ui.game.unwrap_or(0), seq: 0, from_pad: false, kind: JobKind::Search(Box::new(m.clone())), pick: ui.league_pick.clone(), mask: Vec::new() };
        if ui.jobs.send(job).is_err() {
            ui.busy.store(false, Ordering::SeqCst);
            m.status = "Internal error (see log)".to_string();
        } else {
            m.searching = true;
            m.status = "searching...".to_string();
        }
    }
    ui.rare.render(m, &mut ui.icons);
}

/// Where "working..." goes: the last item box if it is on the game window, else near the game window's centre.
fn working_spot(last: Option<Rect>, game: Option<Rect>) -> Option<Rect> {
    let g = game?;
    match last {
        Some(l) if l.x >= g.x && l.x < g.right() && l.y >= g.y && l.y < g.bottom() => Some(l),
        _ => Some(Rect::new(g.x + g.w / 2, g.y + g.h / 3, 0, 0)),
    }
}

fn on_tray_cmd(hwnd: HWND, cmd: TrayCmd) {
    if cmd == TrayCmd::Quit {
        // B35: outside with_ui, so WM_DESTROY (sent at once) can borrow the UI and do its cleanup
        let _ = unsafe { DestroyWindow(hwnd) };
        return;
    }
    with_ui(|ui| match cmd {
        TrayCmd::Quit => {}
        TrayCmd::OpenLog => open_in_notepad(&log::log_path(&ui.data_dir)),
        TrayCmd::OpenConfig => {
            if !config_path(&ui.data_dir).exists() {
                let _ = ui.cfg.save(&ui.data_dir);
            }
            open_in_notepad(&config_path(&ui.data_dir));
        }
        TrayCmd::JewelFinder => on_tray_jewel_finder(ui),
        TrayCmd::SendF13In5s => {
            if ui.hotkey_on {
                hotkey::unregister(ui.hwnd);
                ui.hotkey_on = false;
            }
            ui.hotkey_paused_until = Some(Instant::now() + Duration::from_secs(7));
            hotkey::send_key_later(hotkey::VK_F13, Duration::from_secs(5));
            log::write("will send F13 in 5 s");
            tray::balloon(ui.hwnd, "F13 in 5 seconds", "Open the Steam key picker for your grip button now. F13 will be pressed in 5 seconds.");
        }
        TrayCmd::SaveLastCapture => {
            let on = !ui.save_captures.load(Ordering::SeqCst);
            ui.save_captures.store(on, Ordering::SeqCst);
            tray::set_save_capture_checked(on);
            ui.cfg.debug_save_captures = on;
            // re-read so a user edit made since start is kept; a file with a mistake is left alone
            if let Err(e) = Config::update_file_key(&ui.data_dir, "debug_save_captures", serde_json::Value::Bool(on)) {
                log::write(format!("could not save config: {e}"));
            }
            log::write(format!("save last capture: {}", if on { "on" } else { "off" }));
            if on {
                tray::balloon(ui.hwnd, "Save last capture: on", "Each key press now saves last-capture.png and last-capture.txt next to the log.");
            }
        }
    });
}

fn open_in_notepad(path: &Path) {
    let p = HSTRING::from(path.as_os_str());
    unsafe { ShellExecuteW(None, w!("open"), w!("notepad.exe"), &p, PCWSTR::null(), SW_SHOWNORMAL) };
}

/// Handle every worker answer waiting in the channel (WM_APP_DONE; also on the box timer, M1: an answer whose
/// WM_APP_DONE came while UI was borrowed would otherwise wait for the next one and keep `box_checking` set).
fn drain_done(ui: &mut Ui, hwnd: HWND) {
    // the box mark must count before the result (else a pad result would be dropped as quiet)
    take_box_mark(&mut ui.presses);
    while let Ok(d) = ui.done.try_recv() {
        // a search answer is not a press: straight into the open window (dropped if it closed)
        let d = match d.view {
            View::Listings(set) => {
                if let (true, Some(m)) = (ui.rare.is_open(), ui.model.as_mut()) {
                    m.set_listings(set);
                    ui.rare.render(m, &mut ui.icons);
                }
                continue;
            }
            // B69: an answer counts only for the check the open window uses (a late one of the other kind is ignored)
            View::BoxCheck(found) => {
                ui.box_checking = false;
                if ui_close_check(ui) == Some(CloseCheck::Box) && ui.box_watch.seen(found) {
                    if steps_shown(ui) {
                        pin(ui);
                    } else if ui.rare.is_open() {
                        close_rare(ui, "item box gone");
                    } else {
                        close_helper(ui, "item box gone");
                    }
                }
                continue;
            }
            View::PanelCheck(found) => {
                ui.box_checking = false;
                if ui_close_check(ui) == Some(CloseCheck::Panel) && ui.box_watch.seen(found) {
                    if steps_shown(ui) {
                        pin(ui);
                    } else {
                        close_helper(ui, "Inventory tab closed");
                    }
                }
                continue;
            }
            View::Menu(m, tree) => {
                on_menu_done(ui, m, tree);
                continue;
            }
            View::Helper(r, status) => {
                // into the open helper window (dropped if it closed)
                let a = match (ui.helper.is_open(), ui.helper_model.as_mut()) {
                    (true, Some(m)) => helper_answer(m, r, status),
                    _ => continue,
                };
                helper_action(ui, a);
                continue;
            }
            view => Done { view, ..d },
        };
        if !ui.presses.done(d.seq) {
            log::write("late result dropped (the user was told to try again)");
            continue;
        }
        let _ = unsafe { KillTimer(Some(hwnd), TIMER_SLOW) };
        if ui.presses.quiet() {
            log::write("pad press: no item box, nothing shown");
            ui.presses.cool_down(Instant::now());
            continue;
        }
        let secs = ui.cfg.popup_seconds;
        // no box found: put the message where "working..." was
        let near = d.near.or_else(|| working_spot(ui.last_near, ui.game.and_then(game::window_rect)));
        if d.near.is_some() {
            ui.last_near = d.near;
        }
        match d.view {
            View::Quick(v) => ui.popup.show(&v, &mut ui.icons, near, secs),
            View::Rare(m) => show_rare(ui, *m, near),
            View::Jewel(m, tree, quick) => show_jewel(ui, *m, tree, *quick, near),
            View::Listings(_) | View::BoxCheck(_) | View::PanelCheck(_) | View::Menu(..) | View::Helper(..) => {}
        }
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let tb = TASKBAR_CREATED.load(Ordering::Relaxed);
    if tb != 0 && msg == tb {
        // Explorer restarted: the old icon is gone
        tray::remove(hwnd.0 as isize);
        match tray::add(hwnd.0 as isize, TRAY_TIP) {
            Ok(()) => log::write("tray icon added again (Explorer restarted)"),
            Err(e) => log::write(format!("tray icon re-add failed: {e}")),
        }
        return LRESULT(0);
    }
    match msg {
        WM_TIMER if wp.0 == TIMER_POLL => {
            with_ui(|ui| {
                // a box mark that came while UI was borrowed
                if take_box_mark(&mut ui.presses) {
                    let near = working_spot(ui.last_near, ui.game.and_then(game::window_rect));
                    show_working(ui, near);
                }
                poll_game(ui);
            });
            LRESULT(0)
        }
        WM_TIMER if wp.0 == TIMER_SLOW => {
            with_ui(on_slow);
            LRESULT(0)
        }
        WM_TIMER if wp.0 == TIMER_BOX => {
            with_ui(|ui| {
                drain_done(ui, hwnd);
                on_box_timer(ui);
            });
            LRESULT(0)
        }
        WM_APP_NAV => {
            match NavEvent::from_code(wp.0) {
                // UI borrowed (tray menu open): the step is dropped, said once in the log
                Some(ev) if with_ui(|ui| on_nav(ui, ev)).is_none() => log::write(format!("ui: nav {ev:?} dropped: UI busy")),
                Some(_) => {}
                None => log::write(format!("ui: WM_APP_NAV with unknown code {}", wp.0)),
            }
            LRESULT(0)
        }
        WM_APP_ICON => {
            with_ui(|ui| {
                ui.popup.refresh(&mut ui.icons);
                if let (true, Some(m)) = (ui.rare.is_open(), ui.model.as_ref()) {
                    ui.rare.render(m, &mut ui.icons);
                }
                render_helper(ui);
            });
            LRESULT(0)
        }
        WM_APP_MENU => {
            if with_ui(on_menu).is_none() {
                log::write("menu hold dropped: UI busy");
            }
            LRESULT(0)
        }
        WM_APP_HELPER_MOUSE => {
            with_ui(|ui| on_helper_mouse(ui, wp.0, lp.0));
            LRESULT(0)
        }
        WM_HOTKEY if wp.0 as i32 == hotkey::HOTKEY_ID => {
            with_ui(|ui| on_trigger(ui, false));
            LRESULT(0)
        }
        WM_APP_PAD => {
            with_ui(|ui| on_trigger(ui, true));
            LRESULT(0)
        }
        WM_APP_BOX => {
            BOX_MARK.set(Some(wp.0 as u64));
            with_ui(|ui| {
                if take_box_mark(&mut ui.presses) {
                    let near = working_spot(ui.last_near, ui.game.and_then(game::window_rect));
                    show_working(ui, near);
                }
            });
            LRESULT(0)
        }
        WM_APP_DONE => {
            with_ui(|ui| drain_done(ui, hwnd));
            LRESULT(0)
        }
        tray::WM_TRAY => {
            let ev = (lp.0 & 0xFFFF) as u32;
            if ev == WM_RBUTTONUP || ev == WM_LBUTTONUP {
                // no UI borrow held here: the menu runs a nested message loop
                if let Some(cmd) = tray::show_menu(hwnd.0 as isize) {
                    on_tray_cmd(hwnd, cmd);
                }
            }
            LRESULT(0)
        }
        WM_DESTROY => {
            with_ui(|ui| {
                let _ = unsafe { KillTimer(Some(hwnd), TIMER_POLL) };
                let _ = unsafe { KillTimer(Some(hwnd), TIMER_SLOW) };
                let _ = unsafe { KillTimer(Some(hwnd), TIMER_BOX) };
                if ui.rare.is_open() {
                    ui.rare.close();
                    crate::pad::set_nav_mode(false);
                }
                if ui.helper.is_open() {
                    ui.helper.close();
                    crate::pad::set_nav_mode(false);
                }
                if ui.hotkey_on {
                    hotkey::unregister(ui.hwnd);
                }
                ui.popup.hide();
            });
            tray::remove(hwnd.0 as isize);
            log::write("quit");
            unsafe { PostQuitMessage(0) };
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
}

fn spawn_worker(
    jobs: Receiver<Job>,
    done: Sender<Done>,
    ui_hwnd: isize,
    mut cfg: Config,
    data_dir: PathBuf,
    busy: Arc<AtomicBool>,
    save_captures: Arc<AtomicBool>,
) {
    std::thread::spawn(move || {
        unsafe {
            if let Err(e) = windows::Win32::System::WinRT::RoInitialize(windows::Win32::System::WinRT::RO_INIT_MULTITHREADED) {
                log::write(format!("RoInitialize failed: {e}"));
            }
        }
        // a failure here is retried on the next press (steps())
        let mut capturer = match Capturer::new() {
            Ok(c) => Some(c),
            Err(e) => {
                log::write(format!("capture setup failed (will retry on the next press): {e}"));
                None
            }
        };
        // `league` = the auto-detected league (or the config override); `leagues.in_use` = what prices use
        let (mut league, mut league_ok) = pick_league(&crate::http::get, cfg.league.as_deref(), cfg.last_league.as_deref());
        log::write(format!("league: {league}{}", if league_ok { "" } else { " (detection failed; will retry)" }));
        if league_ok {
            remember_league(&mut cfg, &data_dir, &league);
        }
        let mut league_tried = Instant::now();
        let mut league_retry: Option<Receiver<(String, bool)>> = None;
        // shortcut: both lists are read once per start (live, else the saved copy); a restart picks up new leagues.
        // crash-6: read on their own thread, so a stalled network never holds up the first press
        let mut lists = Some(load_lists_async(crate::http::get, data_dir.clone()));
        let mut leagues = Leagues::default();
        let mut pricer = Pricer::new(&league);
        // v4: timeless data + tree, loaded on the first menu / jewel / helper job
        let mut jewels = Jewels::default();
        for job in jobs {
            if matches!(job.kind, JobKind::BoxCheck | JobKind::PanelCheck) {
                // B56: once a second while the rare / helper window is open: no league work, no log line, `busy` untouched
                let panel = matches!(job.kind, JobKind::PanelCheck);
                let found = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    if panel {
                        panel_on_screen(job.game_hwnd, &mut capturer, true, &job.mask)
                    } else {
                        box_on_screen(job.game_hwnd, &mut capturer, &job.mask)
                    }
                }))
                .ok()
                .flatten();
                let view = if panel { View::PanelCheck(found) } else { View::BoxCheck(found) };
                if done.send(Done { seq: 0, view, near: None }).is_err() {
                    break;
                }
                let _ = unsafe { PostMessageW(Some(HWND(ui_hwnd as *mut _)), WM_APP_DONE, WPARAM(0), LPARAM(0)) };
                continue;
            }
            let t = Instant::now();
            if let Some(rx) = &lists {
                match rx.try_recv() {
                    Ok((trade, ninja)) => {
                        log::write(match &trade {
                            Some(t) => format!("trade leagues: {}", t.join(", ")),
                            None => "trade league list not available (offline?)".to_string(),
                        });
                        (leagues.trade, leagues.ninja, lists) = (trade, ninja, None);
                    }
                    Err(std::sync::mpsc::TryRecvError::Disconnected) => lists = None,
                    Err(std::sync::mpsc::TryRecvError::Empty) => {} // not there yet: auto + Standard + pick meanwhile
                }
            }
            if !league_ok {
                // answer of an earlier retry (runs on its own thread so this press is not slowed down)
                if let Some(rx) = &league_retry {
                    match rx.try_recv() {
                        Ok((l, ok)) => {
                            league_retry = None;
                            if ok {
                                league_ok = true;
                                log::write(format!("league detected on retry: {l}"));
                                remember_league(&mut cfg, &data_dir, &l);
                                league = l; // leagues.apply below moves the pricer if it is the one in use
                            }
                        }
                        Err(std::sync::mpsc::TryRecvError::Disconnected) => league_retry = None,
                        Err(std::sync::mpsc::TryRecvError::Empty) => {}
                    }
                }
                if retry_due(league_ok, league_retry.is_some(), league_tried, t) {
                    league_tried = t;
                    let (tx, rx) = channel();
                    league_retry = Some(rx);
                    let (over, last) = (cfg.league.clone(), cfg.last_league.clone());
                    std::thread::spawn(move || {
                        let _ = tx.send(pick_league(&crate::http::get, over.as_deref(), last.as_deref()));
                    });
                }
            }
            if leagues.apply(&mut pricer, cfg.league.as_deref(), job.pick.as_deref(), &league) {
                log::write(format!("prices now use league {}{}", leagues.in_use, if leagues.ninja_ok { "" } else { " (poe.ninja has no prices for it)" }));
            }
            let list = leagues.list(cfg.league.as_deref(), job.pick.as_deref(), &league);
            let ninja_ok = leagues.ninja_ok;
            cfg.debug_save_captures = save_captures.load(Ordering::SeqCst);
            // a bug in one step must not kill the worker (busy would stay set and every press would be ignored)
            let (seq, from_pad) = (job.seq, job.from_pad);
            let on_box = move || {
                if from_pad {
                    let _ = unsafe { PostMessageW(Some(HWND(ui_hwnd as *mut _)), WM_APP_BOX, WPARAM(seq as usize), LPARAM(0)) };
                }
            };
            let run = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| match &job.kind {
                JobKind::Price { sort } => pipeline(job.game_hwnd, &mut capturer, &mut pricer, &mut jewels, &cfg, &data_dir, from_pad, *sort, ninja_ok, &job.mask, &on_box),
                JobKind::Search(m) => (View::Listings(pricing::rare_search(&mut pricer, m)), None),
                JobKind::Menu { check_panel } => menu_view(job.game_hwnd, &mut capturer, &mut jewels, *check_panel, &job.mask),
                JobKind::Helper(j) => {
                    let (r, status) = helper_job(j, &mut jewels, &mut pricer);
                    (View::Helper(r, status), None)
                }
                JobKind::BoxCheck | JobKind::PanelCheck => (View::BoxCheck(None), None), // handled at the top of the loop
            }));
            let (mut view, near) = run.unwrap_or_else(|_| (panic_view(&job.kind), None));
            tag_league(&mut view, &leagues.in_use, list);
            log::write(format!("{} done in {} ms ({}): {}", if seq == 0 { "search" } else { "press" }, t.elapsed().as_millis(), leagues.in_use, view_text(&view)));
            busy.store(false, Ordering::SeqCst);
            if done.send(Done { seq: job.seq, view, near }).is_err() {
                break;
            }
            unsafe {
                let _ = PostMessageW(Some(HWND(ui_hwnd as *mut _)), WM_APP_DONE, WPARAM(0), LPARAM(0));
            }
        }
    });
}

/// What a job that panicked answers. crash-1: a Search answer must be `Listings` (it goes into the open window and
/// clears "searching..."); a Quick view with seq 0 would be dropped as a late press result.
fn panic_view(kind: &JobKind) -> View {
    const INTERNAL: &str = "Internal error (see log)";
    match kind {
        JobKind::Price { .. } => View::Quick(QuickView::from_result(&PriceResult::message(TITLE, INTERNAL), Rarity::Unknown)),
        JobKind::Search(m) => View::Listings(ListingSet { sort: m.sort, note: Some(INTERNAL.into()), ..Default::default() }),
        JobKind::BoxCheck => View::BoxCheck(None),
        JobKind::PanelCheck => View::PanelCheck(None),
        JobKind::Menu { .. } => View::Menu(None, None),
        // the open window must get an answer (clears its busy flag)
        JobKind::Helper(j) => View::Helper(
            match j {
                HelperJob::PriceAnySeed { .. } => HelperResult::Price(JewelPrice { note: Some(INTERNAL.into()), ..Default::default() }),
                HelperJob::FindSeeds { .. } => HelperResult::Seeds(Vec::new()),
                HelperJob::PriceSeeds { .. } => HelperResult::SeedPrices(SeedPrices { note: Some(INTERNAL.into()), ..Default::default() }),
                HelperJob::ExplainSocket { info, .. } => {
                    HelperResult::Explain(Explain { title: format!("{} {}", info.jewel.name(), info.seed), lines: vec![INTERNAL.into()], info: Some(*info) })
                }
            },
            Some(INTERNAL.into()),
        ),
    }
}

/// v4 timeless data on the worker (rule 5: lazy, worker thread only).
#[derive(Default)]
struct Jewels {
    data: TimelessData,
    tree: Option<Arc<TreeData>>,
    loaded: bool,
    /// A data file could not be read (shown as DATA_MISSING, never a crash).
    missing: bool,
    /// Jewels whose table failed to load (B64: logged once each).
    failed: std::collections::HashSet<Jewel>,
}

impl Jewels {
    /// shortcut: tried once per run; a data folder fixed while the app runs needs a restart.
    fn load(&mut self) {
        self.load_from(&jewel::data_folder());
    }

    fn load_from(&mut self, dir: &Path) {
        if self.loaded {
            return;
        }
        self.loaded = true;
        // M-i: which folder is used (an installed app never reads the build machine's project folder)
        log::write(format!("timeless data folder: {}", dir.display()));
        match TimelessData::load(dir) {
            Ok(d) => self.data = d,
            Err(e) => {
                log::write(format!("timeless data: {e} ({})", dir.display()));
                self.missing = true;
            }
        }
        match TreeData::load(dir) {
            Ok(t) => self.tree = Some(Arc::new(t)),
            Err(e) => {
                log::write(format!("passive tree data: {e} ({})", dir.display()));
                self.missing = true;
            }
        }
    }

    /// B64: tree + `jewel`'s table ready for seed / socket work. None = missing or broken (logged once per jewel).
    fn ready(&mut self, jewel: Jewel) -> Option<Arc<TreeData>> {
        self.load();
        // shortcut: a broken table is not re-read / re-inflated on every job; fixing the file needs a restart
        if self.failed.contains(&jewel) {
            return None;
        }
        match (&self.tree, self.data.ensure(jewel)) {
            (Some(t), Ok(())) => Some(t.clone()),
            (_, Err(e)) => {
                if self.failed.insert(jewel) {
                    log::write(format!("timeless data: {}: {e}", jewel.name()));
                }
                None
            }
            (None, Ok(())) => None, // the tree failure was logged by load
        }
    }
}

/// Worker side of a menu hold: panel check (our windows masked, e.g. a free helper window), then the menu model.
fn menu_view(game_hwnd: isize, capturer: &mut Option<Capturer>, jewels: &mut Jewels, check_panel: bool, mask: &[Rect]) -> (View, Option<Rect>) {
    match check_panel.then(|| panel_on_screen(game_hwnd, capturer, false, mask)) {
        None | Some(Some(true)) => {}
        Some(found) => {
            log::write(format!("menu hold: {}, nothing shown", if found.is_none() { "capture failed" } else { "no open Inventory tab" }));
            return (View::Menu(None, None), None);
        }
    }
    jewels.load();
    (View::Menu(Some(Box::new(menu_model(jewels))), jewels.tree.clone()), None)
}

/// The helper menu for the loaded data (league is filled in by tag_league).
fn menu_model(jewels: &Jewels) -> HelperModel {
    let wants = jewel::search::catalogue(&jewels.data);
    let sockets = jewels.tree.as_ref().map(|t| t.socket_order()).unwrap_or_default();
    let mut m = HelperModel::new(wants, sockets, "");
    if jewels.missing {
        m.status = DATA_MISSING.into();
    }
    m
}

/// A press on a timeless jewel. `interactive_window` on: the Explain screen model (+ a short quick popup for when
/// the window cannot open). Off (B62): the old quick popup (`price`: poe.ninja unique price + trade rows) + one
/// keystone line.
fn jewel_press(info: &JewelInfo, jewels: &mut Jewels, interactive_window: bool, price: impl FnOnce() -> QuickView) -> View {
    if !interactive_window {
        let mut q = price();
        q.lines.push(keystone_line(info));
        return View::Quick(q);
    }
    jewel_view(info, jewels)
}

/// The Explain screen model for a held jewel; its sockets let the user pick one ("What it does near a socket", B59).
fn jewel_view(info: &JewelInfo, jewels: &mut Jewels) -> View {
    jewels.load();
    let tree = jewels.tree.clone();
    let mut e = jewel::explain::explain(info, &mut jewels.data, tree.as_deref(), None);
    if jewels.missing {
        e.lines.push(DATA_MISSING.into());
    }
    let quick = QuickView { title: e.title.clone(), rarity: Rarity::Unique, lines: vec![keystone_line(info)], ..Default::default() };
    let mut m = HelperModel::for_explain(e, "");
    m.sockets = tree.as_ref().map(|t| t.socket_order()).unwrap_or_default();
    View::Jewel(Box::new(m), tree, Box::new(quick))
}

/// One short line (fits the quick popup, B62): "Caspiro: keystone Supreme Ostentation".
fn keystone_line(info: &JewelInfo) -> String {
    let Some(c) = info.conqueror else { return "Name not read: keystone unknown".into() };
    match jewel::search::keystones().into_iter().find(|k| Conqueror::from_name(&k.conqueror) == Some(c)) {
        Some(k) => format!("{}: keystone {}", c.name(), k.keystone),
        None => format!("{}: keystone unknown", c.name()),
    }
}

/// One helper job (trade through the pricer's TradeClient: limiters, 429 locks all, never retried) + a status line
/// that goes over the model's own (B64: missing data must not read as "no seeds give these effects").
fn helper_job(job: &HelperJob, jewels: &mut Jewels, pricer: &mut Pricer) -> (HelperResult, Option<String>) {
    let missing = || Some(DATA_MISSING.to_string());
    match job {
        HelperJob::PriceAnySeed { jewel, conqueror } => (HelperResult::Price(jewel::trade_jewel::price_any_seed(&mut pricer.trade, *jewel, *conqueror)), None),
        HelperJob::FindSeeds { jewel, socket, wants } => match jewels.ready(*jewel) {
            Some(t) => (HelperResult::Seeds(jewel::search::best_seeds(&mut jewels.data, &t, *jewel, *socket, wants, jewel::trade_jewel::MAX_FILTERS)), None),
            None => (HelperResult::Seeds(Vec::new()), missing()),
        },
        HelperJob::PriceSeeds { jewel, conqueror, seeds } => (HelperResult::SeedPrices(jewel::trade_jewel::price_seeds(&mut pricer.trade, *jewel, *conqueror, seeds)), None),
        HelperJob::ExplainSocket { info, socket } => {
            // B59: what this jewel's seed does near the picked socket
            let ready = jewels.ready(info.jewel).is_some();
            // not ready: no socket, so explain does not try the broken table a second time
            let mut e = jewel::explain::explain(info, &mut jewels.data, jewels.tree.as_deref(), ready.then_some(*socket));
            if !ready {
                e.lines.retain(|l| !l.starts_with("Pick a socket")); // the status line says data is missing
            }
            (HelperResult::Explain(e), if ready { None } else { missing() })
        }
    }
}

/// A worker answer into the open helper model; the worker's status line wins when the model kept the answer.
fn helper_answer(m: &mut HelperModel, r: HelperResult, status: Option<String>) -> HelperAction {
    let a = m.set_result(r);
    if let (Some(s), HelperAction::Redraw) = (status, &a) {
        m.status = s;
    }
    a
}

/// (league to use, true = really detected or set by the user). false = both online sources failed: the saved
/// last league (or "Standard") is used and detection is tried again later.
fn pick_league(fetch: &dyn Fn(&str) -> crate::Result<String>, over: Option<&str>, last: Option<&str>) -> (String, bool) {
    let (l, fallback) = league::detect_league(fetch, over, last);
    (l, !fallback)
}

/// Both league lists (trade, poe.ninja), read on a new thread; the answer comes once on the returned channel.
fn load_lists_async(fetch: fn(&str) -> crate::Result<String>, dir: PathBuf) -> Receiver<(Option<Vec<String>>, Option<Vec<String>>)> {
    let (tx, rx) = channel();
    std::thread::spawn(move || {
        let trade = league::load_list(&fetch, league::TRADE_LEAGUES_URL, &dir, league::TRADE_LEAGUES_CACHE, league::trade_leagues);
        let ninja = league::load_list(&fetch, league::NINJA_LEAGUES_URL, &dir, league::NINJA_LEAGUES_CACHE, league::ninja_leagues);
        let _ = tx.send((trade, ninja));
    });
    rx
}

/// B36: new league, same trade client, so a 429 lockout and the learned rate limits are kept (they are per IP).
/// `ninja_ok` false (poe.ninja does not track `league`): the poe.ninja cache points at NINJA_IDS_LEAGUE, used only
/// for trade ids of bulk items (pricing::price_quick_in shows no poe.ninja price then).
fn switch_league(pricer: &mut Pricer, league: &str, ninja_ok: bool) {
    pricer.ninja = crate::ninja::NinjaCache::new(if ninja_ok { league } else { NINJA_IDS_LEAGUE }, Box::new(crate::http::get));
    // the trade client's 30 s search reuse is keyed on league + query (B47), so it never answers for the old league
    pricer.trade.league = league.to_string();
}

/// A league poe.ninja tracks; its trade ids are the same in every league.
const NINJA_IDS_LEAGUE: &str = "Standard";

/// Which league the worker prices in (league.rs has the rules: config override > picked > auto).
#[derive(Default)]
struct Leagues {
    /// Trade league list (pc, no SSF); None = not available (offline, no saved copy).
    trade: Option<Vec<String>>,
    /// poe.ninja league list; None = not available.
    ninja: Option<Vec<String>>,
    /// League the pricer uses now ("" before the first job).
    in_use: String,
    /// poe.ninja has prices for `in_use`.
    ninja_ok: bool,
}

impl Leagues {
    fn list(&self, over: Option<&str>, pick: Option<&str>, auto: &str) -> Vec<String> {
        league::league_list(self.trade.as_deref(), over, pick, auto)
    }

    /// Point the pricer at the league to use now (rebuilds the poe.ninja cache, keeps the trade client). True = changed.
    fn apply(&mut self, pricer: &mut Pricer, over: Option<&str>, pick: Option<&str>, auto: &str) -> bool {
        let want = league::choose_league(over, pick, &self.list(over, pick, auto), auto);
        let ninja_ok = league::ninja_tracks(&want, self.ninja.as_deref());
        // the poe.ninja list can arrive after the first job (crash-6) and change ninja_ok for the same league
        if want == self.in_use && ninja_ok == self.ninja_ok {
            return false;
        }
        self.ninja_ok = ninja_ok;
        switch_league(pricer, &want, self.ninja_ok);
        self.in_use = want;
        true
    }
}

/// The league (title bar) on every view, and the league list for the rare window's League button.
fn tag_league(view: &mut View, in_use: &str, list: Vec<String>) {
    match view {
        View::Quick(q) => q.league = in_use.to_string(),
        View::Rare(m) => {
            m.league = in_use.to_string();
            m.leagues = list;
        }
        View::Menu(Some(m), _) => m.league = in_use.to_string(),
        View::Jewel(m, _, q) => {
            m.league = in_use.to_string();
            q.league = in_use.to_string();
        }
        View::Listings(_) | View::BoxCheck(_) | View::Menu(None, _) | View::Helper(..) | View::PanelCheck(_) => {}
    }
}

/// A failed detection is retried on a press, at most every LEAGUE_RETRY, one try at a time.
fn retry_due(league_ok: bool, in_flight: bool, last_try: Instant, now: Instant) -> bool {
    !league_ok && !in_flight && now.saturating_duration_since(last_try) >= LEAGUE_RETRY
}

/// Save an auto-detected league to state.json (never into the user's config.json).
fn remember_league(cfg: &mut Config, data_dir: &Path, league: &str) {
    // B37: a blank override is no override
    if cfg.league.as_deref().is_some_and(|l| !l.trim().is_empty()) || cfg.last_league.as_deref() == Some(league) {
        return;
    }
    cfg.last_league = Some(league.to_string());
    if let Err(e) = crate::config::save_last_league(data_dir, league) {
        log::write(format!("could not save last league: {e}"));
    }
}

/// `slot` or, if it is empty, a new value from `make` (kept for next time). Lets a failed setup be retried.
fn ensure<T>(slot: &mut Option<T>, make: impl FnOnce() -> crate::Result<T>) -> crate::Result<&mut T> {
    if slot.is_none() {
        *slot = Some(make()?);
    }
    Ok(slot.as_mut().expect("just set"))
}

/// v1 entry kept for tools/tests: capture -> detect -> OCR -> parse -> v1 price text. Never panics.
pub fn run_pipeline(game_hwnd: isize, capturer: &mut Option<Capturer>, pricer: &mut Pricer, cfg: &Config, data_dir: &Path) -> (PriceResult, Option<Rect>) {
    let _ = (cfg, data_dir);
    let (item, near) = steps(game_hwnd, capturer, &mut Shot::default(), &[], &|| {});
    (item.map_or_else(|msg| msg, |i| pricing::price(&i, pricer)), near)
}

/// Rares go to the rare window when the config says so; everything else to the quick popup.
/// integration-3: no usable controller (`pad_ready` false) -> the quick popup path (cheapest first, no
/// "could not open the price window" line: nothing was tried).
fn wants_rare_window(item: &ParsedItem, cfg: &Config, pad_ready: bool) -> bool {
    cfg.interactive_window && pad_ready && pricing::route(item) == pricing::Route::Trade
}

/// One line for the log (no seller data exists in any view).
fn view_text(v: &View) -> String {
    match v {
        View::Quick(q) => format!("{} | {}", q.title, q.text_lines().join(" | ")),
        View::Rare(m) => format!("{} | rare window, {} rows, {} listed {}", m.title, m.rows.len(), m.listings.total, m.status),
        View::Listings(s) => format!("{} rows of {} listed {}", s.rows.len(), s.total, s.note.as_deref().unwrap_or("")),
        View::BoxCheck(f) => format!("box check: {f:?}"),
        View::PanelCheck(f) => format!("panel check: {f:?}"),
        View::Menu(Some(m), _) => format!("helper menu, {} wants, {} sockets {}", m.wants.len(), m.sockets.len(), m.status),
        View::Menu(None, _) => "helper menu: no panel".to_string(),
        View::Jewel(m, _, _) => format!("timeless jewel: {}", m.explain.as_ref().map_or("", |e| e.title.as_str())),
        View::Helper(r, status) => {
            let s = status.as_deref().unwrap_or("");
            match r {
                HelperResult::Price(p) => format!("jewel price: {} rows of {} listed {} {s}", p.rows.len(), p.total, p.note.as_deref().unwrap_or("")),
                HelperResult::Seeds(h) => format!("best seeds: {} {s}", h.len()),
                HelperResult::SeedPrices(p) => format!(
                    "seed prices: {} found, {} seeds searched, {} fetched of {} {} {s}",
                    p.cheapest.len(),
                    p.searched,
                    p.fetched,
                    p.total,
                    p.note.as_deref().unwrap_or("")
                ),
                HelperResult::Explain(e) => format!("explain near a socket: {} ({} lines) {s}", e.title, e.lines.len()),
            }
        }
    }
}

/// Where a parsed press goes. Timeless jewels first (they are Uniques, which would go to the quick popup).
#[derive(Debug, PartialEq)]
enum Arm {
    Jewel(JewelInfo),
    Rare,
    Quick,
}

fn arm_for(item: &ParsedItem, cfg: &Config, pad_ready: bool) -> Arm {
    if let Some(info) = jewel::explain::read_jewel(item) {
        Arm::Jewel(info)
    } else if wants_rare_window(item, cfg, pad_ready) {
        Arm::Rare
    } else {
        Arm::Quick
    }
}

/// Save the capture of this press? Not for a pad press without an item box.
fn keep_shot(from_pad: bool, boxed: bool) -> bool {
    !from_pad || boxed
}

/// What "Save last capture" writes.
#[derive(Default)]
struct Shot {
    image: Option<Frame>,
    text: String,
}

/// `on_box` runs once an item box is found (before OCR and the price lookup).
/// A pad press without an item box saves no capture (it would overwrite the one the user wants to keep).
#[allow(clippy::too_many_arguments)]
fn pipeline(
    game_hwnd: isize,
    capturer: &mut Option<Capturer>,
    pricer: &mut Pricer,
    jewels: &mut Jewels,
    cfg: &Config,
    data_dir: &Path,
    from_pad: bool,
    sort: Sort,
    ninja_ok: bool,
    mask: &[Rect],
    on_box: &dyn Fn(),
) -> (View, Option<Rect>) {
    let mut shot = Shot::default();
    let boxed = std::cell::Cell::new(false);
    let mark = || {
        boxed.set(true);
        on_box();
    };
    let (item, near) = steps(game_hwnd, capturer, &mut shot, mask, &mark);
    let view = match item {
        Err(msg) => View::Quick(QuickView::from_result(&msg, Rarity::Unknown)),
        Ok(item) => match arm_for(&item, cfg, crate::pad::pad_ready()) {
            Arm::Jewel(info) => jewel_press(&info, jewels, cfg.interactive_window, || pricing::price_quick_in(&item, pricer, ninja_ok)),
            Arm::Rare => View::Rare(Box::new(pricing::price_rare_start(&item, pricer, sort))),
            Arm::Quick => View::Quick(pricing::price_quick_in(&item, pricer, ninja_ok)),
        },
    };
    if cfg.debug_save_captures && keep_shot(from_pad, boxed.get()) {
        shot.text.push_str(&format!("result: {}\n", view_text(&view)));
        save_shot(&shot, data_dir);
    }
    (view, near)
}

/// Popup lines for a failed step: short text first, the error (cut) under it. Full details go to the log.
fn fail(what: &str, e: &AppError) -> PriceResult {
    log::write(format!("{what}: {e}"));
    let detail: String = e.to_string().chars().take(60).collect();
    PriceResult { title: TITLE.into(), lines: vec![what.into(), detail], ..Default::default() }
}

/// capture -> detect -> OCR -> parse. Err = the message to show instead of a price.
fn steps(game_hwnd: isize, capturer: &mut Option<Capturer>, shot: &mut Shot, mask: &[Rect], on_box: &dyn Fn()) -> (std::result::Result<ParsedItem, PriceResult>, Option<Rect>) {
    // setup failed at start (GPU driver not ready, ...): try again now
    let cap = match ensure(capturer, Capturer::new) {
        Ok(c) => c,
        Err(e) => return (Err(fail("Screen capture not available", &e)), None),
    };
    let mut frame = match cap.capture_monitor_of(game_hwnd) {
        Ok(f) => f,
        Err(e) => return (Err(fail("Screen capture failed", &e)), None),
    };
    // B57: our own windows (rare window, popups) look like item boxes
    detect::mask_screen_rects(&mut frame, mask);
    shot.text.push_str(&format!("frame: {}x{} at ({}, {})\n", frame.width, frame.height, frame.screen_x, frame.screen_y));
    let Some(item_box) = detect::find_item_box(&frame) else {
        log::write(format!("press: no item box found (frame {}x{})", frame.width, frame.height));
        shot.text.push_str("item box: none\n");
        shot.image = Some(frame);
        return (Err(PriceResult::message(TITLE, NO_BOX)), None);
    };
    on_box();
    let p = item_box.plate;
    log::write(format!("press: item box found, rarity hint {:?}, plate {}x{} at ({}, {}), body {}x{}", item_box.rarity_hint, p.w, p.h, p.x, p.y, item_box.body.w, item_box.body.h));
    shot.text.push_str(&describe_box(&item_box));
    let m = (p.w / 20).max(4);
    let bottom = item_box.body.bottom().max(p.bottom());
    shot.image = Some(frame.crop(&Rect::new(p.x - m, p.y - m, p.w + 2 * m, bottom - p.y + 2 * m)));
    let near = Some(p.offset(frame.screen_x, frame.screen_y));
    let rows = match ocr::read_box(&frame, &item_box) {
        Ok(r) if !r.is_empty() => r,
        Ok(_) => return (Err(PriceResult::message(TITLE, "Could not read item")), near),
        Err(e) => return (Err(fail("Could not read item", &e)), near),
    };
    shot.text.push_str(&describe_rows(&rows));
    let item = parse::parse_rows(&rows, &item_box, item_box.rarity_hint);
    log::write(format!(
        "press: {} ocr rows, parsed rarity {:?} class {:?} gem level {:?}, route {:?}",
        rows.len(),
        item.rarity,
        item.item_class,
        item.gem_level,
        pricing::route(&item)
    ));
    shot.text.push_str(&describe_item(&item));
    (Ok(item), near)
}

fn describe_box(b: &ItemBox) -> String {
    format!("item box: plate {:?} body {:?} hint {:?} separators {:?}\n", b.plate, b.body, b.rarity_hint, b.separators_y)
}

fn describe_rows(rows: &[OcrRow]) -> String {
    let mut s = format!("ocr rows ({}):\n", rows.len());
    for r in rows {
        s.push_str(&format!("  [{}, {}, {}x{}] {}\n", r.rect.x, r.rect.y, r.rect.w, r.rect.h, r.text));
    }
    s
}

fn describe_item(i: &ParsedItem) -> String {
    format!(
        "parsed: {:?} name={:?} base={:?} class={:?} q={:?} ilvl={:?} gem={:?} corrupted={} links={:?} stack={:?}\n  implicits={:?}\n  explicits={:?}\n",
        i.rarity, i.name, i.base_type, i.item_class, i.quality, i.item_level, i.gem_level, i.corrupted, i.links, i.stack_size, i.implicits, i.explicits
    )
}

/// Overwrites `<data dir>/last-capture.png` + `last-capture.txt` (only the last press is kept, so the folder
/// never fills up).
fn save_shot(shot: &Shot, dir: &Path) {
    let _ = std::fs::create_dir_all(dir);
    if let Err(e) = std::fs::write(dir.join("last-capture.txt"), &shot.text) {
        log::write(format!("could not save last-capture.txt: {e}"));
    }
    let Some(frame) = shot.image.as_ref().filter(|f| f.width > 0 && f.height > 0) else { return };
    let mut rgba = frame.bgra.clone();
    for p in rgba.chunks_exact_mut(4) {
        p.swap(0, 2);
        p[3] = 255;
    }
    if let Err(e) = image::save_buffer(dir.join("last-capture.png"), &rgba, frame.width, frame.height, image::ExtendedColorType::Rgba8) {
        log::write(format!("could not save last-capture.png: {e}"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn working_spot_uses_last_box_on_the_game_window() {
        let g = Some(Rect::new(-2560, 0, 2560, 1440));
        assert_eq!(working_spot(Some(Rect::new(-2000, 300, 400, 60)), g), Some(Rect::new(-2000, 300, 400, 60)));
        // last box on another monitor -> near the game centre
        assert_eq!(working_spot(Some(Rect::new(100, 300, 400, 60)), g), Some(Rect::new(-1280, 480, 0, 0)));
        assert_eq!(working_spot(None, g), Some(Rect::new(-1280, 480, 0, 0)));
        assert_eq!(working_spot(None, None), None);
    }

    // B10: the key is only taken while PoE1 is the foreground window
    #[test]
    fn hotkey_only_while_poe_in_front() {
        assert!(want_hotkey(Some(5), true, false));
        assert!(!want_hotkey(Some(5), false, false), "PoE in the background must not keep the key");
        assert!(!want_hotkey(Some(5), true, true), "Send F13 pause");
        assert!(!want_hotkey(None, true, false));
    }

    // B18: failed detection is noticed, falls back to the saved league, and is retried at most every 5 min
    #[test]
    fn league_fallback_and_retry() {
        let down = |_: &str| -> crate::Result<String> { Err(AppError::Other("offline".into())) };
        assert_eq!(pick_league(&down, None, None), ("Standard".to_string(), false));
        assert_eq!(pick_league(&down, None, Some("Covens")), ("Covens".to_string(), false));
        assert_eq!(pick_league(&down, Some("Hardcore Covens"), None), ("Hardcore Covens".to_string(), true));
        assert_eq!(pick_league(&down, Some("Standard"), Some("Covens")), ("Standard".to_string(), true));
        let up = |u: &str| -> crate::Result<String> {
            if u == league::GGG_LEAGUES_URL { Ok(r#"[{"id":"Covens","category":{"current":true},"rules":[]}]"#.into()) } else { Err(AppError::Other("x".into())) }
        };
        assert_eq!(pick_league(&up, None, Some("Old")), ("Covens".to_string(), true));

        let t0 = Instant::now();
        assert!(!retry_due(false, false, t0, t0 + Duration::from_secs(60)));
        assert!(retry_due(false, false, t0, t0 + LEAGUE_RETRY));
        assert!(!retry_due(false, true, t0, t0 + LEAGUE_RETRY), "one try at a time");
        assert!(!retry_due(true, false, t0, t0 + LEAGUE_RETRY * 10), "detected: no more tries");
    }

    #[test]
    fn remember_league_writes_state_only() {
        let dir = std::env::temp_dir().join(format!("poepc-league-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(config_path(&dir), "{ broken").unwrap();
        let mut cfg = Config::default();
        remember_league(&mut cfg, &dir, "Covens");
        assert_eq!(cfg.last_league.as_deref(), Some("Covens"));
        assert_eq!(crate::config::load_last_league(&dir).as_deref(), Some("Covens"));
        assert_eq!(std::fs::read_to_string(config_path(&dir)).unwrap(), "{ broken");
        // user override: nothing saved
        let mut over = Config { league: Some("X".into()), ..Config::default() };
        remember_league(&mut over, &dir, "Y");
        assert_eq!(crate::config::load_last_league(&dir).as_deref(), Some("Covens"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    // B33: a real "Standard" answer from GGG counts as detected (no endless retry, no last_league swap)
    #[test]
    fn detected_standard_is_ok() {
        let std_up = |u: &str| -> crate::Result<String> {
            if u == league::GGG_LEAGUES_URL { Ok(r#"[{"id":"Standard","category":{"current":true},"rules":[]}]"#.into()) } else { Err(AppError::Other("x".into())) }
        };
        assert_eq!(pick_league(&std_up, None, Some("Covens")), ("Standard".to_string(), true));
    }

    // B37: a blank league override does not stop the detected league being saved
    #[test]
    fn blank_override_still_remembers() {
        let dir = std::env::temp_dir().join(format!("poepc-blank-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut cfg = Config { league: Some("  ".into()), ..Config::default() };
        remember_league(&mut cfg, &dir, "Covens");
        assert_eq!(crate::config::load_last_league(&dir).as_deref(), Some("Covens"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    // B36: a league change keeps the trade client (its rate-limit state) and moves both sources to the new league
    #[test]
    fn switch_league_keeps_trade_client() {
        let mut p = Pricer::new("Standard");
        switch_league(&mut p, "Covens", true);
        assert_eq!((p.ninja.league.as_str(), p.trade.league.as_str()), ("Covens", "Covens"));
        switch_league(&mut p, "Ruthless Covens", false);
        assert_eq!((p.ninja.league.as_str(), p.trade.league.as_str()), (NINJA_IDS_LEAGUE, "Ruthless Covens"));
    }

    // league picker: override > pick (while it exists) > auto; each change rebuilds the pricer once
    #[test]
    fn leagues_apply_order() {
        let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        let mut l = Leagues { trade: Some(s(&["Covens", "Ruthless Covens", "Standard"])), ninja: Some(s(&["Covens", "Standard"])), ..Leagues::default() };
        let mut p = Pricer::new("Covens");
        assert!(l.apply(&mut p, None, None, "Covens"), "first job sets it");
        assert!(!l.apply(&mut p, None, None, "Covens"), "no change, no rebuild");
        assert_eq!((l.in_use.as_str(), l.ninja_ok, p.ninja.league.as_str()), ("Covens", true, "Covens"));
        assert!(l.apply(&mut p, None, Some("Ruthless Covens"), "Covens"));
        assert_eq!((l.ninja_ok, p.ninja.league.as_str(), p.trade.league.as_str()), (false, NINJA_IDS_LEAGUE, "Ruthless Covens"));
        assert!(l.apply(&mut p, None, Some("Gone League"), "Covens"), "pick no longer listed -> auto");
        assert_eq!((l.in_use.as_str(), l.ninja_ok), ("Covens", true));
        assert!(l.apply(&mut p, Some("Hardcore Covens"), Some("Standard"), "Covens"), "config override wins");
        assert_eq!(p.trade.league, "Hardcore Covens");
        assert_eq!(l.list(Some("Hardcore Covens"), Some("Standard"), "Covens"), s(&["Hardcore Covens"]));

        let mut v = View::Rare(Box::default());
        tag_league(&mut v, "Covens", s(&["Covens", "Standard"]));
        let View::Rare(m) = v else { panic!() };
        assert_eq!((m.league.as_str(), m.leagues.len()), ("Covens", 2));
        let mut q = View::Quick(QuickView::default());
        tag_league(&mut q, "Standard", vec![]);
        let View::Quick(q) = q else { panic!() };
        assert_eq!(q.league, "Standard");
    }

    // B19: a failed setup is tried again next time instead of staying None for the whole run
    #[test]
    fn ensure_retries_failed_setup() {
        let mut slot: Option<u32> = None;
        assert!(ensure(&mut slot, || Err(AppError::Capture("no gpu".into()))).is_err());
        assert_eq!(slot, None);
        assert_eq!(*ensure(&mut slot, || Ok(7)).unwrap(), 7);
        assert_eq!(*ensure(&mut slot, || panic!("not called when already set")).unwrap(), 7);
    }

    // B20: after the time cap the "slow" message shows once and the late result is dropped; the next press works
    #[test]
    fn press_time_cap() {
        let mut p = Presses::default();
        let a = p.start(false);
        assert!(p.timed_out(), "cap hit -> show slow message");
        assert!(!p.timed_out());
        assert!(!p.done(a), "late result dropped");
        let b = p.start(true);
        assert!(p.pad);
        assert!(p.done(b));
        assert!(!p.timed_out(), "result came first -> no slow message");
        assert_ne!(a, b);
    }

    // B41: a pad press shows nothing (result, capture error, slow message) until its item box was found;
    // the keyboard key always shows
    #[test]
    fn pad_press_quiet_without_box() {
        let mut p = Presses::default();
        let a = p.start(true);
        assert!(p.quiet(), "pad press, no box yet");
        assert!(!p.timed_out(), "no slow message for a pad press without a box");
        assert!(!p.done(a));

        let b = p.start(true);
        assert!(!p.box_found(a), "box of an old press does not count");
        assert!(p.quiet());
        assert!(p.box_found(b));
        assert!(!p.quiet(), "box found: normal behaviour");
        assert!(p.timed_out(), "box found: the slow message shows");

        let c = p.start(true);
        assert!(p.done(c));
        assert!(p.quiet(), "result without a box (no box / capture failed): nothing shown");

        let d = p.start(false);
        assert!(!p.quiet(), "keyboard key always shows");
        assert!(p.done(d));
        p.start(true);
        p.start(false);
        assert!(p.timed_out(), "a new key press is not quiet because an old pad press was");
        // debug capture: not saved for a pad press without a box
        assert!(!keep_shot(true, false));
        assert!(keep_shot(true, true) && keep_shot(false, false));
    }

    // C3: a key press while another press runs is never silent: busy text after the time cap, or while a quiet
    // pad press (no box yet, nothing on screen) runs; a key press during a shown press ("working...") needs none
    #[test]
    fn key_while_busy_is_never_silent() {
        let mut p = Presses::default();
        let a = p.start(true);
        assert!(p.key_busy_text(), "quiet pad press running: show the busy text");
        assert!(p.box_found(a));
        assert!(!p.key_busy_text(), "pad press with a box shows \"working...\" already");
        p.start(false);
        assert!(!p.key_busy_text(), "key press shows \"working...\" already");
        assert!(p.timed_out());
        assert!(p.key_busy_text(), "after the time cap: the slow lookup still runs");
    }

    // C4: a box mark that arrives while the UI is borrowed is kept and applied on the next UI turn
    #[test]
    fn box_mark_survives_a_busy_ui() {
        let mut p = Presses::default();
        let a = p.start(true);
        BOX_MARK.set(Some(a));
        // UI borrowed now: nothing applies the mark; later handlers do
        assert!(take_box_mark(&mut p));
        assert!(!p.quiet(), "the pad result is shown");
        assert!(!take_box_mark(&mut p), "used once");
        BOX_MARK.set(Some(a + 7));
        assert!(!take_box_mark(&mut p), "a mark for another press does nothing");
    }

    // B46: after a pad press with no item box, pad holds are ignored for 3 s; a press with a box sets no pause
    #[test]
    fn pad_cooldown_after_no_box() {
        let t0 = Instant::now();
        let mut p = Presses::default();
        assert!(!p.pad_cooling(t0));
        p.cool_down(t0);
        assert!(p.pad_cooling(t0 + Duration::from_millis(2900)));
        assert!(!p.pad_cooling(t0 + PAD_COOLDOWN));
        assert_eq!(PAD_COOLDOWN, Duration::from_secs(3));
    }

    // crash-1: a panicking Search job answers Listings with a note (clears "searching..."), a press a Quick view
    #[test]
    fn v2r1_panic_answer_matches_the_job() {
        let m = RareModel { sort: Sort::Newest, searching: true, ..RareModel::default() };
        let View::Listings(set) = panic_view(&JobKind::Search(Box::new(m.clone()))) else { panic!("search -> Listings") };
        assert_eq!((set.note.as_deref(), set.sort), (Some("Internal error (see log)"), Sort::Newest));
        let mut m = m;
        m.set_listings(set);
        assert!(!m.searching && m.status.contains("Internal error"), "window leaves searching...");
        assert!(matches!(panic_view(&JobKind::Price { sort: Sort::Cheapest }), View::Quick(_)));
    }

    // crash-6: the league lists never block the worker; they arrive later on the channel
    #[test]
    fn v2r1_league_lists_load_off_the_worker_path() {
        const TRADE_LIST: &str = r#"{"result":[{"id":"Covens","realm":"pc"},{"id":"Standard","realm":"pc"}]}"#;
        fn slow(u: &str) -> crate::Result<String> {
            std::thread::sleep(Duration::from_millis(700));
            if u == league::TRADE_LEAGUES_URL {
                Ok(TRADE_LIST.into())
            } else {
                Err(AppError::Network("down".into()))
            }
        }
        let dir = std::env::temp_dir().join(format!("poepc-lists-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let t = Instant::now();
        let rx = load_lists_async(slow, dir.clone());
        assert!(t.elapsed() < Duration::from_millis(300), "returns at once");
        assert!(rx.try_recv().is_err(), "not there yet");
        let (trade, ninja) = rx.recv_timeout(Duration::from_secs(10)).expect("lists arrive");
        assert!(trade.is_some_and(|t| t.iter().any(|l| l == "Covens")));
        assert!(ninja.is_none(), "poe.ninja down, no saved copy");
        let _ = std::fs::remove_dir_all(&dir);

        // a poe.ninja list that arrives later re-applies the same league when it changes ninja_ok
        let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        let mut l = Leagues::default();
        let mut p = Pricer::new("Covens");
        assert!(l.apply(&mut p, None, None, "Covens"));
        assert!(l.ninja_ok, "no ninja list yet: assumed tracked");
        l.ninja = Some(s(&["Standard"]));
        assert!(l.apply(&mut p, None, None, "Covens"), "list says poe.ninja has no Covens");
        assert_eq!((l.ninja_ok, p.ninja.league.as_str()), (false, NINJA_IDS_LEAGUE));
        assert!(!l.apply(&mut p, None, None, "Covens"), "no change, no rebuild");
    }

    // integration-3 / spec-3: no controller -> quick path and no "could not open the price window" line
    #[test]
    fn v2r1_no_pad_means_quick_popup_without_controller_line() {
        let rare = ParsedItem { rarity: Rarity::Rare, base_type: "TWO-STONE RING".into(), name: "DOOM LOOP".into(), ..Default::default() };
        let cfg = Config::default();
        assert!(cfg.interactive_window);
        assert!(pricing::route(&rare) == pricing::Route::Trade);
        assert!(wants_rare_window(&rare, &cfg, true));
        assert!(!wants_rare_window(&rare, &cfg, false), "no pad: quick path (cheapest), not the window sort");
        assert_eq!(not_opened_line(false), None, "nothing tried: no controller line");
        assert_eq!(not_opened_line(true), Some(NO_WINDOW), "open failed: the line shows");
    }

    // B56: two misses in a row close the window; a hit resets; a capture error neither counts nor resets
    #[test]
    fn b56_box_watch_closes_after_two_misses() {
        let mut w = BoxWatch::default();
        assert!(!w.seen(Some(true)));
        assert!(!w.seen(Some(false)), "one miss: stays open");
        assert!(!w.seen(Some(true)), "hit resets");
        assert!(!w.seen(Some(false)));
        assert!(!w.seen(None), "capture error: no count");
        assert!(w.seen(Some(false)), "second miss in a row (error in between ignored): close");
        let mut w = BoxWatch::default();
        assert!(!w.seen(None) && !w.seen(None) && !w.seen(None), "errors alone never close");
        assert!(matches!(panic_view(&JobKind::BoxCheck), View::BoxCheck(None)));
    }

    /// Elegant Hubris tooltip as parse.rs gives it (recon/jewel/app/APP.md section 4), seed line as OCR reads it.
    fn hubris(seed_line: &str) -> ParsedItem {
        let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        let explicits = s(&[seed_line, "PASSIVES IN RADIUS ARE CONQUERED BY THE ETERNAL EMPIRE", "HISTORIC"]);
        let mut raw = s(&["ELEGANT HUBRIS", "TIMELESS JEWEL", "LIMITED TO: 1 HISTORIC", "RADIUS: LARGE"]);
        raw.extend(explicits.iter().cloned());
        ParsedItem {
            rarity: Rarity::Unique,
            name: "ELEGANT HUBRIS".into(),
            base_type: "TIMELESS JEWEL".into(),
            properties: s(&["LIMITED TO: 1 HISTORIC", "RADIUS: LARGE"]),
            explicits,
            flavour: s(&["THEY BELIEVED THEMSELVES BETTER THAN THE PAST, BUT THAT", "CONFIDENCE BROUGHT ABOUT NIGHTMARE."]),
            raw_rows: raw,
            ..Default::default()
        }
    }

    // v4: hold B / the key on a timeless jewel goes to the Explain view, before the quick (unique) and rare arms
    #[test]
    fn v4_timeless_jewel_routes_to_explain() {
        let cfg = Config::default();
        let want = Arm::Jewel(JewelInfo { jewel: jewel::Jewel::ElegantHubris, seed: 134460, conqueror: Some(jewel::Conqueror::Caspiro) });
        assert_eq!(arm_for(&hubris("COMMISSIONED 134460 COINS TO COMMEMORATE CASPIRO"), &cfg, true), want);
        assert_eq!(arm_for(&hubris("COMMISSIONED 134.460 COINS TO COMMEMORATE CASPIRO"), &cfg, false), want, "grouped seed, no pad: still explained");
        // not a timeless jewel: unchanged routes
        let tabula = ParsedItem { rarity: Rarity::Unique, name: "TABULA RASA".into(), base_type: "SIMPLE ROBE".into(), ..Default::default() };
        assert_eq!(arm_for(&tabula, &cfg, true), Arm::Quick);
        let rare = ParsedItem { rarity: Rarity::Rare, base_type: "TWO-STONE RING".into(), name: "DOOM LOOP".into(), ..Default::default() };
        assert_eq!(arm_for(&rare, &cfg, true), Arm::Rare);
        assert_eq!(arm_for(&rare, &cfg, false), Arm::Quick);
    }

    // v4 rule 6: missing data files never crash; the menu and the Explain screen say so
    #[test]
    fn v4_missing_timeless_data_is_a_line_not_a_crash() {
        let mut j = Jewels::default();
        j.load_from(&std::env::temp_dir().join(format!("poepc-no-timeless-{}", std::process::id())));
        assert!(j.missing && j.tree.is_none());
        let m = menu_model(&j);
        assert_eq!((m.screen(), m.status.as_str()), (crate::ui::helper_model::Screen::Menu, DATA_MISSING));
        let info = JewelInfo { jewel: jewel::Jewel::LethalPride, seed: 12345, conqueror: None };
        let View::Jewel(m, tree, _) = jewel_view(&info, &mut j) else { panic!("jewel view") };
        assert!(tree.is_none());
        assert_eq!(m.screen(), crate::ui::helper_model::Screen::Explain);
        assert!(m.explain.as_ref().is_some_and(|e| e.lines.iter().any(|l| l == DATA_MISSING)), "{m:?}");
        // the real project data loads (tree.json is shipped)
        let mut real = Jewels::default();
        real.load_from(&jewel::data_folder());
        assert!(real.tree.is_some(), "data/timeless/tree.json");
    }

    // v4: the helper window starts below the game's top menu bar (16% of the client height)
    #[test]
    fn v4_helper_stays_below_the_top_bar() {
        let game = Rect::new(100, 200, 2560, 1440);
        let limit = top_bar_limit(Some(game));
        assert_eq!(limit, Some(200 + 230));
        assert_eq!(top_bar_limit(None), None);
        let plate = Rect::new(900, 250, 300, 40);
        assert_eq!(helper_near(Some(plate), limit), Some(Rect::new(900, 430, 300, 40)), "item box high up: moved down, x kept");
        let low = Rect::new(900, 800, 300, 40);
        assert_eq!(helper_near(Some(low), limit), Some(low));
        assert_eq!(helper_near(None, limit), None, "no near: centred");
        assert_eq!(helper_near(Some(plate), None), Some(plate), "no game window");
        // the menu spot (16:9: right of the game centre, a third down) is already below the bar
        let spot = menu_near(game);
        assert_eq!((spot.x, spot.right(), spot.y), (100, 100 + 1280, 200 + 480));
        assert!(spot.y >= limit.unwrap());
        // 4:3: right of the inventory grid, right under the bar
        let narrow = menu_near(Rect::new(0, 0, 1600, 1200));
        assert_eq!((narrow.x, narrow.right(), narrow.y), (0, 984, 192));
    }

    #[test]
    fn v4_only_trade_links_open_in_the_browser() {
        assert!(trade_url_ok("https://www.pathofexile.com/trade/search/Covens/abc123"));
        assert!(!trade_url_ok("https://evil.example/trade/"));
        assert!(!trade_url_ok("file:///C:/Windows/notepad.exe"));
        assert!(!trade_url_ok("https://www.pathofexile.com/trade/search/Covens/a b"));
        assert!(!trade_url_ok("http://www.pathofexile.com/trade/search/Covens/abc"));
    }

    // v4: a panicking helper job still answers the window (its busy flag clears); a menu / panel job answers "nothing"
    #[test]
    fn v4_panic_answers_for_helper_jobs() {
        let j = HelperJob::PriceSeeds { jewel: jewel::Jewel::GloriousVanity, conqueror: None, seeds: vec![100] };
        let View::Helper(HelperResult::SeedPrices(p), _) = panic_view(&JobKind::Helper(j)) else { panic!() };
        assert!(p.note.is_some_and(|n| n.contains("Internal error")));
        // B59: the new job answers too (the Explain screen stops waiting)
        let info = JewelInfo { jewel: jewel::Jewel::ElegantHubris, seed: 2000, conqueror: None };
        let View::Helper(HelperResult::Explain(e), Some(s)) = panic_view(&JobKind::Helper(HelperJob::ExplainSocket { info, socket: 1 })) else { panic!() };
        assert_eq!((e.info, s.contains("Internal error")), (Some(info), true));
        assert!(matches!(panic_view(&JobKind::Menu { check_panel: true }), View::Menu(None, None)));
        assert!(matches!(panic_view(&JobKind::PanelCheck), View::PanelCheck(None)));
        let mut v = View::Menu(Some(Box::default()), None);
        tag_league(&mut v, "Covens", vec![]);
        let View::Menu(Some(m), _) = v else { panic!() };
        assert_eq!(m.league, "Covens");
    }

    fn caspiro() -> JewelInfo {
        JewelInfo { jewel: jewel::Jewel::ElegantHubris, seed: 134460, conqueror: Some(jewel::Conqueror::Caspiro) }
    }

    // B59: the Explain screen's socket pick runs on the worker and answers with the lines for that socket
    #[test]
    fn b59_explain_socket_job_answers_for_the_socket() {
        let mut j = Jewels::default();
        j.load_from(&jewel::data_folder());
        let View::Jewel(m, tree, _) = jewel_view(&caspiro(), &mut j) else { panic!("jewel view") };
        let sockets = tree.expect("tree").socket_order();
        assert!(!sockets.is_empty());
        assert_eq!(m.sockets, sockets, "the Explain model can open the socket pick");
        let mut pricer = Pricer::new("Standard");
        let (r, status) = helper_job(&HelperJob::ExplainSocket { info: caspiro(), socket: sockets[0] }, &mut j, &mut pricer);
        let HelperResult::Explain(e) = r else { panic!("not an Explain answer") };
        assert_eq!((status, e.info), (None, Some(caspiro())));
        assert!(!e.lines.iter().any(|l| l.starts_with("Pick a socket")), "{:?}", e.lines);
        assert!(e.lines.len() >= 2, "{:?}", e.lines);
    }

    // B64: a missing / broken table says "timeless data missing" (not "no seeds give these effects"), logged once
    #[test]
    fn b64_missing_table_is_data_missing() {
        let dir = std::env::temp_dir().join(format!("poepc-b64-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        for f in ["legion.json", "node_index.json", "tree.json", "keystones.json"] {
            std::fs::copy(jewel::data_folder().join(f), dir.join(f)).unwrap();
        }
        std::fs::write(dir.join("ElegantHubris.zip"), b"not zlib").unwrap(); // broken; Lethal Pride missing
        let mut j = Jewels::default();
        j.load_from(&dir);
        assert!(!j.missing && j.tree.is_some());
        let socket = j.tree.as_ref().unwrap().socket_order()[0];
        let mut pricer = Pricer::new("Standard");
        for jewel in [jewel::Jewel::ElegantHubris, jewel::Jewel::LethalPride] {
            let find = HelperJob::FindSeeds { jewel, socket, wants: vec![("eternal_notable_shock_1".into(), 1.0)] };
            let (r, status) = helper_job(&find, &mut j, &mut pricer);
            assert_eq!((r, status.as_deref()), (HelperResult::Seeds(vec![]), Some(DATA_MISSING)), "{jewel:?}");
        }
        let (r, status) = helper_job(&HelperJob::ExplainSocket { info: caspiro(), socket }, &mut j, &mut pricer);
        assert!(matches!(r, HelperResult::Explain(_)));
        assert_eq!(status.as_deref(), Some(DATA_MISSING));
        assert_eq!(j.failed.len(), 2, "one log line per jewel");
        let HelperResult::Explain(e) = r else { panic!() };
        assert!(!e.lines.iter().any(|l| l.starts_with("Pick a socket")), "{:?}", e.lines);
        // r2 minor: a failed table is remembered, not read again on the next job (a good file now is not picked up)
        std::fs::copy(jewel::data_folder().join("ElegantHubris.zip"), dir.join("ElegantHubris.zip")).unwrap();
        assert!(j.ready(jewel::Jewel::ElegantHubris).is_none());
        // the model shows the worker's line over its own "no seeds" text
        let mut m = HelperModel::default();
        m.pending = Some(HelperJob::ExplainSocket { info: caspiro(), socket });
        m.busy = true;
        let a = helper_answer(&mut m, HelperResult::Explain(Explain::default()), Some(DATA_MISSING.into()));
        assert_eq!((a, m.status.as_str(), m.busy), (HelperAction::Redraw, DATA_MISSING, false));
        let _ = std::fs::remove_dir_all(&dir);
    }

    // B60: a free (tray / no controller) window lets price checks + menu holds through; a pad window does not
    #[test]
    fn b60_free_window_does_not_own_the_pad() {
        assert!(owns_pad(true, false), "pad window: presses go to the window");
        assert!(!owns_pad(true, true), "free window: presses still price items");
        assert!(!owns_pad(false, false) && !owns_pad(false, true));
    }

    // B69: a controller Explain window from a jewel press (inventory or stash) closes when the item box is gone,
    // like the rare window; only the R2/L2 menu window uses the Inventory-tab panel check; a free window has none
    #[test]
    fn b69_close_check_per_window_origin() {
        assert_eq!(close_check(true, false, false), Some(CloseCheck::Box), "rare window");
        assert_eq!(close_check(false, true, true), Some(CloseCheck::Box), "jewel press window: item box check");
        assert_eq!(close_check(false, true, false), Some(CloseCheck::Panel), "R2/L2 menu window: panel check");
        assert_eq!(close_check(false, false, true), None, "free window (no pad): no check");
        assert_eq!(close_check(false, false, false), None, "nothing open");
    }

    // B62: a jewel press without a controller still opens the Explain window (mouse only) when PoE is in front;
    // interactive_window off = the old quick popup price + one short keystone line
    #[test]
    fn b62_jewel_press_without_a_pad() {
        assert_eq!(jewel_window(true, false), Some(true), "no pad, PoE in front: free mouse window");
        assert_eq!(jewel_window(true, true), Some(false), "pad: controller window");
        assert_eq!(jewel_window(false, true), None, "PoE not in front: quick popup");
        let mut j = Jewels::default();
        let price = || QuickView { title: "Elegant Hubris".into(), lines: vec!["low confidence".into()], ..Default::default() };
        let View::Quick(q) = jewel_press(&caspiro(), &mut j, false, price) else { panic!("quick popup") };
        assert_eq!(q.lines, ["low confidence", "Caspiro: keystone Supreme Ostentation"]);
        assert!(!j.loaded, "config off: no timeless data work");
        let View::Jewel(_, _, quick) = jewel_press(&caspiro(), &mut j, true, || panic!("no price lookup for the window")) else { panic!() };
        assert_eq!(quick.lines, ["Caspiro: keystone Supreme Ostentation"], "fallback popup: one short line, no cut-off text");
        // every keystone line fits the quick popup (MAX_W 480 DIPs: ~55 small chars)
        for c in jewel::Conqueror::ALL {
            let l = keystone_line(&JewelInfo { jewel: c.jewel(), seed: 0, conqueror: Some(c) });
            assert!(l.chars().count() <= 45 && !l.contains("unknown"), "{l}");
        }
        assert!(keystone_line(&JewelInfo { conqueror: None, ..caspiro() }).chars().count() <= 45);
    }

    // B55: the window closes when PoE leaves the front (alt-tab), closes, or the controller goes away
    #[test]
    fn rare_window_close_rules() {
        assert_eq!(rare_close_reason(true, true, true), None, "PoE in front, pad ready: stays open");
        assert!(rare_close_reason(true, false, true).is_some(), "alt-tab");
        assert!(rare_close_reason(false, false, true).is_some(), "PoE closed");
        assert!(rare_close_reason(true, true, false).is_some(), "controller gone");
    }

    #[test]
    fn fail_is_short() {
        let r = fail("Screen capture failed", &AppError::Capture("x".repeat(500)));
        assert_eq!(r.lines.len(), 2);
        assert_eq!(r.lines[0], "Screen capture failed");
        assert!(r.lines[1].chars().count() <= 60);
    }

    #[test]
    fn shot_files_written() {
        let dir = std::env::temp_dir().join(format!("poepc-shot-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let shot = Shot { image: Some(Frame::from_rgba(2, 1, vec![255, 0, 0, 0, 0, 255, 0, 0])), text: "frame: 2x1\n".into() };
        save_shot(&shot, &dir);
        assert!(std::fs::read_to_string(dir.join("last-capture.txt")).unwrap().contains("2x1"));
        let img = image::open(dir.join("last-capture.png")).unwrap().to_rgba8();
        assert_eq!(img.get_pixel(0, 0).0, [255, 0, 0, 255]);
        // empty crop: text only, no crash
        save_shot(&Shot { image: Some(Frame::default()), text: String::new() }, &dir);
        let _ = std::fs::remove_dir_all(&dir);
    }

    // B57: the mask list holds this thread's visible windows (an offscreen no-activate test window) and no hidden ones
    #[test]
    fn b57_own_window_rects_lists_visible_windows_only() {
        use windows::Win32::UI::WindowsAndMessaging::{ShowWindow, SW_SHOWNOACTIVATE, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_POPUP};
        let r = Rect::new(-30000, -30000, 50, 40);
        let h = unsafe { CreateWindowExW(WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW, w!("STATIC"), PCWSTR::null(), WS_POPUP, r.x, r.y, r.w, r.h, None, None, None, None) }.expect("test window");
        assert!(!own_window_rects().contains(&r), "hidden window must not be masked");
        unsafe {
            let _ = ShowWindow(h, SW_SHOWNOACTIVATE);
        }
        assert!(own_window_rects().contains(&r), "{:?}", own_window_rects());
        unsafe {
            let _ = DestroyWindow(h);
        }
    }
    /// B70/B75: our panel checks black out the menu window (B57 mask), so it must never cover what they read: the
    /// inventory grid (x 155.5..665.5 + ~5 px sample reach, y 505..717.5 of 819 client px, detect.rs GRID) and the top
    /// bar with the lit tab (rows 0..=127). All in the game CLIENT (B75: the outer window rect has the title bar, so
    /// a bar limit from it sat 20-30 px too high and a tall window covered the lit tab in a windowed game).
    #[test]
    fn b70_menu_window_keeps_off_the_grid_and_the_top_bar() {
        use crate::ui::draw::{place, to_px};
        use crate::ui::helper_view::TOP_BAR;
        use crate::ui::helper_window::keep_below;
        const ALL: &[u32] = &[96, 120, 144, 168, 192];
        // (monitor size, client in it: None = borderless whole monitor, Some(x, y, w, h) = windowed), dpis that fit
        // the window right of the grid
        let fits: &[((i32, i32), Option<(i32, i32, i32, i32)>, &[u32])] = &[
            ((2560, 1440), None, ALL),
            ((3840, 2160), None, ALL),
            ((2560, 1440), Some((300, 200, 1600, 900)), ALL),  // windowed, not at the monitor top
            ((2560, 1440), Some((0, 31, 1600, 900)), ALL),     // window at the monitor top: client under its title bar
            ((3840, 2160), Some((960, 540, 1920, 1080)), ALL),
            ((3840, 2160), Some((8, 31, 1920, 1080)), ALL),
            ((1920, 1200), None, &[96, 120, 144]),             // 16:10
            ((2560, 1600), None, ALL),
            ((1680, 1050), None, &[96, 120]),
            ((1600, 1200), None, &[96]),                       // 4:3
            ((2048, 1536), None, &[96, 120]),
        ];
        // too narrow for the window right of the grid: it goes to the monitor's right edge, top under the bar
        let narrow: &[((i32, i32), Option<(i32, i32, i32, i32)>, &[u32])] =
            &[((1024, 768), None, &[96]), ((1600, 1200), None, &[120, 144]), ((1920, 1200), None, &[168, 192]), ((2048, 1536), None, &[144])];
        for (cases, must_fit) in [(fits, true), (narrow, false)] {
            for &((mw, mh), client, dpis) in cases {
                for mon_x in [0, -mw] {
                    let mon = Rect::new(mon_x, 0, mw, mh);
                    let c = client.map_or(mon, |(x, y, w, h)| Rect::new(mon.x + x, mon.y + y, w, h));
                    let k = c.h as f32 / 819.0;
                    let grid = Rect::new(c.x + (150.0 * k) as i32, c.y + (505.0 * k) as i32, (521.0 * k).ceil() as i32, (212.5 * k).ceil() as i32 + 1);
                    let bar_end = c.y + (128.0 * k).ceil() as i32;
                    if client.is_some() {
                        // B75: the old limit from the outer rect (31 px title bar, 8 px borders) is inside the bar
                        let outer = Rect::new(c.x - 8, c.y - 31, c.w + 16, c.h + 39);
                        assert!(top_bar_limit(Some(outer)).unwrap() < bar_end, "outer-rect limit should be too high here");
                    }
                    let limit = top_bar_limit(Some(c));
                    assert!(limit.unwrap() >= bar_end);
                    let near = helper_near(Some(menu_near(c)), limit);
                    for &dpi in dpis {
                        let (w, gap) = (to_px(560.0, dpi), to_px(8.0, dpi));
                        let room = near.unwrap().right() + gap + w <= mon.right() || near.unwrap().x - gap - w >= mon.x;
                        assert_eq!(room, must_fit, "{mw}x{mh} {client:?} dpi {dpi}: room for the window");
                        for h in (to_px(240.0, dpi)..=mh).step_by(37) {
                            // the placement path: helper_view draw (place + below_bar), then HelperWindow keep_below
                            let (x, y) = place(near, w, h, mon, gap);
                            // shortcut: same clamp as helper_view.rs below_bar (private there, CONTRACT-ISSUE B75); keep in step
                            let y = y.min(mon.bottom() - h).max(mon.y + (mon.h as f32 * TOP_BAR).ceil() as i32);
                            let r = Rect::new(x, y, w, h);
                            let r = Rect { y: keep_below(r, limit).unwrap_or(r.y), ..r };
                            let at = format!("{mw}x{mh} at {mon_x}, client {c:?}, dpi {dpi}, h {h}: window {r:?}");
                            assert!(r.y >= bar_end, "{at} covers the top bar (ends {bar_end})");
                            let overlaps = |g: Rect| r.x < g.right() && g.x < r.right() && r.y < g.bottom() && g.y < r.bottom();
                            if must_fit {
                                assert!(!overlaps(grid), "{at} covers the grid {grid:?}");
                            } else {
                                let top = limit.unwrap().max(mon.y + (mon.h as f32 * TOP_BAR).ceil() as i32);
                                assert_eq!((r.x, r.y), (mon.right() - w, top), "{at}: right edge, under the bar");
                            }
                        }
                    }
                }
            }
        }
    }

    /// B75: the bar limit and the menu spot come from the game's CLIENT rect, not the outer one with the title bar.
    #[test]
    fn b75_game_rect_is_the_client_rect() {
        use windows::Win32::UI::WindowsAndMessaging::{GetWindowRect, WS_CAPTION};
        let h = unsafe { CreateWindowExW(WINDOW_EX_STYLE(0), w!("STATIC"), PCWSTR::null(), WS_OVERLAPPEDWINDOW | WS_CAPTION, -30000, -30000, 900, 700, None, None, None, None) }.expect("test window");
        let mut o = windows::Win32::Foundation::RECT::default();
        unsafe { GetWindowRect(h, &mut o) }.expect("window rect");
        let c = game_client(h.0 as isize).expect("client rect");
        unsafe {
            let _ = DestroyWindow(h);
        }
        assert!(c.y >= o.top + 20, "client {c:?} must start under the title bar of {o:?}");
        assert!(c.h <= o.bottom - o.top - 20 && c.w <= o.right - o.left, "client {c:?} inside {o:?}");
        assert_eq!(game_client(0), None, "no window");
    }

}

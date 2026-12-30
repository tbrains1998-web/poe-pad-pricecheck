//! Shared types. FIXED CONTRACT: builders do not change this file (see CONTRACTS.md). v2 types: src/v2types.rs.
//! If something is missing, write `CONTRACT-ISSUE:` in your own file and report it.

use serde::{Deserialize, Serialize};
use std::fmt;

pub type Result<T> = std::result::Result<T, AppError>;

/// Fetch a URL and return the body as text. Injected so tests can serve files from samples/api.
/// Real one: `crate::http::get`.
pub type FetchFn = Box<dyn Fn(&str) -> Result<String> + Send>;

/// Axis-aligned rectangle in pixels. x/y = top-left. Which coordinate space is said where it is used.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl Rect {
    pub fn new(x: i32, y: i32, w: i32, h: i32) -> Self {
        Rect { x, y, w, h }
    }
    /// Exclusive right edge (x + w).
    pub fn right(&self) -> i32 {
        self.x + self.w
    }
    /// Exclusive bottom edge (y + h).
    pub fn bottom(&self) -> i32 {
        self.y + self.h
    }
    pub fn cx(&self) -> f32 {
        self.x as f32 + self.w as f32 / 2.0
    }
    pub fn cy(&self) -> f32 {
        self.y as f32 + self.h as f32 / 2.0
    }
    /// Same rect moved by (dx, dy).
    pub fn offset(&self, dx: i32, dy: i32) -> Rect {
        Rect::new(self.x + dx, self.y + dy, self.w, self.h)
    }
}

/// One captured screen image (one monitor).
/// Pixel format: **BGRA8**, row-major, no padding: `bgra.len() == width * height * 4`.
/// (BGRA because WGC gives it and Windows OCR wants it.)
/// `screen_x/screen_y` = virtual-desktop position of pixel (0,0) (the monitor's top-left),
/// so frame coords + (screen_x, screen_y) = screen coords for the popup. Tests use 0,0.
#[derive(Clone, Default)]
pub struct Frame {
    pub width: u32,
    pub height: u32,
    pub bgra: Vec<u8>,
    pub screen_x: i32,
    pub screen_y: i32,
}

impl fmt::Debug for Frame {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Frame {}x{} at ({},{})", self.width, self.height, self.screen_x, self.screen_y)
    }
}

impl Frame {
    /// Build from RGBA8 bytes (e.g. `image::RgbaImage::into_raw()`); swaps to BGRA.
    pub fn from_rgba(width: u32, height: u32, mut rgba: Vec<u8>) -> Frame {
        assert_eq!(rgba.len(), (width * height * 4) as usize, "rgba buffer size");
        for p in rgba.chunks_exact_mut(4) {
            p.swap(0, 2);
        }
        Frame { width, height, bgra: rgba, screen_x: 0, screen_y: 0 }
    }

    /// (R, G, B) at x,y. Panics if out of range.
    pub fn rgb(&self, x: u32, y: u32) -> [u8; 3] {
        let i = ((y * self.width + x) * 4) as usize;
        [self.bgra[i + 2], self.bgra[i + 1], self.bgra[i]]
    }

    /// Copy of the part inside `r`, clamped to the frame. screen_x/y follow the crop.
    pub fn crop(&self, r: &Rect) -> Frame {
        let x0 = r.x.clamp(0, self.width as i32) as u32;
        let y0 = r.y.clamp(0, self.height as i32) as u32;
        let x1 = r.right().clamp(0, self.width as i32) as u32;
        let y1 = r.bottom().clamp(0, self.height as i32) as u32;
        let (w, h) = (x1.saturating_sub(x0), y1.saturating_sub(y0));
        let mut out = Vec::with_capacity((w * h * 4) as usize);
        for y in y0..y1 {
            let s = ((y * self.width + x0) * 4) as usize;
            out.extend_from_slice(&self.bgra[s..s + (w * 4) as usize]);
        }
        Frame { width: w, height: h, bgra: out, screen_x: self.screen_x + x0 as i32, screen_y: self.screen_y + y0 as i32 }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Rarity {
    Normal,
    Magic,
    Rare,
    Unique,
    Gem,
    Currency,
    DivinationCard,
    #[default]
    Unknown,
}

/// One OCR text row after merging split lines. `text` is as OCR gives it (UPPER CASE for PoE's font).
/// `rect` is in FRAME coordinates (already divided by the OCR upscale factor and offset by the crop).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct OcrRow {
    pub text: String,
    pub rect: Rect,
}

/// The item info box found on screen. All rects/ys are in FRAME coordinates.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ItemBox {
    /// Header plate (name/base lines), border to border.
    pub plate: Rect,
    /// Body below the plate (best estimate; OCR trims it to the last centred row).
    pub body: Rect,
    /// Rarity from the header text colour; only a hint.
    pub rarity_hint: Rarity,
    /// y of each thin section separator line inside the body, top to bottom.
    pub separators_y: Vec<i32>,
}

/// Item as read from the screen. Texts keep the OCR case (UPPER); compare case-insensitively.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ParsedItem {
    pub rarity: Rarity,
    /// First header line (rare/unique name; for one-line headers the whole line, e.g. "DIVINE ORB").
    pub name: String,
    /// Base type: 2nd header line for rare/unique; for normal/gem/currency/card = name;
    /// for magic = name without affixes (best effort).
    pub base_type: String,
    /// Weapon class line shown under the plate ("WAND", "ONE HANDED SWORD"), if any.
    pub item_class: Option<String>,
    pub quality: Option<u32>,
    pub item_level: Option<u32>,
    pub gem_level: Option<u32>,
    pub corrupted: bool,
    /// Linked sockets (5/6) if readable; None = unknown or < 5.
    pub links: Option<u32>,
    /// "Stack Size: 3/10" -> 3.
    pub stack_size: Option<u32>,
    pub header: Vec<String>,
    pub properties: Vec<String>,
    pub requirements: Vec<String>,
    pub implicits: Vec<String>,
    pub explicits: Vec<String>,
    pub flavour: Vec<String>,
    /// All row texts in order, unchanged.
    pub raw_rows: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PriceSource {
    Ninja,
    Trade,
    #[default]
    None,
}

/// What the popup shows. `title` + `lines` are display-ready text (producers add any
/// "low confidence" / "variant?" note to `lines` themselves).
/// chaos_min/chaos_max: the price range shown, in chaos (equal for a single price; None = no price).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct PriceResult {
    pub title: String,
    pub lines: Vec<String>,
    pub chaos_min: Option<f64>,
    pub chaos_max: Option<f64>,
    pub low_confidence: bool,
    pub source: PriceSource,
}

impl PriceResult {
    /// A no-price message (errors, "no matches", "not built yet").
    pub fn message(title: &str, line: &str) -> PriceResult {
        PriceResult { title: title.to_string(), lines: vec![line.to_string()], ..Default::default() }
    }
}

/// User settings, stored as JSON in `<data dir>/config.json`. Missing fields take the defaults.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    /// League override (e.g. "Hardcore Covens"); None = auto-detect.
    pub league: Option<String>,
    /// Last auto-detected league (fallback when offline). Written by the app.
    pub last_league: Option<String>,
    /// Virtual-key code of the trigger key. Default 0x7C = F13.
    pub hotkey_vk: u32,
    /// How long the popup stays, seconds.
    pub popup_seconds: u32,
    /// Save each capture as PNG in `<data dir>/captures` (for bug reports).
    pub debug_save_captures: bool,
    /// v2: rares open the interactive window that takes the controller. false = rares use the quick popup.
    pub interactive_window: bool,
}

impl Default for Config {
    fn default() -> Self {
        Config { league: None, last_league: None, hotkey_vk: 0x7C, popup_seconds: 6, debug_save_captures: false, interactive_window: true }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum AppError {
    /// Placeholder not filled in yet (foundation skeleton). Text = module name.
    NotBuilt(&'static str),
    Capture(String),
    Ocr(String),
    Parse(String),
    /// HTTP status that is not 2xx (and not 429).
    Http { status: u16, url: String },
    /// Trade API said 429 / own limiter says wait. Seconds to wait.
    RateLimited { wait_secs: u64 },
    Network(String),
    NotFound(String),
    Io(String),
    Other(String),
}

impl fmt::Display for AppError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            AppError::NotBuilt(m) => write!(f, "{m}: not built yet"),
            AppError::Capture(s) => write!(f, "capture failed: {s}"),
            AppError::Ocr(s) => write!(f, "OCR failed: {s}"),
            AppError::Parse(s) => write!(f, "could not read item: {s}"),
            AppError::Http { status, url } => write!(f, "HTTP {status} from {url}"),
            AppError::RateLimited { wait_secs } => write!(f, "trade busy, try again in {wait_secs} s"),
            AppError::Network(s) => write!(f, "network error: {s}"),
            AppError::NotFound(s) => write!(f, "not found: {s}"),
            AppError::Io(s) => write!(f, "file error: {s}"),
            AppError::Other(s) => write!(f, "{s}"),
        }
    }
}

impl std::error::Error for AppError {}

impl From<std::io::Error> for AppError {
    fn from(e: std::io::Error) -> Self {
        AppError::Io(e.to_string())
    }
}

impl From<serde_json::Error> for AppError {
    fn from(e: serde_json::Error) -> Self {
        AppError::Parse(format!("json: {e}"))
    }
}

impl From<windows::core::Error> for AppError {
    fn from(e: windows::core::Error) -> Self {
        AppError::Other(format!("windows: {e}"))
    }
}

impl From<ureq::Error> for AppError {
    fn from(e: ureq::Error) -> Self {
        AppError::Network(e.to_string())
    }
}

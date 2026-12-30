//! Direct2D + DirectWrite drawing into a 32bpp DIB, shown with UpdateLayeredWindow (per-pixel alpha)
//! (owner: render, HIGH). Recipe + API notes: recon/v2-ui.md section 2, working demo recon/scratch-ui.
//! Create once, reuse: factories + DC render target live in `Canvas`; the DIB is re-made only when the pixel
//! size changes (then BindDC again). Draw in DIPs (render target dpi = monitor dpi). Text antialias GRAYSCALE.
//! D2D bitmaps for icons are cached per IconId inside the Canvas (same render target, so they stay valid).
//! v3 look (PoE item tooltip, recon/v3-look.md): Fontin SmallCaps compiled into the exe and loaded in memory
//! (licence: embedding is allowed, shipping the .ttf files is not), header plates, separators, gold frames.
//! Colours are 0xRRGGBB.

use crate::icons::IconImage;
use crate::types::{AppError, Rarity, Rect, Result};
use crate::v2types::IconId;
use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use windows::core::{w, Interface};
use windows::Win32::Foundation::{COLORREF, D2DERR_RECREATE_TARGET, HWND, POINT, RECT, SIZE};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_BEZIER_SEGMENT, D2D1_COLOR_F, D2D1_FIGURE_BEGIN_FILLED, D2D1_FIGURE_BEGIN_HOLLOW,
    D2D1_FIGURE_END_CLOSED, D2D1_FIGURE_END_OPEN, D2D1_GRADIENT_STOP, D2D1_PIXEL_FORMAT, D2D_RECT_F, D2D_SIZE_U,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1CreateFactory, ID2D1Bitmap, ID2D1DCRenderTarget, ID2D1Factory, ID2D1LinearGradientBrush, ID2D1PathGeometry,
    ID2D1SolidColorBrush, ID2D1StrokeStyle, D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, D2D1_BITMAP_PROPERTIES,
    D2D1_CAP_STYLE_ROUND, D2D1_DASH_STYLE_SOLID, D2D1_DRAW_TEXT_OPTIONS_CLIP, D2D1_ELLIPSE, D2D1_EXTEND_MODE_CLAMP,
    D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_FEATURE_LEVEL_DEFAULT, D2D1_GAMMA_2_2, D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES,
    D2D1_LINE_JOIN_ROUND, D2D1_RENDER_TARGET_PROPERTIES, D2D1_RENDER_TARGET_TYPE_DEFAULT, D2D1_RENDER_TARGET_USAGE_NONE,
    D2D1_ROUNDED_RECT, D2D1_STROKE_STYLE_PROPERTIES, D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE,
};
use windows::Win32::Graphics::DirectWrite::{
    DWriteCreateFactory, IDWriteFactory, IDWriteFactory5, IDWriteFontCollection, IDWriteTextFormat,
    DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_WEIGHT,
    DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_MEASURING_MODE_NATURAL,
    DWRITE_PARAGRAPH_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING,
    DWRITE_TEXT_ALIGNMENT_TRAILING, DWRITE_TEXT_METRICS, DWRITE_TRIMMING, DWRITE_TRIMMING_GRANULARITY_CHARACTER,
    DWRITE_WORD_WRAPPING_NO_WRAP,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::{
    CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, GdiFlush, GetDC, ReleaseDC, SelectObject,
    AC_SRC_ALPHA, AC_SRC_OVER, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, BLENDFUNCTION, DIB_RGB_COLORS, HBITMAP, HDC,
    HGDIOBJ,
};
use windows::Win32::UI::WindowsAndMessaging::{UpdateLayeredWindow, ULW_ALPHA};
use windows_numerics::Vector2;

// v2 greys (kept for the contract; the v3 views use the PoE palette below)
pub const GRAY_900: u32 = 0x1a202c;
pub const GRAY_800: u32 = 0x2d3748;
pub const GRAY_700: u32 = 0x4a5568;
pub const GRAY_600: u32 = 0x718096;
pub const GRAY_500: u32 = 0xa0aec0;
pub const GRAY_400: u32 = 0xcbd5e0;
pub const GRAY_300: u32 = 0xe2e8f0;
pub const GRAY_200: u32 = 0xedf2f7;
pub const GOLD: u32 = 0xe4c29a;
pub const BLUE_400: u32 = 0x63b3ed;
pub const RED_500: u32 = 0xf56565;

// v3 PoE tooltip palette (recon/v3-look.md section 3)
/// Window body: black, BODY_ALPHA see-through, square corners, no border.
pub const BODY: u32 = 0x000000;
pub const BODY_ALPHA: f32 = 0.90;
/// Mod / stat lines (PoE magic blue).
pub const MOD_BLUE: u32 = 0x8888ff;
/// Property labels, headers, item class line.
pub const LABEL: u32 = 0x7f7f7f;
/// Values (prices, min numbers).
pub const VALUE: u32 = 0xffffff;
/// Softer text for status / info lines.
pub const SOFT: u32 = 0xa8a8a8;
/// Faint text: times, hints, greyed lines.
pub const FAINT: u32 = 0x6a6a6a;
/// Focus border and button borders.
pub const GOLD_FRAME: u32 = 0xa88a45;
/// Focused border (brighter) and the check mark.
pub const GOLD_BRIGHT: u32 = 0xe2b85c;
/// Thin borders of min boxes / unchecked check boxes.
pub const GOLD_DIM: u32 = 0x5c4a26;
/// Fill of buttons, boxes and check boxes.
pub const BOX_FILL: u32 = 0x0b0907;

/// Controller button pictures (`Canvas::pad_button`); same look as docs/buttons/*.svg.
pub const XBOX_RED: u32 = 0xe0383e;
const PAD_DARK: u32 = 0x1c1c1c;
const PAD_GREY: u32 = 0x3a3a3a;
const PAD_EDGE: u32 = 0x5e5e5e;
const PAD_TEXT: u32 = 0xe0e0e0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PadButton {
    B,
    R2,
    L2,
}

/// Width of a pad button picture `size` DIPs high: B is round, the triggers are wider.
pub fn pad_button_w(kind: PadButton, size: f32) -> f32 {
    match kind {
        PadButton::B => size,
        PadButton::R2 | PadButton::L2 => size * 1.6,
    }
}

/// PoE rarity colour for titles (v3: the standard PoE values).
pub fn rarity_colour(r: Rarity) -> u32 {
    match r {
        Rarity::Normal => 0xc8c8c8,
        Rarity::Magic => 0x8888ff,
        Rarity::Rare => 0xffff77,
        Rarity::Unique => 0xaf6025,
        Rarity::Gem => 0x1ba29b,
        Rarity::Currency => 0xaa9e82,
        Rarity::DivinationCard => 0x0ebaff,
        Rarity::Unknown => 0xc8c8c8,
    }
}

/// Colours of a header plate (frame lines, vertical fill gradient, ornaments) and its separators.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct PlateLook {
    pub(crate) frame: u32,
    /// top, middle, bottom of the fill
    fill: [u32; 3],
    /// lighter band between the two lines of a 2-line plate
    band: u32,
    orn_hi: u32,
    orn_lo: u32,
    /// Leaf scroll (rare, unique) or hook curl (the rest).
    pub(crate) leaf: bool,
    pub(crate) sep: u32,
}

pub(crate) fn plate_look(r: Rarity) -> PlateLook {
    let p = |frame, fill, band, orn_hi, orn_lo, leaf, sep| PlateLook { frame, fill, band, orn_hi, orn_lo, leaf, sep };
    match r {
        Rarity::Rare => p(0x8f7015, [0x2f2114, 0x432f18, 0x1d1b17], 0x654b20, 0xffca45, 0x8c6b36, true, 0x8a6e30),
        Rarity::Unique => p(0x8c5420, [0x2c170a, 0x40230f, 0x1c1008], 0x6a3c18, 0xf2bc5c, 0x8a5a26, true, 0x8a5a30),
        Rarity::Gem => p(0x496459, [0x112d24, 0x193632, 0x13241a], 0x2e5048, 0x8aa09a, 0x5d726c, false, 0x3a6355),
        Rarity::Magic => p(0x4c4c88, [0x12122a, 0x1c1c3e, 0x0e0e20], 0x34346a, 0xa8a8f0, 0x5c5c9c, false, 0x4e4e90),
        Rarity::Currency => p(0x6c6248, [0x1e1b14, 0x2c271c, 0x14120d], 0x4a4232, 0xd8cca8, 0x7a6e52, false, 0x7a6e52),
        Rarity::DivinationCard => p(0x2a5e7a, [0x0c1e2a, 0x123040, 0x0a1620], 0x24506a, 0x8ad8ff, 0x3a7a9a, false, 0x2e6e8e),
        Rarity::Normal | Rarity::Unknown => p(0x5e5e5e, [0x1a1a1a, 0x262626, 0x121212], 0x3c3c3c, 0xc8c8c8, 0x6e6e6e, false, 0x6a6a6a),
    }
}

/// Width one end ornament of a plate `h` DIPs high takes.
fn ornament_w(h: f32) -> f32 {
    (h * 0.48).clamp(14.0, 28.0)
}

/// Room each plate end needs (ornament + gap): callers keep the title text out of it.
pub fn plate_inset(h: f32) -> f32 {
    ornament_w(h) + 8.0
}

static SMALLCAPS: &[u8] = include_bytes!("../../assets/fonts/Fontin-SmallCaps.ttf");
static REGULAR: &[u8] = include_bytes!("../../assets/fonts/Fontin-Regular.ttf");
static BOLD: &[u8] = include_bytes!("../../assets/fonts/Fontin-Bold.ttf");
/// The family the v3 text formats ask for.
pub const FONT_FAMILY: &str = "Fontin SmallCaps";
static FONT_FAIL_LOGGED: AtomicBool = AtomicBool::new(false);

thread_local! {
    /// Fontin collection, loaded once per (UI) thread. Inner None = loading failed (Segoe UI is used).
    static FONTS: RefCell<Option<Option<IDWriteFontCollection>>> = const { RefCell::new(None) };
}

/// Fontin (SmallCaps, Regular, Bold) from the bytes compiled into the exe -> in-memory DirectWrite collection.
/// Never written to disk (recipe: recon/v3-look.md section 2).
fn load_fontin(dw: &IDWriteFactory) -> windows::core::Result<IDWriteFontCollection> {
    unsafe {
        let f5: IDWriteFactory5 = dw.cast()?; // Windows 10 1703+
        let loader = f5.CreateInMemoryFontFileLoader()?;
        f5.RegisterFontFileLoader(&loader)?; // stays registered: the collection keeps using it
        let builder = f5.CreateFontSetBuilder()?;
        for bytes in [SMALLCAPS, REGULAR, BOLD] {
            // owner None: DirectWrite copies the bytes
            let file = loader.CreateInMemoryFontFileReference(dw, bytes.as_ptr() as _, bytes.len() as u32, None)?;
            builder.AddFontFile(&file)?;
        }
        let coll = f5.CreateFontCollectionFromFontSet(&builder.CreateFontSet()?)?;
        let mut idx = 0u32;
        let mut exists = windows::core::BOOL(0);
        coll.FindFamilyName(w!("Fontin SmallCaps"), &mut idx, &mut exists)?;
        if !exists.as_bool() {
            return Err(windows::core::Error::new(windows::core::HRESULT(0x80004005u32 as i32), "Fontin SmallCaps family missing"));
        }
        coll.cast()
    }
}

/// The Fontin collection for this thread (loaded on first use); None when loading failed (logged once).
fn fontin(dw: &IDWriteFactory) -> Option<IDWriteFontCollection> {
    FONTS.with(|f| {
        let mut f = f.borrow_mut();
        if f.is_none() {
            let r = load_fontin(dw);
            if let Err(e) = &r {
                if !FONT_FAIL_LOGGED.swap(true, Ordering::Relaxed) {
                    crate::log::write(format!("Fontin font could not be loaded, using Segoe UI: {e}"));
                }
            }
            *f = Some(r.ok());
        }
        f.clone().flatten()
    })
}

type P = (f32, f32);

fn v2(p: P) -> Vector2 {
    Vector2 { X: p.0, Y: p.1 }
}

/// Rectangle in DIPs (left, top, right, bottom).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct RectF {
    pub l: f32,
    pub t: f32,
    pub r: f32,
    pub b: f32,
}

impl RectF {
    pub fn new(l: f32, t: f32, r: f32, b: f32) -> RectF {
        RectF { l, t, r, b }
    }
    pub fn w(&self) -> f32 {
        self.r - self.l
    }
    pub fn h(&self) -> f32 {
        self.b - self.t
    }
}

/// Fontin SmallCaps sizes (DIPs): Title 20, Row 16, Small 14, Big 26. Segoe UI fallback: same sizes, titles semibold.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextStyle {
    Title,
    Row,
    Small,
    Big,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Align {
    Left,
    Centre,
    Right,
}

/// D2D factory + DirectWrite factory + DC render target + DIB + text formats + icon bitmap cache.
pub struct Canvas {
    d2d: ID2D1Factory,
    dw: IDWriteFactory,
    /// Render target + its one brush (re-made after D2DERR_RECREATE_TARGET).
    rt: Option<(ID2D1DCRenderTarget, ID2D1SolidColorBrush)>,
    /// Title, Row, Small, Big.
    formats: [IDWriteTextFormat; 4],
    mem: HDC,
    dib: HBITMAP,
    old: HGDIOBJ,
    bits: *mut u8,
    px: (i32, i32),
    drawing: bool,
    bitmaps: HashMap<IconId, ID2D1Bitmap>,
    /// Frame size in DIPs (set by begin).
    dip: (f32, f32),
    /// Round caps + joins for ornaments and the check mark.
    round: Option<ID2D1StrokeStyle>,
    /// Formats use Fontin (false = Segoe UI fallback).
    fontin: bool,
}

fn col(hex: u32, a: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F {
        r: ((hex >> 16) & 255) as f32 / 255.0,
        g: ((hex >> 8) & 255) as f32 / 255.0,
        b: (hex & 255) as f32 / 255.0,
        a: a.clamp(0.0, 1.0),
    }
}

fn d2r(r: RectF) -> D2D_RECT_F {
    D2D_RECT_F { left: r.l, top: r.t, right: r.r, bottom: r.b }
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

/// Text layout with ligatures off: Fontin's "ffi"/"ff" ligature glyphs are empty ("Efficiency" drew as "E   ciency").
fn layout_no_liga(dw: &IDWriteFactory, s: &[u16], fmt: &IDWriteTextFormat, w: f32, h: f32) -> Option<windows::Win32::Graphics::DirectWrite::IDWriteTextLayout> {
    use windows::Win32::Graphics::DirectWrite::{
        DWRITE_FONT_FEATURE, DWRITE_FONT_FEATURE_TAG_CONTEXTUAL_LIGATURES, DWRITE_FONT_FEATURE_TAG_DISCRETIONARY_LIGATURES,
        DWRITE_FONT_FEATURE_TAG_STANDARD_LIGATURES, DWRITE_TEXT_RANGE,
    };
    unsafe {
        let layout = dw.CreateTextLayout(s, fmt, w, h).ok()?;
        if let Ok(t) = dw.CreateTypography() {
            for tag in [DWRITE_FONT_FEATURE_TAG_STANDARD_LIGATURES, DWRITE_FONT_FEATURE_TAG_CONTEXTUAL_LIGATURES, DWRITE_FONT_FEATURE_TAG_DISCRETIONARY_LIGATURES] {
                let _ = t.AddFontFeature(DWRITE_FONT_FEATURE { nameTag: tag, parameter: 0 });
            }
            let _ = layout.SetTypography(&t, DWRITE_TEXT_RANGE { startPosition: 0, length: s.len() as u32 });
        }
        Some(layout)
    }
}

fn style_index(s: TextStyle) -> usize {
    match s {
        TextStyle::Title => 0,
        TextStyle::Row => 1,
        TextStyle::Small => 2,
        TextStyle::Big => 3,
    }
}

/// DIPs -> whole pixels at `dpi` (rounded up, at least 1).
pub(crate) fn to_px(dip: f32, dpi: u32) -> i32 {
    ((dip * dpi as f32 / 96.0).ceil() as i32).max(1)
}

fn text_format(dw: &IDWriteFactory, fonts: Option<&IDWriteFontCollection>, size: f32, weight: DWRITE_FONT_WEIGHT) -> Result<IDWriteTextFormat> {
    unsafe {
        let f = match fonts {
            // Fontin SmallCaps has one weight (400): asking for more would fake a bold
            Some(c) => dw.CreateTextFormat(w!("Fontin SmallCaps"), c, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_STRETCH_NORMAL, size, w!("en-us"))?,
            None => dw.CreateTextFormat(w!("Segoe UI"), None, weight, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_STRETCH_NORMAL, size, w!("en-us"))?,
        };
        f.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
        f.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
        let sign = dw.CreateEllipsisTrimmingSign(&f)?;
        let trim = DWRITE_TRIMMING { granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER, delimiter: 0, delimiterCount: 0 };
        f.SetTrimming(&trim, &sign)?;
        Ok(f)
    }
}

impl Canvas {
    pub fn new() -> Result<Canvas> {
        unsafe {
            let d2d: ID2D1Factory = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
            let dw: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
            let fonts = fontin(&dw);
            let make = |fonts: Option<&IDWriteFontCollection>| -> Result<[IDWriteTextFormat; 4]> {
                Ok([
                    text_format(&dw, fonts, 20.0, DWRITE_FONT_WEIGHT_SEMI_BOLD)?,
                    text_format(&dw, fonts, 16.0, DWRITE_FONT_WEIGHT_NORMAL)?,
                    text_format(&dw, fonts, 14.0, DWRITE_FONT_WEIGHT_NORMAL)?,
                    text_format(&dw, fonts, 26.0, DWRITE_FONT_WEIGHT_SEMI_BOLD)?,
                ])
            };
            let (formats, fontin) = match fonts.as_ref().map(|c| make(Some(c))) {
                Some(Ok(f)) => (f, true),
                Some(Err(e)) => {
                    if !FONT_FAIL_LOGGED.swap(true, Ordering::Relaxed) {
                        crate::log::write(format!("Fontin text format failed, using Segoe UI: {e}"));
                    }
                    (make(None)?, false)
                }
                None => (make(None)?, false),
            };
            let props = D2D1_STROKE_STYLE_PROPERTIES {
                startCap: D2D1_CAP_STYLE_ROUND,
                endCap: D2D1_CAP_STYLE_ROUND,
                dashCap: D2D1_CAP_STYLE_ROUND,
                lineJoin: D2D1_LINE_JOIN_ROUND,
                miterLimit: 1.0,
                dashStyle: D2D1_DASH_STYLE_SOLID,
                dashOffset: 0.0,
            };
            let round = d2d.CreateStrokeStyle(&props, None).ok();
            let mem = CreateCompatibleDC(None);
            if mem.is_invalid() {
                return Err(AppError::Other("CreateCompatibleDC failed".into()));
            }
            Ok(Canvas {
                d2d,
                dw,
                rt: None,
                formats,
                mem,
                dib: HBITMAP::default(),
                old: HGDIOBJ::default(),
                bits: std::ptr::null_mut(),
                px: (0, 0),
                drawing: false,
                bitmaps: HashMap::new(),
                dip: (0.0, 0.0),
                round,
                fontin,
            })
        }
    }

    /// New 32bpp top-down DIB of `w` x `h` px selected into the memory DC (old one deleted).
    fn make_dib(&mut self, w: i32, h: i32) -> Result<()> {
        let mut bmi = BITMAPINFO::default();
        bmi.bmiHeader = BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w,
            biHeight: -h,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        };
        let mut bits = std::ptr::null_mut();
        let dib = unsafe { CreateDIBSection(Some(self.mem), &bmi, DIB_RGB_COLORS, &mut bits, None, 0) }?;
        if bits.is_null() {
            let _ = unsafe { DeleteObject(dib.into()) };
            return Err(AppError::Other("CreateDIBSection gave no bits".into()));
        }
        unsafe {
            let prev = SelectObject(self.mem, dib.into());
            if self.dib.is_invalid() {
                self.old = prev;
            } else {
                let _ = DeleteObject(self.dib.into());
            }
        }
        self.dib = dib;
        self.bits = bits as *mut u8;
        self.px = (w, h);
        Ok(())
    }

    fn make_rt(&mut self) -> Result<()> {
        let props = D2D1_RENDER_TARGET_PROPERTIES {
            r#type: D2D1_RENDER_TARGET_TYPE_DEFAULT,
            pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED },
            dpiX: 96.0,
            dpiY: 96.0,
            usage: D2D1_RENDER_TARGET_USAGE_NONE,
            minLevel: D2D1_FEATURE_LEVEL_DEFAULT,
        };
        unsafe {
            let rt = self.d2d.CreateDCRenderTarget(&props)?;
            let brush = rt.CreateSolidColorBrush(&col(GRAY_200, 1.0), None)?;
            self.rt = Some((rt, brush));
        }
        self.bitmaps.clear();
        Ok(())
    }

    /// Start a frame `w` x `h` DIPs at `dpi`; clears to fully transparent.
    pub fn begin(&mut self, w: f32, h: f32, dpi: u32) -> Result<()> {
        if self.drawing {
            // begin without end: finish the old frame first (its pixels are thrown away by the Clear below)
            let _ = self.end();
        }
        let dpi = if dpi == 0 { 96 } else { dpi };
        let (pw, ph) = (to_px(w.max(1.0), dpi), to_px(h.max(1.0), dpi));
        if pw > 16384 || ph > 16384 {
            return Err(AppError::Other(format!("canvas too big: {pw}x{ph}")));
        }
        if self.px != (pw, ph) || self.dib.is_invalid() {
            self.make_dib(pw, ph)?;
        }
        if self.rt.is_none() {
            self.make_rt()?;
        }
        let Some((rt, _)) = &self.rt else { return Err(AppError::Other("no render target".into())) };
        unsafe {
            rt.BindDC(self.mem, &RECT { left: 0, top: 0, right: pw, bottom: ph })?;
            rt.SetDpi(dpi as f32, dpi as f32);
            rt.BeginDraw();
            rt.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
            rt.Clear(Some(&col(0, 0.0)));
        }
        self.drawing = true;
        self.dip = (w, h);
        Ok(())
    }

    /// True when the text formats use the embedded Fontin (false = Segoe UI fallback).
    pub fn uses_fontin(&self) -> bool {
        self.fontin
    }

    /// Square stroke drawn just inside `r`.
    pub fn frame(&mut self, r: RectF, colour: u32, alpha: f32, width: f32) {
        let Some((rt, brush)) = self.target() else { return };
        let i = width / 2.0;
        unsafe {
            brush.SetColor(&col(colour, alpha));
            rt.DrawRectangle(&d2r(RectF::new(r.l + i, r.t + i, r.r - i, r.b - i)), brush, width, None);
        }
    }

    /// Straight line from `a` to `b`.
    pub fn line(&mut self, a: (f32, f32), b: (f32, f32), colour: u32, alpha: f32, width: f32) {
        let Some((rt, brush)) = self.target() else { return };
        unsafe {
            brush.SetColor(&col(colour, alpha));
            rt.DrawLine(v2(a), v2(b), brush, width, self.round.as_ref());
        }
    }

    /// Linear gradient brush from `p0` to `p1`; stops are (position 0..1, colour, alpha).
    fn gradient(&self, p0: P, p1: P, stops: &[(f32, u32, f32)]) -> Option<ID2D1LinearGradientBrush> {
        let (rt, _) = self.target()?;
        let st: Vec<D2D1_GRADIENT_STOP> = stops.iter().map(|&(position, c, a)| D2D1_GRADIENT_STOP { position, color: col(c, a) }).collect();
        unsafe {
            let coll = rt.CreateGradientStopCollection(&st, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP).ok()?;
            let props = D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES { startPoint: v2(p0), endPoint: v2(p1) };
            rt.CreateLinearGradientBrush(&props, None, &coll).ok()
        }
    }

    /// `r` filled with a gradient running top -> bottom (`vertical`) or left -> right.
    pub fn fill_gradient(&mut self, r: RectF, vertical: bool, stops: &[(f32, u32, f32)]) {
        let (p0, p1) = if vertical { ((r.l, r.t), (r.l, r.b)) } else { ((r.l, r.t), (r.r, r.t)) };
        let Some(g) = self.gradient(p0, p1, stops) else { return };
        let Some((rt, _)) = self.target() else { return };
        unsafe { rt.FillRectangle(&d2r(r), &g) };
    }

    /// Path through cubic Bezier segments [control 1, control 2, end] from `start` (closed = a filled shape).
    fn path(&self, start: P, segs: &[[P; 3]], closed: bool) -> Option<ID2D1PathGeometry> {
        unsafe {
            let g = self.d2d.CreatePathGeometry().ok()?;
            let sink = g.Open().ok()?;
            sink.BeginFigure(v2(start), if closed { D2D1_FIGURE_BEGIN_FILLED } else { D2D1_FIGURE_BEGIN_HOLLOW });
            for s in segs {
                sink.AddBezier(&D2D1_BEZIER_SEGMENT { point1: v2(s[0]), point2: v2(s[1]), point3: v2(s[2]) });
            }
            sink.EndFigure(if closed { D2D1_FIGURE_END_CLOSED } else { D2D1_FIGURE_END_OPEN });
            sink.Close().ok()?;
            Some(g)
        }
    }

    /// Closed shape filled with a gradient (`p0` -> `p1`) and outlined in `outline`.
    fn shape(&self, g: &ID2D1PathGeometry, fill: &ID2D1LinearGradientBrush, outline: u32, outline_a: f32, ow: f32) {
        let Some((rt, brush)) = self.target() else { return };
        unsafe {
            rt.FillGeometry(g, fill, None);
            if ow > 0.0 {
                brush.SetColor(&col(outline, outline_a));
                rt.DrawGeometry(g, brush, ow, self.round.as_ref());
            }
        }
    }

    /// Open stroke along `g`.
    fn stroke_path(&self, g: &ID2D1PathGeometry, colour: u32, alpha: f32, width: f32) {
        let Some((rt, brush)) = self.target() else { return };
        unsafe {
            brush.SetColor(&col(colour, alpha));
            rt.DrawGeometry(g, brush, width, self.round.as_ref());
        }
    }

    /// PoE item header plate over `r`: dark rarity-tinted gradient, frame lines top and bottom, ornaments at both
    /// ends (gold leaf scroll for rare/unique, hook curl tinted by rarity for the rest). Plates taller than 40 DIPs
    /// get the light band between their two text lines. The caller draws the title (keep `plate_inset` free).
    pub fn header_plate(&mut self, r: RectF, rarity: Rarity) {
        if !self.drawing || r.w() <= 0.0 || r.h() <= 0.0 {
            return;
        }
        let k = plate_look(rarity);
        let [top, mid, bot] = k.fill;
        self.fill_gradient(r, true, &[(0.0, top, 1.0), (0.5, mid, 1.0), (1.0, bot, 1.0)]);
        if r.h() > 40.0 {
            let cy = (r.t + r.b) / 2.0;
            self.fill_gradient(RectF::new(r.l, cy - 1.0, r.r, cy + 1.0), false, &[(0.0, k.band, 0.0), (0.2, k.band, 0.9), (0.8, k.band, 0.9), (1.0, k.band, 0.0)]);
        }
        // darker toward both ends
        self.fill_gradient(r, false, &[(0.0, 0, 0.5), (0.16, 0, 0.0), (0.84, 0, 0.0), (1.0, 0, 0.5)]);
        // frame: dark outer line, then the frame colour (2 DIPs) top and bottom
        self.fill(RectF::new(r.l, r.t, r.r, r.t + 1.0), 0x0a0604, 1.0);
        self.fill(RectF::new(r.l, r.t + 1.0, r.r, r.t + 3.0), k.frame, 1.0);
        self.fill(RectF::new(r.l, r.b - 3.0, r.r, r.b - 1.0), k.frame, 1.0);
        self.fill(RectF::new(r.l, r.b - 1.0, r.r, r.b), 0x0a0604, 1.0);
        let ow = ornament_w(r.h());
        for (edge, dir) in [(r.l + 1.0, 1.0f32), (r.r - 1.0, -1.0)] {
            // thin vertical line at the very end
            self.fill(RectF::new(edge.min(edge + dir * 1.5), r.t + 1.0, edge.max(edge + dir * 1.5), r.b - 1.0), k.frame, 1.0);
            self.ornament(&k, edge + dir * 2.0, (r.t + r.b) / 2.0, ow, r.h() / 2.0 - 2.5, dir);
        }
    }

    /// One end ornament: `x` = outer edge, it opens toward the centre (`dir` +1 = left end, -1 = right end).
    /// Shapes are in unit coordinates: u 0..1 from the edge inward, v -1..1 from the centre line.
    fn ornament(&self, k: &PlateLook, x: f32, cy: f32, ow: f32, hh: f32, dir: f32) {
        let m = |u: f32, v: f32| (x + dir * u * ow, cy + v * hh);
        let seg = |a: (f32, f32), b: (f32, f32), c: (f32, f32)| [m(a.0, a.1), m(b.0, b.1), m(c.0, c.1)];
        if k.leaf {
            let Some(fill) = self.gradient(m(0.0, -1.0), m(0.6, 1.0), &[(0.0, k.orn_hi, 1.0), (0.55, k.orn_hi, 0.95), (1.0, k.orn_lo, 1.0)]) else { return };
            // middle petal: a leaf pointing at the centre
            let middle = [seg((0.30, -0.38), (0.72, -0.30), (1.0, 0.0)), seg((0.72, 0.30), (0.30, 0.38), (0.06, 0.0))];
            // upper / lower petals: sweep out, curl back in to a hook
            let upper = [
                seg((0.02, -0.62), (0.40, -1.02), (0.86, -0.86)),
                seg((0.62, -0.80), (0.40, -0.66), (0.50, -0.40)),
                seg((0.36, -0.30), (0.18, -0.20), (0.06, -0.10)),
            ];
            let lower = upper.map(|s| s.map(|p| (p.0, 2.0 * cy - p.1)));
            for (start, segs) in [(m(0.06, -0.10), &upper[..]), (m(0.06, 0.10), &lower[..]), (m(0.06, 0.0), &middle[..])] {
                if let Some(g) = self.path(start, segs, true) {
                    self.shape(&g, &fill, 0x2a1804, 0.9, 0.8);
                }
            }
            // vein along the middle petal
            if let Some((rt, brush)) = self.target() {
                unsafe {
                    brush.SetColor(&col(0x2a1804, 0.75));
                    rt.DrawLine(v2(m(0.22, 0.0)), v2(m(0.80, 0.0)), brush, 0.9, self.round.as_ref());
                }
            }
            // a bud at the stem
            if let Some(g) = self.path(m(0.0, -0.22), &[seg((0.14, -0.22), (0.20, -0.08), (0.20, 0.0)), seg((0.20, 0.08), (0.14, 0.22), (0.0, 0.22))], true) {
                self.shape(&g, &fill, 0x2a1804, 0.9, 0.8);
            }
        } else {
            // hook curl: claw from the top / bottom corner curling in toward the middle, and a small diamond
            let top = [seg((0.55, -0.98), (1.0, -0.55), (0.66, -0.16)), seg((0.48, 0.02), (0.24, -0.20), (0.44, -0.36))];
            let bottom = top.map(|s| s.map(|p| (p.0, 2.0 * cy - p.1)));
            let sw = (hh / 9.0).clamp(1.2, 2.0);
            for (start, segs) in [(m(0.04, -0.86), &top[..]), (m(0.04, 0.86), &bottom[..])] {
                if let Some(g) = self.path(start, segs, false) {
                    self.stroke_path(&g, 0x000000, 0.7, sw + 1.4);
                    self.stroke_path(&g, k.orn_lo, 1.0, sw + 0.6);
                    self.stroke_path(&g, k.orn_hi, 0.9, sw * 0.55);
                }
            }
            let d = [seg((0.10, -0.1), (0.18, -0.2), (0.24, -0.26)), seg((0.30, -0.13), (0.38, -0.05), (0.44, 0.0)), seg((0.38, 0.05), (0.30, 0.13), (0.24, 0.26)), seg((0.18, 0.2), (0.10, 0.1), (0.04, 0.0))];
            if let (Some(g), Some(fill)) = (self.path(m(0.04, 0.0), &d, true), self.gradient(m(0.0, -0.3), m(0.0, 0.3), &[(0.0, k.orn_hi, 1.0), (1.0, k.orn_lo, 1.0)])) {
                self.shape(&g, &fill, 0x000000, 0.6, 0.8);
            }
        }
    }

    /// Thin centred line across the frame at `y`, tinted by rarity, fading out toward both edges.
    pub fn separator(&mut self, y: f32, rarity: Rarity) {
        let c = plate_look(rarity).sep;
        let w = self.dip.0;
        self.fill_gradient(RectF::new(0.0, y, w, y + 1.0), false, &[(0.06, c, 0.0), (0.32, c, 1.0), (0.68, c, 1.0), (0.94, c, 0.0)]);
    }

    /// Gold border just inside `r`; focused = brighter with a soft glow outside it.
    pub fn gold_frame(&mut self, r: RectF, focused: bool) {
        if focused {
            for (d, a) in [(3.0, 0.07), (2.0, 0.14), (1.0, 0.26)] {
                self.frame(RectF::new(r.l - d, r.t - d, r.r + d, r.b + d), GOLD_BRIGHT, a, 1.0);
            }
            self.frame(r, GOLD_BRIGHT, 1.0, 1.25);
        } else {
            self.frame(r, GOLD_FRAME, 0.85, 1.0);
        }
    }

    /// Dark button with a gold border (see `gold_frame`).
    pub fn button(&mut self, r: RectF, focused: bool) {
        self.fill(r, BOX_FILL, 0.95);
        if focused {
            self.fill_gradient(r, true, &[(0.0, GOLD_FRAME, 0.16), (1.0, GOLD_FRAME, 0.04)]);
        }
        self.gold_frame(r, focused);
    }

    /// PoE-like check box: dark square, gold border, gold check mark when `checked`.
    pub fn checkbox(&mut self, r: RectF, checked: bool) {
        self.fill(r, BOX_FILL, 1.0);
        self.frame(r, if checked { GOLD_FRAME } else { GOLD_DIM }, 1.0, 1.0);
        if checked {
            let (w, h) = (r.w(), r.h());
            let p = |u: f32, v: f32| (r.l + u * w, r.t + v * h);
            let width = (w / 7.0).max(1.6);
            self.line(p(0.24, 0.52), p(0.43, 0.72), GOLD_BRIGHT, 1.0, width);
            self.line(p(0.43, 0.72), p(0.78, 0.28), GOLD_BRIGHT, 1.0, width);
        }
    }

    /// Xbox-style pad button picture with its top-left at (x, y), `size` DIPs high. Returns its width
    /// (`pad_button_w`). B = dark round button, red ring and letter; R2 / L2 = dark grey trigger, light text.
    pub fn pad_button(&mut self, kind: PadButton, x: f32, y: f32, size: f32) -> f32 {
        let w = pad_button_w(kind, size);
        let r = RectF::new(x, y, x + w, y + size);
        match kind {
            PadButton::B => {
                if let Some((rt, brush)) = self.target() {
                    let e = |rad: f32| D2D1_ELLIPSE { point: v2((x + w / 2.0, y + size / 2.0)), radiusX: rad, radiusY: rad };
                    unsafe {
                        brush.SetColor(&col(PAD_DARK, 1.0));
                        rt.FillEllipse(&e(size / 2.0), brush);
                        brush.SetColor(&col(XBOX_RED, 1.0));
                        rt.DrawEllipse(&e(size / 2.0 - 0.75), brush, 1.5, None);
                    }
                }
                self.text("B", r, TextStyle::Small, XBOX_RED, Align::Centre);
            }
            PadButton::R2 | PadButton::L2 => {
                let rad = size * 0.3;
                self.fill_rounded(r, rad, PAD_GREY, 1.0);
                self.stroke_rounded(r, rad, PAD_EDGE, 1.0);
                let label = if kind == PadButton::R2 { "R2" } else { "L2" };
                self.text(label, r, TextStyle::Small, PAD_TEXT, Align::Centre);
            }
        }
        w
    }

    /// `alpha` 0..1 (panel body 0.98-1.0, see recon).
    pub fn fill_rounded(&mut self, r: RectF, radius: f32, colour: u32, alpha: f32) {
        let Some((rt, brush)) = self.target() else { return };
        unsafe {
            brush.SetColor(&col(colour, alpha));
            rt.FillRoundedRectangle(&D2D1_ROUNDED_RECT { rect: d2r(r), radiusX: radius, radiusY: radius }, brush);
        }
    }

    /// Stroke drawn just inside `r`.
    pub fn stroke_rounded(&mut self, r: RectF, radius: f32, colour: u32, width: f32) {
        let Some((rt, brush)) = self.target() else { return };
        let i = width / 2.0;
        let rr = RectF::new(r.l + i, r.t + i, r.r - i, r.b - i);
        unsafe {
            brush.SetColor(&col(colour, 1.0));
            rt.DrawRoundedRectangle(&D2D1_ROUNDED_RECT { rect: d2r(rr), radiusX: radius, radiusY: radius }, brush, width, None);
        }
    }

    pub fn fill(&mut self, r: RectF, colour: u32, alpha: f32) {
        let Some((rt, brush)) = self.target() else { return };
        unsafe {
            brush.SetColor(&col(colour, alpha));
            rt.FillRectangle(&d2r(r), brush);
        }
    }

    /// One line, cut with "..." when too long.
    pub fn text(&mut self, s: &str, r: RectF, style: TextStyle, colour: u32, align: Align) {
        if s.is_empty() || r.w() <= 0.0 || r.h() <= 0.0 {
            return;
        }
        let fmt = &self.formats[style_index(style)];
        let Some((rt, brush)) = self.target() else { return };
        let a = match align {
            Align::Left => DWRITE_TEXT_ALIGNMENT_LEADING,
            Align::Centre => DWRITE_TEXT_ALIGNMENT_CENTER,
            Align::Right => DWRITE_TEXT_ALIGNMENT_TRAILING,
        };
        unsafe {
            let _ = fmt.SetTextAlignment(a);
            brush.SetColor(&col(colour, 1.0));
            let ws = wide(s);
            match layout_no_liga(&self.dw, &ws, fmt, r.w(), r.h()) {
                Some(l) => rt.DrawTextLayout(Vector2 { X: r.l, Y: r.t }, &l, brush, D2D1_DRAW_TEXT_OPTIONS_CLIP),
                None => rt.DrawText(&ws, fmt, &d2r(r), brush, D2D1_DRAW_TEXT_OPTIONS_CLIP, DWRITE_MEASURING_MODE_NATURAL),
            }
        }
    }

    /// Width of `s` in DIPs.
    pub fn measure(&mut self, s: &str, style: TextStyle) -> f32 {
        if s.is_empty() {
            return 0.0;
        }
        let fmt = &self.formats[style_index(style)];
        unsafe {
            let _ = fmt.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING);
            let Some(layout) = layout_no_liga(&self.dw, &wide(s), fmt, 100_000.0, 100.0) else { return 0.0 };
            let mut m = DWRITE_TEXT_METRICS::default();
            if layout.GetMetrics(&mut m).is_err() {
                return 0.0;
            }
            m.widthIncludingTrailingWhitespace
        }
    }

    /// The icon (D2D bitmap cached by `id`) or, when `img` is None, `icons::fallback_text(id)` in `fallback_colour`.
    /// The fallback text starts at `r.l` and may run past `r.r` when it is wider than the icon box.
    pub fn icon(&mut self, id: &IconId, img: Option<&IconImage>, r: RectF, fallback_colour: u32) {
        if !self.drawing {
            return;
        }
        if !self.bitmaps.contains_key(id) {
            if let Some(b) = img.and_then(|i| self.make_bitmap(i)) {
                self.bitmaps.insert(id.clone(), b);
            }
        }
        if let (Some(b), Some((rt, _))) = (self.bitmaps.get(id), &self.rt) {
            unsafe { rt.DrawBitmap(b, Some(&d2r(r)), 1.0, D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, None) };
            return;
        }
        let t = crate::icons::fallback_text(id.as_str());
        let tw = self.measure(&t, TextStyle::Small) + 2.0;
        self.text(&t, RectF::new(r.l, r.t, r.l + tw.max(r.w()), r.b), TextStyle::Small, fallback_colour, Align::Left);
    }

    fn make_bitmap(&self, img: &IconImage) -> Option<ID2D1Bitmap> {
        let (w, h) = (img.width, img.height);
        if w == 0 || h == 0 || w > 1024 || h > 1024 || img.bgra_premul.len() < (w * h * 4) as usize {
            return None;
        }
        let (rt, _) = self.rt.as_ref()?;
        let props = D2D1_BITMAP_PROPERTIES {
            pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED },
            dpiX: 96.0,
            dpiY: 96.0,
        };
        unsafe { rt.CreateBitmap(D2D_SIZE_U { width: w, height: h }, Some(img.bgra_premul.as_ptr() as _), w * 4, &props).ok() }
    }

    fn target(&self) -> Option<&(ID2D1DCRenderTarget, ID2D1SolidColorBrush)> {
        if self.drawing {
            self.rt.as_ref()
        } else {
            None
        }
    }

    pub fn end(&mut self) -> Result<()> {
        if !self.drawing {
            return Err(AppError::Other("Canvas::end without begin".into()));
        }
        self.drawing = false;
        let Some((rt, _)) = &self.rt else { return Err(AppError::Other("no render target".into())) };
        let r = unsafe { rt.EndDraw(None, None) };
        unsafe {
            let _ = GdiFlush();
        }
        if let Err(e) = r {
            if e.code() == D2DERR_RECREATE_TARGET {
                // made again on the next begin(); icon bitmaps belong to the old target
                self.rt = None;
                self.bitmaps.clear();
            }
            return Err(e.into());
        }
        Ok(())
    }

    /// UpdateLayeredWindow(ULW_ALPHA) at SCREEN px (x, y) with the frame's pixel size.
    pub fn present(&self, hwnd: isize, x: i32, y: i32) -> Result<()> {
        if hwnd == 0 || self.px == (0, 0) {
            return Err(AppError::Other("nothing to present".into()));
        }
        let blend = BLENDFUNCTION { BlendOp: AC_SRC_OVER as u8, BlendFlags: 0, SourceConstantAlpha: 255, AlphaFormat: AC_SRC_ALPHA as u8 };
        unsafe {
            let screen = GetDC(None);
            let r = UpdateLayeredWindow(
                HWND(hwnd as *mut _),
                Some(screen),
                Some(&POINT { x, y }),
                Some(&SIZE { cx: self.px.0, cy: self.px.1 }),
                Some(self.mem),
                Some(&POINT::default()),
                COLORREF(0),
                Some(&blend),
                ULW_ALPHA,
            );
            ReleaseDC(None, screen);
            r?;
        }
        Ok(())
    }

    /// Pixel size of the last frame.
    pub fn pixel_size(&self) -> (i32, i32) {
        self.px
    }

    /// Premultiplied BGRA pixel (x, y) of the last frame (tests).
    #[cfg(test)]
    pub(crate) fn pixel(&self, x: i32, y: i32) -> Option<[u8; 4]> {
        if self.bits.is_null() || x < 0 || y < 0 || x >= self.px.0 || y >= self.px.1 {
            return None;
        }
        let i = ((y * self.px.0 + x) * 4) as usize;
        let s = unsafe { std::slice::from_raw_parts(self.bits.add(i), 4) };
        Some([s[0], s[1], s[2], s[3]])
    }
}

impl Drop for Canvas {
    fn drop(&mut self) {
        self.rt = None;
        self.bitmaps.clear();
        unsafe {
            if !self.dib.is_invalid() {
                SelectObject(self.mem, self.old);
                let _ = DeleteObject(self.dib.into());
            }
            let _ = DeleteDC(self.mem);
        }
    }
}

/// Monitor rect (SCREEN px) + effective DPI for `near` (primary when None). Finished (popup.rs code).
pub fn monitor_for(near: Option<Rect>) -> (Rect, u32) {
    crate::popup::monitor_for(near)
}

/// Top-left for a `w` x `h` px window next to `near`, clamped inside `mon`. Finished (popup.rs code).
pub fn place(near: Option<Rect>, w: i32, h: i32, mon: Rect, gap: i32) -> (i32, i32) {
    crate::popup::place(near, w, h, mon, gap)
}

/// "now" (< 1 min, or in the future), "5 min ago", "2 h ago", "3 d ago" (whole units, rounded down).
pub fn time_ago(indexed: i64, now: i64) -> String {
    let d = now.saturating_sub(indexed);
    if d < 60 {
        "now".to_string()
    } else if d < 3600 {
        format!("{} min ago", d / 60)
    } else if d < 86_400 {
        format!("{} h ago", d / 3600)
    } else {
        format!("{} d ago", d / 86_400)
    }
}

/// Price amount for the UI: "606", "40.5", "4.85", "0.25", "<0.01". No trailing zeros.
pub(crate) fn amount_text(v: f64) -> String {
    if !v.is_finite() || v < 0.0 {
        return "?".to_string();
    }
    if v == 0.0 {
        return "0".to_string();
    }
    if v < 0.01 {
        return "<0.01".to_string();
    }
    let s = if v >= 100.0 {
        format!("{v:.0}")
    } else if v >= 10.0 {
        format!("{v:.1}")
    } else {
        format!("{v:.2}")
    };
    trim_zeros(s)
}

/// Amount in `currency` for the UI. Below 0.5 chaos it is flipped to how many you get per chaos ("68 per", drawn
/// before the chaos icon): 0.0147c as "0.01" hides the difference between offers (B49, B51).
pub(crate) fn price_text(v: f64, currency: &str) -> String {
    match crate::v2types::per_chaos(v, currency) {
        Some(n) => format!("{n} per"),
        None => amount_text(v),
    }
}

/// "12.50" -> "12.5", "3.00" -> "3"; whole numbers stay as they are.
pub(crate) fn trim_zeros(s: String) -> String {
    if s.contains('.') {
        s.trim_end_matches('0').trim_end_matches('.').to_string()
    } else {
        s
    }
}

/// Test helpers for the visual checks: second display only, screenshot of one screen region.
#[cfg(test)]
pub(crate) mod testutil {
    use windows::core::BOOL;
    use windows::Win32::Foundation::{LPARAM, RECT};
    use windows::Win32::Graphics::Gdi::{
        BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, DeleteDC, DeleteObject, EnumDisplayMonitors, GetDC,
        GetDIBits, GetMonitorInfoW, ReleaseDC, SelectObject, BITMAPINFO, BITMAPINFOHEADER, CAPTUREBLT, DIB_RGB_COLORS,
        HDC, HMONITOR, MONITORINFO, SRCCOPY,
    };
    use windows::Win32::UI::WindowsAndMessaging::{DispatchMessageW, PeekMessageW, TranslateMessage, MSG, PM_REMOVE};

    /// Rect of the first NON-primary monitor (the "Beyond TV"), None when there is only one.
    pub fn second_display() -> Option<RECT> {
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
        second
    }

    pub fn pump(ms: u64) {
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
    }

    /// Screenshot of screen region (x, y, w, h) -> PNG at `out`. Caller makes sure it is on the second display.
    pub fn shot(x: i32, y: i32, w: i32, h: i32, out: &std::path::Path) {
        unsafe {
            let sdc = GetDC(None);
            let mdc = CreateCompatibleDC(Some(sdc));
            let bmp = CreateCompatibleBitmap(sdc, w, h);
            let old = SelectObject(mdc, bmp.into());
            BitBlt(mdc, 0, 0, w, h, Some(sdc), x, y, SRCCOPY | CAPTUREBLT).unwrap();
            SelectObject(mdc, old);
            let mut bi = BITMAPINFO::default();
            bi.bmiHeader = BITMAPINFOHEADER { biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32, biWidth: w, biHeight: -h, biPlanes: 1, biBitCount: 32, ..Default::default() };
            let mut buf = vec![0u8; (w * h * 4) as usize];
            GetDIBits(mdc, bmp, 0, h as u32, Some(buf.as_mut_ptr() as *mut _), &mut bi, DIB_RGB_COLORS);
            for p in buf.chunks_exact_mut(4) {
                p.swap(0, 2);
                p[3] = 255;
            }
            if let Some(dir) = out.parent() {
                let _ = std::fs::create_dir_all(dir);
            }
            image::save_buffer(out, &buf, w as u32, h as u32, image::ExtendedColorType::Rgba8).unwrap();
            let _ = DeleteObject(bmp.into());
            let _ = DeleteDC(mdc);
            ReleaseDC(None, sdc);
        }
    }

    /// Last canvas frame -> PNG, over a dark grey background (premultiplied: out = src + bg * (1 - a)).
    pub fn save_canvas(c: &super::Canvas, out: &std::path::Path) {
        let (w, h) = c.pixel_size();
        let mut buf = Vec::with_capacity((w * h * 4) as usize);
        for y in 0..h {
            for x in 0..w {
                let [b, g, r, a] = c.pixel(x, y).unwrap();
                let bg = 0x20u16 * (255 - a as u16) / 255;
                buf.extend([(r as u16 + bg).min(255) as u8, (g as u16 + bg).min(255) as u8, (b as u16 + bg).min(255) as u8, 255]);
            }
        }
        if let Some(dir) = out.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        image::save_buffer(out, &buf, w as u32, h as u32, image::ExtendedColorType::Rgba8).unwrap();
    }

    pub fn shots_dir() -> std::path::PathBuf {
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("recon").join("v2-shots")
    }

    pub fn v3_shots_dir() -> std::path::PathBuf {
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("recon").join("v3-shots")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn amount_texts() {
        assert_eq!(amount_text(606.0), "606");
        assert_eq!(amount_text(100.0), "100");
        assert_eq!(amount_text(1234.6), "1235");
        assert_eq!(amount_text(40.5), "40.5");
        assert_eq!(amount_text(40.04), "40");
        assert_eq!(amount_text(4.851), "4.85");
        assert_eq!(amount_text(3.0), "3");
        assert_eq!(amount_text(0.25), "0.25");
        assert_eq!(amount_text(0.004), "<0.01");
        assert_eq!(amount_text(0.0), "0");
        assert_eq!(amount_text(f64::NAN), "?");
        assert_eq!(trim_zeros("10".into()), "10");
    }

    /// B49/B51: rates below 0.5 chaos read as "N per" chaos, so cheap offers can be told apart.
    #[test]
    fn price_texts_per_chaos() {
        assert_eq!(price_text(1.0 / 68.0, "chaos"), "68 per");
        assert_eq!(price_text(1.0 / 70.0, "chaos"), "70 per");
        assert_eq!(price_text(1.0 / 65.0, "chaos"), "65 per");
        assert_eq!(price_text(0.0147, "chaos"), "68 per");
        assert_eq!(price_text(0.08, "chaos"), "12.5 per");
        assert_eq!(price_text(0.5, "chaos"), "0.5");
        // B51: 0.5..1 chaos stays plain so 5:4 / 6:5 ratios stay apart; below 0.5 N gets 2 decimals under 10
        assert_eq!(price_text(0.8, "chaos"), "0.8");
        assert_eq!(price_text(0.833, "chaos"), "0.83");
        assert_eq!(price_text(0.9, "chaos"), "0.9");
        assert_eq!(price_text(0.99, "chaos"), "0.99");
        assert_eq!(price_text(0.45, "chaos"), "2.22 per");
        assert_eq!(price_text(0.4, "chaos"), "2.5 per");
        assert_eq!(price_text(1.0 / 15.0, "chaos"), "15 per");
        assert_eq!(price_text(1.0 / 12.34, "chaos"), "12.3 per");
        assert_eq!(price_text(0.0001, "chaos"), "10000 per");
        // 1 chaos and up, other currencies, odd values: unchanged
        assert_eq!(price_text(1.0, "chaos"), "1");
        assert_eq!(price_text(124.92, "chaos"), "125");
        assert_eq!(price_text(0.5, "divine"), "0.5");
        assert_eq!(price_text(0.0, "chaos"), "0");
        assert_eq!(price_text(f64::NAN, "chaos"), "?");
    }

    /// The embedded Fontin loads in memory, has the families the formats ask for, and the formats use it.
    #[test]
    fn fontin_loads_from_memory() {
        let dw: IDWriteFactory = unsafe { DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED) }.unwrap();
        let coll = load_fontin(&dw).expect("load");
        for fam in [w!("Fontin SmallCaps"), w!("Fontin")] {
            let (mut idx, mut exists) = (0u32, windows::core::BOOL(0));
            unsafe { coll.FindFamilyName(fam, &mut idx, &mut exists) }.unwrap();
            assert!(exists.as_bool());
        }
        let c = Canvas::new().expect("canvas");
        assert!(c.uses_fontin());
        for f in &c.formats {
            let n = unsafe { f.GetFontFamilyNameLength() } as usize;
            let mut buf = vec![0u16; n + 1];
            unsafe { f.GetFontFamilyName(&mut buf) }.unwrap();
            assert_eq!(String::from_utf16_lossy(&buf[..n]), FONT_FAMILY);
        }
        // really Fontin: the same text measures differently in Segoe UI
        let mut c = c;
        let fontin_w = c.measure("48% increased Physical Damage", TextStyle::Row);
        let segoe = text_format(&dw, None, 16.0, DWRITE_FONT_WEIGHT_NORMAL).unwrap();
        let s = wide("48% increased Physical Damage");
        let layout = unsafe { dw.CreateTextLayout(&s, &segoe, 100_000.0, 100.0) }.unwrap();
        let mut m = DWRITE_TEXT_METRICS::default();
        unsafe { layout.GetMetrics(&mut m) }.unwrap();
        assert!((fontin_w - m.widthIncludingTrailingWhitespace).abs() > 2.0, "{fontin_w} vs {}", m.widthIncludingTrailingWhitespace);
    }

    #[test]
    fn v3_colours() {
        assert_eq!(rarity_colour(Rarity::Unique), 0xaf6025);
        assert_eq!(rarity_colour(Rarity::Rare), 0xffff77);
        assert_eq!(rarity_colour(Rarity::Magic), 0x8888ff);
        assert_eq!(rarity_colour(Rarity::Normal), 0xc8c8c8);
        assert_eq!(rarity_colour(Rarity::Gem), 0x1ba29b);
        assert_eq!(rarity_colour(Rarity::Currency), 0xaa9e82);
        assert_eq!((MOD_BLUE, LABEL, VALUE, GOLD_FRAME, BODY), (0x8888ff, 0x7f7f7f, 0xffffff, 0xa88a45, 0));
        assert!((BODY_ALPHA - 0.9).abs() < 1e-6);
        // leaf scroll only on rare / unique plates
        assert!(plate_look(Rarity::Rare).leaf && plate_look(Rarity::Unique).leaf);
        assert!(!plate_look(Rarity::Gem).leaf && !plate_look(Rarity::Magic).leaf && !plate_look(Rarity::Currency).leaf);
        assert!(plate_inset(56.0) > plate_inset(30.0) && plate_inset(500.0) <= 40.0);
    }

    /// Plate, separator, gold frame and check box draw offscreen where they should.
    #[test]
    fn v3_helpers_draw() {
        let mut c = Canvas::new().expect("canvas");
        c.begin(300.0, 120.0, 96).expect("begin");
        c.header_plate(RectF::new(0.0, 0.0, 300.0, 56.0), Rarity::Rare);
        c.separator(80.0, Rarity::Rare);
        c.gold_frame(RectF::new(100.0, 90.0, 200.0, 110.0), false);
        c.checkbox(RectF::new(20.0, 90.0, 36.0, 106.0), true);
        c.header_plate(RectF::new(0.0, 0.0, 0.0, 0.0), Rarity::Gem); // empty: nothing, no panic
        c.end().expect("end");
        let fill = c.pixel(150, 20).unwrap();
        assert_eq!(fill[3], 255, "plate is opaque");
        assert!(fill[2] > fill[0], "plate fill is warm (rare): {fill:?}");
        // ornament at the left end: bright gold somewhere in the first ornament_w DIPs
        let ow = ornament_w(56.0) as i32;
        let gold = (2..ow + 2).flat_map(|x| (4..52).map(move |y| (x, y))).filter_map(|(x, y)| c.pixel(x, y)).any(|p| p[2] > 0xd0 && p[1] > 0x90);
        assert!(gold, "leaf ornament drawn");
        // separator: solid in the middle, gone at the edges
        assert!(c.pixel(150, 80).unwrap()[3] > 200);
        assert_eq!(c.pixel(5, 80).unwrap()[3], 0);
        // gold frame: left edge line, inside untouched
        assert!(c.pixel(100, 100).unwrap()[3] > 150);
        assert_eq!(c.pixel(150, 100).unwrap()[3], 0);
        // check box: dark inside with a gold check mark through the middle
        let check = (20..36).flat_map(|x| (90..106).map(move |y| (x, y))).filter_map(|(x, y)| c.pixel(x, y)).any(|p| p[2] > 0xc0 && p[1] > 0x90);
        assert!(check);
    }

    #[test]
    fn time_ago_edges() {
        assert_eq!(time_ago(0, 86_399), "23 h ago");
        assert_eq!(time_ago(i64::MIN, 0), "106751991167300 d ago");
        assert_eq!(time_ago(i64::MAX, 0), "now");
    }

    #[test]
    fn px_rounding() {
        assert_eq!(to_px(460.0, 120), 575);
        assert_eq!(to_px(10.1, 96), 11);
        assert_eq!(to_px(0.0, 96), 1);
    }

    /// Offscreen: draw into the DIB at 125 % and read pixels back (no window).
    #[test]
    fn canvas_draws_into_dib() {
        let mut c = Canvas::new().expect("canvas");
        c.begin(100.0, 50.0, 120).expect("begin");
        assert_eq!(c.pixel_size(), (125, 63));
        c.fill_rounded(RectF::new(0.0, 0.0, 100.0, 50.0), 8.0, GRAY_800, 1.0);
        c.fill(RectF::new(10.0, 10.0, 20.0, 20.0), 0xff0000, 1.0);
        c.text("Hello", RectF::new(30.0, 0.0, 100.0, 50.0), TextStyle::Row, GRAY_200, Align::Left);
        c.icon(&IconId::new("chaos"), None, RectF::new(60.0, 20.0, 80.0, 40.0), GOLD);
        c.end().expect("end");
        // corner stays transparent (rounded), centre is the panel colour, red square is red (BGRA)
        assert_eq!(c.pixel(0, 0).unwrap()[3], 0);
        assert_eq!(c.pixel(62, 2).unwrap(), [0x48, 0x37, 0x2d, 255]);
        assert_eq!(c.pixel(18, 18).unwrap(), [0, 0, 255, 255]);
        assert!(c.measure("Hello", TextStyle::Row) > 20.0);
        assert!(c.measure("Hello", TextStyle::Big) > c.measure("Hello", TextStyle::Small));
        assert_eq!(c.measure("", TextStyle::Row), 0.0);
        // a real icon: 2x2 opaque white, then a size change re-makes the DIB
        let img = IconImage { width: 2, height: 2, bgra_premul: vec![255; 16] };
        c.begin(40.0, 40.0, 96).expect("begin 2");
        c.icon(&IconId::new("white"), Some(&img), RectF::new(0.0, 0.0, 40.0, 40.0), GOLD);
        c.end().expect("end 2");
        assert_eq!(c.pixel_size(), (40, 40));
        assert_eq!(c.pixel(20, 20).unwrap(), [255, 255, 255, 255]);
        // broken image (too few bytes) -> text fallback, no panic
        let bad = IconImage { width: 8, height: 8, bgra_premul: vec![0; 4] };
        c.begin(40.0, 40.0, 96).expect("begin 3");
        c.icon(&IconId::new("bad"), Some(&bad), RectF::new(0.0, 0.0, 40.0, 40.0), GOLD);
        c.end().expect("end 3");
        // drawing outside begin/end does nothing
        c.fill(RectF::new(0.0, 0.0, 40.0, 40.0), 0xff0000, 1.0);
        assert!(c.end().is_err());
    }
}

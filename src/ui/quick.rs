//! Quick popup v2 (owner: render, HIGH), v3 PoE tooltip look: see-through black body, header plate in the
//! rarity's colours with the title centred, the league small and faint under it, big price + currency icon,
//! text lines, a separator, up to 10 listing / bulk rows (amount + icon, stock for bulk, "5 min ago", "N listed").
//! Same rules as popup.rs: WS_EX_TOPMOST|NOACTIVATE|TOOLWINDOW|LAYERED|TRANSPARENT, SW_SHOWNOACTIVATE,
//! MA_NOACTIVATE, HTTRANSPARENT; never takes focus; auto-hide after `seconds`. Drawn with ui::draw::Canvas.
//! If the Canvas can not be made (no D2D) it falls back to the v1 text popup (popup.rs) with `text_lines()`.

use crate::icons::{IconImage, Icons};
use crate::popup::Popup;
use crate::types::{AppError, Rarity, Rect, Result};
use crate::ui::draw::{
    amount_text, monitor_for, place, plate_inset, price_text, rarity_colour, time_ago, to_px, Align, Canvas, RectF,
    TextStyle, BODY, BODY_ALPHA, FAINT, LABEL, MOD_BLUE, SOFT, VALUE,
};
use crate::v2types::{now_unix, IconId, Listing, QuickRows, QuickView, Sort};
use std::collections::HashMap;
use std::sync::Arc;
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{GetLastError, ERROR_CLASS_ALREADY_EXISTS, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, IsWindowVisible, KillTimer, RegisterClassW, SetTimer, SetWindowPos, ShowWindow,
    HTTRANSPARENT, HWND_TOPMOST, MA_NOACTIVATE, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SW_HIDE, SW_SHOWNOACTIVATE,
    WM_DPICHANGED, WM_MOUSEACTIVATE, WM_NCHITTEST, WM_TIMER, WNDCLASSW, WS_EX_LAYERED, WS_EX_NOACTIVATE,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
};

const TIMER_HIDE: usize = 1;
const MAX_ROWS: usize = 10;
// layout in DIPs
const PAD: f32 = 12.0;
/// 1-line header plate.
const PLATE_H: f32 = 36.0;
/// League line under the plate (only when there is a league).
const LEAGUE_H: f32 = 20.0;
const BIG_H: f32 = 40.0;
const BIG_ICON: f32 = 30.0;
const LINE_H: f32 = 19.0;
const HEAD_H: f32 = 24.0;
const ROW_H: f32 = 24.0;
const ICON: f32 = 20.0;
const AMOUNT_W: f32 = 56.0;
/// Time column ("10 min ago" in Fontin needs ~80).
const TIME_W: f32 = 92.0;
const MIN_W: f32 = 240.0;
const ROWS_MIN_W: f32 = 300.0;
const MAX_W: f32 = 480.0;
/// Gap between the lines above and the rows header, with the separator in the middle.
const SEP_GAP: f32 = 9.0;
const GAP: f32 = 8.0;

pub struct QuickPopup {
    /// v1 text popup: used when D2D drawing fails.
    fallback: Popup,
    /// Our own layered window (UpdateLayeredWindow; the v1 popup uses SetLayeredWindowAttributes, can't share).
    hwnd: isize,
    canvas: Option<Canvas>,
    /// What is showing (for `refresh`); None after a fallback show.
    shown: Option<(QuickView, Option<Rect>)>,
}

impl QuickPopup {
    /// Called once on the UI thread.
    pub fn create() -> Result<QuickPopup> {
        let fallback = Popup::create()?;
        let hwnd = match create_window() {
            Ok(h) => h,
            Err(e) => {
                crate::log::write(format!("quick popup window failed, using the text popup: {e}"));
                0
            }
        };
        let canvas = match Canvas::new() {
            Ok(c) => Some(c),
            Err(e) => {
                crate::log::write(format!("Direct2D canvas failed, using the text popup: {e}"));
                None
            }
        };
        Ok(QuickPopup { fallback, hwnd, canvas, shown: None })
    }

    /// Show `v` next to `near` (SCREEN coords) for `seconds`. A new show replaces the old one.
    pub fn show(&mut self, v: &QuickView, icons: &mut Icons, near: Option<Rect>, seconds: u32) {
        self.show_inner(v, Some(icons), near, seconds);
    }

    /// Text only ("working...", busy, errors).
    pub fn show_text(&mut self, title: &str, lines: &[String], near: Option<Rect>, seconds: u32) {
        let v = QuickView { title: title.to_string(), rarity: Rarity::Unknown, lines: lines.to_vec(), ..Default::default() };
        self.show_inner(&v, None, near, seconds);
    }

    fn show_inner(&mut self, v: &QuickView, icons: Option<&mut Icons>, near: Option<Rect>, seconds: u32) {
        match self.render(v, icons, near) {
            Ok(()) => {
                self.fallback.hide();
                self.shown = Some((v.clone(), near));
                let h = HWND(self.hwnd as *mut _);
                unsafe {
                    let _ = SetWindowPos(h, Some(HWND_TOPMOST), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
                    let _ = ShowWindow(h, SW_SHOWNOACTIVATE);
                    SetTimer(Some(h), TIMER_HIDE, seconds.max(1).saturating_mul(1000), None);
                }
            }
            Err(e) => {
                if self.hwnd != 0 && self.canvas.is_some() {
                    crate::log::write(format!("quick popup draw failed, text popup instead: {e}"));
                }
                self.hide_own();
                self.shown = None;
                self.fallback.show_rarity(&v.title, &v.text_lines(), near, seconds, v.rarity);
            }
        }
    }

    /// Draw `v` and move/size the window (UpdateLayeredWindow). Does not show it.
    fn render(&mut self, v: &QuickView, icons: Option<&mut Icons>, near: Option<Rect>) -> Result<()> {
        if self.hwnd == 0 {
            return Err(AppError::Other("no quick popup window".into()));
        }
        let Some(c) = self.canvas.as_mut() else { return Err(AppError::Other("no canvas".into())) };
        let imgs = load_icons(v, icons);
        let (mon, dpi) = monitor_for(near);
        draw_quick(c, v, &imgs, dpi, now_unix())?;
        let (pw, ph) = c.pixel_size();
        let (x, y) = place(near, pw, ph, mon, to_px(GAP, dpi));
        c.present(self.hwnd, x, y)
    }

    /// Redraw what is showing (an icon arrived). No-op when hidden; does not restart the hide timer.
    pub fn refresh(&mut self, icons: &mut Icons) {
        if self.hwnd == 0 || !unsafe { IsWindowVisible(HWND(self.hwnd as *mut _)) }.as_bool() {
            return;
        }
        let Some((v, near)) = self.shown.clone() else { return };
        if let Err(e) = self.render(&v, Some(icons), near) {
            crate::log::write(format!("quick popup refresh failed: {e}"));
        }
    }

    pub fn hide(&mut self) {
        self.hide_own();
        self.fallback.hide();
    }

    fn hide_own(&mut self) {
        if self.hwnd != 0 {
            hide_window(HWND(self.hwnd as *mut _));
        }
    }

    #[cfg(test)]
    fn hwnd(&self) -> isize {
        self.hwnd
    }
}

fn create_window() -> Result<isize> {
    let hinst = unsafe { GetModuleHandleW(None) }?;
    let class = w!("PoePadPriceCheckQuick");
    let wc = WNDCLASSW { lpfnWndProc: Some(wndproc), hInstance: hinst.into(), lpszClassName: class, ..Default::default() };
    if unsafe { RegisterClassW(&wc) } == 0 && unsafe { GetLastError() } != ERROR_CLASS_ALREADY_EXISTS {
        return Err(AppError::Other("RegisterClassW(quick popup) failed".into()));
    }
    let ex = WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_LAYERED | WS_EX_TRANSPARENT;
    let hwnd = unsafe { CreateWindowExW(ex, class, PCWSTR::null(), WS_POPUP, 0, 0, 1, 1, None, None, Some(hinst.into()), None) }?;
    Ok(hwnd.0 as isize)
}

fn hide_window(hwnd: HWND) {
    unsafe {
        let _ = KillTimer(Some(hwnd), TIMER_HIDE);
        let _ = ShowWindow(hwnd, SW_HIDE);
    }
}

/// Only touches the window itself (never app.rs state).
unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_TIMER if wp.0 == TIMER_HIDE => {
            hide_window(hwnd);
            LRESULT(0)
        }
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        WM_NCHITTEST => LRESULT(HTTRANSPARENT as isize),
        // size + DPI come from show() for the target monitor
        WM_DPICHANGED => LRESULT(0),
        _ => unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
}

type IconMap = HashMap<IconId, Option<Arc<IconImage>>>;

/// Every icon the view needs, looked up once (Icons::get never blocks).
fn load_icons(v: &QuickView, icons: Option<&mut Icons>) -> IconMap {
    let mut ids: Vec<IconId> = Vec::new();
    if let Some(p) = &v.price {
        ids.push(p.currency.clone());
    }
    match &v.rows {
        QuickRows::None => {}
        QuickRows::Listings(s) => ids.extend(s.rows.iter().take(MAX_ROWS).map(|l| IconId::new(&l.price_currency))),
        QuickRows::Bulk(b) => ids.push(IconId::new(&b.have)),
    }
    let mut out = IconMap::new();
    match icons {
        Some(icons) => {
            for id in ids {
                if !out.contains_key(&id) && !id.as_str().is_empty() {
                    let img = icons.get(&id);
                    out.insert(id, img);
                }
            }
        }
        None => {}
    }
    out
}

fn img<'a>(m: &'a IconMap, id: &IconId) -> Option<&'a IconImage> {
    m.get(id).and_then(|o| o.as_deref())
}

/// Width taken by an icon slot: the icon, or its fallback text when there is no image yet.
fn icon_w(c: &mut Canvas, m: &IconMap, id: &IconId, size: f32) -> f32 {
    if img(m, id).is_some() {
        size
    } else {
        size.max(c.measure(&crate::icons::fallback_text(id.as_str()), TextStyle::Small) + 2.0)
    }
}

/// Rows part: header text left/right, row count, note under the rows.
struct RowsPart {
    head_left: String,
    head_right: String,
    count: usize,
    note: Option<String>,
}

fn rows_part(v: &QuickView) -> Option<RowsPart> {
    let (head_left, head_right, count, note) = match &v.rows {
        QuickRows::None => return None,
        QuickRows::Listings(s) => {
            let left = if s.sort == Sort::Newest { "Newest listings" } else { "Cheapest listings" };
            (left.to_string(), format!("{} listed", s.total), s.rows.len().min(MAX_ROWS), s.note.clone())
        }
        QuickRows::Bulk(b) => {
            let mut right = format!("{} listed", b.total);
            if b.dropped > 0 {
                right.push_str(&format!(", {} too cheap hidden", b.dropped));
            }
            (format!("Bulk offers, price in {}", b.have), right, b.rows.len().min(MAX_ROWS), b.note.clone())
        }
    };
    // from_rare / price_quick_in already copy the note into the lines (maybe as "trade: <note>"): don't show it twice
    let had_note = note.is_some();
    let note = note.filter(|n| !v.lines.iter().any(|l| l.contains(n.as_str())));
    let note = if count == 0 && !had_note { Some("no listings".to_string()) } else { note };
    // trade busy/failed: "0 listed" would read as "nothing for sale"; the note says what happened
    let head_right = if count == 0 && had_note && head_right.starts_with("0 ") { String::new() } else { head_right }; // a real total (fetch failed) stays
    Some(RowsPart { head_left, head_right, count, note })
}

/// Plate + the league line under it (when there is a league).
fn head_h(v: &QuickView) -> f32 {
    PLATE_H + if v.league.is_empty() { 0.0 } else { LEAGUE_H }
}

/// Size (DIPs) of the popup for `v`.
fn layout_size(c: &mut Canvas, v: &QuickView, imgs: &IconMap) -> (f32, f32) {
    let rows = rows_part(v);
    let mut w = c.measure(&v.title, TextStyle::Title) + 2.0 * plate_inset(PLATE_H) + 2.0;
    if !v.league.is_empty() {
        w = w.max(c.measure(&v.league, TextStyle::Small) + 2.0 * PAD);
    }
    let mut h = head_h(v) + PAD * 0.5;
    if let Some(p) = &v.price {
        let pw = c.measure(&price_text(p.amount, p.currency.as_str()), TextStyle::Big) + 8.0 + icon_w(c, imgs, &p.currency, BIG_ICON) + 2.0 * PAD;
        w = w.max(pw + 80.0);
        h += BIG_H;
    }
    for l in &v.lines {
        w = w.max(c.measure(l, TextStyle::Small) + 2.0 * PAD);
        h += LINE_H;
    }
    let min_w = if let Some(r) = &rows {
        h += SEP_GAP + HEAD_H + ROW_H * r.count as f32 + if r.note.is_some() { LINE_H } else { 0.0 };
        w = w.max(c.measure(&r.head_left, TextStyle::Small) + c.measure(&r.head_right, TextStyle::Small) + 2.0 * PAD + 16.0);
        ROWS_MIN_W
    } else {
        MIN_W
    };
    h += PAD * 0.75;
    (w.clamp(min_w, MAX_W).ceil(), h.ceil())
}

/// Draw the whole popup into the canvas (begin .. end).
fn draw_quick(c: &mut Canvas, v: &QuickView, imgs: &IconMap, dpi: u32, now: i64) -> Result<()> {
    let (w, h) = layout_size(c, v, imgs);
    c.begin(w, h, dpi)?;
    c.fill(RectF::new(0.0, 0.0, w, h), BODY, BODY_ALPHA);
    // header plate with the title centred, the league small and faint under it
    c.header_plate(RectF::new(0.0, 0.0, w, PLATE_H), v.rarity);
    let inset = plate_inset(PLATE_H);
    c.text(&v.title, RectF::new(inset, 3.0, w - inset, PLATE_H - 3.0), TextStyle::Title, rarity_colour(v.rarity), Align::Centre);
    c.text(&v.league, RectF::new(PAD, PLATE_H, w - PAD, PLATE_H + LEAGUE_H), TextStyle::Small, LABEL, Align::Centre);
    let mut y = head_h(v) + PAD * 0.5;

    if let Some(p) = &v.price {
        let txt = price_text(p.amount, p.currency.as_str());
        let aw = c.measure(&txt, TextStyle::Big);
        c.text(&txt, RectF::new(PAD, y, PAD + aw + 2.0, y + BIG_H), TextStyle::Big, VALUE, Align::Left);
        let ix = PAD + aw + 8.0;
        let iy = y + (BIG_H - BIG_ICON) / 2.0;
        c.icon(&p.currency, img(imgs, &p.currency), RectF::new(ix, iy, ix + BIG_ICON, iy + BIG_ICON), VALUE);
        c.text("poe.ninja", RectF::new(PAD, y, w - PAD, y + BIG_H), TextStyle::Small, FAINT, Align::Right);
        y += BIG_H;
    }
    for l in &v.lines {
        c.text(l, RectF::new(PAD, y, w - PAD, y + LINE_H), TextStyle::Small, SOFT, Align::Left);
        y += LINE_H;
    }

    if let Some(part) = rows_part(v) {
        c.separator(y + SEP_GAP / 2.0 - 0.5, v.rarity); // 1-DIP line centred in the gap
        y += SEP_GAP;
        c.text(&part.head_left, RectF::new(PAD, y, w - PAD, y + HEAD_H), TextStyle::Small, LABEL, Align::Left);
        let rw = c.measure(&part.head_right, TextStyle::Small) + 2.0;
        c.text(&part.head_right, RectF::new(w - PAD - rw, y, w - PAD, y + HEAD_H), TextStyle::Small, LABEL, Align::Right);
        y += HEAD_H;
        match &v.rows {
            QuickRows::Listings(s) => {
                for (i, l) in s.rows.iter().take(MAX_ROWS).enumerate() {
                    stripe(c, i, y, w);
                    listing_row(c, l, imgs, y, w, now);
                    y += ROW_H;
                }
            }
            QuickRows::Bulk(b) => {
                let have = IconId::new(&b.have);
                let col = bulk_amount_w(c, b);
                for (i, o) in b.rows.iter().take(MAX_ROWS).enumerate() {
                    stripe(c, i, y, w);
                    let colour = if o.market { MOD_BLUE } else { VALUE };
                    let x = amount_and_icon(c, &price_text(o.rate, &b.have), col, &have, imgs, y, colour);
                    let mid = if o.market { "poe.ninja rate".to_string() } else { format!("stock {}", o.stock) };
                    let right = if o.market { String::new() } else { o.indexed.map(|t| time_ago(t, now)).unwrap_or_default() };
                    let mid_r = if right.is_empty() { w - PAD } else { w - PAD - TIME_W };
                    c.text(&mid, RectF::new(x, y, mid_r, y + ROW_H), TextStyle::Small, if o.market { MOD_BLUE } else { LABEL }, Align::Left);
                    c.text(&right, RectF::new(w - PAD - TIME_W, y, w - PAD, y + ROW_H), TextStyle::Small, FAINT, Align::Right);
                    y += ROW_H;
                }
            }
            QuickRows::None => {}
        }
        if let Some(n) = &part.note {
            c.text(n, RectF::new(PAD, y, w - PAD, y + LINE_H), TextStyle::Small, LABEL, Align::Left);
        }
    }
    c.end()
}

/// Very faint band on every other row (PoE has none; this only helps the eye follow a row).
fn stripe(c: &mut Canvas, i: usize, y: f32, w: f32) {
    if i % 2 == 1 {
        c.fill_gradient(RectF::new(0.0, y, w, y + ROW_H), false, &[(0.0, VALUE, 0.0), (0.2, VALUE, 0.035), (0.8, VALUE, 0.035), (1.0, VALUE, 0.0)]);
    }
}

/// Amount column width for bulk rows: wide enough for "10000 per".
fn bulk_amount_w(c: &mut Canvas, b: &crate::v2types::BulkSet) -> f32 {
    b.rows.iter().take(MAX_ROWS).fold(AMOUNT_W, |m, o| m.max(c.measure(&price_text(o.rate, &b.have), TextStyle::Row) + 2.0))
}

/// Amount text right-aligned in a `col` wide column, then the currency icon. Returns the x where the next text can start.
fn amount_and_icon(c: &mut Canvas, txt: &str, col: f32, id: &IconId, imgs: &IconMap, y: f32, colour: u32) -> f32 {
    c.text(txt, RectF::new(PAD, y, PAD + col, y + ROW_H), TextStyle::Row, colour, Align::Right);
    let ix = PAD + col + 6.0;
    let iy = y + (ROW_H - ICON) / 2.0;
    c.icon(id, img(imgs, id), RectF::new(ix, iy, ix + ICON, iy + ICON), colour);
    ix + icon_w(c, imgs, id, ICON) + 10.0
}

/// Extra facts of a listing ("x20", "lv 21 q 20", "ilvl 84").
fn listing_extra(l: &Listing) -> String {
    let mut parts = Vec::new();
    if let Some(s) = l.stack_size.filter(|s| *s > 1) {
        parts.push(format!("x{s}"));
    }
    if let Some(g) = l.gem_level {
        parts.push(format!("lv {g}"));
    }
    if let Some(q) = l.gem_quality.filter(|q| *q > 0) {
        parts.push(format!("q {q}"));
    }
    if let Some(i) = l.item_level {
        parts.push(format!("ilvl {i}"));
    }
    parts.join("  ")
}

fn listing_row(c: &mut Canvas, l: &Listing, imgs: &IconMap, y: f32, w: f32, now: i64) {
    let id = IconId::new(&l.price_currency);
    let x = amount_and_icon(c, &amount_text(l.price_amount), AMOUNT_W, &id, imgs, y, VALUE);
    c.text(&listing_extra(l), RectF::new(x, y, w - PAD - TIME_W, y + ROW_H), TextStyle::Small, LABEL, Align::Left);
    let t = l.indexed.map(|t| time_ago(t, now)).unwrap_or_default();
    c.text(&t, RectF::new(w - PAD - TIME_W, y, w - PAD, y + ROW_H), TextStyle::Small, FAINT, Align::Right);
}

// Shared with rare_view.rs (same row look).
pub(crate) fn listing_row_at(c: &mut Canvas, l: &Listing, imgs: &HashMap<IconId, Option<Arc<IconImage>>>, i: usize, y: f32, w: f32, now: i64) {
    stripe(c, i, y, w);
    listing_row(c, l, imgs, y, w, now);
}

pub(crate) const LISTING_ROW_H: f32 = ROW_H;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::draw::testutil;
    use crate::v2types::{BulkOffer, BulkSet, ListingSet, Price};

    fn listing(amount: f64, cur: &str, ago: i64, now: i64) -> Listing {
        Listing { price_amount: amount, price_currency: cur.into(), indexed: Some(now - ago), ..Default::default() }
    }

    fn unique_view(now: i64) -> QuickView {
        let rows = vec![
            listing(4.5, "divine", 120, now),
            listing(4.7, "divine", 4000, now),
            listing(590.0, "chaos", 30, now),
            listing(5.0, "divine", 90_000, now),
            listing(1.0, "mirror", 600, now),
            listing(620.0, "chaos", 7200, now),
        ];
        QuickView {
            title: "THE COVENANT".into(),
            rarity: Rarity::Unique,
            price: Some(Price { amount: 4.85, currency: IconId::new("divine") }),
            lines: vec!["6-link: 14 div".into(), "low confidence: only 3 listed".into()],
            rows: QuickRows::Listings(ListingSet { total: 822, rows, sort: Sort::Cheapest, note: None }),
            league: "Hardcore Covens".into(),
        }
    }

    fn currency_view(now: i64) -> QuickView {
        let rows = vec![
            BulkOffer { rate: 124.0, stock: 40, indexed: Some(now - 300), market: false },
            BulkOffer { rate: 124.92, stock: 0, indexed: None, market: true },
            BulkOffer { rate: 125.5, stock: 312, indexed: Some(now - 5000), market: false },
            BulkOffer { rate: 126.0, stock: 9, indexed: Some(now - 20), market: false },
        ];
        QuickView {
            title: "DIVINE ORB".into(),
            rarity: Rarity::Currency,
            price: Some(Price { amount: 124.92, currency: IconId::new("chaos") }),
            lines: vec![],
            rows: QuickRows::Bulk(BulkSet { want: "divine".into(), have: "chaos".into(), total: 64, rows, dropped: 2, note: None }),
            league: "Covens".into(),
        }
    }

    #[test]
    fn rows_part_texts() {
        let now = 1_000_000;
        let r = rows_part(&unique_view(now)).unwrap();
        assert_eq!((r.head_left.as_str(), r.head_right.as_str(), r.count, r.note), ("Cheapest listings", "822 listed", 6, None));
        let r = rows_part(&currency_view(now)).unwrap();
        assert_eq!(r.head_right, "64 listed, 2 too cheap hidden");
        assert!(rows_part(&QuickView::default()).is_none());
        // empty listings: says so; a note already in the lines is not repeated
        let mut v = QuickView { rows: QuickRows::Listings(ListingSet::default()), ..Default::default() };
        assert_eq!(rows_part(&v).unwrap().note.as_deref(), Some("no listings"));
        assert_eq!(rows_part(&v).unwrap().head_right, "0 listed");
        v.rows = QuickRows::Listings(ListingSet { note: Some("trade busy, try again in 5 s".into()), ..Default::default() });
        assert_eq!(rows_part(&v).unwrap().note.as_deref(), Some("trade busy, try again in 5 s"));
        assert_eq!(rows_part(&v).unwrap().head_right, "", "busy: no '0 listed'");
        v.lines = vec!["trade busy, try again in 5 s".into()];
        assert_eq!(rows_part(&v).unwrap().note, None);
    }

    /// Orb of Alchemy: poe.ninja ~0.0147c, offers 1/65 .. 1/70 c.
    fn alch_view(now: i64) -> QuickView {
        let rows = vec![
            BulkOffer { rate: 1.0 / 70.0, stock: 500, indexed: Some(now - 60), market: false },
            BulkOffer { rate: 1.0 / 68.0, stock: 0, indexed: None, market: true },
            BulkOffer { rate: 1.0 / 68.0, stock: 2000, indexed: Some(now - 900), market: false },
            BulkOffer { rate: 1.0 / 65.0, stock: 120, indexed: Some(now - 4000), market: false },
            BulkOffer { rate: 0.08, stock: 3, indexed: Some(now - 10), market: false },
            BulkOffer { rate: 0.0001, stock: 1, indexed: Some(now - 10), market: false },
        ];
        QuickView {
            title: "ORB OF ALCHEMY".into(),
            rarity: Rarity::Currency,
            price: Some(Price { amount: 0.0147, currency: IconId::new("chaos") }),
            lines: vec![],
            rows: QuickRows::Bulk(BulkSet { want: "alch".into(), have: "chaos".into(), total: 41, rows, dropped: 0, note: None }),
            league: "Covens".into(),
        }
    }

    /// B49: cheap bulk offers and the big price show as "N per" chaos, each offer different; the column fits them.
    #[test]
    fn cheap_bulk_rates_readable() {
        let mut c = Canvas::new().expect("canvas");
        let v = alch_view(1_000_000);
        let QuickRows::Bulk(b) = &v.rows else { unreachable!() };
        let texts: Vec<String> = b.rows.iter().map(|o| price_text(o.rate, &b.have)).collect();
        assert_eq!(texts, ["70 per", "68 per", "68 per", "65 per", "12.5 per", "10000 per"]);
        let p = v.price.as_ref().unwrap();
        assert_eq!(price_text(p.amount, p.currency.as_str()), "68 per");
        let col = bulk_amount_w(&mut c, b);
        assert!(col >= c.measure("10000 per", TextStyle::Row), "{col}");
        // divine bulk (>= 1c) keeps the normal column
        let QuickRows::Bulk(d) = &currency_view(0).rows else { unreachable!() };
        assert_eq!(bulk_amount_w(&mut c, d), AMOUNT_W);
        draw_quick(&mut c, &v, &IconMap::new(), 96, 1_000_000).expect("draw");
    }

    /// correctness-3 / crash-2: price_quick_in puts the note in the lines as "trade: <note>"; not repeated under the rows.
    #[test]
    fn prefixed_note_not_repeated() {
        let note = "trade busy, try again in 9 s".to_string();
        let mut v = QuickView { rows: QuickRows::Bulk(BulkSet { note: Some(note.clone()), ..Default::default() }), ..Default::default() };
        v.lines = vec![format!("trade: {note}")];
        assert_eq!(rows_part(&v).unwrap().note, None);
        v.rows = QuickRows::Listings(ListingSet { note: Some("no matches".into()), ..Default::default() });
        v.lines = vec!["trade: no matches".into()];
        assert_eq!(rows_part(&v).unwrap().note, None);
        // an unrelated line keeps the note
        v.lines = vec!["6-link: 14 div".into()];
        assert_eq!(rows_part(&v).unwrap().note.as_deref(), Some("no matches"));
    }

    /// Bone Offering (samples/inventory-gem-bone-offering.jpg) with gem listings.
    fn gem_view(now: i64) -> QuickView {
        let rows = (0..5)
            .map(|i| Listing {
                gem_level: Some(20 + (i % 2) as u32),
                gem_quality: Some(if i < 2 { 20 } else { 0 }),
                ..listing([3.0, 4.0, 5.0, 1.0, 6.0][i], if i == 3 { "divine" } else { "chaos" }, 600 * (i as i64 + 1).pow(3), now)
            })
            .collect();
        QuickView {
            title: "BONE OFFERING".into(),
            rarity: Rarity::Gem,
            price: Some(Price { amount: 3.0, currency: IconId::new("chaos") }),
            lines: vec!["level 20, quality 20".into()],
            rows: QuickRows::Listings(ListingSet { total: 37, rows, sort: Sort::Cheapest, note: None }),
            league: "Covens".into(),
        }
    }

    /// v3 look offscreen: every rarity draws its plate (frame line in the plate colour at the top), black body.
    #[test]
    fn v3_plates_offscreen() {
        let mut c = Canvas::new().expect("canvas");
        let now = 1_000_000;
        for v in [unique_view(now), currency_view(now), gem_view(now), alch_view(now), QuickView { title: "Price check".into(), lines: vec!["working...".into()], ..Default::default() }] {
            draw_quick(&mut c, &v, &IconMap::new(), 96, now).expect("draw");
            let (pw, ph) = c.pixel_size();
            let frame = crate::ui::draw::plate_look(v.rarity).frame;
            let [b, g, r, a] = c.pixel(pw / 2, 2).unwrap();
            assert_eq!((r as u32, g as u32, b as u32, a), (frame >> 16, (frame >> 8) & 255, frame & 255, 255), "{}", v.title);
            let body = c.pixel(2, ph - 2).unwrap();
            assert_eq!(&body[..3], &[0, 0, 0], "{}", v.title);
            assert!((225..=235).contains(&body[3]), "{} {body:?}", v.title);
        }
    }

    /// Offscreen pictures of the v3 look (no window at all) into recon/v3-shots/.
    /// Run by hand: `cargo test --lib ui::quick::tests::v3_shots -- --ignored`.
    #[test]
    #[ignore]
    fn v3_shots() {
        let mut c = Canvas::new().expect("canvas");
        let now = 1_000_000;
        let mut icons = Icons::new(&std::env::temp_dir().join("poepc-render-test"), || {});
        let msg = QuickView { title: "Price check".into(), lines: vec!["working...".into()], ..Default::default() };
        for (name, v) in [("quick-unique", unique_view(now)), ("quick-currency", currency_view(now)), ("quick-alch", alch_view(now)), ("quick-gem", gem_view(now)), ("quick-message", msg)] {
            let imgs = load_icons(&v, Some(&mut icons)); // baked chaos/divine are there at once
            draw_quick(&mut c, &v, &imgs, 120, now).expect("draw");
            let out = testutil::v3_shots_dir().join(format!("{name}.png"));
            testutil::save_canvas(&c, &out);
            eprintln!("{name} -> {}", out.display());
        }
    }

    #[test]
    fn listing_extras() {
        let l = Listing { stack_size: Some(20), gem_level: Some(21), gem_quality: Some(20), item_level: Some(84), ..Default::default() };
        assert_eq!(listing_extra(&l), "x20  lv 21  q 20  ilvl 84");
        assert_eq!(listing_extra(&Listing { stack_size: Some(1), gem_quality: Some(0), ..Default::default() }), "");
    }

    /// Offscreen layout: sizes stay inside the limits; many rows are capped at 10; long titles do not grow past MAX_W.
    #[test]
    fn layout_sizes() {
        let mut c = Canvas::new().expect("canvas");
        let now = 1_000_000;
        let none = IconMap::new();
        let (w, h) = layout_size(&mut c, &unique_view(now), &none);
        assert!((ROWS_MIN_W..=MAX_W).contains(&w), "{w}");
        assert!(h > PLATE_H + BIG_H + 6.0 * ROW_H, "{h}");
        let mut big = unique_view(now);
        big.title = "A VERY LONG TITLE ".repeat(10);
        if let QuickRows::Listings(s) = &mut big.rows {
            s.rows = (0..40).map(|i| listing(i as f64, "chaos", 60, now)).collect();
        }
        let (w2, h2) = layout_size(&mut c, &big, &none);
        assert_eq!(w2, MAX_W);
        assert!(h2 < PLATE_H + LEAGUE_H + BIG_H + 2.0 * LINE_H + 12.0 * ROW_H + 60.0, "{h2}");
        let (w3, h3) = layout_size(&mut c, &QuickView { title: "X".into(), ..Default::default() }, &none);
        assert_eq!(w3, MIN_W);
        // the league gets its own line under the plate; the title keeps the ornaments free
        let lg = QuickView { title: "A FAIRLY LONG UNIQUE ITEM NAME".into(), league: "HC Ruthless Covens".into(), ..Default::default() };
        let (_, h4) = layout_size(&mut c, &QuickView { title: "X".into(), league: "Covens".into(), ..Default::default() }, &none);
        assert_eq!(h4 - h3, LEAGUE_H);
        let (w5, _) = layout_size(&mut c, &lg, &none);
        assert!(w5 >= c.measure(&lg.title, TextStyle::Title) + 2.0 * plate_inset(PLATE_H), "{w5}");
        // full draw works offscreen too
        draw_quick(&mut c, &big, &none, 120, now).expect("draw");
        assert_eq!(c.pixel_size().0, to_px(MAX_W, 120));
    }

    /// Visual check, run by hand: `cargo test --lib ui::quick -- --ignored --nocapture`.
    /// Shows two quick popups on the SECOND display only (skips when there is none), checks the foreground window
    /// does not change, screenshots only the popup region into recon/v2-shots/, then checks auto-hide.
    #[test]
    #[ignore]
    fn visual_quick_on_second_display() {
        use windows::Win32::Foundation::RECT;
        use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowRect};
        let Some(m) = testutil::second_display() else {
            eprintln!("no second display: skipped");
            return;
        };
        eprintln!("second display: {m:?}");
        let fg_before = unsafe { GetForegroundWindow() };
        let dir = std::env::temp_dir().join("poepc-render-test");
        let mut icons = Icons::new(&dir, || {});
        let mut p = QuickPopup::create().expect("popup");
        let h = HWND(p.hwnd() as *mut _);
        let now = now_unix();
        let near = Rect::new(m.left + 200, m.top + 200, 400, 60);
        for (name, v) in [("quick-unique", unique_view(now)), ("quick-currency", currency_view(now))] {
            p.show_text("Price check", &["working...".to_string()], Some(near), 30);
            testutil::pump(200);
            p.show(&v, &mut icons, Some(near), 30);
            testutil::pump(1200); // icons may arrive in the background
            p.refresh(&mut icons);
            testutil::pump(300);
            assert!(p.shown.is_some(), "drawn with Direct2D (not the text fallback)");
            assert!(unsafe { IsWindowVisible(h) }.as_bool());
            let mut r = RECT::default();
            unsafe { GetWindowRect(h, &mut r) }.unwrap();
            assert!(r.left >= m.left && r.right <= m.right && r.top >= m.top && r.bottom <= m.bottom, "inside second display");
            let out = testutil::shots_dir().join(format!("{name}.png"));
            testutil::shot(r.left - 16, r.top - 16, r.right - r.left + 32, r.bottom - r.top + 32, &out);
            eprintln!("{name}: rect {r:?} -> {}", out.display());
        }
        p.show(&currency_view(now), &mut icons, Some(near), 1);
        testutil::pump(1500);
        assert!(!unsafe { IsWindowVisible(h) }.as_bool(), "auto-hide");
        assert_eq!(fg_before, unsafe { GetForegroundWindow() }, "foreground window changed");
        unsafe {
            let _ = windows::Win32::UI::WindowsAndMessaging::DestroyWindow(h);
        }
    }
}

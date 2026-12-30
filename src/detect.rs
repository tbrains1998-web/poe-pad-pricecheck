//! Find the item info box in a frame (owner: vision builder).
//! Detector A from recon/ocr-capture.md section 2 (reference: recon/scratch/plate_detect.py).
//! All pixel constants were measured on a 1456x819 sample: scale them by k = frame.height / 819, because PoE
//! scales its UI with the game client HEIGHT (capture crops the frame to the game client, so frame = game).
//! Separators: thin gold lines inside the body (sample: y 186, 211, 236; runs ~90-100 px at k=1).

use crate::types::{Frame, ItemBox, Rarity, Rect};

/// Height of the sample (game client) the recon constants were measured on.
const REF_H: f32 = 819.0;

/// Mean of R,G,B per pixel (`v`) and max of R,G,B (`mx`: saturated text like teal gem names stays bright), row-major.
struct Lum {
    w: usize,
    h: usize,
    v: Vec<u8>,
    mx: Vec<u8>,
}

impl Lum {
    fn of(frame: &Frame) -> Option<Lum> {
        let (w, h) = (frame.width as usize, frame.height as usize);
        if w == 0 || h == 0 || frame.bgra.len() < w * h * 4 {
            return None;
        }
        let px = || frame.bgra.chunks_exact(4).take(w * h);
        let v = px().map(|p| ((p[0] as u16 + p[1] as u16 + p[2] as u16) / 3) as u8).collect();
        let mx = px().map(|p| p[0].max(p[1]).max(p[2])).collect();
        Some(Lum { w, h, v, mx })
    }
    /// Size factor vs the recon sample (UI size follows the client height, not the width: 21:9 / 32:9 screens).
    fn k(&self) -> f32 {
        self.h as f32 / REF_H
    }
    #[inline]
    fn at(&self, x: usize, y: usize) -> i16 {
        self.v[y * self.w + x] as i16
    }
}

/// Runs of `hit` x positions in 0..w, joining runs whose gap is <= max_gap. Inclusive (x0, x1).
fn runs(x_from: usize, x_to: usize, max_gap: usize, mut hit: impl FnMut(usize) -> bool, out: &mut Vec<(usize, usize)>) {
    out.clear();
    let mut cur: Option<(usize, usize)> = None;
    for x in x_from..x_to {
        if !hit(x) {
            continue;
        }
        cur = match cur {
            Some((s, p)) if x - p <= max_gap + 1 => Some((s, x)),
            Some(r) => {
                out.push(r);
                Some((x, x))
            }
            None => Some((x, x)),
        };
    }
    if let Some(r) = cur {
        out.push(r);
    }
}

/// v4 (owner: B6, B66, B68): is the Inventory tab open? Controller UI, two landmarks, both needed:
/// - the 12x5 inventory grid at its place in the lower left (or of a 16:9 UI centred on a wider screen): at least
///   25 of its 137 cell sides show a thin line brighter than the dark cell edge on both sides. Empty and filled
///   cells both count (B68: a full inventory still shows the lines between items). Not there on the Passives tab,
///   in town, NPC dialogs, the trade market or a fight;
/// - SOME lit (orange) tab in the top menu bar, with the dark bar and its light rule above it (recon/jewel/app/APP.md
///   section 2). Which tab is lit is not checked (its x place depends on how many tabs the account has: Inventory
///   was at +0.256 x height from the screen centre with 7 tabs, +0.190 with 8); the grid tells the tabs apart.
///   The stash view has the grid but no top bar, so it gives false (user decision B66: L2/R2 flip stash tabs there).
/// Pure, no OCR, ~2-20 ms (720..2160 high, release). false = not sure.
pub fn panel_open(frame: &Frame) -> bool {
    let Some(l) = Lum::of(frame) else { return false };
    // below ~330 px of client height the bar is too small to judge
    if l.k() < PANEL.min_k {
        return false;
    }
    inventory_grid(&l) && lit_tab(frame, &l)
}

/// The inventory grid at its place (k-scaled from the 1456x819 samples): count cell sides whose line is brighter
/// than the dark cell just inside on both sides. Items, tooltips and the stash's "Use" labels cover some sides.
fn inventory_grid(l: &Lum) -> bool {
    grid_best(l) >= GRID.min_hits
}

fn grid_best(l: &Lum) -> usize {
    // UI left-anchored, or a 16:9 UI centred on a wider screen (not seen on a real ultrawide shot yet)
    let centred = (l.w as f32 - l.h as f32 * 16.0 / 9.0) / 2.0;
    [0.0, centred].into_iter().filter(|&o| o >= 0.0).map(|o| grid_hits(l, o)).max().unwrap_or(0)
}

/// R3 (final check): keep an OPEN menu window while the Inventory tab still shows. A tooltip above a bottom-row item
/// can hide rows 0-3 (only ~15-37 sides left), so staying open needs fewer sides than opening; the Passives tab
/// (4-7 sides) and the stash (no lit bar) still close it.
pub fn panel_still_open(frame: &Frame) -> bool {
    let Some(l) = Lum::of(frame) else { return false };
    if l.k() < PANEL.min_k {
        return false;
    }
    grid_best(&l) >= GRID.keep_hits && lit_tab(frame, &l)
}

/// Cell sides (of 13x5 vertical + 6x12 horizontal) that look like a grid line. Per side, over the middle 60% of its
/// length: the line (best column/row within the slack, median along the side) is brighter than the cell edge just
/// next to it on both sides, and those edges are dark. B68: sampling right next to the line (not a quarter cell in)
/// counts filled cells too: their dark navy background reaches the line, the item art mostly stays inside (median).
fn grid_hits(l: &Lum, x_off: f32) -> usize {
    let k = l.k();
    let p = GRID.pitch * k;
    let t = ((GRID.tol * k).round() as usize).max(2); // line position slack (rounding, scaling)
    let d = ((GRID.side * k).round() as usize).max(2); // line to cell edge sample (past the line's blur)
    let reach = t + d + 1;
    let (gx, gy) = (x_off + GRID.x0 * k, GRID.y0 * k);
    let mut buf = Vec::new();
    let mut n = 0;
    for i in 0..=12 {
        let x = (gx + i as f32 * p).round() as usize;
        if x < reach || x + reach >= l.w {
            continue;
        }
        for r in 0..5 {
            let (y0, y1) = ((gy + (r as f32 + 0.2) * p) as usize, (gy + (r as f32 + 0.8) * p) as usize);
            if y1 > l.h {
                continue;
            }
            n += side_hit(&mut buf, x, t, d, |c, b| b.extend((y0..y1).map(|y| l.v[y * l.w + c]))) as usize;
        }
    }
    for j in 0..=5 {
        let y = (gy + j as f32 * p).round() as usize;
        if y < reach || y + reach >= l.h {
            continue;
        }
        for c in 0..12 {
            let (x0, x1) = ((gx + (c as f32 + 0.2) * p) as usize, (gx + (c as f32 + 0.8) * p) as usize);
            if x1 > l.w {
                continue;
            }
            n += side_hit(&mut buf, y, t, d, |r, b| b.extend_from_slice(&l.v[r * l.w + x0..r * l.w + x1])) as usize;
        }
    }
    n
}

/// One cell side across `pos` (a column for vertical sides, a row for horizontal ones): `strip(at, buf)` pushes the
/// luminances along the side at column/row `at`. Needs pos >= t + d and pos + t + d inside the frame.
fn side_hit(buf: &mut Vec<u8>, pos: usize, t: usize, d: usize, strip: impl Fn(usize, &mut Vec<u8>)) -> bool {
    let mut med = |at: usize| {
        buf.clear();
        strip(at, buf);
        let mid = buf.len() / 2;
        if buf.is_empty() { 255 } else { *buf.select_nth_unstable(mid).1 as i16 }
    };
    let (c, line) = (pos - t..=pos + t).map(|c| (c, med(c))).max_by_key(|&(_, v)| v).unwrap_or((pos, 0));
    let side = med(c - d).max(med(c + d));
    line - side > GRID.line_over_cell && side < GRID.cell_max
}

/// Inventory grid thresholds (1456x819 samples; positions and lengths scale by k).
struct GridCheck {
    /// First vertical / horizontal grid line, cell pitch (lines at x0 + i * pitch, y0 + j * pitch).
    x0: f32,
    y0: f32,
    pitch: f32,
    /// How far (x k) the line may sit from its place; how far (x k) from the line the cell edges are sampled.
    tol: f32,
    side: f32,
    /// A side counts when its line is this much brighter than the cells next to it, and those cells are this dark.
    line_over_cell: i16,
    cell_max: i16,
    /// Sides needed of 137. Measured (B68, 720..2160 high): Inventory tab 43-112 (inventory 18-100% full, also only
    /// big items, a tooltip over the two bottom rows: tests/panel_samples.rs), old 1456x819 samples 92-104, stash
    /// view 102-113 (false via the tab bar); all others <= 12 (passives 4-7, trade market 11-12, dread crop 0-12).
    min_hits: usize,
    keep_hits: usize,
}

const GRID: GridCheck = GridCheck { x0: 155.5, y0: 505.0, pitch: 42.5, tol: 2.0, side: 2.0, line_over_cell: 12, cell_max: 30, min_hits: 25, keep_hits: 12 };

/// The lit (orange) tab of the controller-UI top menu bar, with the dark bar and its light rule above it.
fn lit_tab(frame: &Frame, l: &Lum) -> bool {
    let k = l.k();
    let ky = |v: f32| ((v * k) as usize).min(l.h - 1);
    let (min_len, max_len) = ((PANEL.tab_len.0 * k) as usize, (PANEL.tab_len.1 * k).ceil() as usize);
    let mut found = Vec::new();
    for y in ky(PANEL.glow_y.0)..=ky(PANEL.glow_y.1) {
        let orange = |x: usize| {
            let [r, g, b] = frame.rgb(x as u32, y as u32);
            let (r, g, b) = (r as f32, g as f32, b as f32);
            r > 110.0 && r - b > 80.0 && g > 0.3 * r && g < 0.7 * r
        };
        // gap 2: JPEG / scaling noise inside the glow
        runs(0, l.w, 2, orange, &mut found);
        for &(x0, x1) in &found {
            let len = x1 - x0 + 1;
            if len < min_len || len > max_len {
                continue;
            }
            // the bar above the glow is dark (no game world) with a light thin rule over it
            let dark = mean_lum(&l, x0, x1, ky(PANEL.dark_y.0), ky(PANEL.dark_y.1));
            let rule = mean_lum(&l, x0, x1, ky(PANEL.rule_y.0), ky(PANEL.rule_y.1));
            if dark < PANEL.dark_max && rule > dark + PANEL.rule_over_dark {
                return true;
            }
        }
    }
    false
}

/// lit_tab thresholds (1456x819 controller-UI samples; y and lengths scale by k).
struct PanelCheck {
    min_k: f32,
    /// Rows of the active tab's orange glow (inclusive).
    glow_y: (f32, f32),
    /// Glow run length (tab width) range.
    tab_len: (f32, f32),
    /// Dark bar rows above the glow (end exclusive), and the light rule rows.
    dark_y: (f32, f32),
    rule_y: (f32, f32),
    dark_max: f32,
    rule_over_dark: f32,
}

const PANEL: PanelCheck = PanelCheck {
    min_k: 0.4,
    glow_y: (116.0, 127.0),
    tab_len: (95.0, 125.0),
    dark_y: (38.0, 50.0),
    rule_y: (29.0, 33.0),
    dark_max: 40.0,
    rule_over_dark: 15.0,
};

/// Mean luminance of columns x0..=x1, rows y0..y1 (at least one row).
fn mean_lum(l: &Lum, x0: usize, x1: usize, y0: usize, y1: usize) -> f32 {
    let y1 = y1.max(y0 + 1).min(l.h);
    let (mut sum, mut n) = (0u64, 0u64);
    for y in y0..y1 {
        for x in x0..=x1.min(l.w - 1) {
            sum += l.at(x, y) as u64;
            n += 1;
        }
    }
    if n == 0 {
        return 255.0;
    }
    sum as f32 / n as f32
}

/// B57: black out `rects` (SCREEN coords, e.g. our own visible windows) in `frame`, so find_item_box never takes our
/// own window for an item box. Uses frame.screen_x/screen_y (after the client crop); clamped to the frame.
pub fn mask_screen_rects(frame: &mut Frame, rects: &[Rect]) {
    let (fw, fh) = (frame.width as i64, frame.height as i64);
    if (frame.bgra.len() as i64) < fw * fh * 4 {
        return;
    }
    for r in rects {
        let x0 = (r.x as i64 - frame.screen_x as i64).clamp(0, fw);
        let y0 = (r.y as i64 - frame.screen_y as i64).clamp(0, fh);
        let x1 = (r.x as i64 + r.w.max(0) as i64 - frame.screen_x as i64).clamp(0, fw);
        let y1 = (r.y as i64 + r.h.max(0) as i64 - frame.screen_y as i64).clamp(0, fh);
        for y in y0..y1 {
            let row = (y * fw * 4) as usize;
            for p in frame.bgra[row + (x0 * 4) as usize..row + (x1 * 4) as usize].chunks_exact_mut(4) {
                p[..3].fill(0);
            }
        }
    }
}

/// Find the header plate + body + separators. None if no box is on screen. Never panics (also on 0x0 frames).
pub fn find_item_box(frame: &Frame) -> Option<ItemBox> {
    let lum = Lum::of(frame)?;
    let k = lum.k();
    let plate = find_plate(&lum, k)?;
    let body = body_rect(&lum, &plate);
    let separators_y = find_separators(frame, &lum, k, &plate, &body);
    Some(ItemBox { plate, body, rarity_hint: rarity_from_header(frame, &plate), separators_y })
}

/// Header plate: a long thin bright top border line and a matching bottom border line with centred bright text
/// between them (Detector A). Plate rect is border to border.
fn find_plate(l: &Lum, k: f32) -> Option<Rect> {
    let d = ((3.0 * k).round() as usize).max(1);
    if l.h <= 2 * d {
        return None;
    }
    let min_len = (150.0 * k) as usize;
    let gap = (3.0 * k) as usize;
    // one-sided edges on purpose: the plate inside is dark, the outside may be bright game world
    let mut tops: Vec<(usize, usize, usize)> = Vec::new();
    let mut bots: Vec<Vec<(usize, usize)>> = vec![Vec::new(); l.h];
    let mut buf = Vec::new();
    for y in d..l.h - d {
        runs(0, l.w, gap, |x| l.at(x, y) - l.at(x, y + d) > 20, &mut buf);
        tops.extend(buf.iter().filter(|r| r.1 - r.0 >= min_len).map(|&(a, b)| (y, a, b)));
        runs(0, l.w, gap, |x| l.at(x, y) - l.at(x, y - d) > 20, &mut buf);
        bots[y].extend(buf.iter().filter(|r| r.1 - r.0 >= min_len));
    }
    // 1-line headers (normal/magic/currency) are shorter than the 2-line rare plate: allow 14k (recon said 18k)
    let (h_min, h_max) = (14.0 * k, 60.0 * k);
    // the border runs end inside the end ornaments, by up to ~9k px depending on the scale (6k missed 800-950 high)
    let end_tol = 12.0 * k;
    let min_text_px = (30.0 * k * k) as usize;
    let mut best: Option<((u8, u8, usize), usize, Rect)> = None; // ((lit ornaments, ornament ends, score), top y, plate)
    for &(y, a0, a1) in &tops {
        let y2_from = y + h_min.ceil() as usize;
        let y2_to = (y + h_max.floor() as usize).min(l.h - 1);
        for y2 in y2_from..=y2_to {
            for &(b0, b1) in &bots[y2] {
                if (a0 as f32 - b0 as f32).abs() > end_tol || (a1 as f32 - b1 as f32).abs() > end_tol {
                    continue;
                }
                let (x0, x1) = (a0.max(b0), a1.min(b1));
                if x1 <= x0 || !header_text_ok(l, x0, x1, y, y2, min_text_px) {
                    continue;
                }
                // a real plate has its end ornaments (an unrelated line pair, e.g. a UI bar above the plate's top
                // border, does not); then prefer the full (tall) plate over a line inside it
                let (r, ends) = widen_to_border(l, k, Rect::new(x0 as i32, y as i32, (x1 - x0 + 1) as i32, (y2 - y + 1) as i32));
                // B71: ground-item labels have the same border pair + centred text, but no lit end ornaments. A
                // preference, not a gate (review: dark scenes / dark magic-normal plates can miss the test): a plate
                // with lit ornaments beats any without; with none lit it is the old ranking (no regression).
                let lit = end_ornament(l, k, &r) as u8;
                let score = (lit, ends, (x1 - x0) + 2 * (y2 - y));
                if best.is_none_or(|(s, by, _)| score > s || (score == s && y < by)) {
                    best = Some((score, y, r));
                }
            }
        }
    }
    best.map(|b| b.2)
}

/// The border-line runs stop inside the plate's end ornaments (a bright vertical bar, so no "darker below" edge):
/// ~8k px short on the left. Move each side out to the outer edge of that bar: the outermost column within 14k px
/// that is > 20 brighter than the column d further out on >= 80% of the plate rows (text next to the box only
/// covers some rows). Never moves a side in; over a bright game world there is no such edge and the side stays.
/// Also returns how many sides had that ornament edge (0-2).
fn widen_to_border(l: &Lum, k: f32, p: Rect) -> (Rect, u8) {
    let d = ((3.0 * k).round() as i32).max(1);
    let reach = (14.0 * k).round() as i32;
    let (y0, y1) = (p.y.max(0) as usize, (p.bottom().max(0) as usize).min(l.h));
    let edge = |x: i32, out: i32| {
        if x < 0 || x + out < 0 || x >= l.w as i32 || x + out >= l.w as i32 || y1 <= y0 {
            return false;
        }
        let n = (y0..y1).filter(|&y| l.at(x as usize, y) - l.at((x + out) as usize, y) > 20).count();
        n * 5 >= (y1 - y0) * 4
    };
    // reach 1 px inside too: when the run already ends at the bar's outer edge, that edge still counts
    let left = (p.x - reach..=p.x).find(|&x| edge(x, -d));
    let right = (p.right()..=p.right() + reach).rev().find(|&x| edge(x - 1, d));
    let (x0, x1) = (left.unwrap_or(p.x), right.unwrap_or(p.right()));
    (Rect::new(x0, p.y, x1 - x0, p.h), left.is_some() as u8 + right.is_some() as u8)
}

/// B71: a real header plate has a lit end ornament inside BOTH ends: a filled bar (wand/shroud/contract ~17-30k
/// wide, unique ~17k, gem ~10k) or a thin curl (currency/normal, ~16k, with dark gaps); measured on the widened
/// plate. A ground-item label has only its thin border (1-2k), dark padding, text and maybe a small icon (~4k);
/// world showing through a see-through label lights one end at most. Per column: median over the middle rows;
/// bright = >= the plate background (30th percentile of the middle) + 10, and >= 30 (the darkest plate, unique,
/// sits right at 30; near-black see-through labels let any world count as bright otherwise). Each end needs
/// >= 60% bright columns in its outer 12k (labels seen: <= 50% on at least one end).
fn end_ornament(l: &Lum, k: f32, r: &Rect) -> bool {
    let (x0, x1) = (r.x.max(0) as usize, (r.right().max(0) as usize).min(l.w));
    let (y0, y1) = (r.y.max(0) as usize + r.h.max(0) as usize / 4, (r.y.max(0) as usize + r.h.max(0) as usize * 3 / 4).min(l.h));
    if x1 <= x0 + 8 || y1 <= y0 {
        return false;
    }
    let q = (x1 - x0) / 4;
    let mut mid: Vec<u8> = (y0..y1).flat_map(|y| l.v[y * l.w + x0 + q..y * l.w + x1 - q].iter().copied()).collect();
    let p30 = mid.len() * 3 / 10;
    let thr = (*mid.select_nth_unstable(p30).1 as i16 + 10).max(30);
    let mut col = Vec::with_capacity(y1 - y0);
    let mut bright = |x: usize| {
        col.clear();
        col.extend((y0..y1).map(|y| l.v[y * l.w + x]));
        let m = col.len() / 2;
        (*col.select_nth_unstable(m).1 as i16 >= thr) as usize
    };
    let n = ((12.0 * k) as usize).max(3).min(q);
    let left = (x0..x0 + n).map(&mut bright).sum::<usize>();
    let right = (x1 - n..x1).map(&mut bright).sum::<usize>();
    left * 10 >= n * 6 && right * 10 >= n * 6
}
/// Bright pixels in the middle band must be many, centred and symmetric (kills inventory grid hits).
/// Bright = max channel > band median + 50 (at least 90). Teal gem text (~22,116,98) has an RGB mean of only
/// ~80 on a lighter teal plate: the old fixed "mean > 120" found 1 text pixel there, so gems gave no box.
fn header_text_ok(l: &Lum, x0: usize, x1: usize, y0: usize, y1: usize, min_px: usize) -> bool {
    let (h, w) = (y1 - y0, x1 - x0);
    let (by0, by1) = (y0 + (h as f32 * 0.2) as usize, y1 - (h as f32 * 0.2) as usize);
    let (bx0, bx1) = (x0 + (w as f32 * 0.1) as usize, x1 - (w as f32 * 0.1) as usize);
    if by1 <= by0 || bx1 <= bx0 {
        return false;
    }
    let bw = (bx1 - bx0) as f32;
    let mut band: Vec<u8> = (by0..by1).flat_map(|y| l.mx[y * l.w + bx0..y * l.w + bx1].iter().copied()).collect();
    let mid = band.len() / 2;
    let thr = (*band.select_nth_unstable(mid).1 as i16 + 50).max(90);
    // bright pixels per column of the band
    let mut cols = vec![0usize; bx1 - bx0];
    for y in by0..by1 {
        for (c, &v) in cols.iter_mut().zip(&l.mx[y * l.w + bx0..y * l.w + bx1]) {
            *c += (v as i16 > thr) as usize;
        }
    }
    let n: usize = cols.iter().sum();
    if n < min_px.max(1) {
        return false;
    }
    let cen = cols.iter().enumerate().map(|(i, &c)| i * c).sum::<usize>() as f32 / n as f32 / bw;
    // text extent without the outer 1% of bright pixels: one bright fleck of the (rare) plate texture near an
    // end made a 1440p 2-line plate look lopsided once colourful pixels counted as bright
    let trim = n / 100;
    let mut cum = 0;
    let mn = cols.iter().position(|&c| {
        cum += c;
        cum > trim
    });
    cum = 0;
    let mx = cols.iter().rposition(|&c| {
        cum += c;
        cum > trim
    });
    let (Some(mn), Some(mx)) = (mn, mx) else { return false };
    let (left, right) = (mn as f32 / bw, 1.0 - mx as f32 / bw);
    (cen - 0.5).abs() <= 0.08 && (left - right).abs() <= 0.12
}

/// Body under the plate: plate x +-3% of its width; bottom where the dark box ends (row median jumps up
/// after >= 4 dark rows), else a generous guess (OCR stops at the first big gap anyway).
fn body_rect(l: &Lum, plate: &Rect) -> Rect {
    let pad = (plate.w as f32 * 0.03).round() as i32;
    let bx0 = (plate.x - pad).max(0);
    let bx1 = (plate.right() + pad).min(l.w as i32);
    let top = plate.bottom().min(l.h as i32);
    let bottom = body_bottom(l, plate).unwrap_or_else(|| (plate.y + (1.6 * plate.w as f32) as i32).min(l.h as i32));
    Rect::new(bx0, top, bx1 - bx0, (bottom - top).max(0))
}

fn body_bottom(l: &Lum, plate: &Rect) -> Option<i32> {
    let (x0, x1) = (plate.x.max(0) as usize, (plate.right().max(0) as usize).min(l.w));
    if x1 <= x0 {
        return None;
    }
    // Text rows over a bright background lift the row median for up to ~10k rows (recon's "median jumps"
    // rule stopped at a text row on the sample), so the box ends only where the median stays up for 16k rows.
    let k = l.k();
    let need = ((16.0 * k) as usize).max(8);
    let mut row = Vec::with_capacity(x1 - x0);
    let (mut dark, mut bright_from, mut bright_n) = (0u32, None::<usize>, 0usize);
    for y in (plate.bottom() + 1).max(0) as usize..l.h {
        row.clear();
        row.extend_from_slice(&l.v[y * l.w + x0..y * l.w + x1]);
        let mid = row.len() / 2;
        let med = *row.select_nth_unstable(mid).1;
        if med <= 20 {
            dark += 1;
            bright_from = None;
            bright_n = 0;
            continue;
        }
        if bright_from.is_none() {
            if dark < 4 {
                continue;
            }
            bright_from = Some(y);
        }
        bright_n += 1;
        if bright_n >= need {
            return bright_from.map(|b| b as i32);
        }
    }
    None
}

/// Thin gold lines inside the body: brighter than the rows d above and below, 15-50% of the plate width
/// long, centred on the plate, gold on average. One y per line (middle of its thickness).
fn find_separators(frame: &Frame, l: &Lum, k: f32, plate: &Rect, body: &Rect) -> Vec<i32> {
    let d = ((3.0 * k).round() as usize).max(1);
    let gap = ((2.0 * k) as usize).max(1);
    let pw = plate.w as f32;
    let (x0, x1) = (body.x.max(0) as usize, (body.right().max(0) as usize).min(l.w));
    let y_from = (plate.bottom().max(0) as usize + 2 * d).max(d);
    let y_to = (body.bottom().max(0) as usize).min(l.h.saturating_sub(d));
    let mut hits: Vec<usize> = Vec::new();
    let mut buf = Vec::new();
    for y in y_from..y_to {
        let line = |x: usize| {
            let c = l.at(x, y);
            c - l.at(x, y - d) > 20 && c - l.at(x, y + d) > 20
        };
        runs(x0, x1, gap, line, &mut buf);
        let found = buf.iter().any(|&(a, b)| {
            let len = (b - a + 1) as f32;
            let cx = (a + b) as f32 / 2.0 + 0.5;
            if len < 0.15 * pw || len > 0.5 * pw || (cx - plate.cx()).abs() > 0.08 * pw {
                return false;
            }
            let (mut r, mut g, mut bl, mut n) = (0u32, 0u32, 0u32, 0u32);
            for x in a..=b {
                if line(x) {
                    let [pr, pg, pb] = frame.rgb(x as u32, y as u32);
                    r += pr as u32;
                    g += pg as u32;
                    bl += pb as u32;
                    n += 1;
                }
            }
            let (r, g, b) = (r as f32 / n as f32, g as f32 / n as f32, bl as f32 / n as f32);
            r > 60.0 && g >= 0.6 * r && g <= 1.05 * r && b <= 0.6 * r
        });
        if found {
            hits.push(y);
        }
    }
    // a line can be several rows thick: one y per group of close rows
    let mut out = Vec::new();
    let mut i = 0;
    while i < hits.len() {
        let mut j = i;
        while j + 1 < hits.len() && hits[j + 1] - hits[j] <= d {
            j += 1;
        }
        out.push(((hits[i] + hits[j]) as f32 / 2.0).round() as i32);
        i = j + 1;
    }
    out
}

/// Rarity from the header text colour inside `plate` (frame coords). Only a hint.
/// Sample only the text band (20%-80% height, 12%-88% width, pixels with max channel > 120), ratios per recon.
pub fn rarity_from_header(frame: &Frame, plate: &Rect) -> Rarity {
    let (fw, fh) = (frame.width as i32, frame.height as i32);
    if frame.bgra.len() < (fw as usize) * (fh as usize) * 4 {
        return Rarity::Unknown;
    }
    let (h, w) = (plate.h, plate.w);
    let y0 = (plate.y + (h as f32 * 0.2) as i32).clamp(0, fh);
    let y1 = (plate.bottom() - (h as f32 * 0.2) as i32).clamp(0, fh);
    let x0 = (plate.x + (w as f32 * 0.12) as i32).clamp(0, fw);
    let x1 = (plate.right() - (w as f32 * 0.12) as i32).clamp(0, fw);
    let (mut r, mut g, mut b, mut n) = (0u64, 0u64, 0u64, 0u64);
    for y in y0..y1 {
        for x in x0..x1 {
            let [pr, pg, pb] = frame.rgb(x as u32, y as u32);
            if pr.max(pg).max(pb) > 120 {
                r += pr as u64;
                g += pg as u64;
                b += pb as u64;
                n += 1;
            }
        }
    }
    if n < 20 {
        return Rarity::Unknown;
    }
    let (r, g, b) = (r as f32 / n as f32, g as f32 / n as f32, b as f32 / n as f32);
    let (mx, mn) = (r.max(g).max(b), r.min(g).min(b));
    if b > r * 1.25 && b > g * 1.1 {
        Rarity::Magic
    } else if g > r * 1.3 && b > r * 1.3 {
        Rarity::Gem
    } else if r > b * 1.6 && g > r * 0.85 {
        Rarity::Rare
    } else if r > b * 1.8 && g < r * 0.75 {
        Rarity::Unique
    } else if mx - mn < 25.0 {
        // grey: normal (#C8C8C8); weak hint, the parser decides with the text
        Rarity::Normal
    } else {
        // grey-tan (#AA9E82); weak hint
        Rarity::Currency
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    fn sample() -> Frame {
        let img = sample_img();
        let (w, h) = img.dimensions();
        Frame::from_rgba(w, h, img.into_raw())
    }

    /// samples/inventory-rare-wand.jpg (1456x819, the game client at k = 1).
    pub(crate) fn sample_img() -> image::RgbaImage {
        let p = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("samples/inventory-rare-wand.jpg");
        image::open(p).unwrap().to_rgba8()
    }

    /// Rows removed by `one_line_img` (the 2nd header line): plate becomes y 41..67 like a 1-line header.
    pub(crate) const CUT: (u32, u32) = (55, 17);

    /// The sample with its 2-line rare plate squashed to a 1-line-like 26 px plate.
    pub(crate) fn one_line_img() -> image::RgbaImage {
        let src = sample_img();
        let mut out = src.clone();
        let (cut_from, cut) = CUT;
        for y in cut_from..src.height() - cut {
            for x in 0..src.width() {
                out.put_pixel(x, y, *src.get_pixel(x, y + cut));
            }
        }
        out
    }

    /// `game` resized to gw x gh and pasted at (px, py) into a black fw x fh frame (a windowed game on a monitor).
    pub(crate) fn game_in_frame(game: &image::RgbaImage, gw: u32, gh: u32, fw: u32, fh: u32, px: u32, py: u32) -> Frame {
        let g = image::imageops::resize(game, gw, gh, image::imageops::FilterType::Lanczos3);
        let mut big = image::RgbaImage::from_pixel(fw, fh, image::Rgba([0, 0, 0, 255]));
        image::imageops::replace(&mut big, &g, px as i64, py as i64);
        Frame::from_rgba(fw, fh, big.into_raw())
    }

    /// B9: a 1-line plate in a 1600x900 game on a 32:9 (3200x900) screen. Scale must come from the height.
    #[test]
    fn one_line_plate_found_on_ultrawide() {
        let f = game_in_frame(&one_line_img(), 1600, 900, 3200, 900, 800, 0);
        let s = 900.0 / 819.0;
        let b = find_item_box(&f).expect("1-line plate not found on 32:9 frame");
        let near = |got: i32, want: f32, tol: f32, what: &str| assert!((got as f32 - want).abs() <= tol, "{what}: {got} want {want} ({b:?})");
        near(b.plate.y, 41.0 * s, 4.0 * s, "top");
        near(b.plate.bottom(), (84 - CUT.1) as f32 * s, 4.0 * s, "bottom");
        near(b.plate.x, 800.0 + 286.0 * s, 12.0 * s, "left");
        near(b.plate.right(), 800.0 + 663.0 * s, 12.0 * s, "right");
    }

    fn scaled(w: u32, h: u32) -> Frame {
        let p = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("samples/inventory-rare-wand.jpg");
        let img = image::open(p).unwrap().to_rgba8();
        let big = image::imageops::resize(&img, w, h, image::imageops::FilterType::Lanczos3);
        Frame::from_rgba(w, h, big.into_raw())
    }

    #[test]
    fn separators_and_body_at_1440p() {
        // the sample is a 1.758x downscale of the real 2560x1440 screen
        let f = scaled(2560, 1440);
        let b = find_item_box(&f).expect("box at 1440p");
        let k = 2560.0 / 1456.0;
        assert!((b.plate.x as f32 - 286.0 * k).abs() < 12.0 * k && (b.plate.right() as f32 - 663.0 * k).abs() < 12.0 * k, "{b:?}");
        assert_eq!(b.separators_y.len(), 3, "{:?}", b.separators_y);
        for (got, want) in b.separators_y.iter().zip([186.0, 211.0, 236.0]) {
            assert!((*got as f32 - want * k).abs() <= 4.0 * k, "sep {got} want {}", want * k);
        }
        assert!(b.body.bottom() as f32 >= 310.0 * k, "{b:?}");
        assert_eq!(b.rarity_hint, Rarity::Rare);
    }

    #[test]
    fn one_line_header_plate_found() {
        // squash the 2-line rare plate (43 px) to a 1-line-like 26 px plate by cutting out the middle rows
        let img = one_line_img();
        let f = Frame::from_rgba(img.width(), img.height(), img.into_raw());
        let b = find_item_box(&f).expect("1-line plate not found");
        assert!((b.plate.y - 41).abs() <= 4 && (b.plate.bottom() - (84 - CUT.1 as i32)).abs() <= 4, "{b:?}");
    }

    #[test]
    fn tiny_and_odd_frames_do_not_panic() {
        for (w, h) in [(1u32, 1u32), (3, 2000), (2000, 3), (10, 10)] {
            let f = Frame { width: w, height: h, bgra: vec![255; (w * h * 4) as usize], screen_x: 0, screen_y: 0 };
            assert!(find_item_box(&f).is_none());
        }
        // buffer shorter than width*height*4
        let f = Frame { width: 100, height: 100, bgra: vec![0; 10], screen_x: 0, screen_y: 0 };
        assert!(find_item_box(&f).is_none());
        assert_eq!(rarity_from_header(&f, &Rect::new(0, 0, 50, 50)), Rarity::Unknown);
        // plate partly outside the frame
        let s = sample();
        let _ = rarity_from_header(&s, &Rect::new(-50, -50, 5000, 5000));
    }

    #[test]
    fn rarity_ratios() {
        let mk = |rgb: [u8; 3]| {
            let mut f = Frame { width: 100, height: 50, bgra: vec![0; 100 * 50 * 4], screen_x: 0, screen_y: 0 };
            for y in 20..30 {
                for x in 30..70 {
                    let i = (y * 100 + x) * 4;
                    f.bgra[i..i + 3].copy_from_slice(&[rgb[2], rgb[1], rgb[0]]);
                }
            }
            rarity_from_header(&f, &Rect::new(0, 0, 100, 50))
        };
        assert_eq!(mk([0x88, 0x88, 0xFF]), Rarity::Magic);
        assert_eq!(mk([0x1B, 0xA2, 0x9B]), Rarity::Gem);
        assert_eq!(mk([0xFF, 0xFF, 0x77]), Rarity::Rare);
        assert_eq!(mk([0xAF, 0x60, 0x25]), Rarity::Unique);
        assert_eq!(mk([0xC8, 0xC8, 0xC8]), Rarity::Normal);
        assert_eq!(mk([0xAA, 0x9E, 0x82]), Rarity::Currency);
    }

    /// B9: windowed game sizes. Before: no plate at heights ~800-950 (border runs cut by the end ornaments,
    /// end_tol too tight), a wrong plate (UI bar above + plate top border) at 1060/1560/1880, a giant box at 1760,
    /// and the left edge ~8k px inside. Both plate kinds at each height: edges within 3k, 3 separators.
    /// (Checked 560..2200 step 20 in release while fixing; this subset keeps the debug test fast.)
    #[test]
    fn plate_at_many_game_heights() {
        for gh in [640u32, 860, 1060] {
            let gw = gh * 1456 / 819;
            let s = gh as f32 / 819.0;
            for (img, bottom) in [(sample_img(), 84.0), (one_line_img(), (84 - CUT.1) as f32)] {
                let f = game_in_frame(&img, gw, gh, gw, gh, 0, 0);
                let b = find_item_box(&f).unwrap_or_else(|| panic!("no plate at height {gh}, bottom {bottom}"));
                let p = b.plate;
                for (got, want, what) in [(p.x, 286.0, "left"), (p.right(), 663.0, "right"), (p.y, 41.0, "top"), (p.bottom(), bottom, "bottom")] {
                    assert!((got as f32 / s - want).abs() <= 3.0, "height {gh} bottom {bottom}: {what} {got} want {} ({p:?})", want * s);
                }
                assert_eq!(b.separators_y.len(), 3, "height {gh}: {:?}", b.separators_y);
            }
        }
    }

    /// v4: orange game world at the tab's height is not a lit tab (too wide, or no dark bar with a rule above it).
    #[test]
    fn v4_panel_open_ignores_orange_world() {
        let (w, h) = (1456u32, 819u32);
        let paint = |f: &mut Frame, x0: u32, x1: u32, y0: u32, y1: u32, rgb: [u8; 3]| {
            for y in y0..y1 {
                for x in x0..x1 {
                    let i = ((y * w + x) * 4) as usize;
                    f.bgra[i..i + 3].copy_from_slice(&[rgb[2], rgb[1], rgb[0]]);
                }
            }
        };
        let orange = [200, 100, 20];
        let mut all = Frame::from_rgba(w, h, vec![255; (w * h * 4) as usize]);
        paint(&mut all, 0, w, 0, h, orange);
        assert!(!panel_open(&all), "whole screen orange (lava)");
        // a tab-wide orange patch over a bright world
        let mut bright = Frame::from_rgba(w, h, vec![160; (w * h * 4) as usize]);
        paint(&mut bright, 900, 1010, 110, 130, orange);
        assert!(!panel_open(&bright), "orange patch, no dark bar");
        // B66: the 12x5 inventory grid (dark cells, lines lum 40) at its place
        let grid = |f: &mut Frame| {
            paint(f, 150, 670, 500, 723, [8, 8, 8]);
            for i in 0..=12 {
                let x = (GRID.x0 + i as f32 * GRID.pitch) as u32;
                paint(f, x - 1, x + 1, 505, 718, [40, 40, 40]);
            }
            for j in 0..=5 {
                let y = (GRID.y0 + j as f32 * GRID.pitch) as u32;
                paint(f, 155, 666, y - 1, y + 1, [40, 40, 40]);
            }
        };
        // the same patch with the dark bar + light rule above it = a lit tab
        let mut bar = bright.clone();
        paint(&mut bar, 0, w, 0, 110, [20, 21, 23]);
        paint(&mut bar, 0, w, 28, 34, [70, 70, 70]);
        assert!(!panel_open(&bar), "lit tab but no inventory grid (e.g. the Passives tab)");
        grid(&mut bar);
        assert!(panel_open(&bar), "dark bar + rule + glow + grid");
        // dark bar but no rule (e.g. a dark cave)
        let mut cave = bright.clone();
        paint(&mut cave, 0, w, 0, 110, [20, 21, 23]);
        grid(&mut cave);
        assert!(!panel_open(&cave), "no light rule");
        // the grid alone (stash view: no top bar)
        let mut stash = bright.clone();
        grid(&mut stash);
        assert!(!panel_open(&stash), "grid without the tab bar");
        // a plain dark screen has no grid lines
        let dark = Frame::from_rgba(w, h, vec![8; (w * h * 4) as usize]);
        assert_eq!(grid_hits(&Lum::of(&dark).unwrap(), 0.0), 0);
    }

    /// B68: a FULL inventory (every cell navy with bright item art over its middle 60%) still counts as the grid.
    /// Before: the cell sample sat a quarter cell inside, on the art, so no filled cell ever counted.
    #[test]
    fn b68_grid_counts_filled_cells() {
        let (w, h) = (1456u32, 819u32);
        let mut f = Frame::from_rgba(w, h, vec![160; (w * h * 4) as usize]);
        let mut paint = |x0: f32, x1: f32, y0: f32, y1: f32, rgb: [u8; 3]| {
            for y in y0 as u32..y1 as u32 {
                for x in x0 as u32..x1 as u32 {
                    let i = ((y * w + x) * 4) as usize;
                    f.bgra[i..i + 3].copy_from_slice(&[rgb[2], rgb[1], rgb[0]]);
                }
            }
        };
        let (gx, gy, p) = (GRID.x0, GRID.y0, GRID.pitch);
        paint(gx - 5.0, gx + 12.0 * p + 5.0, gy - 5.0, gy + 5.0 * p + 5.0, [10, 12, 40]); // navy filled cells
        for c in 0..12 {
            for r in 0..5 {
                let (x, y) = (gx + c as f32 * p, gy + r as f32 * p);
                paint(x + 0.2 * p, x + 0.8 * p, y + 0.2 * p, y + 0.8 * p, [200, 150, 90]); // item art
            }
        }
        for i in 0..=12 {
            let x = gx + i as f32 * p;
            paint(x - 1.0, x + 1.0, gy, gy + 5.0 * p, [60, 50, 35]); // brown grid lines
        }
        for j in 0..=5 {
            let y = gy + j as f32 * p;
            paint(gx, gx + 12.0 * p, y - 1.0, y + 1.0, [60, 50, 35]);
        }
        let n = grid_hits(&Lum::of(&f).unwrap(), 0.0);
        assert!(n >= 100, "full inventory: {n} grid sides of 137");
    }

    /// B66 margins: cargo test --release --lib detect -- --ignored --nocapture panel_margins
    #[test]
    #[ignore]
    fn panel_margins() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("samples");
        let names = ["inventory-rare-wand.jpg", "inventory-gem-bone-offering.jpg", "inventory-rare-dread-shroud.png"]
            .map(String::from)
            .into_iter()
            .chain(std::fs::read_dir(dir.join("user-shots")).into_iter().flatten().flatten().map(|e| format!("user-shots/{}", e.file_name().to_string_lossy())));
        for n in names {
            let img = image::open(dir.join(&n)).unwrap().to_rgba8();
            for h in [img.height(), 720, 1440, 2160] {
                let w = img.width() * h / img.height();
                let f = image::imageops::resize(&img, w, h, image::imageops::FilterType::Triangle);
                let f = Frame::from_rgba(w, h, f.into_raw());
                let l = Lum::of(&f).unwrap();
                let t = std::time::Instant::now();
                let r = panel_open(&f);
                println!("{n} h{h}: grid {} tab {} -> {r} ({:?})", grid_hits(&l, 0.0), lit_tab(&f, &l), t.elapsed());
            }
        }
    }

    #[test]
    #[ignore] // timing only: cargo test --release --lib detect -- --ignored --nocapture
    fn timing_1440p() {
        let f = scaled(2560, 1440);
        let t = std::time::Instant::now();
        let b = find_item_box(&f);
        println!("detect 2560x1440: {:?} -> {b:?}", t.elapsed());
    }
}

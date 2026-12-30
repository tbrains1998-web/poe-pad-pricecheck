//! Drawing of the interactive rare window (owner: render, HIGH). Window/focus logic is rare_window.rs (interact).
//! Layout (560 DIP wide, so typical mod lines fit in Fontin), v3 PoE tooltip look (recon/v3-look.md): 2-line rare header plate (item name + base,
//! rare yellow, centred), the league small and faint under it, one row per FilterRow: check box + mod text (PoE
//! blue) + min box (focused row: gold frame with glow), greyed `unmatched` lines, the two buttons (Search again,
//! `sort.label()`), the full-width "League: <name>" button (when the model has a league list), status line,
//! the full-width "In-game steps" / "Show listings" button (v4.2), status line, "N listed", then listing rows
//! (amount + currency icon, time_ago) OR, with `model.steps`, the in-game Trade Market steps
//! (rare_model::in_game_steps, wrapped) in the same place, then two controls lines with pad button pictures.
//! Gold separators between the parts. Keep the focused row visible when the list is long (scroll the rows part).
//! `draw` only draws + moves/sizes the window (UpdateLayeredWindow); showing it is rare_window.rs's job.

use crate::icons::{IconImage, Icons};
use crate::rare_model::in_game_steps;
use crate::types::{AppError, Rarity, Rect, Result};
use crate::ui::draw::{
    monitor_for, pad_button_w, place, plate_inset, rarity_colour, to_px, trim_zeros, Align, Canvas, PadButton, RectF, TextStyle, BODY,
    BODY_ALPHA, BOX_FILL, FAINT, GOLD_BRIGHT, GOLD_DIM, GOLD_FRAME, LABEL, MOD_BLUE, SOFT, VALUE,
};
use crate::ui::quick::{listing_row_at, LISTING_ROW_H};
use crate::v2types::{now_unix, IconId, RareModel};
use std::collections::HashMap;
use std::sync::Arc;

// layout in DIPs
const W: f32 = 560.0;
const PAD: f32 = 12.0;
/// 2-line header plate (name + base).
const PLATE_H: f32 = 56.0;
/// League line under the plate (only when the model has a league).
const LEAGUE_H: f32 = 20.0;
const ROW_H: f32 = 30.0;
const CHECK: f32 = 16.0;
const MIN_W: f32 = 60.0;
const SMALL_H: f32 = 20.0;
const BTN_H: f32 = 30.0;
const STATUS_H: f32 = 24.0;
const MAX_VIS_ROWS: usize = 12;
const MAX_UNMATCHED: usize = 3;
const MAX_LISTINGS: usize = 20;
const MIN_LISTINGS: usize = 5;
const GAP: f32 = 8.0;
/// One line of the in-game steps (v4.2), wrapped continuation lines indented.
const STEP_H: f32 = 20.0;
const STEP_INDENT: f32 = 14.0;
/// One piece of the controls hint: a button picture, a word, or a wider gap between groups.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum HintPart {
    Pad(PadButton),
    Word(&'static str),
    Sep,
}
use HintPart::{Pad, Sep, Word};
/// Bottom lines: the controller buttons as pictures (user-confirmed controls, PoE keeps the foreground).
pub const HINT_LINES: [&[HintPart]; 2] = [
    &[Pad(PadButton::R2), Word("down"), Sep, Pad(PadButton::L2), Word("up"), Sep, Pad(PadButton::B), Word("select")],
    &[Word("hold"), Pad(PadButton::R2), Word("/"), Pad(PadButton::L2), Word("change min"), Sep, Word("hold"), Pad(PadButton::B), Word("close")],
];
const HINT_LINE_H: f32 = 24.0;
const HINT_BTN: f32 = 18.0;
const HINT_GAP: f32 = 4.0;
const HINT_SEP: f32 = 18.0;

/// Width of one hint line (pictures, words, gaps).
fn hint_w(c: &mut Canvas, parts: &[HintPart]) -> f32 {
    let mut w = 0.0;
    for (i, p) in parts.iter().enumerate() {
        w += match *p {
            Pad(k) => pad_button_w(k, HINT_BTN),
            Word(t) => c.measure(t, TextStyle::Small),
            Sep => HINT_SEP - HINT_GAP, // the gaps on both sides make it HINT_SEP + HINT_GAP
        };
        if i + 1 < parts.len() {
            w += HINT_GAP;
        }
    }
    w
}

/// One hint line centred in the window, from `y` (HINT_LINE_H high).
fn draw_hint_line(c: &mut Canvas, parts: &[HintPart], w: f32, y: f32) {
    let mut x = ((w - hint_w(c, parts)) / 2.0).max(PAD);
    for p in parts {
        match *p {
            Pad(k) => x += c.pad_button(k, x, y + (HINT_LINE_H - HINT_BTN) / 2.0, HINT_BTN),
            Word(t) => {
                let tw = c.measure(t, TextStyle::Small);
                c.text(t, RectF::new(x, y, x + tw + 2.0, y + HINT_LINE_H), TextStyle::Small, LABEL, Align::Left);
                x += tw;
            }
            Sep => x += HINT_SEP - HINT_GAP,
        }
        x += HINT_GAP;
    }
}

pub struct RareView {
    canvas: Option<Canvas>,
    /// First filter row shown (the rows part scrolls to keep the focused row visible).
    scroll: usize,
}

/// Layout counts for one frame.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Plan {
    vis_rows: usize,
    unmatched_lines: usize,
    listings: usize,
    note_line: bool,
    league_btn: bool,
    /// Step lines shown (`model.steps`; the rest is cut with a "+N more lines" line, only on a tiny screen).
    steps: usize,
    h: f32,
}

/// One drawn line of the in-game steps.
#[derive(Debug, Clone, PartialEq)]
struct StepLine {
    text: String,
    colour: u32,
    /// A wrapped continuation line.
    indent: bool,
}

/// The in-game steps of `m` wrapped to the window width (empty when the listings show).
fn step_lines(c: &mut Canvas, m: &RareModel) -> Vec<StepLine> {
    if !m.steps {
        return Vec::new();
    }
    let mut out = Vec::new();
    for (i, s) in in_game_steps(m).into_iter().enumerate() {
        let colour = if i == 0 {
            LABEL
        } else if s.starts_with("Stat:") || s.starts_with("Item") {
            VALUE
        } else {
            SOFT
        };
        for (k, t) in wrap(c, &s, W - 2.0 * PAD - STEP_INDENT).into_iter().enumerate() {
            out.push(StepLine { text: t, colour, indent: k > 0 });
        }
    }
    out
}

/// Words of `s` into lines no wider than `width` (Small text). A single long word stays whole.
fn wrap(c: &mut Canvas, s: &str, width: f32) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    for word in s.split_whitespace() {
        let next = if cur.is_empty() { word.to_string() } else { format!("{cur} {word}") };
        if !cur.is_empty() && c.measure(&next, TextStyle::Small) > width {
            out.push(std::mem::replace(&mut cur, word.to_string()));
        } else {
            cur = next;
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

/// Steps button text: what a B tap shows next.
fn steps_label(m: &RareModel) -> &'static str {
    if m.steps {
        "Show listings"
    } else {
        "In-game steps"
    }
}

impl RareView {
    pub fn new() -> RareView {
        RareView { canvas: None, scroll: 0 }
    }

    /// Draw `model` into the layered window `hwnd` placed next to `near` (SCREEN coords) on that monitor and
    /// show it there (UpdateLayeredWindow). Returns the window rect used (SCREEN px).
    pub fn draw(&mut self, hwnd: isize, model: &RareModel, icons: &mut Icons, near: Option<Rect>) -> Result<Rect> {
        if hwnd == 0 {
            return Err(AppError::Other("no rare window".into()));
        }
        if self.canvas.is_none() {
            self.canvas = Some(Canvas::new()?);
        }
        let (mon, dpi) = monitor_for(near);
        let max_h = (mon.h as f32 * 96.0 / dpi.max(1) as f32 - 2.0 * GAP).max(300.0);
        let Some(c) = self.canvas.as_mut() else { return Err(AppError::Other("no canvas".into())) };
        let steps = step_lines(c, model);
        let plan = plan(model, max_h, steps.len());
        self.scroll = scroll_for(model.focus, model.rows.len(), plan.vis_rows, self.scroll);
        let mut imgs: HashMap<IconId, Option<Arc<IconImage>>> = HashMap::new();
        for l in model.listings.rows.iter().take(plan.listings) {
            let id = IconId::new(&l.price_currency);
            if !imgs.contains_key(&id) && !l.price_currency.is_empty() {
                let i = icons.get(&id);
                imgs.insert(id, i);
            }
        }
        draw_rare(c, model, &plan, &steps, self.scroll, &imgs, dpi, now_unix())?;
        let (pw, ph) = c.pixel_size();
        let (x, y) = place(near, pw, ph, mon, to_px(GAP, dpi));
        c.present(hwnd, x, y)?;
        Ok(Rect::new(x, y, pw, ph))
    }
}

impl Default for RareView {
    fn default() -> Self {
        RareView::new()
    }
}

/// First visible row so that `focus` (when it is a row) stays inside the `vis` rows shown.
fn scroll_for(focus: usize, n: usize, vis: usize, cur: usize) -> usize {
    if vis == 0 || n <= vis {
        return 0;
    }
    let mut s = cur.min(n - vis);
    if focus < n {
        if focus < s {
            s = focus;
        } else if focus >= s + vis {
            s = focus + 1 - vis;
        }
    }
    s
}

/// Text the status line shows on the left ("searching...", "trade busy ...", a note).
fn status_text(m: &RareModel) -> String {
    if !m.status.is_empty() {
        m.status.clone()
    } else if m.searching {
        "searching...".to_string()
    } else {
        m.listings.note.clone().unwrap_or_default()
    }
}

/// "N listed" on the status line; empty when there is nothing to count or the trade note (busy/failed) explains
/// the empty list ("0 listed" would read as "nothing for sale").
fn listed_text(m: &RareModel) -> String {
    let busy = m.listings.rows.is_empty() && m.listings.total == 0 && m.listings.note.as_ref().is_some_and(|n| !n.is_empty());
    if !busy && (m.listings.total > 0 || !m.listings.rows.is_empty()) {
        format!("{} listed", m.listings.total)
    } else {
        String::new()
    }
}

/// Height of the listing area: the listing rows, or with the steps shown the step lines (+ "+N more"), never
/// less than the listing rows so the window does not jump on the Steps button.
fn area_h(list: usize, steps: usize, cut: bool) -> f32 {
    let rows = list as f32 * LISTING_ROW_H;
    if steps == 0 {
        return rows;
    }
    rows.max(8.0 + (steps + cut as usize) as f32 * STEP_H) // 4 above + 4 below the lines
}

/// Fit everything into `max_h` DIPs: fewer listing rows first (down to 5), then fewer visible filter rows, then
/// (steps shown, tiny screen only) fewer step lines. `steps` = wrapped step lines (0 = the listings show).
fn plan(m: &RareModel, max_h: f32, steps: usize) -> Plan {
    let unmatched_lines = if m.unmatched.len() > MAX_UNMATCHED { MAX_UNMATCHED + 1 } else { m.unmatched.len() };
    let note_line = m.listings.note.as_ref().is_some_and(|n| !n.is_empty() && *n != status_text(m));
    let mut vis_rows = m.rows.len().clamp(1, MAX_VIS_ROWS); // an empty list shows one "no searchable mods" line
    let mut listings = m.listings.rows.len().min(MAX_LISTINGS);
    let mut steps_vis = steps;
    let league_btn = !m.leagues.is_empty();
    let head = head_h(m);
    let height = |vis: usize, list: usize, st: usize| {
        head
            + 4.0
            + vis as f32 * ROW_H
            + unmatched_lines as f32 * SMALL_H
            + 10.0
            + BTN_H
            + 8.0
            + if league_btn { BTN_H + 8.0 } else { 0.0 }
            + BTN_H // In-game steps button (v4.2)
            + 8.0
            + STATUS_H
            + if note_line { SMALL_H } else { 0.0 }
            + area_h(list, st, st < steps)
            + hint_h()
            + PAD * 0.75
    };
    while height(vis_rows, listings, steps_vis) > max_h && listings > MIN_LISTINGS {
        listings -= 1;
    }
    while height(vis_rows, listings, steps_vis) > max_h && vis_rows > 3 {
        vis_rows -= 1;
    }
    while height(vis_rows, listings, steps_vis) > max_h && steps_vis > 4 {
        steps_vis -= 1;
    }
    Plan { vis_rows, unmatched_lines, listings, note_line, league_btn, steps: steps_vis, h: height(vis_rows, listings, steps_vis).ceil() }
}

/// The controls hint under the last separator (2 px top margin + the picture lines).
fn hint_h() -> f32 {
    2.0 + HINT_LINES.len() as f32 * HINT_LINE_H
}

/// Plate + the league line under it (when there is a league).
fn head_h(m: &RareModel) -> f32 {
    PLATE_H + if m.league.is_empty() { 0.0 } else { LEAGUE_H }
}

/// Min box text: "105", "1.5"; None -> "any".
fn min_text(min: Option<f64>) -> String {
    match min {
        Some(v) if v.is_finite() => trim_zeros(format!("{v:.2}")),
        _ => "any".to_string(),
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_rare(c: &mut Canvas, m: &RareModel, p: &Plan, steps: &[StepLine], scroll: usize, imgs: &HashMap<IconId, Option<Arc<IconImage>>>, dpi: u32, now: i64) -> Result<()> {
    let (w, h) = (W, p.h);
    c.begin(w, h, dpi)?;
    c.fill(RectF::new(0.0, 0.0, w, h), BODY, BODY_ALPHA);
    // header plate: name + base type centred in rare yellow, the league small and faint under it
    c.header_plate(RectF::new(0.0, 0.0, w, PLATE_H), Rarity::Rare);
    let inset = plate_inset(PLATE_H);
    let title_c = rarity_colour(Rarity::Rare);
    let mid = PLATE_H / 2.0;
    if m.base_type.is_empty() {
        c.text(&m.title, RectF::new(inset, 3.0, w - inset, PLATE_H - 3.0), TextStyle::Title, title_c, Align::Centre);
    } else {
        c.text(&m.title, RectF::new(inset, 4.0, w - inset, mid + 1.0), TextStyle::Title, title_c, Align::Centre);
        c.text(&m.base_type, RectF::new(inset, mid - 1.0, w - inset, PLATE_H - 4.0), TextStyle::Title, title_c, Align::Centre);
    }
    c.text(&m.league, RectF::new(PAD, PLATE_H, w - PAD, PLATE_H + LEAGUE_H), TextStyle::Small, LABEL, Align::Centre);
    let mut y = head_h(m) + 4.0;

    // filter rows
    let n = m.rows.len();
    if n == 0 {
        c.text("no searchable mods found", RectF::new(PAD, y, w - PAD, y + ROW_H), TextStyle::Row, LABEL, Align::Left);
        y += ROW_H;
    } else {
        let top = y;
        for (i, row) in m.rows.iter().enumerate().skip(scroll).take(p.vis_rows) {
            let focused = m.focus == i;
            let text_c = if row.enabled { MOD_BLUE } else { FAINT };
            let cy = y + ROW_H / 2.0;
            if focused {
                c.fill(RectF::new(PAD * 0.5, y + 1.0, w - PAD * 0.5, y + ROW_H - 1.0), GOLD_FRAME, 0.08);
                c.gold_frame(RectF::new(PAD * 0.5, y + 1.0, w - PAD * 0.5, y + ROW_H - 1.0), true);
            }
            c.checkbox(RectF::new(PAD, cy - CHECK / 2.0, PAD + CHECK, cy + CHECK / 2.0), row.enabled);
            let tx = PAD + CHECK + 10.0;
            c.text(&row.text, RectF::new(tx, y, w - PAD - MIN_W - 10.0, y + ROW_H), TextStyle::Row, text_c, Align::Left);
            let mb = RectF::new(w - PAD - MIN_W, y + 5.0, w - PAD - 2.0, y + ROW_H - 5.0);
            c.fill(mb, BOX_FILL, 1.0);
            c.frame(mb, if focused { GOLD_BRIGHT } else { GOLD_DIM }, 1.0, 1.0);
            let min_c = if row.min.is_none() || !row.enabled { FAINT } else { VALUE };
            c.text(&min_text(row.min), mb, TextStyle::Row, min_c, Align::Centre);
            y += ROW_H;
        }
        if n > p.vis_rows {
            // thin scroll bar at the right edge of the rows part
            let track = RectF::new(w - 4.0, top, w - 2.0, top + p.vis_rows as f32 * ROW_H);
            c.fill(track, BOX_FILL, 1.0);
            let th = track.h() * p.vis_rows as f32 / n as f32;
            let ty = track.t + track.h() * scroll as f32 / n as f32;
            c.fill(RectF::new(track.l, ty, track.r, ty + th), GOLD_FRAME, 1.0);
        }
    }
    for u in m.unmatched.iter().take(MAX_UNMATCHED) {
        c.text(&format!("not searchable: {u}"), RectF::new(PAD, y, w - PAD, y + SMALL_H), TextStyle::Small, FAINT, Align::Left);
        y += SMALL_H;
    }
    if m.unmatched.len() > MAX_UNMATCHED {
        let more = format!("+{} more not searchable", m.unmatched.len() - MAX_UNMATCHED);
        c.text(&more, RectF::new(PAD, y, w - PAD, y + SMALL_H), TextStyle::Small, FAINT, Align::Left);
        y += SMALL_H;
    }

    // buttons: Search again, Sort
    c.separator(y + 4.0, Rarity::Rare); // whole DIP keeps the 1-DIP line crisp (4 above, 5 below)
    y += 10.0;
    let bw = (w - 2.0 * PAD - 8.0) / 2.0;
    for (k, label) in ["Search again", m.sort.label()].into_iter().enumerate() {
        let x = PAD + k as f32 * (bw + 8.0);
        let r = RectF::new(x, y, x + bw, y + BTN_H);
        let focused = m.focus == n + k;
        c.button(r, focused);
        c.text(label, r, TextStyle::Row, if focused { VALUE } else { SOFT }, Align::Centre);
    }
    y += BTN_H + 8.0;
    if p.league_btn {
        let r = RectF::new(PAD, y, w - PAD, y + BTN_H);
        let focused = m.focus == n + 2;
        c.button(r, focused);
        if focused && m.leagues.len() > 1 {
            // B = next league
            c.text("\u{25B6}", RectF::new(r.r - 30.0, y, r.r - 10.0, y + BTN_H), TextStyle::Small, GOLD_FRAME, Align::Right);
        }
        let label = format!("League: {}", m.league);
        c.text(&label, RectF::new(r.l + 32.0, y, r.r - 32.0, y + BTN_H), TextStyle::Row, if focused { VALUE } else { SOFT }, Align::Centre);
        y += BTN_H + 8.0;
    }
    {
        // v4.2: In-game steps / Show listings, always the last button
        let r = RectF::new(PAD, y, w - PAD, y + BTN_H);
        let focused = m.focus == n + if p.league_btn { 3 } else { 2 };
        c.button(r, focused);
        c.text(steps_label(m), r, TextStyle::Row, if focused { VALUE } else { SOFT }, Align::Centre);
        y += BTN_H + 8.0;
    }

    // status line + "N listed"
    let status = status_text(m);
    let listed = listed_text(m);
    let lw = if listed.is_empty() { 0.0 } else { c.measure(&listed, TextStyle::Small) + 2.0 };
    c.text(&status, RectF::new(PAD, y, w - PAD - lw - 8.0, y + STATUS_H), TextStyle::Small, SOFT, Align::Left);
    c.text(&listed, RectF::new(w - PAD - lw, y, w - PAD, y + STATUS_H), TextStyle::Small, LABEL, Align::Right);
    y += STATUS_H;
    if p.note_line {
        if let Some(note) = &m.listings.note {
            c.text(note, RectF::new(PAD, y, w - PAD, y + SMALL_H), TextStyle::Small, LABEL, Align::Left);
        }
        y += SMALL_H;
    }
    if p.listings > 0 || !steps.is_empty() {
        c.separator(y - 1.0, Rarity::Rare);
    }
    if steps.is_empty() {
        for (i, l) in m.listings.rows.iter().take(p.listings).enumerate() {
            listing_row_at(c, l, imgs, i, y, w, now);
            y += LISTING_ROW_H;
        }
    } else {
        // the in-game steps in place of the listings (same area height: the window does not jump)
        let cut = p.steps < steps.len();
        let end = y + area_h(p.listings, p.steps, cut);
        let mut ty = y + 4.0;
        for s in steps.iter().take(p.steps) {
            let x = PAD + if s.indent { STEP_INDENT } else { 0.0 };
            c.text(&s.text, RectF::new(x, ty, w - PAD, ty + STEP_H), TextStyle::Small, s.colour, Align::Left);
            ty += STEP_H;
        }
        if cut {
            let more = format!("+{} more lines", steps.len() - p.steps);
            c.text(&more, RectF::new(PAD, ty, w - PAD, ty + STEP_H), TextStyle::Small, FAINT, Align::Left);
        }
        y = end;
    }
    c.separator(y, Rarity::Rare);
    for (i, parts) in HINT_LINES.iter().enumerate() {
        draw_hint_line(c, parts, w, y + 2.0 + i as f32 * HINT_LINE_H);
    }
    c.end()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::draw::testutil;
    use crate::v2types::{FilterRow, Listing, ListingSet, Sort};

    fn row(text: &str, enabled: bool, min: Option<f64>) -> FilterRow {
        FilterRow { stat_id: "explicit.stat_1".into(), text: text.into(), enabled, min, value: min.map(|v| v / 0.9), ..Default::default() }
    }

    fn stat(id: &str, stat_text: &str, r: FilterRow) -> FilterRow {
        FilterRow { stat_id: id.into(), stat_text: stat_text.into(), ..r }
    }

    /// A long rare: 12 ticked stats with long trade texts (some wrap), 4 unmatched lines, 20 listings, a note.
    fn heavy(now: i64) -> RareModel {
        let texts = [
            "Adds # to # Fire Damage to Spells and Attacks",
            "Minions have #% increased Attack and Cast Speed if you or your Minions have Killed Recently",
            "#% increased Elemental Damage with Attack Skills",
            "Gain #% of Physical Damage as Extra Chaos Damage",
            "+# to Level of all Physical Spell Skill Gems",
            "#% chance to gain a Power Charge when you Stun with Melee Damage",
            "Adds # to # Lightning Damage to Spells while Dual Wielding",
            "#% increased Critical Strike Chance for Spells",
            "+#% to Global Critical Strike Multiplier",
            "Regenerate # Mana per second",
            "Minions deal #% increased Damage",
            "#% increased Cast Speed",
        ];
        let rows = texts
            .iter()
            .enumerate()
            .map(|(i, t)| stat(&format!("{}.stat_{i}", if i == 0 { "implicit" } else { "explicit" }), t, row(&t.to_uppercase().replace('#', "12"), true, Some(10.0 + i as f64))))
            .collect();
        RareModel {
            rows,
            unmatched: (0..4).map(|i| format!("GARBLE {i}")).collect(),
            listings: ListingSet { note: Some("trade busy, try again in 9 s".into()), ..sample(now).listings },
            status: "searching...".into(),
            focus: 15,
            steps: true,
            ..sample(now)
        }
    }

    fn sample(now: i64) -> RareModel {
        let curs = ["chaos", "divine", "chaos", "exalted", "chaos"];
        let rows: Vec<Listing> = (0..20)
            .map(|i| Listing {
                price_amount: [35.0, 1.5, 40.0, 3.0, 55.0][i % 5] + i as f64,
                price_currency: curs[i % 5].into(),
                indexed: Some(now - 97 * (i as i64 + 1) * (i as i64 + 1) * 10),
                ..Default::default()
            })
            .collect();
        RareModel {
            title: "DOOM SONG".into(),
            base_type: "IMBUED WAND".into(),
            category: Some("weapon.wand".into()),
            rows: vec![
                row("+1 TO LEVEL OF ALL SPELL SKILL GEMS", true, Some(1.0)),
                row("ADDS 12 TO 24 FIRE DAMAGE TO SPELLS AND ATTACKS AND A VERY LONG TAIL OF TEXT", true, Some(16.0)),
                row("+68 TO MAXIMUM MANA", false, Some(61.0)),
                row("12% INCREASED CAST SPEED", true, Some(10.0)),
                row("GAIN 1.5% OF ELEMENTAL DAMAGE AS EXTRA CHAOS", true, Some(1.3)),
                row("CORRUPTED BLOOD CANNOT BE INFLICTED ON YOU", true, None),
            ],
            unmatched: vec!["SOME OCR GARBLE LINE".into()],
            focus: 1,
            sort: Sort::Cheapest,
            listings: ListingSet { total: 137, rows, sort: Sort::Cheapest, note: None },
            searching: false,
            status: String::new(),
            league: "Hardcore Covens".into(),
            leagues: ["Covens", "Hardcore Covens", "Ruthless Covens", "Standard"].map(String::from).to_vec(), steps: false,
        }
    }

    #[test]
    fn scroll_keeps_focus_visible() {
        assert_eq!(scroll_for(0, 5, 12, 0), 0, "all fit");
        assert_eq!(scroll_for(15, 20, 12, 0), 4, "focus below -> scroll down");
        assert_eq!(scroll_for(2, 20, 12, 4), 2, "focus above -> scroll up");
        assert_eq!(scroll_for(20, 20, 12, 4), 4, "buttons focused: keep");
        assert_eq!(scroll_for(21, 20, 12, 99), 8, "clamped to the end");
        assert_eq!(scroll_for(3, 20, 0, 3), 0);
    }

    #[test]
    fn plan_fits_the_monitor() {
        let now = 1_000_000;
        let m = sample(now);
        let p = plan(&m, 2000.0, 0);
        assert_eq!((p.vis_rows, p.listings, p.unmatched_lines, p.note_line, p.league_btn), (6, 20, 1, false, true));
        let no_lg = plan(&RareModel { leagues: vec![], ..m.clone() }, 2000.0, 0);
        assert_eq!(p.h - no_lg.h, BTN_H + 8.0, "League button row");
        // short monitor: fewer listings first, never below 5 while rows can shrink
        let p = plan(&m, 500.0, 0);
        assert!(p.h <= 500.0 || (p.listings == MIN_LISTINGS && p.vis_rows == 3), "{p:?}");
        assert!(p.listings >= MIN_LISTINGS);
        let mut many = m.clone();
        many.rows = (0..30).map(|i| row(&format!("ROW {i}"), true, Some(i as f64))).collect();
        many.unmatched = (0..9).map(|i| format!("U{i}")).collect();
        let p = plan(&many, 2000.0, 0);
        assert_eq!((p.vis_rows, p.unmatched_lines), (MAX_VIS_ROWS, MAX_UNMATCHED + 1));
        // note line only when it is not already the status text
        let mut busy = RareModel { listings: ListingSet { note: Some("trade busy, try again in 9 s".into()), ..Default::default() }, ..Default::default() };
        assert!(!plan(&busy, 2000.0, 0).note_line);
        busy.status = "searching...".into();
        assert!(plan(&busy, 2000.0, 0).note_line);
        assert_eq!(plan(&RareModel::default(), 2000.0, 0).vis_rows, 1);
    }

    #[test]
    fn listed_hidden_when_busy() {
        let now = 1_000_000;
        assert_eq!(listed_text(&sample(now)), "137 listed");
        let busy = RareModel { listings: ListingSet { total: 0, note: Some("trade busy, try again in 9 s".into()), ..Default::default() }, ..Default::default() };
        assert_eq!(listed_text(&busy), "");
        // search found items but the fetch failed: the real count stays
        let fetch_failed = RareModel { listings: ListingSet { total: 3, note: Some("trade busy, try again in 9 s".into()), ..Default::default() }, ..Default::default() };
        assert_eq!(listed_text(&fetch_failed), "3 listed");
        assert_eq!(listed_text(&RareModel::default()), "");
    }

    /// Fontin is wider than Segoe UI: typical long mod lines must fit the mod text column in full (no "...").
    #[test]
    fn long_mod_lines_fit() {
        let mut c = Canvas::new().expect("canvas");
        let col = (W - PAD - MIN_W - 10.0) - (PAD + CHECK + 10.0);
        for t in [
            "GAIN 1.5% OF ELEMENTAL DAMAGE AS EXTRA CHAOS",
            "CORRUPTED BLOOD CANNOT BE INFLICTED ON YOU",
            "ADDS 12 TO 24 FIRE DAMAGE TO SPELLS AND ATTACKS",
            "MINIONS HAVE 6% INCREASED ATTACK AND CAST SPEED",
        ] {
            let tw = c.measure(t, TextStyle::Row);
            assert!(tw <= col, "{t}: {tw} > {col}");
        }
        // 1920 px wide monitor at 150 %: still well inside
        assert!(to_px(W, 144) <= 1920 / 2, "{}", to_px(W, 144));
    }

    #[test]
    fn texts() {
        assert_eq!(min_text(Some(105.0)), "105");
        assert_eq!(min_text(Some(1.3)), "1.3");
        assert_eq!(min_text(None), "any");
        let mut m = RareModel::default();
        assert_eq!(status_text(&m), "");
        m.searching = true;
        assert_eq!(status_text(&m), "searching...");
        m.status = "trade busy, try again in 9 s".into();
        assert_eq!(status_text(&m), "trade busy, try again in 9 s");
    }

    /// Offscreen draw of every focus position + an empty model: no panic, right size.
    #[test]
    fn draws_offscreen() {
        let mut c = Canvas::new().expect("canvas");
        let now = 1_000_000;
        let m = sample(now);
        for f in 0..m.rows.len() + 4 {
            let mm = RareModel { focus: f, ..m.clone() };
            let p = plan(&mm, 1100.0, 0);
            draw_rare(&mut c, &mm, &p, &[], 0, &HashMap::new(), 120, now).expect("draw");
            assert_eq!(c.pixel_size(), (to_px(W, 120), to_px(p.h, 120)));
        }
        let e = RareModel::default();
        draw_rare(&mut c, &e, &plan(&e, 1100.0, 0), &[], 0, &HashMap::new(), 96, now).expect("draw empty");
    }

    /// The Morbid Weaver from samples/inventory-rare-wand.jpg (OCR case), with listings.
    fn morbid_weaver(now: i64) -> RareModel {
        let curs = ["chaos", "chaos", "divine", "chaos", "chaos", "divine"];
        let rows: Vec<Listing> = (0..12)
            .map(|i| Listing {
                price_amount: if curs[i % 6] == "divine" { 1.0 + i as f64 * 0.25 } else { 18.0 + 4.0 * i as f64 },
                price_currency: curs[i % 6].into(),
                indexed: Some(now - 60 * (i as i64 * i as i64 * 7 + 3)),
                item_level: Some(80 + (i as u32 % 5)),
                ..Default::default()
            })
            .collect();
        RareModel {
            title: "MORBID WEAVER".into(),
            base_type: "CALLING WAND".into(),
            category: Some("weapon.wand".into()),
            // real trade ids + texts (samples/api/trade-data-stats.json) so the in-game steps read like the app's
            rows: vec![
                stat("implicit.stat_1589917703", "Minions deal #% increased Damage", row("MINIONS DEAL 13% INCREASED DAMAGE", true, Some(12.0))),
                stat("explicit.stat_1509134228", "#% increased Physical Damage", row("48% INCREASED PHYSICAL DAMAGE", true, Some(43.0))),
                stat("explicit.stat_1368271171", "Gain # Mana per Enemy Killed", row("GAIN 7 MANA PER ENEMY KILLED", false, Some(6.0))),
                stat("explicit.stat_1589917703", "Minions deal #% increased Damage", row("MINIONS DEAL 38% INCREASED DAMAGE", true, Some(34.0))),
                stat("explicit.stat_3091578504", "Minions have #% increased Attack and Cast Speed", row("MINIONS HAVE 6% INCREASED ATTACK AND CAST SPEED", true, None)),
            ],
            unmatched: vec![],
            focus: 1,
            sort: Sort::Cheapest,
            listings: ListingSet { total: 48, rows, sort: Sort::Cheapest, note: None },
            searching: false,
            status: String::new(),
            league: "Covens".into(),
            leagues: ["Covens", "Hardcore Covens", "Standard"].map(String::from).to_vec(), steps: false,
        }
    }

    /// v3 look offscreen: the plate is drawn (gold frame line, dark fill), the body is see-through black, the
    /// focused row has a gold frame, and the text uses Fontin.
    #[test]
    fn v3_look_offscreen() {
        let mut c = Canvas::new().expect("canvas");
        assert!(c.uses_fontin());
        let now = 1_000_000;
        let m = morbid_weaver(now);
        let p = plan(&m, 1100.0, 0);
        draw_rare(&mut c, &m, &p, &[], 0, &HashMap::new(), 96, now).expect("draw");
        assert_eq!(c.pixel_size(), (W as i32, p.h as i32));
        // frame line at y 1..3 in the middle: the rare plate gold (BGRA, opaque)
        let [b, g, r, a] = c.pixel(W as i32 / 2, 2).unwrap();
        assert_eq!(a, 255);
        assert!(r > 0x70 && g > 0x50 && b < 0x40, "gold frame {r:x} {g:x} {b:x}");
        // body: black at 90 % (premultiplied, so colour 0 and alpha ~230)
        let body = c.pixel(3, p.h as i32 - 3).unwrap();
        assert_eq!(&body[..3], &[0, 0, 0]);
        assert!((225..=235).contains(&body[3]), "{body:?}");
        // focused row 1: gold frame line at its left edge (x = PAD/2)
        let ry = (head_h(&m) + 4.0 + ROW_H * 1.5) as i32;
        let [b, g, r, _] = c.pixel((PAD * 0.5) as i32, ry).unwrap();
        assert!(r > 0xb0 && g > 0x90 && b < 0x80, "focus frame {r:x} {g:x} {b:x}");
        // 2-line plate + league line
        assert_eq!(head_h(&m), PLATE_H + LEAGUE_H);
        assert_eq!(head_h(&RareModel::default()), PLATE_H);
    }

    /// Offscreen pictures of the v3 look (no window, no screen capture) into recon/v3-shots/.
    /// Run by hand: `cargo test --lib ui::rare_view::tests::v3_shots -- --ignored`.
    #[test]
    #[ignore]
    fn v3_shots() {
        let now = 1_000_000;
        offscreen_shot(&morbid_weaver(now), "rare-stat-focus.png");
        let m = RareModel { focus: 6, ..morbid_weaver(now) };
        assert_eq!(m.focused(), crate::v2types::Focus::Button(crate::v2types::Button::Sort));
        offscreen_shot(&m, "rare-button-focus.png");
        let m = RareModel { focus: 8, ..sample(now) };
        assert_eq!(m.focused(), crate::v2types::Focus::Button(crate::v2types::Button::League));
        offscreen_shot(&m, "rare-league-focus.png");
    }

    /// The controls hint: both lines fit the window, sit inside its bottom, and show the red B and grey triggers.
    #[test]
    fn controls_hint_pictures() {
        let mut c = Canvas::new().expect("canvas");
        for parts in HINT_LINES {
            let lw = hint_w(&mut c, parts);
            assert!(lw <= W - 2.0 * PAD, "hint line {lw} > {}", W - 2.0 * PAD);
        }
        assert_eq!(hint_h(), 2.0 + 2.0 * HINT_LINE_H, "two lines");
        let now = 1_000_000;
        let m = morbid_weaver(now);
        let p = plan(&m, 1100.0, 0);
        draw_rare(&mut c, &m, &p, &[], 0, &HashMap::new(), 96, now).expect("draw");
        let top = (p.h - PAD * 0.75 - hint_h()) as i32;
        let (pw, ph) = c.pixel_size();
        let px: Vec<[u8; 4]> = (0..pw).flat_map(|x| (top..ph).map(move |y| (x, y))).filter_map(|(x, y)| c.pixel(x, y)).collect();
        // BGRA: Xbox red ring / letter, grey trigger fill
        assert!(px.iter().any(|p| p[2] > 0xc0 && p[1] < 0x60 && p[0] < 0x60), "red B");
        assert!(px.iter().any(|p| p[0] == 0x3a && p[1] == 0x3a && p[2] == 0x3a && p[3] == 255), "grey trigger");
        // nothing of it above the hint part (no red in the listings above)
        let above = (0..pw).flat_map(|x| (0..top).map(move |y| (x, y))).filter_map(|(x, y)| c.pixel(x, y));
        assert!(!above.into_iter().any(|p| p[2] > 0xc0 && p[1] < 0x60 && p[0] < 0x60), "red only in the hint");
    }

    /// Offscreen pictures of the v4 hint (button pictures) into recon/v4-shots/.
    /// Run by hand: `cargo test --release --lib ui::rare_view::tests::v4_shots -- --ignored`.
    #[test]
    #[ignore]
    fn v4_shots() {
        let now = 1_000_000;
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("recon").join("v4-shots");
        offscreen_shot_to(&morbid_weaver(now), &dir.join("rare-controls-hint.png"));
        offscreen_shot_to(&RareModel { focus: 8, ..sample(now) }, &dir.join("rare-controls-hint-long.png"));
    }

    /// v4.2: the window fits the user's screens (1440p at 125 %, 2160p at 150-200 %) with the Steps button, in both
    /// modes, and every step line shows (none cut) even for a long rare.
    #[test]
    fn v42_plan_fits_target_screens() {
        let mut c = Canvas::new().expect("canvas");
        let now = 1_000_000;
        for (mon_h, dpi) in [(1440, 120), (2160, 144), (2160, 168), (2160, 192)] {
            let max_h = mon_h as f32 * 96.0 / dpi as f32 - 2.0 * GAP; // same as draw()
            for base in [morbid_weaver(now), sample(now), heavy(now)] {
                for on in [false, true] {
                    let m = RareModel { steps: on, ..base.clone() };
                    let steps = step_lines(&mut c, &m);
                    assert_eq!(steps.is_empty(), !on);
                    let p = plan(&m, max_h, steps.len());
                    assert!(p.h <= max_h, "{mon_h}p {dpi} dpi, steps {on}, {}: {} > {max_h}", m.title, p.h);
                    assert_eq!(p.steps, steps.len(), "no step line cut ({mon_h}p {dpi} dpi, {})", m.title);
                    assert!(p.vis_rows >= 3 && p.listings >= MIN_LISTINGS.min(m.listings.rows.len()), "{p:?}");
                }
            }
        }
        // the Steps button row is part of the height
        let m = morbid_weaver(now);
        assert_eq!(plan(&m, 2000.0, 0).h, (head_h(&m) + 4.0 + 5.0 * ROW_H + 10.0 + 3.0 * (BTN_H + 8.0) + STATUS_H + 12.0 * LISTING_ROW_H + hint_h() + PAD * 0.75).ceil());
        // tiny screen: lines are cut with a "+N more lines" line, never below 4
        let h = heavy(now);
        let steps = step_lines(&mut c, &h);
        let p = plan(&h, 400.0, steps.len());
        assert!(p.steps >= 4 && p.steps < steps.len(), "{p:?}");
    }

    /// v4.2: wrapped step lines fit the window width; the button text says what a B tap shows next.
    #[test]
    fn v42_step_lines_wrap_and_label() {
        let mut c = Canvas::new().expect("canvas");
        let now = 1_000_000;
        let h = heavy(now);
        let lines = step_lines(&mut c, &h);
        assert_eq!(lines[0], StepLine { text: "In-game Trade Market:".into(), colour: LABEL, indent: false });
        assert!(lines.iter().any(|l| l.indent), "the long stat wraps: {lines:?}");
        for l in &lines {
            let room = W - 2.0 * PAD - if l.indent { STEP_INDENT } else { 0.0 };
            assert!(c.measure(&l.text, TextStyle::Small) <= room, "{l:?}");
        }
        let joined = lines.iter().map(|l| l.text.as_str()).collect::<Vec<_>>().join(" ");
        for s in in_game_steps(&h) {
            assert!(joined.contains(&s), "{s}");
        }
        assert!(step_lines(&mut c, &RareModel { steps: false, ..h.clone() }).is_empty());
        assert_eq!(steps_label(&h), "Show listings");
        assert_eq!(steps_label(&RareModel::default()), "In-game steps");
    }

    /// v4.2 offscreen: the steps replace the listing rows in the same place, the window keeps its size, the focused
    /// Steps button has the gold frame.
    #[test]
    fn v42_steps_replace_listings_offscreen() {
        let mut c = Canvas::new().expect("canvas");
        let now = 1_000_000;
        let base = RareModel { focus: 8, ..morbid_weaver(now) };
        assert_eq!(base.focused(), crate::v2types::Focus::Button(crate::v2types::Button::Steps));
        let mut shots = Vec::new();
        for on in [false, true] {
            let m = RareModel { steps: on, ..base.clone() };
            let steps = step_lines(&mut c, &m);
            let p = plan(&m, 1100.0, steps.len());
            draw_rare(&mut c, &m, &p, &steps, 0, &HashMap::new(), 96, now).expect("draw");
            let (pw, ph) = c.pixel_size();
            let px: Vec<[u8; 4]> = (0..ph).flat_map(|y| (0..pw).map(move |x| (x, y))).filter_map(|(x, y)| c.pixel(x, y)).collect();
            shots.push(((pw, ph), px));
        }
        assert_eq!(shots[0].0, shots[1].0, "same window size: no jump on B");
        let (pw, ph) = shots[0].0;
        let steps_btn = head_h(&base) + 4.0 + 5.0 * ROW_H + 10.0 + 2.0 * (BTN_H + 8.0);
        let area_top = (steps_btn + BTN_H + 8.0 + STATUS_H) as i32 + 2;
        let area_bottom = ph - (hint_h() + PAD * 0.75) as i32 - 2;
        let differs = |y0: i32, y1: i32| (y0..y1).any(|y| (0..pw).any(|x| shots[0].1[(y * pw + x) as usize] != shots[1].1[(y * pw + x) as usize]));
        assert!(differs(area_top, area_bottom), "listing area changed");
        assert!(!differs(0, steps_btn as i32 - 1), "plate, rows and the other buttons unchanged");
        assert!(differs(steps_btn as i32, (steps_btn + BTN_H) as i32), "button text changed");
        // focused Steps button: bright gold frame at its left edge
        let by = (steps_btn + BTN_H / 2.0) as i32;
        let [b, g, r, _] = shots[1].1[(by * pw + PAD as i32) as usize];
        assert!(r > 0xb0 && g > 0x80 && b < 0x80, "focus frame {r:x} {g:x} {b:x}");
    }

    /// Offscreen pictures of the v4.2 in-game steps into recon/v4-shots/ (look at them).
    /// Run by hand: `cargo test --release --lib ui::rare_view::tests::v42_shots -- --ignored`.
    #[test]
    #[ignore]
    fn v42_shots() {
        let now = 1_000_000;
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("recon").join("v4-shots");
        offscreen_shot_to(&RareModel { focus: 8, ..morbid_weaver(now) }, &dir.join("rare-steps-button.png"));
        offscreen_shot_to(&RareModel { focus: 8, steps: true, ..morbid_weaver(now) }, &dir.join("rare-steps-shown.png"));
        offscreen_shot_to(&heavy(now), &dir.join("rare-steps-long.png"));
    }

    fn offscreen_shot(m: &RareModel, file: &str) {
        offscreen_shot_to(m, &testutil::v3_shots_dir().join(file));
    }

    fn offscreen_shot_to(m: &RareModel, path: &std::path::Path) {
        let mut c = Canvas::new().expect("canvas");
        let now = 1_000_000;
        // baked icons only (chaos, divine): no downloads
        let mut icons = Icons::new(&std::env::temp_dir().join("poepc-league-shot"), || {});
        let imgs: HashMap<IconId, Option<Arc<IconImage>>> = ["chaos", "divine"].iter().map(|i| (IconId::new(i), icons.get(&IconId::new(i)))).collect();
        let steps = step_lines(&mut c, m);
        let p = plan(m, 1100.0, steps.len());
        draw_rare(&mut c, m, &p, &steps, 0, &imgs, 120, now).expect("draw");
        let (pw, ph) = c.pixel_size();
        let (bw, bh) = (pw + 32, ph + 32);
        let mut out = vec![0u8; (bw * bh * 4) as usize];
        for y in 0..bh {
            for x in 0..bw {
                // premultiplied BGRA over a dark game-like background
                let px = c.pixel(x - 16, y - 16).unwrap_or([0, 0, 0, 0]);
                let a = px[3] as u32;
                let i = ((y * bw + x) * 4) as usize;
                let bg = [24u32, 20, 18];
                for k in 0..3 {
                    out[i + k] = (px[2 - k] as u32 + bg[k] * (255 - a) / 255).min(255) as u8;
                }
                out[i + 3] = 255;
            }
        }
        if let Some(d) = path.parent() {
            let _ = std::fs::create_dir_all(d);
        }
        image::save_buffer(path, &out, bw as u32, bh as u32, image::ExtendedColorType::Rgba8).expect("png");
        eprintln!("-> {}", path.display());
    }

    /// Visual check, run by hand: `cargo test --lib ui::rare_view -- --ignored --nocapture`.
    /// Draws the rare view into a NON-activating test window on the SECOND display only (skips when there is none),
    /// screenshots only that region into recon/v2-shots/, checks the foreground window did not change.
    #[test]
    #[ignore]
    fn visual_rare_on_second_display() {
        use windows::core::{w, PCWSTR};
        use windows::Win32::Foundation::HWND;
        use windows::Win32::System::LibraryLoader::GetModuleHandleW;
        use windows::Win32::UI::WindowsAndMessaging::{
            CreateWindowExW, DefWindowProcW, DestroyWindow, GetForegroundWindow, RegisterClassW, ShowWindow,
            SW_SHOWNOACTIVATE, WNDCLASSW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
            WS_EX_TRANSPARENT, WS_POPUP,
        };
        let Some(mon) = testutil::second_display() else {
            eprintln!("no second display: skipped");
            return;
        };
        let fg_before = unsafe { GetForegroundWindow() };
        let hinst = unsafe { GetModuleHandleW(None) }.unwrap();
        let class = w!("PoePadPriceCheckRareViewTest");
        unsafe extern "system" fn proc(h: HWND, m: u32, wp: windows::Win32::Foundation::WPARAM, lp: windows::Win32::Foundation::LPARAM) -> windows::Win32::Foundation::LRESULT {
            unsafe { DefWindowProcW(h, m, wp, lp) }
        }
        let wc = WNDCLASSW { lpfnWndProc: Some(proc), hInstance: hinst.into(), lpszClassName: class, ..Default::default() };
        unsafe { RegisterClassW(&wc) };
        let ex = WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_LAYERED | WS_EX_TRANSPARENT;
        let hwnd = unsafe { CreateWindowExW(ex, class, PCWSTR::null(), WS_POPUP, 0, 0, 1, 1, None, None, Some(hinst.into()), None) }.unwrap();
        let dir = std::env::temp_dir().join("poepc-render-test");
        let mut icons = Icons::new(&dir, || {});
        let mut view = RareView::new();
        let near = Rect::new(mon.left + 150, mon.top + 120, 400, 60);
        let now = now_unix();
        let base = sample(now);
        let mut searching = base.clone();
        searching.focus = base.rows.len() + 1;
        searching.searching = true;
        searching.status = "trade busy, try again in 9 s".into();
        searching.listings = ListingSet::default();
        for (name, m) in [("rare-view", base), ("rare-view-busy", searching)] {
            let r = view.draw(hwnd.0 as isize, &m, &mut icons, Some(near)).expect("draw");
            unsafe {
                let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            }
            testutil::pump(1200);
            let r = view.draw(hwnd.0 as isize, &m, &mut icons, Some(near)).unwrap_or(r); // icons that arrived
            testutil::pump(300);
            assert!(r.x >= mon.left && r.right() <= mon.right && r.y >= mon.top && r.bottom() <= mon.bottom, "inside second display: {r:?}");
            let out = testutil::shots_dir().join(format!("{name}.png"));
            testutil::shot(r.x - 16, r.y - 16, r.w + 32, r.h + 32, &out);
            eprintln!("{name}: {r:?} -> {}", out.display());
        }
        assert_eq!(fg_before, unsafe { GetForegroundWindow() }, "foreground window changed");
        unsafe {
            let _ = DestroyWindow(HWND(hwnd.0));
        }
    }
}

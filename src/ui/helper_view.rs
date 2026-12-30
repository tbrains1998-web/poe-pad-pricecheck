//! Helper window drawing (owner: B5; tree picture HIGH). PoE tooltip look with the draw.rs Canvas (header_plate,
//! separator, gold_frame / button for the focused row, Fontin), bottom hint lines with pad pictures
//! (draw.rs pad_button, like rare_view.rs HINT_LINES), list scrolled to keep `focus` visible, height fit to the
//! monitor. SocketPick draws the tree picture (tree_view.rs). Keeps the hit rects of the last draw for the mouse.
//!
//! Each screen is first turned into a `Page` (pure data: plate, text lines, list items, buttons, hints), then
//! planned (how many list rows fit) and drawn. Row numbers = HelperModel focus numbers (helper_model.rs `Screen`
//! docs): list items first, then the buttons; SocketPick: socket index.
//! The window never covers the game's top menu bar (detect::panel_open reads the lit tab there): its top stays
//! below TOP_BAR of the monitor height, and its height fits the rest of the monitor.

use crate::icons::{IconImage, Icons};
use crate::jewel::trade_jewel::in_game_steps;
use crate::jewel::{Conqueror, Jewel, JewelPrice, NodeKind, SeedPrices, Socket, TreeData, Want};
use crate::types::{AppError, Rarity, Rect, Result};
use crate::ui::draw::{
    amount_text, monitor_for, pad_button_w, place, plate_inset, rarity_colour, to_px, Align, Canvas, PadButton, RectF, TextStyle,
    BODY, BODY_ALPHA, BOX_FILL, FAINT, GOLD_BRIGHT, GOLD_FRAME, LABEL, MOD_BLUE, SOFT, VALUE,
};
use crate::ui::helper_model::{quick_pick, HelperModel, Screen, MENU, PAGE, QUICK_PICKS};
use crate::ui::quick::{listing_row_at, LISTING_ROW_H};
use crate::ui::rare_view::HintPart::{self, Pad, Sep, Word};
use crate::ui::tree_view::draw_tree;
use crate::v2types::{now_unix, IconId, Listing};
use std::collections::HashMap;
use std::sync::Arc;

// layout in DIPs
const W: f32 = 560.0;
const PAD: f32 = 12.0;
const PLATE2_H: f32 = 56.0;
const PLATE1_H: f32 = 38.0;
const LEAGUE_H: f32 = 20.0;
const ITEM1_H: f32 = 30.0;
const ITEM2_H: f32 = 44.0;
const CHECK: f32 = 16.0;
const BTN_H: f32 = 30.0;
const BTN_GAP: f32 = 6.0;
const STATUS_H: f32 = 22.0;
const PRICE_H: f32 = 36.0;
const ICON: f32 = 18.0;
const BIG_ICON: f32 = 26.0;
const GAP: f32 = 8.0;
/// Tree picture part (picture ~536 x 400 + margins); on small screens it shrinks to what is left, not below TREE_MIN_H.
const TREE_H: f32 = 412.0;
const TREE_MIN_H: f32 = 200.0;
const MAX_VIS: usize = 10;
const MIN_VIS: usize = 3;
/// Listing rows under the cheapest price.
const MAX_LISTINGS: usize = 4;
/// Top part of the monitor the window keeps free: PoE's controller-UI menu bar is y 0..~128 of 819 (15.6 %).
pub const TOP_BAR: f32 = 0.16;

const HINT_LINE_H: f32 = 24.0;
const HINT_BTN: f32 = 18.0;
const HINT_GAP: f32 = 4.0;
const HINT_SEP: f32 = 18.0;
const MOUSE_H: f32 = 18.0;
const MOUSE_HINT: &str = "mouse: click = pick, wheel = scroll, right click = back";

const NAV: &[HintPart] = &[Pad(PadButton::R2), Word("down"), Sep, Pad(PadButton::L2), Word("up"), Sep, Pad(PadButton::B), Word("select")];
const TREE_NAV: &[HintPart] = &[Pad(PadButton::R2), Word("next socket"), Sep, Pad(PadButton::L2), Word("previous"), Sep, Pad(PadButton::B), Word("pick")];
const PAGE_BACK: &[HintPart] = &[Word("hold"), Pad(PadButton::R2), Word("/"), Pad(PadButton::L2), Word("page"), Sep, Word("hold"), Pad(PadButton::B), Word("back")];
const PAGE_CLOSE: &[HintPart] = &[Word("hold"), Pad(PadButton::R2), Word("/"), Pad(PadButton::L2), Word("page"), Sep, Word("hold"), Pad(PadButton::B), Word("close")];
const BACK: &[HintPart] = &[Word("hold"), Pad(PadButton::B), Word("back")];
/// WantList: the trigger hold jumps between jewel groups (HelperModel::apply).
const GROUP_BACK: &[HintPart] = &[Word("hold"), Pad(PadButton::R2), Word("/"), Pad(PadButton::L2), Word("next / previous jewel"), Sep, Word("hold"), Pad(PadButton::B), Word("back")];
const CLOSE: &[HintPart] = &[Word("hold"), Pad(PadButton::B), Word("close")];

/// Trade button label (v4.1: the in-game Trade Market steps are shown as text; this one opens the website).
const TRADE_BUTTON: &str = "Open trade search (browser)";

/// Second line of the menu row (MENU order).
const MENU_DETAIL: [&str; 1] = ["pick an effect: get the jewel, name and seed"];

/// One line of text-ish content above or under the list.
#[derive(Debug, Clone, PartialEq)]
enum Line {
    Text(String, TextStyle, u32, Align),
    /// Word-wrapped to the window width (`wrap_page` turns it into Text lines).
    Wrap(String, TextStyle, u32),
    /// "cheapest now" + big amount + currency icon + "N listed".
    Price { label: String, listing: Listing, total: u64 },
    /// One trade listing row (index = stripe).
    Listing(Listing, usize),
    Sep,
    Gap(f32),
}

/// Right side of a list item.
#[derive(Debug, Clone, PartialEq)]
enum Right {
    None,
    Text(String, u32),
    /// Cheapest listing + the name it was listed with.
    Price(Listing, String),
}

#[derive(Debug, Clone, PartialEq)]
struct Item {
    text: String,
    /// Small faint text right after `text` ("score 3").
    tag: String,
    detail: String,
    colour: u32,
    check: Option<bool>,
    right: Right,
}

impl Item {
    fn new(text: impl Into<String>, detail: impl Into<String>, colour: u32) -> Item {
        Item { text: text.into(), tag: String::new(), detail: detail.into(), colour, check: None, right: Right::None }
    }
}

/// A screen as data.
#[derive(Debug, Clone, PartialEq)]
struct Page {
    rarity: Rarity,
    title: String,
    /// Second plate line; "" = one-line plate.
    sub: String,
    league: String,
    head: Vec<Line>,
    /// Focus rows 0..items.len() (scrolls).
    items: Vec<Item>,
    /// Shown instead of the list when `items` is empty (and not a tree page).
    empty: String,
    /// SocketPick: the tree picture instead of the list (rows = sockets).
    tree: bool,
    foot: Vec<Line>,
    /// Focus rows items.len().. (always visible): (label, enabled look).
    buttons: Vec<(String, bool)>,
    status: String,
    hints: [&'static [HintPart]; 2],
}

impl Page {
    fn item_h(&self) -> f32 {
        if self.items.iter().any(|i| !i.detail.is_empty()) {
            ITEM2_H
        } else {
            ITEM1_H
        }
    }
    fn plate_h(&self) -> f32 {
        if self.sub.is_empty() {
            PLATE1_H
        } else {
            PLATE2_H
        }
    }
    fn head_h(&self) -> f32 {
        self.plate_h() + if self.league.is_empty() { 0.0 } else { LEAGUE_H }
    }
}

/// Layout counts for one frame.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Plan {
    /// List rows shown.
    vis: usize,
    /// Head lines shown (the rest: one "+N more lines").
    head: usize,
    /// Tree picture part (tree pages): TREE_H, less on small screens (down to TREE_MIN_H).
    tree_h: f32,
    h: f32,
}

fn line_h(l: &Line) -> f32 {
    match l {
        Line::Text(_, s, _, _) | Line::Wrap(_, s, _) => style_h(*s),
        Line::Price { .. } => PRICE_H,
        Line::Listing(..) => LISTING_ROW_H,
        Line::Sep => 9.0,
        Line::Gap(h) => *h,
    }
}

fn style_h(s: TextStyle) -> f32 {
    match s {
        TextStyle::Title => 28.0,
        TextStyle::Row => 24.0,
        TextStyle::Small => 20.0,
        TextStyle::Big => 34.0,
    }
}

fn hint_h() -> f32 {
    2.0 + 2.0 * HINT_LINE_H + MOUSE_H
}

/// Fit into `max_h` DIPs: fewer list rows first (down to 3) / a smaller tree (down to TREE_MIN_H), then fewer
/// head lines (down to 1).
fn plan(p: &Page, max_h: f32) -> Plan {
    let n = p.items.len();
    let fixed = p.head_h() + 4.0;
    let mut tree_h = TREE_H;
    let list_h = |vis: usize, tree_h: f32| {
        if p.tree {
            tree_h
        } else if n == 0 {
            if p.empty.is_empty() {
                0.0
            } else {
                style_h(TextStyle::Row)
            }
        } else {
            vis as f32 * p.item_h()
        }
    };
    let rest = p.foot.iter().map(line_h).sum::<f32>()
        + p.buttons.len() as f32 * (BTN_H + BTN_GAP)
        + if p.buttons.is_empty() { 0.0 } else { 4.0 }
        + if p.status.is_empty() { 0.0 } else { STATUS_H }
        + 9.0
        + hint_h()
        + PAD * 0.5;
    let head_h = |k: usize| p.head[..k].iter().map(line_h).sum::<f32>() + if k < p.head.len() { style_h(TextStyle::Small) } else { 0.0 };
    let height = |vis: usize, k: usize, tree_h: f32| fixed + head_h(k) + list_h(vis, tree_h) + 4.0 + rest;
    let mut vis = n.min(MAX_VIS);
    let mut k = p.head.len();
    while height(vis, k, tree_h) > max_h && vis > MIN_VIS.min(n) {
        vis -= 1;
    }
    if p.tree {
        tree_h = (TREE_H - (height(vis, k, tree_h) - max_h)).clamp(TREE_MIN_H, TREE_H);
    }
    while height(vis, k, tree_h) > max_h && k > 1 {
        k -= 1;
    }
    Plan { vis, head: k, tree_h, h: height(vis, k, tree_h).ceil() }
}

/// First visible row so that `focus` (when it is a list row) stays inside the `vis` rows shown.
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

/// Words of `s` in lines no wider than `width` (a single too-long word gets its own line).
fn wrap(c: &mut Canvas, s: &str, style: TextStyle, width: f32) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    for word in s.split_whitespace() {
        let next = if cur.is_empty() { word.to_string() } else { format!("{cur} {word}") };
        if !cur.is_empty() && c.measure(&next, style) > width {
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

fn wrap_lines(c: &mut Canvas, lines: Vec<Line>) -> Vec<Line> {
    let mut out = Vec::with_capacity(lines.len());
    for l in lines {
        match l {
            Line::Wrap(s, style, colour) => {
                out.extend(wrap(c, &s, style, W - 2.0 * PAD).into_iter().map(|t| Line::Text(t, style, colour, Align::Left)));
            }
            l => out.push(l),
        }
    }
    out
}

fn wrap_page(c: &mut Canvas, p: &mut Page) {
    p.head = wrap_lines(c, std::mem::take(&mut p.head));
    p.foot = wrap_lines(c, std::mem::take(&mut p.foot));
}

// ---------------------------------------------------------------- screens -> pages

fn status_of(m: &HelperModel) -> String {
    if !m.status.is_empty() {
        m.status.clone()
    } else if m.busy {
        "searching...".into()
    } else {
        String::new()
    }
}

/// Second hint line: paging only when the list is longer than a page; "back" on sub screens, "close" on the first.
fn second_hint(m: &HelperModel, rows: usize) -> &'static [HintPart] {
    let first = m.stack.len() <= 1;
    match (rows > PAGE, first) {
        (true, true) => PAGE_CLOSE,
        (true, false) => PAGE_BACK,
        (false, true) => CLOSE,
        (false, false) => BACK,
    }
}

fn base_page(m: &HelperModel) -> Page {
    Page {
        rarity: Rarity::Unique,
        title: String::new(),
        sub: String::new(),
        league: m.league.clone(),
        head: vec![],
        items: vec![],
        empty: String::new(),
        tree: false,
        foot: vec![],
        buttons: vec![],
        status: status_of(m),
        hints: [NAV, second_hint(m, m.row_count())],
    }
}

/// The picked "What do you want?" row.
fn picked(m: &HelperModel) -> Option<&crate::jewel::WantItem> {
    m.picked.and_then(|i| m.wants.get(i))
}

/// Plate title: the held jewel (under Explain) or the picked want's jewel ("Elegant Hubris"), else the finder's name.
fn jewel_title(m: &HelperModel) -> String {
    let held = m.explaining().then(|| m.explain.as_ref().and_then(|e| e.info)).flatten().map(|i| i.jewel);
    held.or(picked(m).map(|w| w.jewel)).map(|j| j.name().to_string()).unwrap_or_else(|| "Timeless jewel finder".into())
}

fn socket_text(m: &HelperModel) -> String {
    match m.socket {
        Some(i) => format!("socket {} of {}", i + 1, m.sockets.len()),
        None => "socket".into(),
    }
}

/// Price lines for a jewel search answer: cheapest (big) + a few more listings + the note.
fn price_lines(rows: &[Listing], total: u64, note: Option<&String>) -> Vec<Line> {
    let mut out = Vec::new();
    if let Some(first) = rows.first() {
        out.push(Line::Sep);
        out.push(Line::Price { label: "cheapest now".into(), listing: first.clone(), total });
        for (i, l) in rows.iter().skip(1).take(MAX_LISTINGS).enumerate() {
            out.push(Line::Listing(l.clone(), i));
        }
    } else if total > 0 {
        out.push(Line::Text(format!("{total} listed"), TextStyle::Small, LABEL, Align::Left));
    }
    if let Some(n) = note.filter(|n| !n.is_empty()) {
        out.push(Line::Wrap(n.clone(), TextStyle::Small, LABEL));
    }
    out
}

fn jewel_price_lines(p: &JewelPrice) -> Vec<Line> {
    price_lines(&p.rows, p.total, p.note.as_ref())
}

fn seed_price_lines(p: &SeedPrices) -> Vec<Line> {
    let rows: Vec<Listing> = p.cheapest.iter().map(|(_, _, l)| l.clone()).collect();
    price_lines(&rows, p.total, p.note.as_ref())
}

/// v4.1: the in-game Trade Market steps (trade_jewel::in_game_steps) under a separator, wrapped.
fn trade_steps(jewel: Jewel, conqueror: Option<Conqueror>, seed: Option<u32>) -> Vec<Line> {
    let mut out = vec![Line::Sep];
    for (i, s) in in_game_steps(jewel, conqueror, seed).into_iter().enumerate() {
        let colour = if i == 0 {
            LABEL
        } else if s.starts_with("Item:") || s.starts_with("Stat:") {
            VALUE
        } else {
            SOFT
        };
        out.push(Line::Wrap(s, TextStyle::Small, colour));
    }
    out
}

fn find_socket(tree: &TreeData, id: u32) -> Option<&Socket> {
    tree.sockets.iter().find(|s| s.id == id)
}

fn node_kind(tree: &TreeData, id: u32) -> Option<NodeKind> {
    match tree.nodes.binary_search_by_key(&id, |n| n.id) {
        Ok(i) => Some(tree.nodes[i].kind),
        Err(_) => tree.nodes.iter().find(|n| n.id == id).map(|n| n.kind),
    }
}

/// Notables + keystones a jewel in the focused socket reaches (lit gold on the picture).
fn reach_highlight(m: &HelperModel, tree: &TreeData) -> Vec<u32> {
    let Some(s) = m.sockets.get(m.focus).and_then(|id| find_socket(tree, *id)) else { return vec![] };
    s.nodes_in_radius.iter().copied().filter(|id| matches!(node_kind(tree, *id), Some(NodeKind::Notable | NodeKind::Keystone))).collect()
}

fn build_page(m: &HelperModel, tree: Option<&TreeData>) -> Page {
    let mut p = base_page(m);
    match m.screen() {
        Screen::Menu => {
            p.rarity = Rarity::Currency;
            p.title = "PoE helper".into();
            p.items = MENU.iter().enumerate().map(|(i, t)| Item::new(*t, MENU_DETAIL.get(i).copied().unwrap_or(""), VALUE)).collect();
            p.foot = vec![Line::Text("crafting helper and map warnings come later".into(), TextStyle::Small, FAINT, Align::Left)];
        }
        Screen::QuickPicks => {
            p.title = "Timeless jewel finder".into();
            p.sub = "What do you want?".into();
            p.items = (0..QUICK_PICKS.len()).filter_map(quick_pick).map(|w| Item::new(w.label, w.detail, MOD_BLUE)).collect();
            p.foot = vec![Line::Text("More... = every effect and notable, by jewel".into(), TextStyle::Small, FAINT, Align::Left)];
            p.buttons = vec![("More...".into(), true)];
        }
        Screen::WantList => {
            p.title = "Timeless jewel finder".into();
            p.sub = "What do you want?".into();
            p.items = m
                .wants
                .iter()
                .map(|w| {
                    let mut it = Item::new(&w.label, &w.detail, MOD_BLUE);
                    if matches!(w.want, Want::Keystone(_)) {
                        it.right = Right::Text("any seed".into(), GOLD_FRAME);
                    }
                    it
                })
                .collect();
            p.empty = "no effects loaded (timeless data missing?)".into();
            // WantList is always under Menu: back, never close
            p.hints[1] = if m.wants.is_empty() { BACK } else { GROUP_BACK };
        }
        Screen::Result => {
            p.title = jewel_title(m);
            if let Some(w) = picked(m) {
                if let Want::Keystone(c) = w.want {
                    p.sub = c.name().into();
                }
                // full-list labels are whole sentences (keystones.json "plain"): wrap them
                p.head.push(Line::Wrap(w.label.clone(), TextStyle::Row, MOD_BLUE));
                // the gold line below says "any seed" once; the row detail's own " - any seed works" is dropped here
                let detail = w.detail.trim_end_matches(" - any seed works");
                if !detail.is_empty() {
                    p.head.push(Line::Wrap(detail.to_string(), TextStyle::Small, SOFT));
                }
                if let Want::Keystone(c) = w.want {
                    p.head.push(Line::Gap(4.0));
                    p.head.push(Line::Text(format!("Any seed works: only the name ({}) matters", c.name()), TextStyle::Row, GOLD_BRIGHT, Align::Left));
                }
            }
            if m.data_missing {
                p.head.push(Line::Text("Timeless data missing.".into(), TextStyle::Small, LABEL, Align::Left));
            }
            if let Some(pr) = &m.price {
                p.foot = jewel_price_lines(pr);
            }
            if let Some(Want::Keystone(c)) = picked(m).map(|w| &w.want) {
                p.foot.extend(trade_steps(c.jewel(), Some(*c), None));
            }
            let has_url = m.price.as_ref().is_some_and(|p| p.url.is_some());
            p.buttons = vec![(TRADE_BUTTON.into(), has_url)];
            // second row exactly when the model counts one (HelperModel::row_count)
            if m.row_count() > 1 {
                p.buttons.push(("Search again".into(), true));
                p.hints[0] = NAV;
            } else {
                p.hints[0] = &[Pad(PadButton::B), Word("open trade search in the browser")];
            }
            p.hints[1] = second_hint(m, 1);
        }
        Screen::SocketPick => {
            p.title = jewel_title(m);
            p.sub = "Pick a jewel socket".into();
            if m.explaining() {
                let seed = m.explain.as_ref().and_then(|e| e.info).map(|i| i.seed.to_string()).unwrap_or_default();
                p.head.push(Line::Text(format!("see what seed {seed} does near it"), TextStyle::Row, MOD_BLUE, Align::Left));
            } else if let Some(w) = picked(m) {
                p.head.push(Line::Text(w.label.clone(), TextStyle::Row, MOD_BLUE, Align::Left));
            }
            match tree {
                Some(t) if !t.nodes.is_empty() && !m.sockets.is_empty() => {
                    p.tree = true;
                    let n = m.focus.min(m.sockets.len() - 1);
                    let (mut notables, mut all) = (0, 0);
                    if let Some(s) = find_socket(t, m.sockets[n]) {
                        all = s.nodes_in_radius.len();
                        notables = s.nodes_in_radius.iter().filter(|id| node_kind(t, **id) == Some(NodeKind::Notable)).count();
                    }
                    let line = format!("socket {} of {}: {notables} notables, {all} passives in reach", n + 1, m.sockets.len());
                    p.foot.push(Line::Text(line, TextStyle::Small, SOFT, Align::Centre));
                }
                Some(t) if !t.nodes.is_empty() => p.head.push(Line::Text("no jewel sockets found".into(), TextStyle::Row, LABEL, Align::Left)),
                _ => p.head.push(Line::Text("passive tree data missing".into(), TextStyle::Row, LABEL, Align::Left)),
            }
            p.hints = [TREE_NAV, second_hint(m, 0)];
        }
        Screen::EffectPick => {
            p.title = jewel_title(m);
            p.sub = format!("Pick effects - {}", socket_text(m));
            p.head.push(Line::Text("seeds that give the most of the checked effects".into(), TextStyle::Small, SOFT, Align::Left));
            p.items = m
                .effects
                .iter()
                .map(|(w, on)| {
                    let mut it = Item::new(&w.label, &w.detail, if *on { MOD_BLUE } else { FAINT });
                    it.check = Some(*on);
                    it
                })
                .collect();
            p.empty = "no effects for this jewel".into();
            let on = m.effects.iter().filter(|(_, on)| *on).count();
            p.foot.push(Line::Text(format!("{on} checked"), TextStyle::Small, LABEL, Align::Left));
            p.buttons = vec![("Find best seeds".into(), on > 0)];
            p.hints = [NAV, second_hint(m, m.row_count())];
        }
        Screen::SeedList => {
            p.title = jewel_title(m);
            p.sub = format!("Best seeds - {}", socket_text(m));
            let wanted: Vec<&str> = m.effects.iter().filter(|(_, on)| *on).map(|(w, _)| w.label.as_str()).collect();
            if !wanted.is_empty() {
                p.head.push(Line::Wrap(format!("wanted: {}", wanted.join(", ")), TextStyle::Small, SOFT));
            }
            let sp = m.seed_prices.as_ref();
            p.items = m
                .hits
                .iter()
                .enumerate()
                .map(|(i, h)| {
                    let detail = h.matches.iter().map(|x| x.text.as_str()).collect::<Vec<_>>().join("; ");
                    let mut it = Item::new(format!("Seed {}", h.seed), detail, VALUE);
                    it.tag = match h.matches.len() {
                        0 => String::new(),
                        1 => "1 match".into(),
                        n => format!("{n} matches"),
                    };
                    it.right = match sp {
                        Some(sp) => match sp.cheapest.iter().find(|(s, _, _)| *s == h.seed) {
                            Some((_, c, l)) => Right::Price(l.clone(), c.name().into()),
                            None if i >= sp.searched => Right::Text("not searched".into(), FAINT),
                            // only the cheapest `fetched` listings were read: a missing seed may be listed dearer
                            None if (sp.fetched as u64) < sp.total => Right::Text(format!("not in the cheapest {}", sp.fetched), FAINT),
                            None => Right::Text("not listed".into(), FAINT),
                        },
                        None if m.busy => Right::Text("pricing...".into(), FAINT),
                        None => Right::None,
                    };
                    it
                })
                .collect();
            p.empty = "no seed gives these effects here".into();
            if let Some(sp) = sp {
                if sp.total > 0 {
                    p.foot.push(Line::Text(format!("{} listed for the first {} seeds", sp.total, sp.searched), TextStyle::Small, LABEL, Align::Left));
                }
                if let Some(n) = sp.note.as_ref().filter(|n| !n.is_empty()) {
                    p.foot.push(Line::Wrap(n.clone(), TextStyle::Small, LABEL));
                }
            }
            // in-game steps for the focused seed (the best one while the button is focused)
            if let Some(j) = m.picked.and_then(|i| m.wants.get(i)).map(|w| w.jewel) {
                if let Some(h) = m.hits.get(m.focus).or(m.hits.first()) {
                    p.foot.extend(trade_steps(j, None, Some(h.seed)));
                }
            }
            let has_url = sp.is_some_and(|s| s.url.is_some());
            p.buttons = vec![(TRADE_BUTTON.into(), has_url)];
        }
        Screen::Explain => {
            let e = m.explain.clone().unwrap_or_default();
            match e.info {
                Some(info) => {
                    p.title = info.jewel.name().into();
                    p.sub = match info.conqueror {
                        Some(c) => format!("{} {}", c.name(), info.seed),
                        None => format!("seed {}", info.seed),
                    };
                }
                None => p.title = if e.title.is_empty() { "Timeless jewel".into() } else { e.title.clone() },
            }
            if e.lines.is_empty() {
                p.head.push(Line::Text("could not read this jewel".into(), TextStyle::Row, LABEL, Align::Left));
            }
            // set by the ExplainSocket answer: the lines below are for this socket
            if m.socket.is_some() {
                p.head.push(Line::Text(format!("near {}", socket_text(m)), TextStyle::Small, SOFT, Align::Left));
            }
            for (i, l) in e.lines.iter().enumerate() {
                p.head.push(Line::Wrap(l.clone(), TextStyle::Row, if i == 0 { VALUE } else { MOD_BLUE }));
            }
            if let Some(sp) = &m.seed_prices {
                p.foot = seed_price_lines(sp);
            } else if let Some(pr) = &m.price {
                p.foot = jewel_price_lines(pr);
            }
            if let Some(info) = e.info {
                p.foot.extend(trade_steps(info.jewel, info.conqueror, Some(info.seed)));
            }
            p.buttons = vec![("Price on trade".into(), e.info.is_some()), ("What it does near a socket".into(), e.info.is_some() && !m.sockets.is_empty())];
            // third row exactly when the model counts one (HelperModel::row_count)
            if m.row_count() > 2 {
                let has_url = m.seed_prices.as_ref().is_some_and(|s| s.url.is_some()) || m.price.as_ref().is_some_and(|s| s.url.is_some());
                p.buttons.push((TRADE_BUTTON.into(), has_url));
            }
            p.hints = [NAV, second_hint(m, m.row_count())];
        }
    }
    p
}

// ---------------------------------------------------------------- drawing

type IconMap = HashMap<IconId, Option<Arc<IconImage>>>;

fn currencies(p: &Page) -> Vec<String> {
    let mut v: Vec<String> = Vec::new();
    for l in p.head.iter().chain(&p.foot) {
        if let Line::Price { listing, .. } | Line::Listing(listing, _) = l {
            v.push(listing.price_currency.clone());
        }
    }
    for it in &p.items {
        if let Right::Price(l, _) = &it.right {
            v.push(l.price_currency.clone());
        }
    }
    v.retain(|c| !c.is_empty());
    v.sort();
    v.dedup();
    v
}

fn icon_img<'a>(imgs: &'a IconMap, id: &IconId) -> Option<&'a IconImage> {
    imgs.get(id).and_then(|i| i.as_deref())
}

/// Currency icon (or its fallback text) at `x`; returns the width used.
fn currency_icon(c: &mut Canvas, cur: &str, imgs: &IconMap, x: f32, cy: f32, size: f32, colour: u32) -> f32 {
    let id = IconId::new(cur);
    let img = icon_img(imgs, &id);
    let w = if img.is_some() { size } else { size.max(c.measure(&crate::icons::fallback_text(cur), TextStyle::Small) + 2.0) };
    c.icon(&id, img, RectF::new(x, cy - size / 2.0, x + size, cy + size / 2.0), colour);
    w
}

fn hint_w(c: &mut Canvas, parts: &[HintPart]) -> f32 {
    let mut w = 0.0;
    for (i, p) in parts.iter().enumerate() {
        w += match *p {
            Pad(k) => pad_button_w(k, HINT_BTN),
            Word(t) => c.measure(t, TextStyle::Small),
            Sep => HINT_SEP - HINT_GAP,
        };
        if i + 1 < parts.len() {
            w += HINT_GAP;
        }
    }
    w
}

fn draw_hint_line(c: &mut Canvas, parts: &[HintPart], y: f32) {
    let mut x = ((W - hint_w(c, parts)) / 2.0).max(PAD);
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

fn draw_line(c: &mut Canvas, l: &Line, y: f32, rarity: Rarity, imgs: &IconMap, now: i64) {
    let h = line_h(l);
    match l {
        Line::Text(s, style, colour, align) => c.text(s, RectF::new(PAD, y, W - PAD, y + h), *style, *colour, *align),
        Line::Wrap(s, style, colour) => c.text(s, RectF::new(PAD, y, W - PAD, y + h), *style, *colour, Align::Left),
        Line::Price { label, listing, total } => {
            let lw = c.measure(label, TextStyle::Small) + 2.0;
            c.text(label, RectF::new(PAD, y, PAD + lw, y + h), TextStyle::Small, LABEL, Align::Left);
            let amount = amount_text(listing.price_amount);
            let x = PAD + lw + 10.0;
            let aw = c.measure(&amount, TextStyle::Big) + 2.0;
            c.text(&amount, RectF::new(x, y, x + aw, y + h), TextStyle::Big, VALUE, Align::Left);
            currency_icon(c, &listing.price_currency, imgs, x + aw + 6.0, y + h / 2.0, BIG_ICON, VALUE);
            if *total > 0 {
                c.text(&format!("{total} listed"), RectF::new(W / 2.0, y, W - PAD, y + h), TextStyle::Small, LABEL, Align::Right);
            }
        }
        Line::Listing(listing, i) => listing_row_at(c, listing, imgs, *i, y, W, now),
        Line::Sep => c.separator(y + 4.0, rarity),
        Line::Gap(_) => {}
    }
}

fn draw_item(c: &mut Canvas, it: &Item, r: RectF, focused: bool, two: bool, imgs: &IconMap) {
    if focused {
        c.fill(r, GOLD_FRAME, 0.08);
        c.gold_frame(r, true);
    }
    let top = RectF::new(r.l, r.t + 2.0, r.r, if two { r.t + 24.0 } else { r.b });
    let bottom = RectF::new(r.l, r.t + 23.0, r.r, r.b - 2.0);
    let mut x = PAD;
    if let Some(on) = it.check {
        let cy = (top.t + top.b) / 2.0;
        c.checkbox(RectF::new(x, cy - CHECK / 2.0, x + CHECK, cy + CHECK / 2.0), on);
        x += CHECK + 10.0;
    }
    // right side first (its width limits the text)
    let mut right_l = r.r - PAD;
    match &it.right {
        Right::None => {}
        Right::Text(s, colour) => {
            let w = c.measure(s, TextStyle::Small) + 2.0;
            right_l -= w;
            c.text(s, RectF::new(right_l, top.t, r.r - PAD, top.b), TextStyle::Small, *colour, Align::Right);
        }
        Right::Price(l, name) => {
            let cy = (top.t + top.b) / 2.0;
            let id = IconId::new(&l.price_currency);
            let iw = if icon_img(imgs, &id).is_some() { ICON } else { ICON.max(c.measure(&crate::icons::fallback_text(&l.price_currency), TextStyle::Small) + 2.0) };
            let ix = r.r - PAD - iw;
            currency_icon(c, &l.price_currency, imgs, ix, cy, ICON, VALUE);
            let amount = amount_text(l.price_amount);
            let aw = c.measure(&amount, TextStyle::Row) + 2.0;
            c.text(&amount, RectF::new(ix - 4.0 - aw, top.t, ix - 4.0, top.b), TextStyle::Row, VALUE, Align::Right);
            right_l = ix - 4.0 - aw;
            if two && !name.is_empty() {
                c.text(name, RectF::new(r.r - PAD - 140.0, bottom.t, r.r - PAD, bottom.b), TextStyle::Small, LABEL, Align::Right);
            }
        }
    }
    let text_r = right_l - 8.0;
    let tw = c.measure(&it.text, TextStyle::Row) + 2.0;
    c.text(&it.text, RectF::new(x, top.t, text_r, top.b), TextStyle::Row, it.colour, Align::Left);
    if !it.tag.is_empty() && x + tw + 10.0 < text_r {
        c.text(&it.tag, RectF::new(x + tw + 10.0, top.t + 2.0, text_r, top.b), TextStyle::Small, FAINT, Align::Left);
    }
    if two && !it.detail.is_empty() {
        let detail_r = if matches!(it.right, Right::Price(..)) { r.r - PAD - 146.0 } else { r.r - PAD };
        c.text(&it.detail, RectF::new(x, bottom.t, detail_r, bottom.b), TextStyle::Small, SOFT, Align::Left);
    }
}

/// Tree part of a SocketPick page.
struct TreeCtx<'a> {
    tree: &'a TreeData,
    sockets: &'a [u32],
    highlight: Vec<u32>,
}

/// Draw `p` with `plan`; returns the hit rects (DIPs) with their focus index.
#[allow(clippy::too_many_arguments)]
fn draw_page(c: &mut Canvas, p: &Page, plan: &Plan, focus: usize, scroll: usize, imgs: &IconMap, dpi: u32, now: i64, tree: Option<TreeCtx>) -> Result<Vec<(RectF, usize)>> {
    let mut hits = Vec::new();
    c.begin(W, plan.h, dpi)?;
    c.fill(RectF::new(0.0, 0.0, W, plan.h), BODY, BODY_ALPHA);
    // plate: title (+ sub) centred in the rarity colour, the league small under it
    let ph = p.plate_h();
    c.header_plate(RectF::new(0.0, 0.0, W, ph), p.rarity);
    let inset = plate_inset(ph);
    let tc = rarity_colour(p.rarity);
    if p.sub.is_empty() {
        c.text(&p.title, RectF::new(inset, 3.0, W - inset, ph - 3.0), TextStyle::Title, tc, Align::Centre);
    } else {
        let mid = ph / 2.0;
        c.text(&p.title, RectF::new(inset, 4.0, W - inset, mid + 1.0), TextStyle::Title, tc, Align::Centre);
        c.text(&p.sub, RectF::new(inset, mid - 1.0, W - inset, ph - 4.0), TextStyle::Title, tc, Align::Centre);
    }
    c.text(&p.league, RectF::new(PAD, ph, W - PAD, ph + LEAGUE_H), TextStyle::Small, LABEL, Align::Centre);
    let mut y = p.head_h() + 4.0;
    for l in p.head.iter().take(plan.head) {
        draw_line(c, l, y, p.rarity, imgs, now);
        y += line_h(l);
    }
    if plan.head < p.head.len() {
        let more = format!("+{} more lines", p.head.len() - plan.head);
        c.text(&more, RectF::new(PAD, y, W - PAD, y + style_h(TextStyle::Small)), TextStyle::Small, FAINT, Align::Left);
        y += style_h(TextStyle::Small);
    }

    // list / tree
    let n = p.items.len();
    if p.tree {
        if let Some(t) = tree {
            let area = RectF::new(PAD, y + 4.0, W - PAD, y + plan.tree_h - 8.0);
            let rects = draw_tree(c, area, t.tree, t.sockets, focus, &t.highlight);
            hits.extend(rects.into_iter().enumerate().filter(|(_, r)| r.w() > 0.0).map(|(i, r)| (r, i)));
        }
        y += plan.tree_h;
    } else if n == 0 && !p.empty.is_empty() {
        c.text(&p.empty, RectF::new(PAD, y, W - PAD, y + style_h(TextStyle::Row)), TextStyle::Row, LABEL, Align::Left);
        y += style_h(TextStyle::Row);
    } else {
        let ih = p.item_h();
        let two = ih == ITEM2_H;
        let top = y;
        for (i, it) in p.items.iter().enumerate().skip(scroll).take(plan.vis) {
            let r = RectF::new(PAD * 0.5, y + 1.0, W - PAD * 0.5, y + ih - 1.0);
            draw_item(c, it, r, focus == i, two, imgs);
            hits.push((RectF::new(0.0, y, W, y + ih), i));
            y += ih;
        }
        if n > plan.vis {
            let track = RectF::new(W - 4.0, top, W - 2.0, top + plan.vis as f32 * ih);
            c.fill(track, BOX_FILL, 1.0);
            let th = track.h() * plan.vis as f32 / n as f32;
            let ty = track.t + track.h() * scroll as f32 / n as f32;
            c.fill(RectF::new(track.l, ty, track.r, ty + th), GOLD_FRAME, 1.0);
        }
    }
    y += 4.0;
    for l in &p.foot {
        draw_line(c, l, y, p.rarity, imgs, now);
        y += line_h(l);
    }
    if !p.buttons.is_empty() {
        y += 4.0;
    }
    for (k, (label, enabled)) in p.buttons.iter().enumerate() {
        let r = RectF::new(PAD, y, W - PAD, y + BTN_H);
        let focused = focus == n + k;
        c.button(r, focused);
        let colour = if !enabled {
            FAINT
        } else if focused {
            VALUE
        } else {
            SOFT
        };
        c.text(label, r, TextStyle::Row, colour, Align::Centre);
        hits.push((r, n + k));
        y += BTN_H + BTN_GAP;
    }
    if !p.status.is_empty() {
        c.text(&p.status, RectF::new(PAD, y, W - PAD, y + STATUS_H), TextStyle::Small, SOFT, Align::Left);
        y += STATUS_H;
    }
    c.separator(y + 4.0, p.rarity);
    y += 9.0;
    for (i, parts) in p.hints.iter().enumerate() {
        draw_hint_line(c, parts, y + 2.0 + i as f32 * HINT_LINE_H);
    }
    let my = y + 2.0 + 2.0 * HINT_LINE_H;
    c.text(MOUSE_HINT, RectF::new(PAD, my, W - PAD, my + MOUSE_H), TextStyle::Small, FAINT, Align::Centre);
    c.end()?;
    Ok(hits)
}

/// Top-left y that keeps a window `h` px high below the monitor's top bar part and inside the monitor.
fn below_bar(y: i32, h: i32, mon: Rect) -> i32 {
    let top = mon.y + (mon.h as f32 * TOP_BAR).ceil() as i32;
    y.min(mon.bottom() - h).max(top)
}

#[derive(Default)]
pub struct HelperView {
    canvas: Option<Canvas>,
    /// Hit rects of the last draw (window px) with their row / socket index.
    rows: Vec<(Rect, usize)>,
    /// First list row shown.
    scroll: usize,
    /// (screen, stack depth) of the last draw: a new screen starts at the top.
    shown: Option<(Screen, usize)>,
}

impl HelperView {
    pub fn new() -> HelperView {
        HelperView::default()
    }

    /// Draw `model` into the layered window `hwnd` placed near `near` (SCREEN coords). Returns the window's
    /// SCREEN rect. `tree` is needed only on SocketPick (None -> a "tree data missing" line).
    pub fn draw(&mut self, hwnd: isize, model: &HelperModel, tree: Option<&TreeData>, icons: &mut Icons, near: Option<Rect>) -> Result<Rect> {
        if hwnd == 0 {
            return Err(AppError::Other("no helper window".into()));
        }
        if self.canvas.is_none() {
            self.canvas = Some(Canvas::new()?);
        }
        let (mon, dpi) = monitor_for(near);
        let gap = to_px(GAP, dpi);
        let bar = (mon.h as f32 * TOP_BAR).ceil() as i32;
        let max_h = ((mon.h - bar - 2 * gap) as f32 * 96.0 / dpi.max(1) as f32).max(240.0);
        let key = (model.screen(), model.stack.len());
        if self.shown != Some(key) {
            self.scroll = 0;
            self.shown = Some(key);
        }
        let imgs: IconMap;
        let (hits, pw, ph) = {
            let Some(c) = self.canvas.as_mut() else { return Err(AppError::Other("no canvas".into())) };
            let mut page = build_page(model, tree);
            wrap_page(c, &mut page);
            let plan = plan(&page, max_h);
            self.scroll = scroll_for(model.focus, page.items.len(), plan.vis, self.scroll);
            imgs = currencies(&page).iter().map(|cur| (IconId::new(cur), icons.get(&IconId::new(cur)))).collect();
            let ctx = if page.tree {
                tree.map(|t| TreeCtx { tree: t, sockets: &model.sockets, highlight: reach_highlight(model, t) })
            } else {
                None
            };
            let hits = draw_page(c, &page, &plan, model.focus, self.scroll, &imgs, dpi, now_unix(), ctx)?;
            let (pw, ph) = c.pixel_size();
            (hits, pw, ph)
        };
        let Some(c) = self.canvas.as_ref() else { return Err(AppError::Other("no canvas".into())) };
        let (x, y) = place(near, pw, ph, mon, gap);
        let y = below_bar(y, ph, mon);
        c.present(hwnd, x, y)?;
        let px = |v: f32| to_px(v, dpi);
        self.rows = hits.into_iter().map(|(r, i)| (Rect::new(px(r.l), px(r.t), px(r.w()).max(1), px(r.h()).max(1)), i)).collect();
        Ok(Rect::new(x, y, pw, ph))
    }

    /// Window-relative pixel -> row index (SocketPick: socket index) from the last draw. None = nothing there.
    pub fn hit(&self, x: i32, y: i32) -> Option<usize> {
        // nearest centre wins where rects overlap (close tree sockets)
        self.rows
            .iter()
            .filter(|(r, _)| x >= r.x && x < r.right() && y >= r.y && y < r.bottom())
            .min_by(|(a, _), (b, _)| {
                let d = |r: &Rect| (r.cx() - x as f32).hypot(r.cy() - y as f32);
                d(a).total_cmp(&d(b))
            })
            .map(|(_, i)| *i)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::jewel::{Conqueror, Explain, Jewel, JewelInfo, SeedHit, SeedMatch, WantItem};
    use crate::ui::tree_view::tests::{order, real_tree};

    const HUBRIS: Jewel = Jewel::ElegantHubris;

    fn want(label: &str, detail: &str, w: Want) -> WantItem {
        WantItem { label: label.into(), detail: detail.into(), jewel: HUBRIS, want: w }
    }

    fn wants() -> Vec<WantItem> {
        let mut v = vec![
            want("Ignore attribute requirements", "Elegant Hubris, Caspiro - any seed works", Want::Keystone(Conqueror::Caspiro)),
            want("Chaos damage can't bypass energy shield", "Elegant Hubris, Cadiro - any seed works", Want::Keystone(Conqueror::Cadiro)),
            want("Spend energy shield before mana for costs", "Elegant Hubris, Victario - any seed works", Want::Keystone(Conqueror::Victario)),
        ];
        for (i, (l, d)) in [
            ("+30% chance to Shock", "Elegant Hubris notable: Instability"),
            ("20% increased Fire Damage", "Elegant Hubris notable: Smouldering"),
            ("+12% to all Elemental Resistances", "Elegant Hubris notable: Prism Guard"),
            ("10% increased maximum Energy Shield", "Elegant Hubris notable"),
            ("25% increased Critical Strike Chance", "Elegant Hubris notable"),
            ("8% increased Attack Speed", "Elegant Hubris notable"),
            ("Minions deal 25% increased Damage", "Elegant Hubris notable"),
            ("15% increased Area of Effect", "Elegant Hubris notable"),
            ("Regenerate 1% of Life per second", "Elegant Hubris notable"),
            ("+1 to maximum Power Charges", "Elegant Hubris notable"),
        ]
        .into_iter()
        .enumerate()
        {
            v.push(want(l, d, Want::Effect(format!("eternal_notable_{i}"))));
        }
        v
    }

    fn listing(a: f64, cur: &str, ago: i64) -> Listing {
        Listing { price_amount: a, price_currency: cur.into(), indexed: Some(now_unix() - ago), ..Default::default() }
    }

    fn model(stack: &[Screen], focus: usize) -> HelperModel {
        let tree = real_tree();
        let mut m = HelperModel::new(wants(), order(&tree), "Covens");
        m.stack = stack.to_vec();
        m.focus = focus;
        m
    }

    fn result_model() -> HelperModel {
        let mut m = model(&[Screen::Menu, Screen::WantList, Screen::Result], 0);
        m.picked = Some(0);
        m.price = Some(JewelPrice {
            rows: vec![listing(28.0, "chaos", 400), listing(30.0, "chaos", 7000), listing(1.0, "divine", 90_000), listing(35.0, "chaos", 200)],
            total: 214,
            url: Some("https://www.pathofexile.com/trade/search/Covens/abc".into()),
            note: None,
        });
        m
    }

    fn effect_model() -> HelperModel {
        let mut m = model(&[Screen::Menu, Screen::WantList, Screen::SocketPick, Screen::EffectPick], 1);
        m.picked = Some(3);
        m.socket = Some(4);
        m.effects = wants().into_iter().skip(3).enumerate().map(|(i, w)| (w, i == 0 || i == 2)).collect();
        m
    }

    fn seed_model() -> HelperModel {
        let mut m = effect_model();
        m.stack.push(Screen::SeedList);
        m.focus = 0;
        let mm = |n: &str, t: &str| SeedMatch { node: 1, node_name: n.into(), effect_id: "eternal_notable_0".into(), text: format!("{n} -> {t}") };
        m.hits = (0..14)
            .map(|i| SeedHit {
                seed: 2000 + 20 * (i * 37 % 100),
                score: 4.0 - i as f64 * 0.25,
                matches: vec![mm("Instability", "+30% chance to Shock"), mm("Heart of Thunder", "+12% to all Elemental Resistances")],
            })
            .collect();
        let sp_rows: Vec<(u32, Conqueror, Listing)> = vec![(m.hits[0].seed, Conqueror::Cadiro, listing(45.0, "chaos", 900)), (m.hits[2].seed, Conqueror::Caspiro, listing(2.0, "divine", 30_000))];
        m.seed_prices = Some(SeedPrices { cheapest: sp_rows, searched: 10, fetched: 3, total: 3, url: Some("https://www.pathofexile.com/trade/search/Covens/x".into()), note: None });
        m
    }

    /// Socket (index into `order`) the Explain-near-a-socket pictures use.
    const EXPLAIN_SOCKET: usize = 4;

    /// Real explain() output for Elegant Hubris Caspiro 134460: (no socket, near socket EXPLAIN_SOCKET). Made once.
    fn real_explains() -> &'static (Explain, Explain) {
        static E: std::sync::OnceLock<(Explain, Explain)> = std::sync::OnceLock::new();
        E.get_or_init(|| {
            let tree = real_tree();
            let mut data = crate::jewel::data::TimelessData::load(&crate::jewel::data_folder()).expect("timeless data");
            let info = JewelInfo { jewel: HUBRIS, seed: 134460, conqueror: Some(Conqueror::Caspiro) };
            let socket = order(&tree)[EXPLAIN_SOCKET];
            let near = crate::jewel::explain::explain(&info, &mut data, Some(&tree), Some(socket));
            (crate::jewel::explain::explain(&info, &mut data, Some(&tree), None), near)
        })
    }

    fn explain_model(priced: bool) -> HelperModel {
        let mut m = HelperModel::for_explain(real_explains().0.clone(), "Covens");
        m.sockets = order(&real_tree());
        if priced {
            m.seed_prices = Some(SeedPrices {
                cheapest: vec![(134460, Conqueror::Caspiro, listing(3.5, "divine", 4000)), (134460, Conqueror::Caspiro, listing(4.0, "divine", 50_000))],
                searched: 1,
                fetched: 2,
                total: 2,
                url: Some("https://www.pathofexile.com/trade/search/Covens/y".into()),
                note: None,
            });
            m.focus = 2;
        }
        m
    }

    /// Explain after "What it does near a socket": the lines for socket EXPLAIN_SOCKET.
    fn explain_socket_model() -> HelperModel {
        let mut m = explain_model(false);
        m.explain = Some(real_explains().1.clone());
        m.socket = Some(EXPLAIN_SOCKET);
        m.focus = 1;
        m
    }

    /// All the screens with a name (pictures + draw tests).
    fn screens() -> Vec<(&'static str, HelperModel)> {
        let mut busy = result_model();
        busy.price = None;
        busy.busy = true;
        busy.status = "searching trade...".into();
        let mut want_far = model(&[Screen::Menu, Screen::WantList], 11);
        want_far.focus = 11;
        let mut sock = model(&[Screen::Menu, Screen::WantList, Screen::SocketPick], 6);
        sock.picked = Some(3);
        let mut seeds_busy = seed_model();
        seeds_busy.seed_prices = None;
        seeds_busy.busy = true;
        seeds_busy.status = "pricing 10 seeds...".into();
        let mut seeds_btn = seed_model();
        seeds_btn.focus = seeds_btn.hits.len();
        let mut failed = result_model();
        failed.price = Some(JewelPrice { note: Some("trade busy, try again in 9 s".into()), ..Default::default() });
        failed.focus = 1;
        let mut ex_sock = explain_model(false);
        ex_sock.stack.push(Screen::SocketPick);
        ex_sock.focus = EXPLAIN_SOCKET;
        vec![
            ("helper-menu", model(&[Screen::Menu], 0)),
            ("helper-quick-picks", model(&[Screen::Menu, Screen::QuickPicks], 0)),
            ("helper-want-list", model(&[Screen::Menu, Screen::WantList], 1)),
            ("helper-want-list-scrolled", want_far),
            ("helper-result", result_model()),
            ("helper-result-busy", busy),
            ("helper-socket-pick", sock),
            ("helper-effect-pick", effect_model()),
            ("helper-seed-list", seed_model()),
            ("helper-seed-list-busy", seeds_busy),
            ("helper-seed-list-button", seeds_btn),
            ("helper-explain", explain_model(false)),
            ("helper-explain-priced", explain_model(true)),
            ("helper-result-failed", failed),
            ("helper-explain-socket-pick", ex_sock),
            ("helper-explain-socket", explain_socket_model()),
        ]
    }

    #[test]
    fn rows_follow_the_screen_docs() {
        // the page's focus rows = HelperModel::row_count: items, then buttons (SocketPick: sockets)
        let mut no_url = explain_model(true);
        if let Some(sp) = no_url.seed_prices.as_mut() {
            sp.url = None;
            sp.note = Some("trade busy, try again in 9 s".into());
        }
        no_url.focus = 0;
        for (name, m) in screens().into_iter().chain([("explain-no-url", no_url)]) {
            let p = build_page(&m, Some(&real_tree()));
            let rows = if p.tree { m.sockets.len() } else { p.items.len() + p.buttons.len() };
            assert_eq!(rows, m.row_count(), "{name}: view and model number rows the same way");
        }
        assert_eq!(build_page(&explain_model(true), None).buttons.len(), 3, "priced: Open trade search");
    }

    /// B59: the Explain screen has the socket row; under Explain the tree page names the held jewel; after the
    /// answer the Explain page says which socket its lines are for (real explain() lines).
    #[test]
    fn b59_explain_socket_pages() {
        let p = build_page(&explain_model(false), Some(&real_tree()));
        assert_eq!(p.buttons, vec![("Price on trade".to_string(), true), ("What it does near a socket".to_string(), true)]);
        let mut no_tree = explain_model(false);
        no_tree.sockets.clear();
        assert!(!build_page(&no_tree, None).buttons[1].1, "no sockets: socket row looks off");
        let p = build_page(&screens().into_iter().find(|(n, _)| *n == "helper-explain-socket-pick").unwrap().1, Some(&real_tree()));
        assert!(p.tree && p.title == "Elegant Hubris", "{p:?}");
        assert!(p.head.iter().any(|l| matches!(l, Line::Text(s, ..) if s.contains("134460"))), "{:?}", p.head);
        let p = build_page(&explain_socket_model(), None);
        let n = order(&real_tree()).len();
        let want = format!("near socket {} of {n}", EXPLAIN_SOCKET + 1);
        assert!(p.head.iter().any(|l| matches!(l, Line::Text(s, ..) if *s == want)), "{:?}", p.head);
        let near = &real_explains().1.lines;
        assert!(near.len() > real_explains().0.lines.len(), "per-socket lines: {near:?}");
        assert!(near.iter().any(|l| l.contains("->")), "notable changes listed: {near:?}");
    }

    /// B63: a searched seed missing from the fetched listings is "not in the cheapest N" when more were listed.
    #[test]
    fn b63_seed_outside_the_fetched_listings() {
        let mut m = seed_model();
        if let Some(sp) = m.seed_prices.as_mut() {
            sp.fetched = 20;
            sp.total = 57;
        }
        let p = build_page(&m, None);
        assert_eq!(p.items[1].right, Right::Text("not in the cheapest 20".into(), FAINT));
        assert_eq!(p.items[12].right, Right::Text("not searched".into(), FAINT));
        assert!(matches!(&p.items[0].right, Right::Price(..)));
    }

    /// M-n: the seed rows say how many wanted effects they hit, never a bare "score N".
    #[test]
    fn mn_seed_rows_count_matches() {
        let mut m = seed_model();
        m.hits[1].matches.truncate(1);
        m.hits[2].matches.clear();
        let p = build_page(&m, None);
        assert_eq!((p.items[0].tag.as_str(), p.items[1].tag.as_str(), p.items[2].tag.as_str()), ("2 matches", "1 match", ""));
        assert!(p.items.iter().all(|i| !i.tag.contains("score")));
    }

    /// M-d: a failed keystone price shows "Search again" (and the B button hint is the normal one).
    #[test]
    fn md_result_failed_page() {
        let (_, m) = screens().into_iter().find(|(n, _)| *n == "helper-result-failed").unwrap();
        let p = build_page(&m, None);
        assert_eq!(p.buttons, vec![(TRADE_BUTTON.to_string(), false), ("Search again".to_string(), true)]);
        assert_eq!(p.hints[0], NAV);
        assert_eq!(build_page(&result_model(), None).buttons.len(), 1, "priced: no retry row");
    }

    fn texts(lines: &[Line]) -> Vec<String> {
        lines
            .iter()
            .filter_map(|l| match l {
                Line::Text(s, ..) | Line::Wrap(s, ..) => Some(s.clone()),
                _ => None,
            })
            .collect()
    }

    /// v4.1: QuickPicks rows (5 picks + More...); Result / SeedList / Explain show the in-game Trade Market steps.
    #[test]
    fn v41_quick_picks_and_in_game_steps() {
        let p = build_page(&model(&[Screen::Menu, Screen::QuickPicks], 0), None);
        assert_eq!(p.items.len(), QUICK_PICKS.len());
        assert_eq!((p.items[0].text.as_str(), p.items[0].detail.as_str()), ("Ignore attribute requirements", "Elegant Hubris, Caspiro - any seed works"));
        assert_eq!(p.buttons, vec![("More...".to_string(), true)]);
        let foot = texts(&build_page(&result_model(), None).foot);
        let want = ["In-game Trade Market:", "Item: Elegant Hubris (Timeless Jewel)", "Stat: Commissioned # coins to commemorate Caspiro (explicit)", "Leave the number empty"];
        assert!(foot.ends_with(&want.map(String::from)), "{foot:?}");
        // seed list: the focused seed, the best one while the button is focused
        let mut m = seed_model();
        m.focus = 2;
        let seed = m.hits[2].seed;
        assert!(texts(&build_page(&m, None).foot).iter().any(|s| s.ends_with(&format!("Caspiro (explicit), min and max = {seed}")) || s.ends_with(&format!("Cadiro (explicit), min and max = {seed}"))));
        m.focus = m.hits.len();
        let foot = texts(&build_page(&m, None).foot);
        assert!(foot.iter().any(|s| s.ends_with(&format!("min and max = {}", m.hits[0].seed))), "{foot:?}");
        assert!(foot.iter().any(|s| s.starts_with("Any name works")), "{foot:?}");
        // explain: the held jewel's name + seed
        let foot = texts(&build_page(&explain_model(true), None).foot);
        assert!(foot.contains(&"Stat: Commissioned # coins to commemorate Caspiro (explicit), min and max = 134460".to_string()), "{foot:?}");
        assert!(texts(&build_page(&HelperModel::for_explain(Explain::default(), ""), None).foot).is_empty(), "no jewel read: no steps");
    }

    /// Minors (v4.1 review): Result says "any seed" once; a quick pick the data does not have shows the data hint.
    #[test]
    fn v41_result_one_any_seed_and_data_hint() {
        let mut m = result_model();
        m.wants[0].detail = "Elegant Hubris, Caspiro - keystone Unwavering Faith - any seed works".into();
        let p = build_page(&m, None);
        let all: Vec<String> = texts(&p.head).into_iter().chain(texts(&p.foot)).collect();
        assert_eq!(all.iter().filter(|s| s.to_lowercase().contains("any seed")).count(), 1, "{all:?}");
        assert!(!all.iter().any(|s| s.contains("Timeless data missing")), "{all:?}");
        m.data_missing = true;
        assert!(texts(&build_page(&m, None).head).iter().any(|s| s.contains("Timeless data missing")));
    }

    /// M-f: the tree part shrinks to fit small screens (tree pages really fit, not only via the list rule).
    #[test]
    fn mf_tree_height_scales_to_the_space_left() {
        let mut c = Canvas::new().expect("canvas");
        for name in ["helper-socket-pick", "helper-explain-socket-pick"] {
            let (_, m) = screens().into_iter().find(|(n, _)| *n == name).unwrap();
            let mut p = build_page(&m, Some(&real_tree()));
            wrap_page(&mut c, &mut p);
            assert!(p.tree, "{name}");
            assert_eq!(plan(&p, 3000.0).tree_h, TREE_H, "{name}: full size on a big screen");
            for max_h in [600.0, 520.0, 460.0] {
                let pl = plan(&p, max_h);
                assert!(pl.h <= max_h, "{name} at {max_h}: {pl:?}");
                assert!(pl.tree_h < TREE_H && pl.tree_h >= TREE_MIN_H, "{name} at {max_h}: {pl:?}");
            }
        }
    }

    #[test]
    fn pages_say_the_right_things() {
        let p = build_page(&result_model(), None);
        assert_eq!((p.title.as_str(), p.sub.as_str()), ("Elegant Hubris", "Caspiro"));
        assert!(p.head.iter().any(|l| matches!(l, Line::Text(s, ..) if s.starts_with("Any seed works"))), "{:?}", p.head);
        assert!(matches!(&p.foot[1], Line::Price { listing, total: 214, .. } if listing.price_amount == 28.0), "{:?}", p.foot);
        assert_eq!(p.foot.iter().filter(|l| matches!(l, Line::Listing(..))).count(), 3);
        assert_eq!(p.buttons, vec![(TRADE_BUTTON.to_string(), true)]);
        assert_eq!(currencies(&p), vec!["chaos".to_string(), "divine".to_string()]);
        // seed list: price per seed, "not listed" inside the searched part, "not searched" after it
        let p = build_page(&seed_model(), None);
        assert!(matches!(&p.items[0].right, Right::Price(l, n) if l.price_amount == 45.0 && n == "Cadiro"));
        assert_eq!(p.items[1].right, Right::Text("not listed".into(), FAINT));
        assert_eq!(p.items[12].right, Right::Text("not searched".into(), FAINT));
        assert_eq!(p.items[0].tag, "2 matches");
        assert!(p.items[0].detail.contains("Instability -> +30% chance to Shock"));
        // explain: jewel + name + seed on the plate, the lines, Price on trade (+ Open trade search once priced)
        let p = build_page(&explain_model(true), None);
        assert_eq!((p.title.as_str(), p.sub.as_str()), ("Elegant Hubris", "Caspiro 134460"));
        assert_eq!(p.buttons.len(), 3);
        assert_eq!(p.hints[1], CLOSE, "Explain is the first screen");
        // missing data never panics and says so
        let mut m = model(&[Screen::Menu, Screen::WantList, Screen::SocketPick], 0);
        assert!(!build_page(&m, None).tree);
        assert!(build_page(&m, None).head.iter().any(|l| matches!(l, Line::Text(s, ..) if s.contains("tree data missing"))));
        m.sockets.clear();
        assert!(!build_page(&m, Some(&real_tree())).tree);
        let empty = HelperModel { stack: vec![Screen::Menu, Screen::WantList], ..Default::default() };
        assert!(build_page(&empty, None).empty.contains("missing"));
        let e = HelperModel::for_explain(Explain::default(), "");
        let p = build_page(&e, None);
        assert_eq!(p.buttons, vec![("Price on trade".to_string(), false), ("What it does near a socket".to_string(), false)]);
    }

    #[test]
    fn hints_per_screen() {
        assert_eq!(build_page(&model(&[Screen::Menu], 0), None).hints, [NAV, CLOSE]);
        assert_eq!(build_page(&model(&[Screen::Menu, Screen::QuickPicks], 0), None).hints, [NAV, BACK]);
        assert_eq!(build_page(&model(&[Screen::Menu, Screen::WantList], 0), None).hints, [NAV, GROUP_BACK], "want list: trigger hold = jewel groups");
        assert_eq!(build_page(&HelperModel { stack: vec![Screen::Menu, Screen::WantList], ..Default::default() }, None).hints[1], BACK);
        let mut s = model(&[Screen::Menu, Screen::WantList, Screen::SocketPick], 0);
        s.picked = Some(3);
        assert_eq!(build_page(&s, Some(&real_tree())).hints, [TREE_NAV, BACK]);
        let mut c = Canvas::new().expect("canvas");
        for parts in [NAV, TREE_NAV, PAGE_BACK, PAGE_CLOSE, BACK, CLOSE, GROUP_BACK] {
            let w = hint_w(&mut c, parts);
            assert!(w <= W - 2.0 * PAD, "hint line {w}");
        }
        assert!(c.measure(MOUSE_HINT, TextStyle::Small) <= W - 2.0 * PAD);
    }

    #[test]
    fn plan_fits_the_monitor() {
        let mut c = Canvas::new().expect("canvas");
        for (name, m) in screens() {
            let mut p = build_page(&m, Some(&real_tree()));
            wrap_page(&mut c, &mut p);
            let big = plan(&p, 3000.0);
            assert_eq!(big.vis, p.items.len().min(MAX_VIS), "{name}");
            assert_eq!(big.head, p.head.len(), "{name}");
            // 1080p at 150 % minus the top bar: 1080 * 0.84 / 1.5 = ~600 DIPs
            let small = plan(&p, 600.0);
            assert!(small.h <= 600.0 || small.vis == MIN_VIS.min(p.items.len()) && small.head <= 1, "{name}: {small:?}");
            assert!(small.vis <= big.vis && small.h <= big.h, "{name}");
        }
        // tree page (largest fixed part) fits a 1440p screen at 125 %: (1440 * 0.84 - 16) / 1.25
        let mut p = build_page(&screens().into_iter().find(|(n, _)| *n == "helper-socket-pick").unwrap().1, Some(&real_tree()));
        wrap_page(&mut c, &mut p);
        assert!(p.tree);
        assert!(plan(&p, (1440.0 * 0.84 - 16.0) / 1.25).h <= (1440.0 * 0.84 - 16.0) / 1.25);
    }

    #[test]
    fn scroll_keeps_focus_visible() {
        assert_eq!(scroll_for(0, 5, 10, 0), 0);
        assert_eq!(scroll_for(12, 13, 10, 0), 3);
        assert_eq!(scroll_for(2, 13, 10, 3), 2);
        assert_eq!(scroll_for(13, 13, 10, 3), 3, "button focused: keep");
        assert_eq!(scroll_for(1, 13, 0, 3), 0);
    }

    #[test]
    fn wrap_splits_long_lines() {
        let mut c = Canvas::new().expect("canvas");
        let s = "Name Caspiro gives the keystone Supreme Ostentation: ignore attribute requirements, but no strength counts.";
        let lines = wrap(&mut c, s, TextStyle::Row, 300.0);
        assert!(lines.len() >= 2, "{lines:?}");
        assert!(lines.iter().all(|l| c.measure(l, TextStyle::Row) <= 300.0));
        assert_eq!(lines.join(" "), s);
        assert!(wrap(&mut c, "", TextStyle::Row, 300.0).is_empty());
        assert_eq!(wrap(&mut c, "Supercalifragilistic", TextStyle::Row, 10.0).len(), 1);
    }

    #[test]
    fn window_stays_below_the_top_bar() {
        let mon = Rect::new(-2560, 0, 2560, 1440);
        let bar = (1440.0 * TOP_BAR).ceil() as i32;
        assert_eq!(below_bar(0, 600, mon), bar, "pushed under the bar");
        assert_eq!(below_bar(480, 600, mon), 480, "game centre spot kept");
        assert_eq!(below_bar(1200, 600, mon), 840, "kept inside the monitor");
        assert!(bar as f32 >= 1440.0 * 128.0 / 819.0, "bar part covers PoE's menu bar (128 of 819)");
    }

    /// Every screen draws offscreen at a few DPIs; hit rects map back to the focus numbers and the focused row is
    /// one of them.
    #[test]
    fn draws_every_screen_offscreen() {
        let tree = real_tree();
        let mut c = Canvas::new().expect("canvas");
        for dpi in [96, 120, 144] {
            for (name, m) in screens() {
                let mut p = build_page(&m, Some(&tree));
                wrap_page(&mut c, &mut p);
                let pl = plan(&p, 1100.0);
                let scroll = scroll_for(m.focus, p.items.len(), pl.vis, 0);
                let ctx = p.tree.then(|| TreeCtx { tree: &tree, sockets: &m.sockets, highlight: reach_highlight(&m, &tree) });
                let hits = draw_page(&mut c, &p, &pl, m.focus, scroll, &HashMap::new(), dpi, now_unix(), ctx).expect(name);
                assert_eq!(c.pixel_size(), (to_px(W, dpi), to_px(pl.h, dpi)), "{name}");
                assert!(hits.iter().any(|(_, i)| *i == m.focus), "{name}: focused row {} has a hit rect", m.focus);
                let rows = m.row_count();
                assert!(hits.iter().all(|(r, i)| *i < rows && r.b <= pl.h + 0.5 && r.t >= 0.0), "{name}");
            }
        }
    }

    /// HelperView::hit on the stored rects: inside -> index, outside -> None, overlap -> nearest centre.
    #[test]
    fn hit_maps_pixels_to_rows() {
        let v = HelperView { rows: vec![(Rect::new(0, 100, 560, 44), 3), (Rect::new(0, 144, 560, 44), 4), (Rect::new(10, 10, 18, 18), 0), (Rect::new(20, 10, 18, 18), 1)], ..Default::default() };
        assert_eq!(v.hit(5, 120), Some(3));
        assert_eq!(v.hit(5, 144), Some(4));
        assert_eq!(v.hit(5, 300), None);
        assert_eq!(v.hit(14, 19), Some(0), "overlap: nearest centre");
        assert_eq!(v.hit(36, 19), Some(1));
        assert_eq!(HelperView::new().hit(1, 1), None);
    }

    /// Offscreen pictures of every helper screen into recon/jewel/shots/ (no window, no screen capture).
    /// Run by hand: `cargo test --release --lib ui::helper_view::tests::v4_jewel_shots -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn v4_jewel_shots() {
        let tree = real_tree();
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("recon").join("jewel").join("shots");
        let mut icons = Icons::new(&std::env::temp_dir().join("poepc-helper-shot"), || {});
        let mut c = Canvas::new().expect("canvas");
        for (name, m) in screens() {
            let mut p = build_page(&m, Some(&tree));
            wrap_page(&mut c, &mut p);
            let pl = plan(&p, 1100.0);
            let scroll = scroll_for(m.focus, p.items.len(), pl.vis, 0);
            let imgs: IconMap = currencies(&p).iter().map(|cur| (IconId::new(cur), icons.get(&IconId::new(cur)))).collect();
            let ctx = p.tree.then(|| TreeCtx { tree: &tree, sockets: &m.sockets, highlight: reach_highlight(&m, &tree) });
            draw_page(&mut c, &p, &pl, m.focus, scroll, &imgs, 120, now_unix(), ctx).expect(name);
            save(&c, &dir.join(format!("{name}.png")));
        }
    }

    fn save(c: &Canvas, path: &std::path::Path) {
        let (pw, ph) = c.pixel_size();
        let (bw, bh) = (pw + 32, ph + 32);
        let mut out = vec![0u8; (bw * bh * 4) as usize];
        for y in 0..bh {
            for x in 0..bw {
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
}

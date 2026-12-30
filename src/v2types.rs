//! v2 shared types (owner: foundation, FIXED CONTRACT like types.rs; see CONTRACTS.md "v2").
//! Builders do not change this file: write `CONTRACT-ISSUE:` in your own file and report it.
//! Methods of RareModel live in src/rare_model.rs (owner: interact); the small helpers here are finished code.
//! Seller data (account, character, whisper, stash) has NO field anywhere here on purpose: it never gets in.

use crate::stats::StatMatch;
use crate::types::{PriceResult, Rarity};

/// Icon key: a trade static id ("chaos", "divine", "alch") or, for other images, a short hash of the image path.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default)]
pub struct IconId(pub String);

impl IconId {
    pub fn new(id: &str) -> IconId {
        IconId(id.to_string())
    }
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Listing order of a trade search. Cheapest = `{"price":"asc"}`, Newest = `{"indexed":"desc"}` (trade.rs builds it).
/// Remembered in state.json (config::load_sort / save_sort).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Sort {
    #[default]
    Cheapest,
    Newest,
}

impl Sort {
    pub fn toggled(self) -> Sort {
        match self {
            Sort::Cheapest => Sort::Newest,
            Sort::Newest => Sort::Cheapest,
        }
    }
    /// Button text: "Sort: cheapest first" / "Sort: newest first".
    pub fn label(self) -> &'static str {
        match self {
            Sort::Cheapest => "Sort: cheapest first",
            Sort::Newest => "Sort: newest first",
        }
    }
    /// Name in state.json.
    pub fn name(self) -> &'static str {
        match self {
            Sort::Cheapest => "cheapest",
            Sort::Newest => "newest",
        }
    }
    pub fn from_name(s: &str) -> Option<Sort> {
        match s.trim().to_lowercase().as_str() {
            "cheapest" => Some(Sort::Cheapest),
            "newest" => Some(Sort::Newest),
            _ => None,
        }
    }
}

/// One trade listing row. Price as listed (no conversion). NO seller fields.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Listing {
    pub price_amount: f64,
    /// Trade static id of the price currency ("chaos", "divine", ...); also the icon id.
    pub price_currency: String,
    /// `listing.indexed` as unix seconds (UTC). None = missing / unreadable.
    pub indexed: Option<i64>,
    pub stack_size: Option<u32>,
    pub item_level: Option<u32>,
    pub gem_level: Option<u32>,
    pub gem_quality: Option<u32>,
}

/// Result of one trade search (1 search + up to 2 fetches = up to 20 rows).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ListingSet {
    /// Search `total` (all matches, not only the rows shown).
    pub total: u64,
    pub rows: Vec<Listing>,
    pub sort: Sort,
    /// Why there are no / few rows: "trade busy, try again in N s", "no matches", errors. None = all fine.
    pub note: Option<String>,
}

/// One bulk exchange offer, or the poe.ninja "market rate" marker row (`market = true`, stock 0).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct BulkOffer {
    /// Price of ONE wanted item in the pay currency (`BulkSet.have`): exchange.amount / item.amount.
    pub rate: f64,
    /// How many the seller has (item.stock).
    pub stock: u32,
    pub indexed: Option<i64>,
    /// true = the poe.ninja rate marker row, not a real offer.
    pub market: bool,
}

/// Bulk exchange result for `want` paid in `have`. Rows sorted by rate (cheapest first), bait rows removed,
/// the poe.ninja marker row placed where its rate fits.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct BulkSet {
    pub want: String,
    pub have: String,
    /// Exchange `total`.
    pub total: u64,
    pub rows: Vec<BulkOffer>,
    /// Offers dropped as bait (rate below 50% of the poe.ninja rate).
    pub dropped: usize,
    pub note: Option<String>,
}

/// One implicit/explicit line of the item and its trade stat (None = no stat matched).
#[derive(Debug, Clone, PartialEq)]
pub struct ModMatch {
    /// Line as read (OCR case).
    pub line: String,
    /// "implicit" | "explicit".
    pub group: String,
    pub stat: Option<StatMatch>,
}

/// One filter row of the rare window.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct FilterRow {
    /// Full trade id, e.g. "explicit.stat_1589917703".
    pub stat_id: String,
    /// Text shown (the item's own line, OCR case).
    pub text: String,
    pub enabled: bool,
    /// Search minimum. None = no number on this stat (or a negative roll): only "has the stat".
    pub min: Option<f64>,
    /// The item's own rolled value (average of the rolled numbers), None if none.
    pub value: Option<f64>,
    /// v4.2: the stat's text as the trade site lists it ("#% increased Physical Damage"), for the in-game steps.
    /// Empty = unknown (the steps then use the item's own line with numbers as '#').
    pub stat_text: String,
}

/// The buttons under the rows, in focus order. `League` only exists when the model has a league list
/// (`RareModel.leagues` not empty; the app always fills it). `Steps` (v4.2) is always last.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Button {
    SearchAgain,
    Sort,
    League,
    /// v4.2 "In-game steps" / "Show listings": swaps the listing area for the in-game Trade Market steps.
    Steps,
}

pub const BUTTONS: [Button; 4] = [Button::SearchAgain, Button::Sort, Button::League, Button::Steps];

/// What `RareModel.focus` points at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Focus {
    Row(usize),
    Button(Button),
}

/// Controller gesture while the rare window is open (pad.rs nav mode; PoE keeps the foreground).
/// L2 tap = Up, R2 tap = Down, L2 / R2 held = LowerMin / RaiseMin (repeats), B tap = Press, B held = Close.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NavEvent {
    Up,
    Down,
    RaiseMin,
    LowerMin,
    Press,
    Close,
}

impl NavEvent {
    const ALL: [NavEvent; 6] = [NavEvent::Up, NavEvent::Down, NavEvent::RaiseMin, NavEvent::LowerMin, NavEvent::Press, NavEvent::Close];
    /// For PostMessage WPARAM.
    pub fn code(self) -> usize {
        NavEvent::ALL.iter().position(|e| *e == self).unwrap_or(0)
    }
    pub fn from_code(c: usize) -> Option<NavEvent> {
        NavEvent::ALL.get(c).copied()
    }
}

/// What the app does after `RareModel::apply`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    None,
    Redraw,
    /// "Search again": run a trade search with the current rows + sort.
    Search,
    /// Sort button: the model already switched `sort`; the app saves it and searches again.
    ToggleSort,
    /// League button press: the model already switched `league`; the app saves the pick and searches again.
    ChangeLeague,
    Close,
}

/// State of the interactive rare window (pure data; logic in rare_model.rs).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct RareModel {
    /// Item name (title line) and base type, OCR case.
    pub title: String,
    pub base_type: String,
    /// Trade category ("weapon.wand"); None -> the query uses the base type.
    pub category: Option<String>,
    pub rows: Vec<FilterRow>,
    /// Mod lines with no trade stat (shown greyed, never searched).
    pub unmatched: Vec<String>,
    /// 0..rows.len() = a row, then BUTTONS in order (see `RareModel::focused`).
    pub focus: usize,
    pub sort: Sort,
    pub listings: ListingSet,
    /// A search job is running (the window shows "searching...").
    pub searching: bool,
    /// One status line ("searching...", "trade busy, try again in 9 s", ...). Empty = none.
    pub status: String,
    /// League the listings are searched in (shown in the title and on the League button).
    pub league: String,
    /// Trade leagues the League button cycles through. Empty = no League button.
    pub leagues: Vec<String>,
    /// v4.2: the listing area shows the in-game Trade Market steps instead of the listings (Steps button).
    pub steps: bool,
}

/// The big price of the quick popup: amount in `currency` (chaos or divine; icon id = currency).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Price {
    pub amount: f64,
    pub currency: IconId,
}

/// Listing rows under the quick popup price.
#[derive(Debug, Clone, PartialEq, Default)]
pub enum QuickRows {
    #[default]
    None,
    Listings(ListingSet),
    Bulk(BulkSet),
}

/// Content of the v2 quick popup (non-rares, and rares when the interactive window is off or failed).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct QuickView {
    pub title: String,
    pub rarity: Rarity,
    /// None = no price (message only).
    pub price: Option<Price>,
    /// Extra text lines (notes, "6-link: ...", "low confidence", errors).
    pub lines: Vec<String>,
    pub rows: QuickRows,
    /// League the price is for (small in the title bar). Empty = not shown.
    pub league: String,
}

impl QuickView {
    /// A v1 PriceResult as a quick view (messages, errors, v1 fallback): title + lines, no big price.
    pub fn from_result(r: &PriceResult, rarity: Rarity) -> QuickView {
        QuickView { title: r.title.clone(), rarity, lines: r.lines.clone(), ..Default::default() }
    }

    /// A rare model as a quick view (interactive window off / could not open it):
    /// title, status, then the listings it already has.
    pub fn from_rare(m: &RareModel) -> QuickView {
        let mut lines = Vec::new();
        if !m.status.is_empty() {
            lines.push(m.status.clone());
        }
        // set_listings copies the note into status: show it once
        lines.extend(m.listings.note.clone().filter(|n| !same_note(n, &m.status)));
        QuickView { title: m.title.clone(), rarity: Rarity::Rare, lines, rows: QuickRows::Listings(m.listings.clone()), league: m.league.clone(), ..Default::default() }
    }

    /// Plain text version (v1 text popup fallback and the log). Rows as "40 chaos" / "135 chaos x6".
    pub fn text_lines(&self) -> Vec<String> {
        let num = |v: f64| {
            let s = format!("{v:.2}");
            s.trim_end_matches('0').trim_end_matches('.').to_string()
        };
        // below 0.5 chaos: "68 per chaos" (0.01 hides the difference between offers, B49)
        let price = |v: f64, cur: &str| match per_chaos(v, cur) {
            Some(n) => format!("{n} per chaos"),
            None => format!("{} {cur}", num(v)),
        };
        let mut out = Vec::new();
        if let Some(p) = &self.price {
            out.push(price(p.amount, p.currency.as_str()));
        }
        out.extend(self.lines.iter().cloned());
        match &self.rows {
            QuickRows::None => {}
            QuickRows::Listings(s) => {
                let shown: Vec<String> = s.rows.iter().take(5).map(|l| format!("{} {}", num(l.price_amount), l.price_currency)).collect();
                if !shown.is_empty() {
                    out.push(format!("{}: {} ({} listed)", if s.sort == Sort::Newest { "Newest" } else { "Cheapest" }, shown.join(", "), s.total));
                }
            }
            QuickRows::Bulk(b) => {
                let shown: Vec<String> = b.rows.iter().filter(|o| !o.market).take(5).map(|o| price(o.rate, &b.have)).collect();
                if !shown.is_empty() {
                    out.push(format!("Bulk: {}", shown.join(", ")));
                }
            }
        }
        out
    }
}

/// How many you get for 1 chaos when `amount` chaos is below 0.5 (0.0147 -> "68", 0.08 -> "12.5", 0.45 -> "2.22").
/// 0.5c and up stay plain amounts (round-1 decision, B51: 5:4 / 6:5 ratios must stay apart). Shared with
/// ui::draw::price_text. None = not chaos, >= 0.5 or not a real amount.
pub(crate) fn per_chaos(amount: f64, currency: &str) -> Option<String> {
    if currency != "chaos" || !amount.is_finite() || amount <= 0.0 || amount >= 0.5 {
        return None;
    }
    let n = 1.0 / amount;
    let s = if n >= 20.0 {
        return Some(format!("{n:.0}"));
    } else if n >= 10.0 {
        format!("{n:.1}")
    } else {
        format!("{n:.2}")
    };
    Some(s.trim_end_matches('0').trim_end_matches('.').to_string())
}

/// Two notes say the same thing ("no matches" = "trade: no matches" = "No matches ").
fn same_note(a: &str, b: &str) -> bool {
    let key = |s: &str| {
        let s = s.trim().to_lowercase();
        s.strip_prefix("trade:").map(|t| t.trim().to_string()).unwrap_or(s)
    };
    key(a) == key(b)
}

/// Now as unix seconds (UTC).
pub fn now_unix() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    // correctness-3 / crash-3: a search note copied into status shows once in the rare quick popup
    #[test]
    fn from_rare_note_once() {
        let mut m = RareModel { title: "DOOM".into(), searching: true, ..Default::default() };
        m.set_listings(ListingSet { note: Some("no matches".into()), ..Default::default() });
        assert_eq!(QuickView::from_rare(&m).lines, vec!["no matches".to_string()]);
        // same meaning, other spelling: still once
        m.status = "trade: No matches".into();
        assert_eq!(QuickView::from_rare(&m).lines.len(), 1);
        // a different status keeps both
        m.status = "searching...".into();
        assert_eq!(QuickView::from_rare(&m).lines.len(), 2);
    }

    #[test]
    fn text_lines_per_chaos() {
        let offer = |rate: f64| BulkOffer { rate, stock: 100, ..Default::default() };
        let v = QuickView {
            price: Some(Price { amount: 1.0 / 68.0, currency: IconId::new("chaos") }),
            rows: QuickRows::Bulk(BulkSet { have: "chaos".into(), rows: vec![offer(1.0 / 70.0), offer(1.0 / 65.0), offer(0.08), offer(2.5)], ..Default::default() }),
            ..Default::default()
        };
        assert_eq!(v.text_lines(), vec!["68 per chaos".to_string(), "Bulk: 70 per chaos, 65 per chaos, 12.5 per chaos, 2.5 chaos".into()]);
        assert_eq!(per_chaos(0.5, "divine"), None);
        // B51: 0.5..1 chaos stays a plain amount, below 0.5 flips
        let big = |a: f64| QuickView { price: Some(Price { amount: a, currency: IconId::new("chaos") }), ..Default::default() }.text_lines();
        assert_eq!(big(0.8), vec!["0.8 chaos".to_string()]);
        assert_eq!(big(0.833), vec!["0.83 chaos".to_string()]);
        assert_eq!(big(0.9), vec!["0.9 chaos".to_string()]);
        assert_eq!(big(0.99), vec!["0.99 chaos".to_string()]);
        assert_eq!(big(0.45), vec!["2.22 per chaos".to_string()]);
        assert_eq!(big(0.4), vec!["2.5 per chaos".to_string()]);
        assert_eq!(per_chaos(0.5, "chaos"), None);
        assert_eq!(per_chaos(1.0, "chaos"), None);
        assert_eq!(per_chaos(0.0, "chaos"), None);
        assert_eq!(per_chaos(f64::NAN, "chaos"), None);
    }
}

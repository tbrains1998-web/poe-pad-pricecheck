//! Route an item to poe.ninja or trade. v1 part: finished foundation code. v2 part (bottom): owner quickprice
//! (MEDIUM); `Pricer`'s pub fields stay as they are (tests build it with a struct literal).

use crate::http;
use crate::ninja::NinjaCache;
use crate::trade::{self, TradeClient};
use crate::types::{ParsedItem, PriceResult, Rarity};
use crate::v2types::{IconId, ListingSet, Price, QuickRows, QuickView, RareModel, Sort};

#[derive(Debug, Clone, PartialEq)]
pub enum Route {
    Ninja,
    Trade,
    /// B72: Heist contract / blueprint -> trade search by base + job + area level, plus the target's poe.ninja
    /// price, shown in the QUICK popup (never the rare window).
    Heist,
    /// Cannot price; text says why.
    Unpriceable(String),
}

/// Rare (except rare maps and beasts) -> trade; everything else -> poe.ninja (uniques, gems, currency, cards, fragments, maps, bases...).
/// An item with no name and no base cannot be priced.
pub fn route(item: &ParsedItem) -> Route {
    if item.name.trim().is_empty() && item.base_type.trim().is_empty() {
        return Route::Unpriceable("Could not read the item name".to_string());
    }
    if crate::heist::read_heist(item).is_some() {
        return Route::Heist;
    }
    // Manager decision: rare maps are priced from poe.ninja Map lines by base, not trade.
    let is_map = item.base_type.split_whitespace().any(|w| w.eq_ignore_ascii_case("map"));
    // B26: rare beasts are priced from poe.ninja's Beast list, like rare maps from the Map lists.
    match item.rarity {
        Rarity::Rare if !is_map && !crate::ninja::is_beast(item) => Route::Trade,
        _ => Route::Ninja,
    }
}

pub struct Pricer {
    pub ninja: NinjaCache,
    pub trade: TradeClient,
}

impl Pricer {
    /// Real network sources for `league`.
    pub fn new(league: &str) -> Pricer {
        Pricer { ninja: NinjaCache::new(league, Box::new(http::get)), trade: TradeClient::new(league) }
    }
}

pub fn price(item: &ParsedItem, p: &mut Pricer) -> PriceResult {
    let title = if item.name.is_empty() { &item.base_type } else { &item.name };
    match route(item) {
        Route::Ninja => p
            .ninja
            .price_item(item)
            .unwrap_or_else(|| PriceResult::message(title, "No poe.ninja price for this item")),
        Route::Trade => {
            let rates = p.ninja.chaos_rates();
            p.trade.price_rare(item, &rates)
        }
        Route::Heist => {
            let v = crate::heist::price_heist(item, p, true);
            PriceResult { title: v.title.clone(), lines: v.text_lines(), source: crate::types::PriceSource::Trade, ..Default::default() }
        }
        Route::Unpriceable(why) => PriceResult::message(title, &why),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn b3_rare_map_goes_to_ninja() {
        let rare = |n: &str, b: &str| ParsedItem { rarity: Rarity::Rare, name: n.into(), base_type: b.into(), ..Default::default() };
        assert_eq!(route(&rare("STRANGE TIDE", "CEMETERY MAP")), Route::Ninja);
        assert_eq!(route(&rare("STRANGE TIDE", "BLIGHTED STRAND MAP")), Route::Ninja);
        assert_eq!(route(&rare("MORBID WEAVER", "CALLING WAND")), Route::Trade);
        assert_eq!(route(&rare("DOOM MAPLE", "MAPLE ROUND SHIELD")), Route::Trade, "whole word only");
    }

    #[test]
    fn b26_rare_beast_goes_to_ninja() {
        let mut b = ParsedItem { rarity: Rarity::Rare, name: "WILD BRISTLE MATRON".into(), ..Default::default() };
        b.item_class = Some("CAPTURED BEAST".into());
        assert_eq!(route(&b), Route::Ninja);
    }
}

/// Price text for the popup: >= 1 divine -> "9.7 div"; >= 10c -> "606c"; >= 1c -> "2.8c"; below -> "0.25c".
pub fn format_chaos(chaos: f64, divine_chaos: Option<f64>) -> String {
    if let Some(d) = divine_chaos.filter(|d| *d > 0.0) {
        if chaos >= d {
            return format!("{:.1} div", chaos / d);
        }
    }
    let s = if chaos >= 10.0 {
        format!("{chaos:.0}")
    } else if chaos >= 1.0 {
        format!("{chaos:.1}")
    } else {
        format!("{chaos:.2}")
    };
    let s = if s.contains('.') { s.trim_end_matches('0').trim_end_matches('.').to_string() } else { s };
    format!("{s}c")
}

// ======================= v2 (owner: quickprice, MEDIUM). Tests: tests/v2_quick.rs =======================

/// Big price for the quick popup: in divine when `chaos` >= 1 divine (amount = chaos / divine), else chaos.
/// The Divine Orb itself is shown in chaos (B22).
pub fn big_price(chaos: f64, divine_chaos: Option<f64>, item: &ParsedItem) -> Price {
    let is_divine = item.rarity != Rarity::Unique && item.name.trim().eq_ignore_ascii_case("divine orb");
    match divine_chaos.filter(|d| *d > 0.0 && chaos >= *d && !is_divine) {
        Some(d) => Price { amount: chaos / d, currency: IconId::new("divine") },
        None => Price { amount: chaos, currency: IconId::new("chaos") },
    }
}

/// PURE: quick view from the poe.ninja result (`ninja`, None = no price), the divine rate and the rows.
/// title = item name (else base), rarity = item.rarity, price = big_price(ninja.chaos_min) when there is one,
/// lines = the ninja lines after its price line (notes like "6-link: ...", "low confidence"), rows as given.
pub fn quick_view(item: &ParsedItem, ninja: Option<&PriceResult>, divine_chaos: Option<f64>, rows: QuickRows) -> QuickView {
    let title = if item.name.trim().is_empty() { item.base_type.clone() } else { item.name.clone() };
    let price = ninja.and_then(|r| r.chaos_min).map(|c| big_price(c, divine_chaos, item));
    let lines = match ninja {
        None => vec!["No poe.ninja price for this item".to_string()],
        // no price: the lines are the message
        Some(r) if price.is_none() => r.lines.clone(),
        // a range: keep the "min - max" line, the big price only shows the low end
        Some(r) if r.chaos_max.is_some_and(|m| Some(m) != r.chaos_min) => r.lines.clone(),
        Some(r) => r.lines.iter().skip(1).cloned().collect(),
    };
    QuickView { title, rarity: item.rarity, price, lines, rows, ..Default::default() }
}

/// Line shown instead of a poe.ninja price in a league poe.ninja does not track (Ruthless, ...).
pub const NO_NINJA_LEAGUE: &str = "no poe.ninja price for this league";

/// Non-rare (and rare with the interactive window off): poe.ninja price + rows: bulk exchange for stackables
/// (`ninja.exchange_id` -> `trade.exchange(id, "chaos", ninja rate)`), else the cheapest trade listings
/// (unique_query / gem_query / map_query). Rares: v1 trade price as text + its listings. Never panics.
/// At most one trade call (search or exchange) per press.
pub fn price_quick(item: &ParsedItem, p: &mut Pricer) -> QuickView {
    price_quick_in(item, p, true)
}

/// `price_quick`, with `ninja_prices` false when poe.ninja does not track the trade league: no poe.ninja price
/// (NO_NINJA_LEAGUE line instead), trade rows only. `p.ninja` is then only asked for trade ids (the same in every
/// league; app.rs points it at a tracked league), and bulk offers get no bait filter (no market rate).
pub fn price_quick_in(item: &ParsedItem, p: &mut Pricer, ninja_prices: bool) -> QuickView {
    let title = if item.name.trim().is_empty() { &item.base_type } else { &item.name };
    match route(item) {
        Route::Unpriceable(why) => return QuickView::from_result(&PriceResult::message(title, &why), item.rarity),
        // shortcut: the rare search (all rows on, cheapest first) stands in for the v1 text price; same 1 search.
        Route::Trade => return QuickView::from_rare(&price_rare_start(item, p, Sort::Cheapest)),
        Route::Heist => return crate::heist::price_heist(item, p, ninja_prices),
        Route::Ninja => {}
    }
    let r = if ninja_prices { p.ninja.price_item(item) } else { None };
    let div = if ninja_prices { p.ninja.divine_chaos() } else { None };
    let name = if item.name.trim().is_empty() { item.base_type.as_str() } else { item.name.as_str() };
    let is_map = item.base_type.split_whitespace().any(|w| w.eq_ignore_ascii_case("map"));
    let rows = if let Some(id) = p.ninja.exchange_id(item) {
        if id == "chaos" {
            QuickRows::None // chaos priced in chaos: nothing to list
        } else {
            QuickRows::Bulk(p.trade.exchange(&id, "chaos", r.as_ref().and_then(|r| r.chaos_min)))
        }
    } else if crate::ninja::is_beast(item) {
        QuickRows::None // beasts: poe.ninja Beast list only
    } else {
        let q = match item.rarity {
            Rarity::Unique if !item.base_type.trim().is_empty() => Some(trade::unique_query(&item.name, &item.base_type, Sort::Cheapest)),
            Rarity::Gem => Some(trade::gem_query(name, item.gem_level, item.quality, item.corrupted, Sort::Cheapest)),
            _ if is_map => Some(trade::map_query(&item.base_type, crate::parse::map_tier(item), Sort::Cheapest)),
            _ => None,
        };
        match q {
            Some(q) => QuickRows::Listings(p.trade.search_listings(&q, Sort::Cheapest)),
            None => QuickRows::None,
        }
    };
    let mut v = quick_view(item, r.as_ref(), div, rows);
    if !ninja_prices {
        v.lines = vec![NO_NINJA_LEAGUE.to_string()];
    }
    // trade busy / locked / failed: the ninja price stays, plus a short note
    let note = match &v.rows {
        QuickRows::Listings(s) => s.note.clone(),
        QuickRows::Bulk(b) => b.note.clone(),
        QuickRows::None => None,
    };
    if let Some(n) = note {
        v.lines.push(trade_note_line(n));
    }
    v
}

/// A trade note as a quick-popup line: "trade: no matches". "trade busy ..." / "trade: network error ..." already
/// say trade, so no "trade: trade: ..." (crash-2).
fn trade_note_line(n: String) -> String {
    if n.to_lowercase().starts_with("trade") {
        n
    } else {
        format!("trade: {n}")
    }
}

/// Rare window start: stat list -> trade::mod_matches -> RareModel::new (category_for, `sort`) -> first search
/// (rare_search). No stat list / no matched rows -> the model with a status line saying so.
pub fn price_rare_start(item: &ParsedItem, p: &mut Pricer, sort: Sort) -> RareModel {
    let category = trade::category_for(item);
    let Some(stats) = p.trade.stat_index() else {
        let mut m = RareModel::new(item, &[], category, sort);
        m.status = "trade stat list not available (offline?)".into();
        return m;
    };
    let mods = trade::mod_matches(item, stats);
    let mut m = RareModel::new(item, &mods, category, sort);
    if m.rows.is_empty() {
        m.status = "no mods matched a trade stat".into();
        return m;
    }
    let set = rare_search(p, &m);
    m.set_listings(set);
    m
}

/// Note of a rare search with no enabled row (no search is sent: it would price any rare of the class).
pub const NO_STATS: &str = "no stats to search";

/// "Search again" / new sort: trade::rare_query(model rows, category, base, model.sort) -> search_listings.
/// No enabled row -> no trade call, note NO_STATS.
pub fn rare_search(p: &mut Pricer, model: &RareModel) -> ListingSet {
    if !model.rows.iter().any(|r| r.enabled) {
        return ListingSet { sort: model.sort, note: Some(NO_STATS.into()), ..Default::default() };
    }
    let q = trade::rare_query(&model.rows, model.category.as_deref(), &model.base_type, model.sort);
    p.trade.search_listings(&q, model.sort)
}

#[cfg(test)]
mod v2_tests {
    use super::*;

    fn res(lines: &[&str], min: Option<f64>, max: Option<f64>) -> PriceResult {
        PriceResult { title: "X".into(), lines: lines.iter().map(|s| s.to_string()).collect(), chaos_min: min, chaos_max: max, ..Default::default() }
    }

    #[test]
    fn quick_view_lines() {
        let it = ParsedItem { rarity: Rarity::Unique, name: "VOICES".into(), base_type: "LARGE CLUSTER JEWEL".into(), ..Default::default() };
        // single price: price line dropped, notes kept
        let v = quick_view(&it, Some(&res(&["606c", "6-link: 9 div"], Some(606.0), Some(606.0))), Some(124.92), QuickRows::None);
        assert_eq!(v.lines, vec!["6-link: 9 div".to_string()]);
        // range: the range line stays
        let v = quick_view(&it, Some(&res(&["5c - 900c", "variant? ..."], Some(5.0), Some(900.0))), Some(124.92), QuickRows::None);
        assert_eq!(v.lines.len(), 2);
        assert_eq!(v.price.map(|p| p.currency), Some(IconId::new("chaos")));
        // message result (no price): all lines
        let v = quick_view(&it, Some(&res(&["map tier not read, no price"], None, None)), None, QuickRows::None);
        assert_eq!((v.price, v.lines.len()), (None, 1));
    }

    // league picker: a league poe.ninja does not track says so instead of "no price for this item"
    #[test]
    fn untracked_league_note() {
        let off: crate::types::FetchFn = Box::new(|_: &str| Err(crate::types::AppError::Network("off".into())));
        let mut p = Pricer { ninja: NinjaCache::new("Standard", off), trade: TradeClient::new("Ruthless Covens") };
        // a plain base: no trade rows either, so no network
        let it = ParsedItem { rarity: Rarity::Normal, base_type: "SIMPLE ROBE".into(), ..Default::default() };
        let v = price_quick_in(&it, &mut p, false);
        assert_eq!((v.price, v.lines), (None, vec![NO_NINJA_LEAGUE.to_string()]));
        let v = price_quick_in(&it, &mut p, true);
        assert_eq!(v.lines, vec!["No poe.ninja price for this item".to_string()]);
    }

    // a Pricer whose network always fails
    fn offline() -> Pricer {
        let off: crate::types::FetchFn = Box::new(|_: &str| Err(crate::types::AppError::Network("off".into())));
        Pricer { ninja: NinjaCache::new("Standard", off), trade: TradeClient::new("Standard") }
    }

    // correctness-4: zero enabled rows (none matched, or all switched off) never sends a search
    #[test]
    fn rare_search_needs_an_enabled_row() {
        let mut p = offline();
        let row = crate::v2types::FilterRow { stat_id: "explicit.a".into(), enabled: false, ..Default::default() };
        for rows in [vec![], vec![row]] {
            let mut m = RareModel { rows, sort: Sort::Newest, searching: true, ..Default::default() };
            let set = rare_search(&mut p, &m);
            assert_eq!((set.note.as_deref(), set.sort, set.total, set.rows.len()), (Some(NO_STATS), Sort::Newest, 0, 0));
            m.set_listings(set);
            assert_eq!(m.status, NO_STATS);
        }
    }

    #[test]
    fn trade_note_prefix_once() {
        assert_eq!(trade_note_line("no matches".into()), "trade: no matches");
        assert_eq!(trade_note_line("trade busy, try again in 9 s".into()), "trade busy, try again in 9 s");
        assert_eq!(trade_note_line("trade: network error (x)".into()), "trade: network error (x)");
    }

    // B49: below 0.5 chaos the big price stays in chaos per ONE item (the UI flips it to "68 per chaos")
    #[test]
    fn big_price_below_one_chaos() {
        let it = ParsedItem { rarity: Rarity::Currency, name: "ORB OF ALCHEMY".into(), ..Default::default() };
        let p = big_price(0.0147, Some(124.92), &it);
        assert_eq!((p.amount, p.currency.as_str()), (0.0147, "chaos"));
        let v = QuickView { price: Some(p), ..Default::default() };
        assert_eq!(v.text_lines(), vec!["68 per chaos".to_string()]);
    }

    #[test]
    fn big_price_edges() {
        let it = ParsedItem::default();
        assert_eq!(big_price(124.92, Some(124.92), &it).currency, IconId::new("divine"), "exactly 1 div");
        assert_eq!(big_price(50.0, Some(0.0), &it).currency, IconId::new("chaos"), "bad rate");
    }
}

//! Timeless jewel trade searches (owner: B3, MEDIUM). recon/jewel/trade/TRADE.md.
//! - Any seed: one stat filter with NO value, `"type":"and"` (name + "Timeless Jewel" type, online, priced).
//! - Seed list: ONE `"type":"count"` group, value min 1, one filter per (conqueror, seed) with min = max = seed.
//!   At most MAX_FILTERS filters per search (40 gave error code 2); extra seeds are left out, not a 2nd search.
//! - Elegant Hubris trade numbers = the in-game seed (the x20 number). Mazcotl = Ahuana on trade.
//! - Calls go through `TradeClient::search_items` (limiters, 429 lock, never retried). Sort cheapest first.

use super::{Conqueror, Jewel, JewelPrice, SeedPrices};
use crate::trade::{parse_listings, url_encode, RawSearch, TradeClient, V2_ROWS};
use crate::v2types::Listing;
use serde_json::{json, Value};

/// Safe stat filters per search, logged out (TRADE.md section 1B).
pub const MAX_FILTERS: usize = 32;
/// Listings fetched for a price answer.
pub const PRICE_ROWS: usize = 10;

/// Online, priced, cheapest first, with one stat group.
fn jewel_query(jewel: Jewel, group: Value) -> Value {
    json!({
        "query": {
            "status": { "option": "online" },
            "name": jewel.name(),
            "type": "Timeless Jewel",
            "stats": [group],
            "filters": { "trade_filters": { "filters": { "sale_type": { "option": "priced" } } } }
        },
        "sort": { "price": "asc" }
    })
}

/// "Cheapest <jewel> with <conqueror>, any seed" query (TRADE.md section 1A).
pub fn any_seed_query(jewel: Jewel, conqueror: Conqueror) -> Value {
    jewel_query(jewel, json!({ "type": "and", "filters": [{ "id": conqueror.trade_stat_id() }] }))
}

/// Query for the first seeds of `seeds` that fit in MAX_FILTERS: one filter per seed for `Some(conqueror)`, else one
/// per (conqueror of the jewel, current + legacy) and seed. Returns (query, number of seeds used).
pub fn seed_query(jewel: Jewel, conqueror: Option<Conqueror>, seeds: &[u32]) -> (Value, usize) {
    let names = conqueror.map_or_else(|| jewel.conquerors(), |c| vec![c]);
    let used = seeds.len().min(MAX_FILTERS / names.len().max(1));
    let filters: Vec<Value> = seeds[..used]
        .iter()
        .flat_map(|&s| names.iter().map(move |c| json!({ "id": c.trade_stat_id(), "value": { "min": s, "max": s } })))
        .collect();
    (jewel_query(jewel, json!({ "type": "count", "value": { "min": 1 }, "filters": filters })), used)
}

/// Browser link: https://www.pathofexile.com/trade/search/<league url-encoded>/<search id>.
pub fn trade_url(league: &str, search_id: &str) -> String {
    format!("https://www.pathofexile.com/trade/search/{}/{}", url_encode(league), url_encode(search_id))
}

/// The jewel's stat as the in-game Trade Market and keystones.json `trade_text` write it, # = the seed:
/// "Commissioned # coins to commemorate Caspiro".
pub fn stat_text(conqueror: Conqueror) -> String {
    conqueror.jewel().seed_sentence().replace("{}", conqueror.name())
}

/// Name for the in-game steps. B74: Ahuana was renamed Mazcotl in 3.30; the market list may show either.
fn step_name(c: Conqueror) -> String {
    match c {
        Conqueror::Ahuana => "Ahuana (newer jewels say Mazcotl)".into(),
        _ => c.name().into(),
    }
}

/// v4.1: what to type into the IN-GAME Trade Market (the app never sends input to the game; the user types it).
/// `seed` None = any seed (keystone: leave the number empty); `conqueror` None = any name (the seed alone decides the
/// notables): the stat is shown with the first current name + one "Any name works" line.
/// B73: the stat names its filter kind as the market shows it: timeless stats are "(explicit)".
pub fn in_game_steps(jewel: Jewel, conqueror: Option<Conqueror>, seed: Option<u32>) -> Vec<String> {
    let mut out = vec!["In-game Trade Market:".to_string(), format!("Item: {} (Timeless Jewel)", jewel.name())];
    let current: Vec<Conqueror> = jewel.conquerors().into_iter().filter(|c| !c.legacy()).collect();
    let Some(name) = conqueror.filter(|c| c.jewel() == jewel).or(current.first().copied()) else { return out };
    let stat = format!("Stat: {} (explicit)", jewel.seed_sentence().replace("{}", &step_name(name)));
    match seed {
        Some(s) => out.push(format!("{stat}, min and max = {s}")),
        None => {
            out.push(stat);
            out.push("Leave the number empty".into());
        }
    }
    if conqueror.is_none() && current.len() > 1 {
        let names: Vec<String> = current.iter().map(|c| step_name(*c)).collect();
        let (last, rest) = names.split_last().expect("len > 1");
        out.push(format!("Any name works: {} or {last}", rest.join(", ")));
    }
    out
}

/// (conqueror, seed) of one mod line: "Commissioned 5760 coins to commemorate Caspiro" (first line of the mod).
fn seed_of_line(line: &str) -> Option<(Conqueror, u32)> {
    let line = line.lines().next()?.trim();
    for c in Conqueror::ALL {
        let (pre, post) = c.jewel().seed_sentence().split_once('#')?;
        let Some(rest) = line.strip_prefix(pre) else { continue };
        let Some((num, name)) = rest.split_once(post.split("{}").next().unwrap_or("")) else { continue };
        if Conqueror::from_name(name) != Some(c) {
            continue;
        }
        let digits: String = num.chars().filter(|ch| !matches!(ch, ',' | '.' | ' ')).collect();
        if let Ok(seed) = digits.parse::<u32>() {
            return Some((c, seed));
        }
    }
    None
}

/// (conqueror, seed) of a fetched trade item (its timeless mod text / description). None = not readable.
/// Takes the whole fetch entry ({"listing","item"}) or its "item".
pub fn seed_of_item(item: &Value) -> Option<(Conqueror, u32)> {
    let item = if item["item"].is_object() { &item["item"] } else { item };
    item["explicitMods"].as_array()?.iter().find_map(|m| seed_of_line(m.as_str().or_else(|| m["description"].as_str())?))
}

/// The price row of one fetch entry (None = no price).
fn listing_of(entry: &Value) -> Option<Listing> {
    parse_listings(&json!({ "result": [entry] })).pop()
}

fn search_url(client: &TradeClient, raw: &RawSearch) -> Option<String> {
    raw.id.as_deref().map(|id| trade_url(&client.league, id))
}

fn wrong_jewel(jewel: Jewel, c: Conqueror) -> String {
    format!("{} is not a {} name", c.name(), jewel.name())
}

/// Cheapest listings for "any seed" + the browser link. One search + one fetch.
pub fn price_any_seed(client: &mut TradeClient, jewel: Jewel, conqueror: Conqueror) -> JewelPrice {
    if conqueror.jewel() != jewel {
        return JewelPrice { note: Some(wrong_jewel(jewel, conqueror)), ..Default::default() };
    }
    let raw = client.search_items(&any_seed_query(jewel, conqueror), PRICE_ROWS);
    JewelPrice { rows: raw.items.iter().filter_map(listing_of).collect(), total: raw.total, url: search_url(client, &raw), note: raw.note }
}

/// Cheapest listing per seed for the seeds that fit in one search (best seeds first in `seeds`) + the link.
pub fn price_seeds(client: &mut TradeClient, jewel: Jewel, conqueror: Option<Conqueror>, seeds: &[u32]) -> SeedPrices {
    if let Some(c) = conqueror.filter(|c| c.jewel() != jewel) {
        return SeedPrices { note: Some(wrong_jewel(jewel, c)), ..Default::default() };
    }
    if seeds.is_empty() {
        return SeedPrices { note: Some("no seeds to search for".into()), ..Default::default() };
    }
    let (query, used) = seed_query(jewel, conqueror, seeds);
    let raw = client.search_items(&query, V2_ROWS);
    let url = search_url(client, &raw);
    seed_prices_of(raw, url, jewel, conqueror, &seeds[..used])
}

/// SeedPrices of one search answer; `used` = the seeds the search asked for.
fn seed_prices_of(raw: RawSearch, url: Option<String>, jewel: Jewel, conqueror: Option<Conqueror>, used: &[u32]) -> SeedPrices {
    SeedPrices {
        cheapest: cheapest_per_seed(&raw.items, jewel, conqueror, used),
        searched: used.len(),
        fetched: raw.items.len(),
        total: raw.total,
        url,
        note: raw.note,
    }
}

/// Entries come cheapest first: keep the first priced one per (seed, conqueror) that the search asked for.
fn cheapest_per_seed(items: &[Value], jewel: Jewel, conqueror: Option<Conqueror>, seeds: &[u32]) -> Vec<(u32, Conqueror, Listing)> {
    let mut out: Vec<(u32, Conqueror, Listing)> = Vec::new();
    for e in items {
        let Some((c, seed)) = seed_of_item(e) else { continue };
        if c.jewel() != jewel || conqueror.is_some_and(|w| w != c) || !seeds.contains(&seed) {
            continue;
        }
        if out.iter().any(|(s, k, _)| *s == seed && *k == c) {
            continue;
        }
        if let Some(l) = listing_of(e) {
            out.push((seed, c, l));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fetch_sample() -> Vec<Value> {
        let v: Value = serde_json::from_str(include_str!("../../samples/jewel/fetch-caspiro-any.json")).unwrap();
        v["result"].as_array().unwrap().clone()
    }

    #[test]
    fn seed_of_entry_and_odd_texts() {
        let res = fetch_sample();
        assert_eq!(seed_of_item(&res[0]), Some((Conqueror::Caspiro, 5760)), "whole fetch entry works too");
        assert_eq!(seed_of_line("Bathed in the blood of 3456 sacrificed in the name of Mazcotl"), Some((Conqueror::Ahuana, 3456)));
        assert_eq!(seed_of_line("Remembrancing 120 songworthy deeds by the line of Medved"), Some((Conqueror::Medved, 120)));
        assert_eq!(seed_of_line("Commissioned 134,460 coins to commemorate Cadiro"), Some((Conqueror::Cadiro, 134460)));
        assert_eq!(seed_of_line("Commissioned coins to commemorate Cadiro"), None);
        assert_eq!(seed_of_line("Commissioned 100 coins to commemorate Kaom"), None, "name of another jewel");
        assert_eq!(seed_of_item(&json!({"explicitMods": ["Commanded leadership over 10500 warriors under Kaom"]})), Some((Conqueror::Kaom, 10500)));
    }

    #[test]
    fn cheapest_per_seed_keeps_first_and_asked_only() {
        let res = fetch_sample();
        // sample seeds: 5760, 134460, 146100, 148400, 8160, 135380, 85660, 71600, 85660 (again), 83480
        let got = cheapest_per_seed(&res, Jewel::ElegantHubris, None, &[85660, 5760, 2000]);
        let seeds: Vec<u32> = got.iter().map(|(s, _, _)| *s).collect();
        assert_eq!(seeds, [5760, 85660]);
        assert!(got.iter().all(|(_, c, _)| *c == Conqueror::Caspiro));
        assert!(cheapest_per_seed(&res, Jewel::ElegantHubris, Some(Conqueror::Cadiro), &[5760]).is_empty());
        assert!(cheapest_per_seed(&res, Jewel::LethalPride, None, &[5760]).is_empty());
    }

    #[test]
    fn seed_prices_counts_fetched_rows() {
        let res = fetch_sample();
        let n = res.len();
        let raw = RawSearch { id: Some("x".into()), total: 50, items: res, note: None };
        let p = seed_prices_of(raw, None, Jewel::ElegantHubris, None, &[5760, 2000]);
        assert_eq!((p.searched, p.fetched, p.total), (2, n, 50), "fetched = listings actually fetched (B63)");
        assert_eq!(p.cheapest.len(), 1);
    }

    /// Live: 1 search + 1 fetch. Run by hand only: cargo test --release --lib v4_live_any_seed -- --ignored
    #[test]
    #[ignore]
    fn v4_live_any_seed() {
        let mut c = TradeClient::new("Standard");
        let p = price_any_seed(&mut c, Jewel::ElegantHubris, Conqueror::Caspiro);
        println!("total {} rows {} url {:?} note {:?} first {:?}", p.total, p.rows.len(), p.url, p.note, p.rows.first());
        assert!(p.note.is_none() && !p.rows.is_empty() && p.url.is_some());
    }

    /// v4.1: in-game Trade Market steps; the stat text is keystones.json `trade_text` for every name.
    #[test]
    fn v41_in_game_steps() {
        for k in crate::jewel::search::keystones() {
            let c = Conqueror::from_name(&k.conqueror).unwrap();
            assert_eq!(stat_text(c), k.trade_text, "{}", k.conqueror);
        }
        assert_eq!(
            in_game_steps(Jewel::ElegantHubris, Some(Conqueror::Caspiro), None),
            [
                "In-game Trade Market:",
                "Item: Elegant Hubris (Timeless Jewel)",
                "Stat: Commissioned # coins to commemorate Caspiro (explicit)",
                "Leave the number empty"
            ]
        );
        assert_eq!(
            in_game_steps(Jewel::ElegantHubris, Some(Conqueror::Caspiro), Some(134460))[2],
            "Stat: Commissioned # coins to commemorate Caspiro (explicit), min and max = 134460"
        );
        let any = in_game_steps(Jewel::LethalPride, None, Some(10500));
        assert_eq!(any[2], "Stat: Commanded leadership over # warriors under Kaom (explicit), min and max = 10500");
        assert_eq!(any[3], "Any name works: Kaom, Rakiata or Akoya", "current names only");
        // a name of another jewel is never written into the stat
        assert!(in_game_steps(Jewel::LethalPride, Some(Conqueror::Caspiro), Some(1))[2].ends_with("under Kaom (explicit), min and max = 1"));
        // B73: every Stat line names the filter kind
        for j in Jewel::ALL {
            for c in j.conquerors().into_iter().map(Some).chain([None]) {
                for seed in [None, Some(7)] {
                    let steps = in_game_steps(j, c, seed);
                    assert!(steps.iter().filter(|s| s.starts_with("Stat:")).all(|s| s.contains(" (explicit)")), "{steps:?}");
                }
            }
        }
        // B74: Ahuana is Mazcotl on newer jewels (3.30 rename): both names in the stat and the any-name line
        let gv = in_game_steps(Jewel::GloriousVanity, Some(Conqueror::Ahuana), Some(3456));
        assert_eq!(gv[2], "Stat: Bathed in the blood of # sacrificed in the name of Ahuana (newer jewels say Mazcotl) (explicit), min and max = 3456");
        let gv = in_game_steps(Jewel::GloriousVanity, None, Some(3456));
        let any = gv.iter().find(|s| s.starts_with("Any name works")).unwrap();
        assert!(any.contains("Ahuana (newer jewels say Mazcotl)"), "{gv:?}");
    }

    #[test]
    fn price_fns_refuse_without_network() {
        let mut c = TradeClient::new("Standard");
        let p = price_any_seed(&mut c, Jewel::LethalPride, Conqueror::Caspiro);
        assert!(p.note.unwrap().contains("not a Lethal Pride name"));
        let s = price_seeds(&mut c, Jewel::ElegantHubris, None, &[]);
        assert_eq!((s.searched, s.note.as_deref()), (0, Some("no seeds to search for")));
    }
}

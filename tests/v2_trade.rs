//! v2 checklist: trade queries, listings, bulk exchange (owner: foundation; trade2 builder makes these pass).
//! No network: samples/api/v2.
mod common;
use common::*;
use poe_pad_pricecheck::*;
use serde_json::{json, Value};

fn v2(name: &str) -> Value {
    api_json(&format!("v2/{name}"))
}

/// JSON equality where numbers compare as f64 (30 == 30.0).
fn same(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Number(x), Value::Number(y)) => x.as_f64() == y.as_f64(),
        (Value::Array(x), Value::Array(y)) => x.len() == y.len() && x.iter().zip(y).all(|(p, q)| same(p, q)),
        (Value::Object(x), Value::Object(y)) => x.len() == y.len() && x.iter().all(|(k, v)| y.get(k).is_some_and(|w| same(v, w))),
        _ => a == b,
    }
}

fn row(id: &str, enabled: bool, min: Option<f64>) -> FilterRow {
    FilterRow { stat_id: id.into(), text: id.into(), enabled, min, value: min, ..Default::default() }
}

#[test]
fn sort_json_both() {
    assert_eq!(trade::sort_json(Sort::Cheapest), json!({"price": "asc"}));
    assert_eq!(trade::sort_json(Sort::Newest), json!({"indexed": "desc"}));
}

#[test]
fn rare_query_matches_the_live_sample() {
    let q = trade::rare_query(&[row("explicit.stat_1589917703", true, Some(30.0))], Some("weapon.wand"), "CALLING WAND", Sort::Newest);
    let want = v2("trade-search-newest-request.json");
    assert!(same(&q, &want), "got {q}\nwant {want}");
}

#[test]
fn rare_query_only_enabled_rows_with_mins() {
    let rows = [row("explicit.stat_1", true, Some(43.0)), row("explicit.stat_2", false, Some(5.0)), row("explicit.stat_3", true, None), row("implicit.stat_4", true, Some(1.3))];
    let q = trade::rare_query(&rows, Some("weapon.wand"), "CALLING WAND", Sort::Cheapest);
    let st = &q["query"]["stats"][0];
    assert_eq!(st["type"], "and");
    let f = st["filters"].as_array().expect("filters");
    assert_eq!(f.len(), 3, "disabled row left out: {q}");
    assert!(same(&f[0], &json!({"id": "explicit.stat_1", "value": {"min": 43}})), "{}", f[0]);
    assert!(same(&f[1], &json!({"id": "explicit.stat_3"})), "no min -> no value: {}", f[1]);
    assert!(same(&f[2]["value"]["min"], &json!(1.3)));
    assert!(!q.to_string().contains("explicit.stat_2"));
    assert_eq!(q["query"]["filters"]["type_filters"]["filters"]["category"]["option"], "weapon.wand");
    assert_eq!(q["query"]["filters"]["type_filters"]["filters"]["rarity"]["option"], "rare");
    assert_eq!(q["query"]["filters"]["trade_filters"]["filters"]["sale_type"]["option"], "priced");
    assert_eq!(q["query"]["status"]["option"], "online");
    assert_eq!(q["sort"], json!({"price": "asc"}));

    // unknown category: the base type, title-cased (trade names are case-sensitive)
    let q = trade::rare_query(&rows, None, "TWO-STONE RING", Sort::Newest);
    assert_eq!(q["query"]["type"], "Two-Stone Ring");
    assert!(q["query"]["filters"]["type_filters"]["filters"].get("category").is_none());
    assert_eq!(q["sort"], json!({"indexed": "desc"}));

    // everything switched off: still a valid body
    let off = [row("explicit.stat_1", false, Some(1.0))];
    let q = trade::rare_query(&off, Some("weapon.wand"), "CALLING WAND", Sort::Cheapest);
    assert_eq!(q["query"]["stats"][0]["filters"], json!([]));
}

#[test]
fn unique_gem_map_query_shapes() {
    let q = trade::unique_query("TABULA RASA", "SIMPLE ROBE", Sort::Cheapest);
    assert_eq!(q["query"]["name"], "Tabula Rasa");
    assert_eq!(q["query"]["type"], "Simple Robe");
    assert_eq!(q["query"]["filters"]["type_filters"]["filters"]["rarity"]["option"], "unique");
    assert_eq!(q["query"]["status"]["option"], "online");
    assert_eq!(q["query"]["filters"]["trade_filters"]["filters"]["sale_type"]["option"], "priced");
    assert_eq!(q["sort"], json!({"price": "asc"}));

    let q = trade::gem_query("VAAL GRACE", Some(20), Some(20), false, Sort::Newest);
    assert_eq!(q["query"]["type"], "Vaal Grace");
    let misc = &q["query"]["filters"]["misc_filters"]["filters"];
    assert!(same(&misc["gem_level"]["min"], &json!(20)), "{q}");
    assert!(same(&misc["quality"]["min"], &json!(20)), "{q}");
    assert_eq!(misc["corrupted"]["option"], "false");
    assert_eq!(q["sort"], json!({"indexed": "desc"}));
    let q = trade::gem_query("ARC", None, None, true, Sort::Cheapest);
    let misc = &q["query"]["filters"]["misc_filters"]["filters"];
    assert!(misc.get("gem_level").is_none() && misc.get("quality").is_none(), "{q}");
    assert_eq!(misc["corrupted"]["option"], "true");

    let q = trade::map_query("CEMETERY MAP", Some(16), Sort::Cheapest);
    assert_eq!(q["query"]["type"], "Cemetery Map");
    let tier = &q["query"]["filters"]["map_filters"]["filters"]["map_tier"];
    assert!(same(tier, &json!({"min": 16, "max": 16})), "{q}");
    let q = trade::map_query("CEMETERY MAP", None, Sort::Cheapest);
    assert!(q["query"]["filters"]["map_filters"]["filters"].get("map_tier").is_none(), "{q}");
    assert_eq!(q["query"]["type"], "Cemetery Map");
}

#[test]
fn indexed_both_forms() {
    assert_eq!(trade::parse_indexed("2026-11-16T10:15:29Z"), Some(1_794_824_129));
    assert_eq!(trade::parse_indexed("2026-11-16T10:13:38+00:00"), Some(1_794_824_018));
    assert_eq!(trade::parse_indexed("2026-11-16T11:13:38+01:00"), Some(1_794_824_018), "offset");
    assert_eq!(trade::parse_indexed("2026-11-16T10:15:29.250Z"), Some(1_794_824_129), "fraction dropped");
    assert_eq!(trade::parse_indexed("1970-01-01T00:00:00Z"), Some(0));
    assert_eq!(trade::parse_indexed(""), None);
    assert_eq!(trade::parse_indexed("yesterday"), None);
    assert_eq!(trade::parse_indexed("2026-13-40T10:15:29Z"), None);
}

#[test]
fn listings_from_fetch_sample() {
    let rows = trade::parse_listings(&v2("trade-fetch-newest.json"));
    assert_eq!(rows.len(), 10);
    assert_eq!((rows[0].price_amount, rows[0].price_currency.as_str()), (40.0, "chaos"));
    assert_eq!(rows[0].indexed, Some(1_794_824_129));
    assert_eq!(rows[0].item_level, Some(76));
    assert_eq!((rows[7].price_amount, rows[7].price_currency.as_str()), (1.0, "divine"));
    assert_eq!((rows[8].price_amount, rows[8].price_currency.as_str()), (5.0, "chaos"), "~b/o counts too");
    assert_eq!(rows[9].indexed, Some(1_794_823_516));
    assert!(rows.windows(2).all(|w| w[0].indexed >= w[1].indexed), "order kept (newest first)");
    let dump = format!("{rows:?}");
    assert!(!dump.contains("Seller") && !dump.contains("whisper"), "no seller data: {dump}");
}

#[test]
fn listings_skip_null_and_unpriced() {
    let one = json!({"listing": {"indexed": "2026-11-16T10:15:29Z", "price": {"type": "~price", "amount": 3, "currency": "alch"}}, "item": {"stackSize": 7}});
    let j = json!({"result": [null, {"listing": {"indexed": "2026-11-16T10:15:29Z"}, "item": {}}, one]});
    let rows = trade::parse_listings(&j);
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert_eq!((rows[0].price_amount, rows[0].price_currency.as_str(), rows[0].stack_size), (3.0, "alch", Some(7)));
    assert!(trade::parse_listings(&Value::Null).is_empty());
}

#[test]
fn exchange_query_matches_the_live_sample() {
    let q = trade::exchange_query("divine", "chaos");
    let want = v2("trade-exchange-divine-for-chaos-request.json");
    assert!(same(&q, &want), "got {q}\nwant {want}");
}

#[test]
fn exchange_drops_bait_and_adds_market_row() {
    let set = trade::parse_exchange(&v2("trade-exchange-divine-for-chaos.json"), "divine", "chaos", Some(124.92));
    assert_eq!((set.want.as_str(), set.have.as_str(), set.total), ("divine", "chaos", 8));
    assert_eq!(set.dropped, 2, "the two 1:1 rows are bait");
    let rates: Vec<f64> = set.rows.iter().map(|o| o.rate).collect();
    assert_eq!(rates, vec![124.92, 135.0, 145.0, 148.0, 173.0, 175.0, 600.0]);
    assert!(set.rows[0].market && set.rows.iter().skip(1).all(|o| !o.market), "marker row where its rate fits");
    assert_eq!(set.rows[1].stock, 6);
    assert_eq!(set.rows[1].indexed, trade::parse_indexed("2026-11-16T10:12:09+00:00"));
    assert!(set.rows[1].indexed.is_some());

    // no poe.ninja rate: nothing dropped, no marker, cheapest first
    let raw = trade::parse_exchange(&v2("trade-exchange-divine-for-chaos.json"), "divine", "chaos", None);
    assert_eq!((raw.rows.len(), raw.dropped), (8, 0));
    assert_eq!(raw.rows[0].rate, 1.0);
    assert!(raw.rows.iter().all(|o| !o.market));
    assert!(!format!("{raw:?}").contains("Seller"), "no seller data");
}

#[test]
fn exchange_rate_and_odd_listings() {
    let offer = |pay: &str, pay_n: f64, get_n: f64, stock: u32| json!({"exchange": {"currency": pay, "amount": pay_n}, "item": {"currency": "alch", "amount": get_n, "stock": stock}});
    let j = json!({"total": 4, "result": {
        "a": {"listing": {"indexed": "2026-11-16T10:13:38+00:00", "offers": [offer("chaos", 3.0, 10.0, 50)]}},
        "b": {"listing": {"indexed": "2026-11-16T10:13:38+00:00", "offers": [offer("divine", 1.0, 400.0, 400)]}},
        "c": {"listing": {"indexed": "2026-11-16T10:13:38+00:00", "offers": [offer("chaos", 1.0, 1.0, 5), offer("chaos", 2.0, 1.0, 5)]}},
        "d": null
    }});
    let set = trade::parse_exchange(&j, "alch", "chaos", None);
    assert_eq!(set.rows.len(), 1, "other pay currency and multi-offer listings left out: {set:?}");
    assert!((set.rows[0].rate - 0.3).abs() < 1e-9, "rate = pay / get");
    assert_eq!(set.rows[0].stock, 50);
}

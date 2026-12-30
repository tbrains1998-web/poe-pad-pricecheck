//! Checklist 5 + 6: stat matching, query JSON, rate limits, listing summary (owner: foundation;
//! trade builder makes these pass). No network.
mod common;
use common::*;
use poe_pad_pricecheck::trade::{RateLimiter, RateRule};
use poe_pad_pricecheck::*;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

fn idx() -> &'static stats::StatIndex {
    static I: OnceLock<stats::StatIndex> = OnceLock::new();
    I.get_or_init(|| stats::StatIndex::from_json(&api("trade-data-stats.json")).expect("stats json"))
}

fn id_of(line: &str, group: &str, local: bool) -> Option<String> {
    idx().match_line(line, group, local).map(|m| m.id)
}

// ---------- stats ----------

#[test]
fn minion_damage_explicit_and_implicit() {
    let m = idx().match_line("MINIONS DEAL 38% INCREASED DAMAGE", "explicit", true).expect("no match");
    assert_eq!(m.id, "explicit.stat_1589917703");
    assert_eq!(m.values, vec![38.0]);
    assert_eq!(id_of("Minions deal 13% increased Damage", "implicit", true).as_deref(), Some("implicit.stat_1589917703"));
}

#[test]
fn physical_damage_on_weapon_has_no_local_variant() {
    assert_eq!(id_of("48% INCREASED PHYSICAL DAMAGE", "explicit", true).as_deref(), Some("explicit.stat_1509134228"));
}

#[test]
fn attack_speed_local_vs_global() {
    assert_eq!(id_of("12% increased Attack Speed", "explicit", true).as_deref(), Some("explicit.stat_210067635"));
    assert_eq!(id_of("12% increased Attack Speed", "explicit", false).as_deref(), Some("explicit.stat_681332047"));
}

#[test]
fn plus_sign_and_two_numbers() {
    let m = idx().match_line("+32 TO MAXIMUM MANA", "explicit", true).expect("mana");
    assert_eq!(m.id, "explicit.stat_1050105434");
    assert_eq!(m.values, vec![32.0]);
    let m = idx().match_line("ADDS 10 TO 20 PHYSICAL DAMAGE", "explicit", true).expect("adds phys");
    assert_eq!(m.id, "explicit.stat_1940865751");
    assert_eq!(m.values, vec![10.0, 20.0]);
    assert_eq!(id_of("Adds 10 to 20 Physical Damage", "explicit", false).as_deref(), Some("explicit.stat_960081730"));
}

#[test]
fn garbage_line_has_no_stat() {
    assert!(idx().match_line("XQZ BLORP 12", "explicit", false).is_none());
    assert!(idx().match_line("", "explicit", false).is_none());
}

// ---------- query ----------

fn morbid_weaver() -> ParsedItem {
    ParsedItem {
        rarity: Rarity::Rare,
        name: "MORBID WEAVER".into(),
        base_type: "CALLING WAND".into(),
        item_class: Some("WAND".into()),
        quality: Some(5),
        implicits: vec!["MINIONS DEAL 13% INCREASED DAMAGE".into()],
        explicits: vec![
            "48% INCREASED PHYSICAL DAMAGE".into(),
            "GAIN 7 MANA PER ENEMY KILLED".into(),
            "MINIONS DEAL 38% INCREASED DAMAGE".into(),
            "MINIONS HAVE 6% INCREASED ATTACK AND CAST SPEED".into(),
        ],
        ..Default::default()
    }
}

#[test]
fn category_of_wand() {
    assert_eq!(trade::category_for(&morbid_weaver()), Some("weapon.wand"));
}

fn stat_filter<'a>(q: &'a Value, id: &str) -> &'a Value {
    q["query"]["stats"][0]["filters"]
        .as_array()
        .unwrap_or_else(|| panic!("no stats[0].filters in {q}"))
        .iter()
        .find(|f| f["id"] == id)
        .unwrap_or_else(|| panic!("{id} missing in {q}"))
}

#[test]
fn query_shape_for_rare_wand() {
    let q = trade::build_query(&morbid_weaver(), idx());
    assert_eq!(q["query"]["status"]["option"], "online", "{q}");
    assert_eq!(q["query"]["filters"]["type_filters"]["filters"]["rarity"]["option"], "rare");
    assert_eq!(q["query"]["filters"]["type_filters"]["filters"]["category"]["option"], "weapon.wand");
    assert_eq!(q["query"]["filters"]["trade_filters"]["filters"]["sale_type"]["option"], "priced");
    assert_eq!(q["sort"]["price"], "asc");
    assert_eq!(q["query"]["stats"][0]["type"], "and");
    for (id, v) in [("explicit.stat_1589917703", 38.0), ("explicit.stat_1509134228", 48.0)] {
        let min = stat_filter(&q, id)["value"]["min"].as_f64().unwrap_or_else(|| panic!("{id} has no min"));
        assert!(min >= 0.8 * v && min <= v, "{id} min {min} should be ~85% of {v}");
    }
    for f in q["query"]["stats"][0]["filters"].as_array().unwrap() {
        let id = f["id"].as_str().unwrap_or("");
        assert!(id.contains(".stat_") || id.starts_with("pseudo."), "bad id {f}");
    }
}

// ---------- rate limits ----------

fn rr(m: u32, p: u32, l: u32) -> RateRule {
    RateRule { max_hits: m, period_s: p, lockout_s: l }
}

const SEARCH_RULES: &str = "5:10:60,15:60:300,30:300:1800,600:21600:3600";
const S: fn(u64) -> Duration = Duration::from_secs;

#[test]
fn parse_rule_header() {
    assert_eq!(trade::parse_rules("5:10:60,15:60:300"), vec![rr(5, 10, 60), rr(15, 60, 300)]);
    assert_eq!(trade::parse_rules("1:10:0,1:60:0").len(), 2);
    assert_eq!(trade::parse_rules("junk,5:10:60"), vec![rr(5, 10, 60)]);
    assert!(trade::parse_rules("").is_empty());
}

#[test]
fn fresh_limiter_allows() {
    assert!(RateLimiter::new().can_search(Instant::now()).is_ok());
}

#[test]
fn state_at_limit_blocks_until_window_passes() {
    let t = Instant::now();
    let mut l = RateLimiter::new();
    l.update(SEARCH_RULES, "1:10:0,1:60:0,1:300:0,1:21600:0", t);
    assert!(l.can_search(t).is_ok());
    l.update(SEARCH_RULES, "5:10:0,5:60:0,5:300:0,5:21600:0", t);
    let wait = l.can_search(t).expect_err("6th search in 10 s must be refused");
    assert!(wait <= S(10), "wait {wait:?}");
    assert!(l.can_search(t + S(11)).is_ok());
}

#[test]
fn active_lockout_in_state() {
    let t = Instant::now();
    let mut l = RateLimiter::new();
    l.update(SEARCH_RULES, "6:10:60,6:60:0,6:300:0,6:21600:0", t);
    let wait = l.can_search(t).expect_err("locked");
    assert!(wait > S(50) && wait <= S(60), "wait {wait:?}");
    assert!(l.can_search(t + S(61)).is_ok());
}

#[test]
fn http_429_locks_until_retry_after() {
    let t = Instant::now();
    let mut l = RateLimiter::new();
    l.on_429(Some(120), t);
    assert!(l.can_search(t + S(119)).is_err());
    assert!(l.can_search(t + S(121)).is_ok());
}

#[test]
fn http_429_without_retry_after_uses_largest_lockout() {
    let t = Instant::now();
    let mut l = RateLimiter::new();
    l.update("5:10:60,15:60:300", "1:10:0,1:60:0", t);
    l.on_429(None, t);
    assert!(l.can_search(t + S(299)).is_err());
    assert!(l.can_search(t + S(301)).is_ok());
}

#[test]
fn own_hits_count_without_headers() {
    let t = Instant::now();
    let mut l = RateLimiter::new();
    l.update(SEARCH_RULES, "0:10:0,0:60:0,0:300:0,0:21600:0", t);
    for _ in 0..5 {
        l.record_hit(t + S(1));
    }
    assert!(l.can_search(t + S(1)).is_err(), "5 own hits in 10 s");
    assert!(l.can_search(t + S(12)).is_ok());
}

#[test]
fn state_replaces_own_hits_no_double_count() {
    let t = Instant::now();
    let mut l = RateLimiter::new();
    for _ in 0..4 {
        l.record_hit(t);
    }
    // the server's state already includes those 4 hits
    l.update(SEARCH_RULES, "4:10:0,4:60:0,4:300:0,4:21600:0", t);
    assert!(l.can_search(t).is_ok(), "4 of 5 used: one more is fine");
}

// ---------- listing summary (popup text) ----------

fn rates() -> HashMap<String, f64> {
    HashMap::from([("chaos".to_string(), 1.0), ("alch".to_string(), 1.0), ("divine".to_string(), 104.0)])
}

#[test]
fn summary_of_fetch_sample() {
    let r = trade::summarize_listings(&api_json("trade-fetch-response.json"), 1040, &rates());
    assert_eq!(r.source, PriceSource::Trade);
    assert_eq!(r.chaos_min, Some(1.0));
    assert_eq!(r.chaos_max, Some(1.0));
    let text = format!("{} {}", r.title, r.lines.join(" "));
    assert!(text.contains("1040"), "total listed should be shown: {text}");
    assert!(!text.contains("SellerAccount") && !text.contains("SellerChar"), "no seller names: {text}");
}

#[test]
fn summary_no_matches() {
    let r = trade::summarize_listings(&json!({"result": []}), 0, &rates());
    assert!(r.lines.join(" ").to_lowercase().contains("no matches"), "{:?}", r.lines);
    assert_eq!(r.chaos_min, None);
}

#[test]
fn summary_skips_unknown_currency() {
    let l = |amount: f64, cur: &str| json!({"id": cur, "listing": {"price": {"type": "~price", "amount": amount, "currency": cur}}, "item": {"name": "", "typeLine": "Calling Wand"}});
    let j = json!({"result": [l(5.0, "mystery"), l(2.0, "chaos")]});
    let r = trade::summarize_listings(&j, 2, &rates());
    assert_eq!((r.chaos_min, r.chaos_max), (Some(2.0), Some(2.0)));
}

// ---------- live smoke test (network; run by hand: cargo test -- --ignored) ----------

#[test]
#[ignore]
fn live_league_and_ninja() {
    let lg = league::current_league(&http::get, None, None);
    assert_ne!(lg, "Standard");
    let mut c = ninja::NinjaCache::new(&lg, Box::new(http::get));
    let r = c.price_item(&item(Rarity::Currency, "DIVINE ORB", "DIVINE ORB")).expect("divine price");
    assert!(r.chaos_min.unwrap_or(0.0) > 1.0);
}

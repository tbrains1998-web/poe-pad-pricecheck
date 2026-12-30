//! Checklist 4: poe.ninja lookups on saved samples + league detection (owner: foundation;
//! ninja builder makes these pass). No network: fetch is served from samples/api.
mod common;
use common::*;
use poe_pad_pricecheck::*;

fn cache() -> (ninja::NinjaCache, std::sync::Arc<std::sync::Mutex<Vec<String>>>) {
    let (f, log) = sample_fetch();
    (ninja::NinjaCache::new("Covens", f), log)
}

fn price(c: &mut ninja::NinjaCache, it: &ParsedItem) -> PriceResult {
    c.price_item(it).unwrap_or_else(|| panic!("no price for {:?}", it.name))
}

fn approx(got: Option<f64>, want: f64, what: &str) {
    let g = got.unwrap_or_else(|| panic!("{what}: no value"));
    assert!((g - want).abs() < 0.01, "{what}: got {g}, want {want}");
}

#[test]
fn unique_by_links() {
    let (mut c, _) = cache();
    let mut it = item(Rarity::Unique, "THE COVENANT", "SPIDERSILK ROBE");
    it.links = Some(6);
    let r = price(&mut c, &it);
    approx(r.chaos_min, 1006.0, "6L");
    assert_eq!(r.source, PriceSource::Ninja);
    it.links = None;
    let r = price(&mut c, &it);
    approx(r.chaos_min, 606.0, "unlinked");
    assert!(!r.low_confidence, "64 listings is not low confidence");
}

#[test]
fn unique_category_fetched_once() {
    let (mut c, log) = cache();
    let it = item(Rarity::Unique, "THE COVENANT", "SPIDERSILK ROBE");
    price(&mut c, &it);
    price(&mut c, &it);
    let n = log.lock().unwrap().iter().filter(|u| u.contains("type=UniqueArmour")).count();
    assert_eq!(n, 1, "UniqueArmour must be fetched once and cached: {:?}", log.lock().unwrap());
}

#[test]
fn unique_unknown_variant_gives_range() {
    let (mut c, _) = cache();
    // Endurance 2060c / Frenzy 1212c; the variant cannot be read from the screen here
    let r = price(&mut c, &item(Rarity::Unique, "RALAKESH'S IMPATIENCE", "RIVETED BOOTS"));
    approx(r.chaos_min, 1212.0, "min");
    approx(r.chaos_max, 2060.0, "max");
    assert!(r.lines.join(" ").to_lowercase().contains("variant"), "{:?}", r.lines);
}

#[test]
fn unique_right_quote_matches() {
    let (mut c, _) = cache();
    let r = c.price_item(&item(Rarity::Unique, "RALAKESH\u{2019}S IMPATIENCE", "RIVETED BOOTS"));
    assert!(r.is_some(), "U+2019 apostrophe must match ASCII '");
}

#[test]
fn thin_data_is_low_confidence() {
    let (mut c, _) = cache();
    let mut it = item(Rarity::Unique, "FOULBORN BELLY OF THE BEAST", "FULL WYRMSCALE");
    it.links = Some(6);
    let r = price(&mut c, &it);
    approx(r.chaos_min, 6060.0, "6L belly");
    assert!(r.low_confidence, "1 listing");
    assert!(r.lines.join(" ").to_lowercase().contains("low confidence"), "{:?}", r.lines);
}

#[test]
fn currency_stash_overview_first() {
    let (mut c, _) = cache();
    // manager decision (round 2): exchange is the real bulk market (alch 68 per chaos); stash "1c" lines are
    // a listing floor. Exchange first for currency items too: annul 5.69c (stash said 2.8c).
    let r = price(&mut c, &item(Rarity::Currency, "ORB OF ANNULMENT", "ORB OF ANNULMENT"));
    approx(r.chaos_min, 5.69, "annul");
}

#[test]
fn currency_exchange_fallback() {
    let (mut c, _) = cache();
    // not in the stash currency sample, only in exchange Currency
    let r = price(&mut c, &item(Rarity::Currency, "FRACTURING ORB", "FRACTURING ORB"));
    approx(r.chaos_min, 364.6, "fracturing orb");
}

#[test]
fn gem_by_level_quality_corrupted() {
    let (mut c, _) = cache();
    let mut g = item(Rarity::Gem, "EYE OF WINTER OF TRANSIENCE", "EYE OF WINTER OF TRANSIENCE");
    g.gem_level = Some(20);
    g.quality = Some(20);
    g.corrupted = true;
    approx(price(&mut c, &g).chaos_min, 20399.0, "20/20c");

    let mut g = item(Rarity::Gem, "GREATER ANCESTRAL CALL SUPPORT", "GREATER ANCESTRAL CALL SUPPORT");
    g.gem_level = Some(1);
    g.quality = Some(20);
    approx(price(&mut c, &g).chaos_min, 12120.0, "1/20");
    g.quality = None;
    approx(price(&mut c, &g).chaos_min, 7272.0, "1 no quality");
}

#[test]
fn divination_card() {
    let (mut c, _) = cache();
    let r = price(&mut c, &item(Rarity::DivinationCard, "A CHILLING WIND", "A CHILLING WIND"));
    approx(r.chaos_min, 3.46, "card");
}

#[test]
fn unknown_item_is_none() {
    let (mut c, _) = cache();
    assert!(c.price_item(&item(Rarity::Unique, "NOT A REAL ITEM", "NOTHING")).is_none());
    // Scarab category is empty today ({"lines":[]}) -> no price, no panic
    assert!(c.price_item(&item(Rarity::Currency, "WINGED AMBUSH SCARAB", "WINGED AMBUSH SCARAB")).is_none());
}

#[test]
fn chaos_rates_for_trade_currency_ids() {
    let (mut c, _) = cache();
    let r = c.chaos_rates();
    assert_eq!(r.get("chaos"), Some(&1.0));
    approx(r.get("alch").copied(), 0.01472, "alch"); // exchange rate (decision round 2)
    approx(r.get("divine").copied(), 124.92, "divine"); // manager decision B11: exchange core rate
    approx(c.divine_chaos(), 124.92, "divine_chaos");
}

// ---------- league ----------

#[test]
fn league_from_ggg_list() {
    assert_eq!(league::league_from_ggg(&api("api-leagues.json")).as_deref(), Some("Covens"));
}

#[test]
fn league_from_ninja_list() {
    assert_eq!(league::league_from_ninja(&api("ninja-leagues.json")).as_deref(), Some("Covens"));
}

#[test]
fn current_league_auto() {
    let (f, _) = sample_fetch();
    assert_eq!(league::current_league(&*f, None, Some("Old")), "Covens");
}

#[test]
fn current_league_ninja_fallback() {
    let (f, _) = sample_fetch();
    let no_ggg = move |u: &str| if u == league::GGG_LEAGUES_URL { Err(AppError::Network("down".into())) } else { f(u) };
    assert_eq!(league::current_league(&no_ggg, None, None), "Covens");
}

#[test]
fn current_league_override_and_offline() {
    let (f, log) = sample_fetch();
    assert_eq!(league::current_league(&*f, Some("Hardcore Covens"), None), "Hardcore Covens");
    assert!(log.lock().unwrap().is_empty(), "override must not fetch");
    let offline = |_: &str| -> Result<String> { Err(AppError::Network("offline".into())) };
    assert_eq!(league::current_league(&offline, None, Some("Old")), "Old");
    assert_eq!(league::current_league(&offline, None, None), "Standard");
}

//! Checklist 6: routing + price text (owner: foundation). pricing.rs is finished foundation code.
mod common;
use common::*;
use poe_pad_pricecheck::pricing::{format_chaos, route, Route};
use poe_pad_pricecheck::*;

#[test]
fn rare_goes_to_trade_others_to_ninja() {
    assert_eq!(route(&item(Rarity::Rare, "MORBID WEAVER", "CALLING WAND")), Route::Trade);
    for r in [Rarity::Unique, Rarity::Gem, Rarity::Currency, Rarity::DivinationCard, Rarity::Normal, Rarity::Magic, Rarity::Unknown] {
        assert_eq!(route(&item(r, "X", "X")), Route::Ninja, "{r:?}");
    }
    assert!(matches!(route(&item(Rarity::Rare, "", "")), Route::Unpriceable(_)));
}

#[test]
fn unique_priced_through_ninja() {
    let (f, _) = sample_fetch();
    let mut p = pricing::Pricer { ninja: ninja::NinjaCache::new("Covens", f), trade: trade::TradeClient::new("Covens") };
    let r = pricing::price(&item(Rarity::Unique, "THE COVENANT", "SPIDERSILK ROBE"), &mut p);
    assert_eq!(r.source, PriceSource::Ninja);
    assert_eq!(r.chaos_min, Some(606.0));
}

#[test]
fn chaos_text() {
    assert_eq!(format_chaos(2.8, Some(104.0)), "2.8c");
    assert_eq!(format_chaos(1.0, Some(104.0)), "1c");
    assert_eq!(format_chaos(606.0, None), "606c");
    assert_eq!(format_chaos(0.25, Some(104.0)), "0.25c");
    assert_eq!(format_chaos(1006.0, Some(104.0)), "9.7 div");
    assert_eq!(format_chaos(104.0, Some(104.0)), "1.0 div");
}

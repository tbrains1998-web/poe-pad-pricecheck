//! v2 checklist: quick popup content + time text (owner: foundation; quickprice + render builders make these
//! pass). No network: poe.ninja from samples/api, trade rows from samples/api/v2.
mod common;
use common::*;
use poe_pad_pricecheck::ui::draw::time_ago;
use poe_pad_pricecheck::*;

const DIV: f64 = 124.92;

#[test]
fn time_ago_text() {
    let now = 1_794_824_129;
    assert_eq!(time_ago(now - 30, now), "now");
    assert_eq!(time_ago(now - 59, now), "now");
    assert_eq!(time_ago(now - 60, now), "1 min ago");
    assert_eq!(time_ago(now - 300, now), "5 min ago");
    assert_eq!(time_ago(now - 3599, now), "59 min ago");
    assert_eq!(time_ago(now - 7200, now), "2 h ago");
    assert_eq!(time_ago(now - 3 * 86400, now), "3 d ago");
    assert_eq!(time_ago(now + 100, now), "now", "clock skew: future is now");
}

#[test]
fn big_price_chaos_or_divine() {
    let cov = item(Rarity::Unique, "THE COVENANT", "SPIDERSILK ROBE");
    let p = pricing::big_price(606.0, Some(DIV), &cov);
    assert_eq!(p.currency, IconId::new("divine"));
    assert!((p.amount - 606.0 / DIV).abs() < 1e-9);
    let p = pricing::big_price(40.0, Some(DIV), &cov);
    assert_eq!((p.amount, p.currency), (40.0, IconId::new("chaos")));
    let p = pricing::big_price(606.0, None, &cov);
    assert_eq!(p.currency, IconId::new("chaos"), "no divine rate: chaos");
    let div = item(Rarity::Currency, "DIVINE ORB", "DIVINE ORB");
    let p = pricing::big_price(130.0, Some(DIV), &div);
    assert_eq!((p.amount, p.currency), (130.0, IconId::new("chaos")), "B22: Divine Orb itself in chaos");
}

#[test]
fn quick_view_for_a_currency() {
    let (f, _) = sample_fetch();
    let mut n = ninja::NinjaCache::new("Covens", f);
    let div = item(Rarity::Currency, "DIVINE ORB", "DIVINE ORB");
    let r = n.price_item(&div).expect("ninja price for Divine Orb");
    let chaos = r.chaos_min.expect("a price");
    let bulk = trade::parse_exchange(&api_json("v2/trade-exchange-divine-for-chaos.json"), "divine", "chaos", Some(DIV));
    let v = pricing::quick_view(&div, Some(&r), Some(DIV), QuickRows::Bulk(bulk.clone()));
    assert_eq!(norm(&v.title), norm("DIVINE ORB"));
    assert_eq!(v.rarity, Rarity::Currency);
    let p = v.price.clone().expect("big price");
    assert_eq!(p.currency, IconId::new("chaos"));
    assert!((p.amount - chaos).abs() < 1e-9);
    assert_eq!(v.rows, QuickRows::Bulk(bulk));
    assert!(!v.lines.iter().any(|l| l.contains("Seller")));
}

#[test]
fn quick_view_for_a_unique() {
    let (f, _) = sample_fetch();
    let mut n = ninja::NinjaCache::new("Covens", f);
    let cov = item(Rarity::Unique, "THE COVENANT", "SPIDERSILK ROBE");
    let r = n.price_item(&cov).expect("ninja price for The Covenant");
    assert_eq!(r.chaos_min, Some(606.0));
    let list = ListingSet { total: 822, rows: trade::parse_listings(&api_json("v2/trade-fetch-newest.json")), sort: Sort::Cheapest, note: None };
    let v = pricing::quick_view(&cov, Some(&r), Some(DIV), QuickRows::Listings(list.clone()));
    assert_eq!(norm(&v.title), norm("THE COVENANT"));
    assert_eq!(v.rarity, Rarity::Unique);
    let p = v.price.clone().expect("big price");
    assert_eq!(p.currency, IconId::new("divine"));
    assert!((p.amount - 606.0 / DIV).abs() < 1e-6, "{p:?}");
    assert_eq!(v.rows, QuickRows::Listings(list));
}

#[test]
fn quick_view_without_price() {
    let it = item(Rarity::Unique, "NOT A UNIQUE", "SIMPLE ROBE");
    let v = pricing::quick_view(&it, None, Some(DIV), QuickRows::None);
    assert_eq!(norm(&v.title), norm("NOT A UNIQUE"));
    assert_eq!(v.price, None);
    assert!(!v.lines.is_empty(), "says there is no price");
    // name missing: the base is the title
    let base = item(Rarity::Normal, "", "SIMPLE ROBE");
    assert_eq!(norm(&pricing::quick_view(&base, None, None, QuickRows::None).title), norm("SIMPLE ROBE"));
}

/// Finished helpers in v2types (pass now; guard the fallback text path).
#[test]
fn fallback_text_lines() {
    let v = QuickView {
        title: "X".into(),
        price: Some(Price { amount: 4.85, currency: IconId::new("divine") }),
        lines: vec!["low confidence".into()],
        rows: QuickRows::Listings(ListingSet { total: 9, rows: vec![Listing { price_amount: 40.0, price_currency: "chaos".into(), ..Default::default() }], ..Default::default() }),
        ..Default::default()
    };
    assert_eq!(v.text_lines(), vec!["4.85 divine".to_string(), "low confidence".into(), "Cheapest: 40 chaos (9 listed)".into()]);
    let m = RareModel { title: "DOOM".into(), status: "trade busy, try again in 5 s".into(), ..Default::default() };
    let q = QuickView::from_rare(&m);
    assert_eq!((q.title.as_str(), q.rarity, q.lines.len()), ("DOOM", Rarity::Rare, 1));
    assert_eq!(Sort::from_name(Sort::Newest.name()), Some(Sort::Newest));
    assert_eq!(Sort::Cheapest.toggled(), Sort::Newest);
    for c in 0..6 {
        assert_eq!(NavEvent::from_code(c).map(NavEvent::code), Some(c));
    }
    assert_eq!(NavEvent::from_code(6), None);
}

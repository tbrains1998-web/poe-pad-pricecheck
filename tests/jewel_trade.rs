//! v4 checklist: timeless jewel trade queries (owner: foundation; B3 makes these pass).
//! Samples: samples/jewel/ = live requests/answers from recon/jewel/trade (TRADE.md), seller fields removed. No network.
mod common;
use common::*;
use poe_pad_pricecheck::jewel::trade_jewel::{any_seed_query, seed_of_item, seed_query, trade_url, MAX_FILTERS};
use poe_pad_pricecheck::jewel::*;
use serde_json::Value;

fn sample(name: &str) -> Value {
    serde_json::from_str(&std::fs::read_to_string(samples().join("jewel").join(name)).unwrap_or_else(|e| panic!("{name}: {e}"))).unwrap()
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

/// Filter order inside a stat group does not matter to the trade site: sort them (id, min) before comparing.
fn sorted_filters(q: &Value) -> Value {
    let mut q = q.clone();
    if let Some(groups) = q["query"]["stats"].as_array_mut() {
        for g in groups {
            if let Some(f) = g["filters"].as_array_mut() {
                f.sort_by_key(|x| (x["id"].as_str().unwrap_or("").to_string(), x["value"]["min"].as_f64().unwrap_or(-1.0) as i64));
            }
        }
    }
    q
}

fn assert_same_query(got: &Value, want: &Value) {
    let (g, w) = (sorted_filters(got), sorted_filters(want));
    assert!(same(&g, &w), "got  {g}\nwant {w}");
}

fn filters(q: &Value) -> &Vec<Value> {
    q["query"]["stats"][0]["filters"].as_array().expect("query.stats[0].filters")
}

#[test]
fn any_seed_query_matches_the_live_sample() {
    assert_same_query(&any_seed_query(Jewel::ElegantHubris, Conqueror::Caspiro), &sample("search-caspiro-any-request.json"));
}

#[test]
fn any_seed_query_ahuana_and_no_value() {
    let q = any_seed_query(Jewel::GloriousVanity, Conqueror::Ahuana);
    assert_eq!(q["query"]["name"], "Glorious Vanity");
    assert_eq!(q["query"]["type"], "Timeless Jewel");
    assert_eq!(q["query"]["stats"][0]["type"], "and");
    let f = filters(&q);
    assert_eq!(f.len(), 1);
    assert_eq!(f[0]["id"], "explicit.pseudo_timeless_jewel_ahuana");
    assert!(f[0].get("value").is_none(), "no value = any seed");
}

#[test]
fn seed_query_any_conqueror_matches_the_live_sample() {
    // Elegant Hubris trade numbers are the in-game seeds (x20 numbers)
    let (q, used) = seed_query(Jewel::ElegantHubris, None, &[5760, 134460, 85660]);
    assert_eq!(used, 3);
    assert_same_query(&q, &sample("search-seeds-count-request.json"));
}

#[test]
fn seed_query_cuts_at_32_filters() {
    let seeds: Vec<u32> = (0..10).map(|i| 2000 + 20 * i).collect();
    // 10 seeds x 4 names = 40 filters -> the site says error code 2; we keep the first 8 seeds (32 filters)
    let (q, used) = seed_query(Jewel::ElegantHubris, None, &seeds);
    assert_eq!(used, 8);
    assert_eq!(filters(&q).len(), MAX_FILTERS);
    assert_same_query(&q, &sample("search-32-filters-request.json"));
    let too_many = sample("search-40-filters-request.json");
    assert_eq!(filters(&too_many).len(), 40, "the request the site refused");
}

#[test]
fn seed_query_one_conqueror_and_other_jewels() {
    let seeds: Vec<u32> = (0..40).map(|i| 2000 + 20 * i).collect();
    let (q, used) = seed_query(Jewel::ElegantHubris, Some(Conqueror::Caspiro), &seeds);
    assert_eq!(used, 32);
    let f = filters(&q);
    assert_eq!(f.len(), 32);
    for (i, x) in f.iter().enumerate() {
        assert_eq!(x["id"], "explicit.pseudo_timeless_jewel_caspiro");
        assert_eq!(x["value"]["min"].as_u64(), Some(2000 + 20 * i as u64));
        assert_eq!(x["value"]["max"].as_u64(), Some(2000 + 20 * i as u64));
    }
    assert_eq!(q["query"]["stats"][0]["type"], "count");
    assert_eq!(q["query"]["stats"][0]["value"]["min"].as_u64(), Some(1));
    assert_eq!(q["sort"]["price"], "asc");

    // Heroic Tragedy has 3 names: 10 seeds fit
    let ht: Vec<u32> = (100..120).collect();
    let (q, used) = seed_query(Jewel::HeroicTragedy, None, &ht);
    assert_eq!((used, filters(&q).len()), (10, 30));
    // Glorious Vanity: 4 names incl. Ahuana (= Mazcotl) and legacy Zerphi
    let (q, used) = seed_query(Jewel::GloriousVanity, None, &[3456]);
    assert_eq!(used, 1);
    let mut ids: Vec<String> = filters(&q).iter().map(|x| x["id"].as_str().unwrap().to_string()).collect();
    ids.sort();
    assert_eq!(
        ids,
        [
            "explicit.pseudo_timeless_jewel_ahuana",
            "explicit.pseudo_timeless_jewel_doryani",
            "explicit.pseudo_timeless_jewel_xibaqua",
            "explicit.pseudo_timeless_jewel_zerphi"
        ]
    );
    assert_eq!(q["query"]["name"], "Glorious Vanity");
}

#[test]
fn seed_query_never_more_than_32_filters() {
    for j in Jewel::ALL {
        let seeds: Vec<u32> = j.seeds().take(100).collect();
        for c in std::iter::once(None).chain(j.conquerors().into_iter().map(Some)) {
            let (q, used) = seed_query(j, c, &seeds);
            let n = filters(&q).len();
            assert!(n <= MAX_FILTERS, "{} {c:?}: {n} filters", j.name());
            let per_seed = if c.is_some() { 1 } else { j.conquerors().len() };
            assert_eq!(n, used * per_seed, "{} {c:?}", j.name());
            assert_eq!(used, MAX_FILTERS / per_seed, "{} {c:?}: as many seeds as fit", j.name());
        }
    }
}

#[test]
fn error_code_2_sample_and_note() {
    // The 400 answer for 40 filters; B3 maps it to TOO_COMPLEX inside trade.rs (`call`, no network test here).
    let e = sample("search-40-filters-too-complex.json");
    assert_eq!(e["error"]["code"].as_u64(), Some(2));
    assert!(!poe_pad_pricecheck::trade::TOO_COMPLEX.trim().is_empty());
}

#[test]
fn trade_url_encodes_the_league() {
    assert_eq!(trade_url("Covens", "H4sIabc"), "https://www.pathofexile.com/trade/search/Covens/H4sIabc");
    assert_eq!(trade_url("Hardcore Covens", "xyz"), "https://www.pathofexile.com/trade/search/Hardcore%20Covens/xyz");
}

#[test]
fn seed_of_fetched_items() {
    let f = sample("fetch-caspiro-any.json");
    let res = f["result"].as_array().unwrap();
    let want = [5760, 134460, 146100, 148400, 8160, 135380, 85660, 71600, 85660, 83480];
    assert_eq!(res.len(), want.len());
    for (r, seed) in res.iter().zip(want) {
        assert_eq!(seed_of_item(&r["item"]), Some((Conqueror::Caspiro, seed)));
    }
    assert_eq!(seed_of_item(&serde_json::json!({})), None);
    assert_eq!(seed_of_item(&Value::Null), None);
}

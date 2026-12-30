//! Current league detection (owner: ninja builder). See recon/prices.md section 1.
//! v2 league picker: the trade league list, the saved pick and which league is used.
//! Order (highest first): config.json "league" override > saved pick (state.json "league_pick", while it is still
//! in the trade league list) > auto-detected league.

use crate::types::Result;
use serde_json::Value;
use std::path::Path;

pub const GGG_LEAGUES_URL: &str = "https://api.pathofexile.com/leagues?type=main&realm=pc";
pub const NINJA_LEAGUES_URL: &str = "https://poe.ninja/poe1/api/economy/leagues";
/// `{"result":[{"id":"Covens","realm":"pc","text":"Covens"},...]}` (all realms; Cache-Control max-age=120).
pub const TRADE_LEAGUES_URL: &str = "https://www.pathofexile.com/api/trade/data/leagues";
/// Saved copies in the data dir (used when offline).
pub const TRADE_LEAGUES_CACHE: &str = "trade-leagues.json";
pub const NINJA_LEAGUES_CACHE: &str = "ninja-leagues.json";

fn is_ssf(id: &str) -> bool {
    let l = id.to_ascii_lowercase();
    l.split_whitespace().any(|w| w == "ssf") || l.contains("solo self-found") || l.contains("solo self found")
}

fn push_unique(out: &mut Vec<String>, id: &str) {
    let id = id.trim();
    if !id.is_empty() && !out.iter().any(|o| o.eq_ignore_ascii_case(id)) {
        out.push(id.to_string());
    }
}

/// Trade leagues of realm pc, in GGG's order, no SSF (no trade there), no duplicates. Bad JSON -> empty.
pub fn trade_leagues(json: &str) -> Vec<String> {
    let mut out = Vec::new();
    let Ok(v) = serde_json::from_str::<Value>(json) else { return out };
    for l in v["result"].as_array().into_iter().flatten() {
        let realm = l["realm"].as_str().unwrap_or("pc");
        match l["id"].as_str() {
            Some(id) if realm == "pc" && !is_ssf(id) => push_unique(&mut out, id),
            _ => {}
        }
    }
    out
}

/// League ids poe.ninja has prices for (its leagues JSON array). Bad JSON -> empty.
pub fn ninja_leagues(json: &str) -> Vec<String> {
    let mut out = Vec::new();
    if let Ok(Value::Array(a)) = serde_json::from_str::<Value>(json) {
        for l in &a {
            if let Some(id) = l["id"].as_str() {
                push_unique(&mut out, id);
            }
        }
    }
    out
}

/// One GET of `url` (saved to `dir/cache` when it parses to a non-empty list), else the saved copy.
/// None = neither worked. Never retried in a loop.
pub fn load_list(fetch: &dyn Fn(&str) -> Result<String>, url: &str, dir: &Path, cache: &str, parse: fn(&str) -> Vec<String>) -> Option<Vec<String>> {
    let path = dir.join(cache);
    if let Ok(text) = fetch(url) {
        let list = parse(&text);
        if !list.is_empty() {
            if let Err(e) = std::fs::create_dir_all(dir).and_then(|_| std::fs::write(&path, &text)) {
                crate::log::write(format!("could not save {cache}: {e}"));
            }
            return Some(list);
        }
    }
    let saved = parse(&std::fs::read_to_string(&path).ok()?);
    (!saved.is_empty()).then_some(saved)
}

/// The leagues the League button cycles through.
/// - config override set: only that one (the override always wins, so there is nothing to pick).
/// - trade list known: that list.
/// - offline with no saved list: the auto league, Standard and the saved pick (we cannot tell it is gone).
pub fn league_list(trade: Option<&[String]>, over: Option<&str>, pick: Option<&str>, auto: &str) -> Vec<String> {
    fn clean(s: Option<&str>) -> Option<&str> {
        s.map(str::trim).filter(|s| !s.is_empty())
    }
    let mut out = Vec::new();
    if let Some(o) = clean(over) {
        push_unique(&mut out, o);
        return out;
    }
    match trade.filter(|t| !t.is_empty()) {
        Some(t) => t.iter().for_each(|l| push_unique(&mut out, l)),
        None => {
            for l in [Some(auto), Some("Standard"), clean(pick)].into_iter().flatten() {
                push_unique(&mut out, l);
            }
        }
    }
    out
}

/// League used for every price: override > saved pick while it is in `list` (list's spelling) > `auto`.
pub fn choose_league(over: Option<&str>, pick: Option<&str>, list: &[String], auto: &str) -> String {
    if let Some(o) = over.map(str::trim).filter(|s| !s.is_empty()) {
        return o.to_string();
    }
    let pick = pick.map(str::trim).filter(|s| !s.is_empty());
    pick.and_then(|p| list.iter().find(|l| l.eq_ignore_ascii_case(p))).cloned().unwrap_or_else(|| auto.to_string())
}

/// Does poe.ninja have prices for `league`? Its list when known; offline with no saved list: all but Ruthless.
/// shortcut: the offline guess only knows Ruthless; the saved ninja list (data dir) covers the rest.
pub fn ninja_tracks(league: &str, ninja: Option<&[String]>) -> bool {
    match ninja.filter(|n| !n.is_empty()) {
        Some(n) => n.iter().any(|l| l.eq_ignore_ascii_case(league.trim())),
        None => !league.to_ascii_lowercase().contains("ruthless"),
    }
}

/// From the GGG leagues JSON (array): the entry with category.current == true and an empty `rules` array.
pub fn league_from_ggg(json: &str) -> Option<String> {
    let v: Value = serde_json::from_str(json).ok()?;
    v.as_array()?
        .iter()
        .find(|l| {
            l["category"]["current"].as_bool() == Some(true)
                && l["rules"].as_array().is_some_and(|r| r.is_empty())
        })
        .and_then(|l| l["id"].as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from)
}

/// From the poe.ninja leagues JSON: the first entry's id.
pub fn league_from_ninja(json: &str) -> Option<String> {
    let v: Value = serde_json::from_str(json).ok()?;
    v.as_array()?.first()?["id"].as_str().map(str::trim).filter(|s| !s.is_empty()).map(String::from)
}

/// Order: `override_league` (no fetch at all) -> GGG -> poe.ninja -> `last_known` -> "Standard".
/// Never panics, never retries in a loop (one GET per source). Callers that must know whether the name
/// was really detected use `detect_league` (same order, plus the fallback flag).
pub fn current_league(fetch: &dyn Fn(&str) -> Result<String>, override_league: Option<&str>, last_known: Option<&str>) -> String {
    detect_league(fetch, override_league, last_known).0
}

/// Same as `current_league`, plus a fallback flag. Use this (not a compare with "Standard") to decide
/// whether to detect again later:
/// - `false`: the name is real: the override, or what GGG / poe.ninja said (that can be "Standard" too).
/// - `true`: both online sources failed, so the name is only `last_known` or "Standard"; the caller
///   should keep the old league / try again later (app.rs `pick_league` does).
pub fn detect_league(fetch: &dyn Fn(&str) -> Result<String>, override_league: Option<&str>, last_known: Option<&str>) -> (String, bool) {
    let clean = |s: Option<&str>| s.map(str::trim).filter(|s| !s.is_empty()).map(String::from);
    if let Some(o) = clean(override_league) {
        return (o, false);
    }
    let online = fetch(GGG_LEAGUES_URL)
        .ok()
        .and_then(|j| league_from_ggg(&j))
        .or_else(|| fetch(NINJA_LEAGUES_URL).ok().and_then(|j| league_from_ninja(&j)));
    match online {
        Some(l) => (l, false),
        None => (clean(last_known).unwrap_or_else(|| "Standard".to_string()), true),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bad_json_is_none() {
        assert_eq!(league_from_ggg("not json"), None);
        assert_eq!(league_from_ggg("{}"), None);
        assert_eq!(league_from_ninja("[]"), None);
        assert_eq!(league_from_ninja(r#"[{"id":""}]"#), None);
    }

    #[test]
    fn ggg_skips_ssf_and_hardcore() {
        let j = r#"[{"id":"Standard","category":{"id":"Standard"},"rules":[]},
            {"id":"SSF X","category":{"id":"X","current":true},"rules":[{"id":"NoParties"}]},
            {"id":"X","category":{"id":"X","current":true},"rules":[]}]"#;
        assert_eq!(league_from_ggg(j).as_deref(), Some("X"));
    }

    #[test]
    fn b18_fallback_is_flagged() {
        let off = |_: &str| -> Result<String> { Err(crate::types::AppError::Network("off".into())) };
        assert_eq!(detect_league(&off, None, None), ("Standard".to_string(), true));
        assert_eq!(detect_league(&off, None, Some("Old")), ("Old".to_string(), true));
        assert_eq!(detect_league(&off, Some("Hardcore X"), None), ("Hardcore X".to_string(), false));
        let on = |_: &str| -> Result<String> { Ok(r#"[{"id":"Covens"}]"#.into()) };
        assert_eq!(detect_league(&on, None, Some("Old")), ("Covens".to_string(), false));
    }

    #[test]
    fn b33_real_standard_is_not_a_fallback() {
        // GGG really says Standard (no current challenge league): detected, so no endless retry
        let std = |u: &str| -> Result<String> {
            if u == GGG_LEAGUES_URL { Err(crate::types::AppError::Network("down".into())) } else { Ok(r#"[{"id":"Standard"}]"#.into()) }
        };
        assert_eq!(detect_league(&std, None, Some("Old")), ("Standard".to_string(), false));
        assert_eq!(current_league(&std, None, Some("Old")), "Standard");
    }

    fn s(v: &[&str]) -> Vec<String> {
        v.iter().map(|x| x.to_string()).collect()
    }

    #[test]
    fn trade_list_pc_only_no_ssf() {
        let j = r#"{"result":[{"id":"Covens","realm":"pc"},{"id":"SSF Covens","realm":"pc"},
            {"id":"Hardcore Covens","realm":"pc"},{"id":"Solo Self-Found Covens","realm":"pc"},
            {"id":"Ruthless Covens","realm":"pc"},{"id":"Covens","realm":"xbox"},{"id":"Standard","realm":"sony"},
            {"id":"Standard","realm":"pc"},{"id":"Standard","realm":"pc"},{"id":""},{"realm":"pc"}]}"#;
        assert_eq!(trade_leagues(j), s(&["Covens", "Hardcore Covens", "Ruthless Covens", "Standard"]));
        assert!(trade_leagues("nope").is_empty() && trade_leagues("{}").is_empty());
        assert_eq!(ninja_leagues(r#"[{"id":"Covens"},{"id":"Standard"},{"x":1}]"#), s(&["Covens", "Standard"]));
        assert!(ninja_leagues("{}").is_empty());
    }

    #[test]
    fn list_and_choice_order() {
        let t = s(&["Covens", "Hardcore Covens", "Standard"]);
        // config override wins and is the only entry
        assert_eq!(league_list(Some(&t), Some("Foo"), Some("Standard"), "Covens"), s(&["Foo"]));
        assert_eq!(choose_league(Some(" Foo "), Some("Standard"), &t, "Covens"), "Foo");
        // saved pick while it exists (list spelling), gone -> auto
        assert_eq!(choose_league(None, Some("hardcore covens"), &t, "Covens"), "Hardcore Covens");
        assert_eq!(choose_league(None, Some("Old League"), &t, "Covens"), "Covens");
        assert_eq!(choose_league(None, None, &t, "Covens"), "Covens");
        assert_eq!(choose_league(Some("  "), Some(""), &t, "Covens"), "Covens");
        assert_eq!(league_list(Some(&t), None, Some("Old"), "Covens"), t);
        // offline, no saved list: auto + Standard + the pick (kept: we cannot tell it is gone)
        let off = league_list(None, None, Some("Hardcore Covens"), "Covens");
        assert_eq!(off, s(&["Covens", "Standard", "Hardcore Covens"]));
        assert_eq!(choose_league(None, Some("Hardcore Covens"), &off, "Covens"), "Hardcore Covens");
        assert_eq!(league_list(Some(&[]), None, None, "Standard"), s(&["Standard"]));
    }

    #[test]
    fn ninja_tracking() {
        let n = s(&["Covens", "Hardcore Covens", "Standard", "Hardcore"]);
        assert!(ninja_tracks("covens", Some(&n)));
        assert!(!ninja_tracks("Ruthless Covens", Some(&n)));
        assert!(!ninja_tracks("HC Ruthless Covens", None));
        assert!(ninja_tracks("Hardcore Covens", None));
        assert!(ninja_tracks("Standard", Some(&[])), "empty list = unknown = guess");
    }

    #[test]
    fn lists_are_cached_for_offline() {
        let dir = std::env::temp_dir().join(format!("poepc-leagues-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let on = |_: &str| -> Result<String> { Ok(r#"{"result":[{"id":"Covens","realm":"pc"}]}"#.into()) };
        let off = |_: &str| -> Result<String> { Err(crate::types::AppError::Network("off".into())) };
        let junk = |_: &str| -> Result<String> { Ok("<html>".into()) };
        assert_eq!(load_list(&off, TRADE_LEAGUES_URL, &dir, TRADE_LEAGUES_CACHE, trade_leagues), None, "no saved copy yet");
        assert_eq!(load_list(&on, TRADE_LEAGUES_URL, &dir, TRADE_LEAGUES_CACHE, trade_leagues), Some(s(&["Covens"])));
        assert_eq!(load_list(&off, TRADE_LEAGUES_URL, &dir, TRADE_LEAGUES_CACHE, trade_leagues), Some(s(&["Covens"])), "saved copy");
        assert_eq!(load_list(&junk, TRADE_LEAGUES_URL, &dir, TRADE_LEAGUES_CACHE, trade_leagues), Some(s(&["Covens"])), "bad answer keeps the copy");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn blank_override_is_ignored() {
        let f = |u: &str| -> Result<String> {
            if u == NINJA_LEAGUES_URL { Ok(r#"[{"id":"Covens"}]"#.into()) } else { Ok("garbage".into()) }
        };
        assert_eq!(current_league(&f, Some("  "), None), "Covens");
    }
}

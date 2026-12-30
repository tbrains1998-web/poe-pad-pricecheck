//! Official trade site search for rares (owner: trade builder). recon/prices.md section 3.
//!
//! Rules:
//! - Max 1 search + 1 fetch per key press. NEVER retry in a loop.
//! - Separate RateLimiter for search and fetch; update from X-Rate-Limit-Ip(+ -State) after every call.
//! - 429 -> stop ALL trade calls until Retry-After (or the largest active lockout) has passed;
//!   popup says "trade busy, try again in N s" (also when our own limiter says wait).
//! - Anonymous: no cookie / POESESSID. Never show or log `listing.account` (personal data).
//! - Search: POST https://www.pathofexile.com/api/trade/search/{league}
//!   Fetch:  GET  https://www.pathofexile.com/api/trade/fetch/{up to 10 ids}?query={search id}

use crate::http;
use crate::pricing::format_chaos;
use crate::stats::StatIndex;
use crate::types::{ParsedItem, PriceResult, PriceSource};
use crate::v2types::{BulkOffer, BulkSet, FilterRow, Listing, ListingSet, ModMatch, Sort};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::PathBuf;
use std::time::{Duration, Instant};

const TRADE_API: &str = "https://www.pathofexile.com/api/trade";
/// Limits seen in recon; used until the first response tells the real ones.
const DEFAULT_SEARCH_RULES: &str = "5:10:60,15:60:300,30:300:1800,600:21600:3600";
const DEFAULT_FETCH_RULES: &str = "12:4:10,16:12:300,50:300:300,1000:21600:1800";
const STATS_CACHE_FILE: &str = "trade-stats.json";
/// Listings shown in the popup (cheapest first).
const SHOW: usize = 5;
/// Longest lockout we accept from a server header (a bigger Retry-After would overflow Instant).
const MAX_LOCK: Duration = Duration::from_secs(2 * 3600);
/// 429 without Retry-After or active state lockout: cap for the endpoint's own rule lockout (seconds).
const NO_RETRY_MAX: u64 = 300;
/// 429 without Retry-After: lock for the OTHER endpoints, and the fallback when nothing is known (seconds).
const NO_RETRY_OTHER: u64 = 60;

/// One "max:period:lockout" rule. Also used for a State entry, where the fields mean
/// "current hits : period : active lockout seconds".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RateRule {
    pub max_hits: u32,
    pub period_s: u32,
    pub lockout_s: u32,
}

/// Parse "5:10:60,15:60:300" -> rules. Bad parts are skipped.
pub fn parse_rules(header: &str) -> Vec<RateRule> {
    header
        .split(',')
        .filter_map(|part| {
            let n: Vec<u32> = part.trim().split(':').map(|x| x.trim().parse().ok()).collect::<Option<_>>()?;
            match n[..] {
                [max_hits, period_s, lockout_s] => Some(RateRule { max_hits, period_s, lockout_s }),
                _ => None,
            }
        })
        .collect()
}

/// Own view of one trade endpoint's limits. Time is passed in so tests need no sleeping.
#[derive(Debug, Clone, Default)]
pub struct RateLimiter {
    rules: Vec<RateRule>,
    /// Last server state (hits per rule window) and when it was observed.
    state: Vec<RateRule>,
    observed: Option<Instant>,
    /// Requests we sent after the last observed state.
    own_hits: Vec<Instant>,
    locked_until: Option<Instant>,
}

impl RateLimiter {
    pub fn new() -> RateLimiter {
        RateLimiter::default()
    }

    /// After every response: rules = X-Rate-Limit-Ip, state = X-Rate-Limit-Ip-State, observed at `now`.
    pub fn update(&mut self, rules_header: &str, state_header: &str, now: Instant) {
        let rules = parse_rules(rules_header);
        if !rules.is_empty() {
            self.rules = rules;
        }
        let state = parse_rules(state_header);
        if state.is_empty() {
            return; // no state header (e.g. a Cloudflare error page): keep counting our own hits
        }
        self.state = state;
        self.observed = Some(now);
        // the server's state already counts the requests we sent before this response
        self.own_hits.retain(|t| *t > now);
        let lock = self.state.iter().map(|s| s.lockout_s).max().unwrap_or(0);
        if lock > 0 {
            self.lock_until(now, lock as u64);
        }
    }

    /// A 429 came back on THIS endpoint. Lock until now + Retry-After; if missing, the time left of the largest
    /// lockout in the last state (one that already ended is never reused, B53), else the largest rule lockout, capped at NO_RETRY_MAX (a header-less 429, e.g. Cloudflare,
    /// must not lock for an hour).
    pub fn on_429(&mut self, retry_after_s: Option<u64>, now: Instant) {
        let secs = retry_after_s
            .filter(|s| *s > 0)
            .or_else(|| {
                let end = self.observed?.checked_add(Duration::from_secs(self.state.iter().map(|s| s.lockout_s as u64).max()?))?;
                Some(end.checked_duration_since(now)?.as_secs()).filter(|s| *s > 0)
            })
            .or_else(|| self.rules.iter().map(|r| r.lockout_s as u64).max().filter(|s| *s > 0).map(|s| s.min(NO_RETRY_MAX)))
            .unwrap_or(NO_RETRY_OTHER);
        self.lock_until(now, secs);
    }

    /// A 429 came back on ANOTHER endpoint: lock for its Retry-After, else a short fixed NO_RETRY_OTHER
    /// (this endpoint's own rule lockouts say nothing about the other endpoint's block).
    pub fn on_other_429(&mut self, retry_after_s: Option<u64>, now: Instant) {
        self.lock_until(now, retry_after_s.filter(|s| *s > 0).unwrap_or(NO_RETRY_OTHER));
    }

    /// We just sent a request (own counting, in case headers are missing).
    pub fn record_hit(&mut self, now: Instant) {
        self.own_hits.push(now);
    }

    /// Ok if one more request now stays inside every window and no lockout is active;
    /// Err(how long to wait) otherwise.
    pub fn can_search(&self, now: Instant) -> Result<(), Duration> {
        let mut wait = Duration::ZERO;
        if let Some(until) = self.locked_until.filter(|u| *u > now) {
            wait = until - now;
        }
        for (i, rule) in self.rules.iter().enumerate().filter(|(_, r)| r.max_hits > 0) {
            let period = Duration::from_secs(rule.period_s as u64);
            // expiry time of every hit still inside this window
            let mut expiries: Vec<Instant> = Vec::new();
            if let Some(obs) = self.observed {
                let server = self.state.iter().find(|s| s.period_s == rule.period_s).or(self.state.get(i));
                let hits = server.map_or(0, |s| s.max_hits /* State: current hits */).min(rule.max_hits + 1);
                if obs + period > now {
                    expiries.extend(std::iter::repeat(obs + period).take(hits as usize));
                }
            }
            expiries.extend(self.own_hits.iter().map(|t| *t + period).filter(|e| *e > now));
            if expiries.len() as u32 >= rule.max_hits {
                expiries.sort();
                // this many hits must expire before one more fits
                let k = expiries.len() + 1 - rule.max_hits as usize;
                let until = expiries[k - 1];
                wait = wait.max(until - now);
            }
        }
        if wait.is_zero() {
            Ok(())
        } else {
            Err(wait)
        }
    }

    /// Lock for `secs` from `now`, capped at MAX_LOCK so a huge header value cannot overflow.
    fn lock_until(&mut self, now: Instant, secs: u64) {
        let d = Duration::from_secs(secs).min(MAX_LOCK);
        let t = now.checked_add(d).unwrap_or(now + MAX_LOCK);
        if self.locked_until.is_none_or(|u| u < t) {
            self.locked_until = Some(t);
        }
    }
}

/// Weapon class line on the tooltip -> trade category.
fn weapon_category(class: &str) -> Option<&'static str> {
    Some(match class.trim().to_lowercase().as_str() {
        "wand" => "weapon.wand",
        "bow" => "weapon.bow",
        "claw" => "weapon.claw",
        "dagger" => "weapon.basedagger",
        "rune dagger" => "weapon.runedagger",
        "one handed sword" => "weapon.basesword",
        "thrusting one handed sword" => "weapon.rapier",
        "one handed axe" => "weapon.oneaxe",
        "one handed mace" => "weapon.basemace",
        "sceptre" => "weapon.sceptre",
        "staff" => "weapon.basestaff",
        "warstaff" => "weapon.warstaff",
        "two handed sword" => "weapon.twosword",
        "two handed axe" => "weapon.twoaxe",
        "two handed mace" => "weapon.twomace",
        "fishing rod" => "weapon.rod",
        _ => return None,
    })
}

/// Last word of the base type -> category (armour has no class line on the tooltip).
/// Word lists from samples/api/trade-data-items.json (armour/accessory/jewel bases).
fn base_category(base: &str) -> Option<&'static str> {
    let b = base.trim().to_lowercase();
    if b.ends_with("cluster jewel") {
        return Some("jewel.cluster");
    }
    if b.ends_with("eye jewel") {
        return Some("jewel.abyss");
    }
    let last = b.split_whitespace().last()?;
    Some(match last {
        "jewel" => "jewel.base",
        "core" => "jewel",
        "amulet" | "talisman" => "accessory.amulet",
        "ring" | "hoop" => "accessory.ring",
        "belt" | "sash" | "vise" | "obi" => "accessory.belt",
        "trinket" => "accessory.trinket",
        "quiver" => "armour.quiver",
        "boots" | "greaves" | "slippers" | "shoes" | "treads" | "sabatons" | "sollerets" | "caligae" => "armour.boots",
        "gloves" | "gauntlets" | "mitts" | "bracers" | "gages" => "armour.gloves",
        "helmet" | "helm" | "hood" | "cap" | "mask" | "crown" | "circlet" | "burgonet" | "bascinet" | "pelt"
        | "tricorne" | "hat" | "sallet" | "cage" | "coif" | "visage" => "armour.helmet",
        // "wreath"/"crest"/"flame": one-off bases (Golden Wreath, Runic Crest, Golden Flame); Golden Flame's slot is
        // a guess (shield) from the Golden set, which covers every other slot.
        "wreath" => "armour.helmet",
        "shield" | "buckler" | "bundle" | "crest" | "flame" => "armour.shield",
        "armour" | "wrap" | "plate" | "robe" | "vest" | "garb" | "jacket" | "coat" | "leather" | "brigandine" | "hauberk" | "chainmail"
        | "ringmail" | "lamellar" | "doublet" | "tunic" | "regalia" | "raiment" | "vestment" | "jerkin" | "mantle"
        | "silks" | "chestplate" | "wyrmscale" | "dragonscale" | "wyvernscale" | "mail" => "armour.chest",
        _ => return None,
    })
}

/// Defence properties on the tooltip mean an armour piece even when the base word is unknown.
fn has_armour_props(item: &ParsedItem) -> bool {
    item.properties.iter().any(|p| {
        let p = p.to_lowercase();
        ["armour:", "evasion rating:", "energy shield:", "ward:", "chance to block:"].iter().any(|k| p.starts_with(k))
    })
}

/// Trade category for the item (e.g. "weapon.wand" from item_class "WAND"), None if unknown.
pub fn category_for(item: &ParsedItem) -> Option<&'static str> {
    item.item_class
        .as_deref()
        .and_then(weapon_category)
        .or_else(|| base_category(&item.base_type))
        .or_else(|| has_armour_props(item).then_some("armour"))
}

/// Weapon/armour mods use the "(Local)" stat variants (quivers have no local stats).
fn is_local(category: Option<&str>) -> bool {
    category.is_some_and(|c| c.starts_with("weapon") || (c.starts_with("armour") && c != "armour.quiver"))
}

/// ~85% of the rolled value, rounded down (one decimal for decimal stats). Multi-number mods use the average.
fn min_value(values: &[f64]) -> Option<f64> {
    if values.is_empty() {
        return None;
    }
    let v = values.iter().sum::<f64>() / values.len() as f64;
    if v <= 0.0 {
        return None; // negative rolls: "less is better" direction unknown, only require the stat
    }
    let m = v * 0.85;
    Some(if v.fract() == 0.0 && values.iter().all(|x| x.fract() == 0.0) { m.floor() } else { (m * 10.0).floor() / 10.0 })
}

/// Query + how many implicit/explicit lines had no stat match.
fn query_and_skipped(item: &ParsedItem, stats: &StatIndex) -> (Value, usize, usize) {
    let category = category_for(item);
    let local = is_local(category);
    let mut filters: Vec<Value> = Vec::new();
    let mut skipped = 0;
    let lines = item.implicits.iter().map(|l| (l, "implicit")).chain(item.explicits.iter().map(|l| (l, "explicit")));
    for (line, group) in lines {
        let Some(m) = stats.match_line(line, group, local) else {
            skipped += 1;
            continue;
        };
        if filters.iter().any(|f| f["id"] == m.id.as_str()) {
            continue; // the game already sums identical stats; a second line is an OCR repeat
        }
        let mut f = json!({ "id": m.id });
        if let Some(min) = min_value(&m.values) {
            f["value"] = json!({ "min": min });
        }
        filters.push(f);
    }
    let matched = filters.len();
    let mut type_filters = json!({ "rarity": { "option": "rare" } });
    let mut query = json!({
        "status": { "option": "online" },
        "stats": [ { "type": "and", "filters": filters } ],
        "filters": {
            "type_filters": { "filters": {} },
            "trade_filters": { "filters": { "sale_type": { "option": "priced" } } }
        }
    });
    match category {
        Some(c) => type_filters["category"] = json!({ "option": c }),
        None if !item.base_type.trim().is_empty() => query["type"] = json!(title_case(&item.base_type)),
        None => {}
    }
    query["filters"]["type_filters"]["filters"] = type_filters;
    (json!({ "query": query, "sort": { "price": "asc" } }), matched, skipped)
}

/// "CALLING WAND" -> "Calling Wand", "TWO-STONE RING" -> "Two-Stone Ring" (trade type names are case-sensitive).
fn title_case(s: &str) -> String {
    let mut out = String::new();
    let mut start = true;
    for c in s.trim().chars() {
        if start {
            out.extend(c.to_uppercase());
        } else {
            out.extend(c.to_lowercase());
        }
        start = c == ' ' || c == '-';
    }
    out
}

/// Search JSON for a rare (shape as samples/api/trade-search-request.json):
/// query.status.option "online"; filters.type_filters.filters.rarity.option "rare";
/// category from `category_for` (else query.type = base_type); stats[0] = {"type":"and","filters":[..]}
/// with each matched implicit/explicit mod {"id", "value":{"min": ~85% of the rolled value}}
/// (weapon/armour -> local=true); trade_filters sale_type "priced"; sort {"price":"asc"}.
pub fn build_query(item: &ParsedItem, stats: &StatIndex) -> Value {
    query_and_skipped(item, stats).0
}

/// Fetch response JSON (samples/api/trade-fetch-response.json) -> popup text.
/// `total` = search total. `rates`: trade currency id -> chaos (unknown currency: skip that listing).
/// chaos_min/max = range of the listings shown; no listings -> a line containing "no matches".
/// Must not include seller names. source = Trade.
pub fn summarize_listings(fetch_json: &Value, total: u64, rates: &HashMap<String, f64>) -> PriceResult {
    let mut prices: Vec<f64> = fetch_json["result"]
        .as_array()
        .map(|a| a.as_slice())
        .unwrap_or_default()
        .iter()
        .filter_map(|r| {
            let p = &r["listing"]["price"];
            let amount = p["amount"].as_f64()?;
            let rate = rates.get(p["currency"].as_str()?)?;
            Some(amount * rate).filter(|c| c.is_finite() && *c > 0.0)
        })
        .collect();
    prices.sort_by(|a, b| a.total_cmp(b));
    prices.truncate(SHOW);
    let mut r = PriceResult { title: "Trade".to_string(), source: PriceSource::Trade, ..Default::default() };
    if prices.is_empty() {
        r.lines.push(if total == 0 { "no matches".to_string() } else { format!("no matches with a known price ({total} listed)") });
        return r;
    }
    let div = rates.get("divine").copied();
    let shown: Vec<String> = prices.iter().map(|c| format_chaos(*c, div)).collect();
    r.lines.push(format!("Cheapest: {}", shown.join(", ")));
    r.lines.push(format!("{total} listed"));
    r.chaos_min = prices.first().copied();
    r.chaos_max = prices.last().copied();
    r.low_confidence = prices.len() < 3;
    if r.low_confidence {
        r.lines.push("few listings: low confidence".to_string());
    }
    r
}

/// Holds HTTP agent, league, limiters, the StatIndex (downloaded lazily once, then kept).
pub struct TradeClient {
    pub league: String,
    agent: ureq::Agent,
    search: RateLimiter,
    fetch: RateLimiter,
    /// Bulk exchange: own policy (trade-exchange-request-limit).
    exchange: RateLimiter,
    /// Once loaded (live, else the saved copy) it is kept for the whole run.
    stats: Option<StatIndex>,
    /// Last good v2 search (request body, when, result): "Search again" with nothing changed reuses it.
    last: Option<(String, Instant, ListingSet)>,
}

/// Result of one trade HTTP call: body text, or a ready popup message.
enum Call {
    Body(String),
    Fail(String),
}

/// Which limiter a call goes through.
#[derive(Clone, Copy, PartialEq)]
enum Lim {
    Search,
    Fetch,
    Exchange,
}

fn header(resp: &ureq::http::Response<ureq::Body>, name: &str) -> String {
    resp.headers().get(name).and_then(|v| v.to_str().ok()).unwrap_or("").to_string()
}

fn url_part(s: &str) -> String {
    s.bytes()
        .map(|b| if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") })
        .collect()
}

fn busy(wait: Duration) -> String {
    format!("trade busy, try again in {} s", wait.as_secs_f64().ceil().max(1.0) as u64)
}

impl TradeClient {
    pub fn new(league: &str) -> TradeClient {
        let now = Instant::now();
        let mut search = RateLimiter::new();
        search.update(DEFAULT_SEARCH_RULES, "", now);
        let mut fetch = RateLimiter::new();
        fetch.update(DEFAULT_FETCH_RULES, "", now);
        let mut exchange = RateLimiter::new();
        exchange.update(DEFAULT_EXCHANGE_RULES, "", now);
        TradeClient { league: league.to_string(), agent: http::agent(), search, fetch, exchange, stats: None, last: None }
    }

    fn limiter(&mut self, which: Lim) -> &mut RateLimiter {
        match which {
            Lim::Search => &mut self.search,
            Lim::Fetch => &mut self.fetch,
            Lim::Exchange => &mut self.exchange,
        }
    }

    /// Stats list: live once per start (saved to the data dir), else the saved copy.
    /// Both failing -> the next press tries again (one GET per press, no loop).
    fn ensure_stats(&mut self) {
        if self.stats.is_some() {
            return;
        }
        let cache: PathBuf = crate::config::data_dir().join(STATS_CACHE_FILE);
        match http::get(&format!("{TRADE_API}/data/stats")).and_then(|t| StatIndex::from_json(&t).map(|i| (t, i))) {
            Ok((text, idx)) => {
                if let Err(e) = std::fs::write(&cache, text) {
                    crate::log::write(format!("trade: could not save stats list: {e}"));
                }
                self.stats = Some(idx);
                return;
            }
            Err(e) => crate::log::write(format!("trade: stats list download failed ({e}), using saved copy")),
        }
        match std::fs::read_to_string(&cache).map_err(Into::into).and_then(|t| StatIndex::from_json(&t)) {
            Ok(idx) => self.stats = Some(idx),
            Err(e) => crate::log::write(format!("trade: no saved stats list: {e}")),
        }
    }

    /// A 429 on `which`: that endpoint by its own state/rules, the other two for Retry-After or NO_RETRY_OTHER.
    fn lock_all_429(&mut self, which: Lim, retry: Option<u64>, now: Instant) {
        for l in [Lim::Search, Lim::Fetch, Lim::Exchange] {
            if l == which {
                self.limiter(l).on_429(retry, now);
            } else {
                self.limiter(l).on_other_429(retry, now);
            }
        }
    }

    /// One HTTP call through `limiter` (checked before, updated after). Never retried.
    fn call(&mut self, which: Lim, url: &str, body: Option<&Value>) -> Call {
        let limiter = self.limiter(which);
        if let Err(w) = limiter.can_search(Instant::now()) {
            return Call::Fail(busy(w));
        }
        limiter.record_hit(Instant::now());
        let sent = match body {
            Some(b) => self.agent.post(url).header("Accept", "application/json").send_json(b),
            None => self.agent.get(url).header("Accept", "application/json").call(),
        };
        let mut resp = match sent {
            Ok(r) => r,
            Err(e) => return Call::Fail(format!("trade: network error ({e})")),
        };
        let now = Instant::now();
        self.limiter(which).update(&header(&resp, "x-rate-limit-ip"), &header(&resp, "x-rate-limit-ip-state"), now);
        let status = resp.status().as_u16();
        if status == 429 {
            let retry = header(&resp, "retry-after").trim().parse::<u64>().ok();
            // 429 = stop ALL trade calls, not only this endpoint (each by its own rules: crash-4)
            self.lock_all_429(which, retry, now);
            let wait = self.limiter(which).can_search(now).err().unwrap_or(Duration::from_secs(retry.unwrap_or(60)).min(MAX_LOCK));
            crate::log::write(format!("trade: 429, locked for {} s", wait.as_secs()));
            return Call::Fail(busy(wait));
        }
        if !(200..300).contains(&status) {
            crate::log::write(format!("trade: HTTP {status} from {}", url.split('?').next().unwrap_or(url)));
            if status == 400 && resp.body_mut().with_config().limit(64 * 1024).read_to_string().is_ok_and(|b| too_complex(&b)) {
                return Call::Fail(TOO_COMPLEX.to_string());
            }
            return Call::Fail(format!("trade site error (HTTP {status})"));
        }
        match resp.body_mut().with_config().limit(8 * 1024 * 1024).read_to_string() {
            Ok(t) => Call::Body(t),
            Err(e) => Call::Fail(format!("trade: network error ({e})")),
        }
    }

    /// One search + one fetch, respecting the limiters. Returns a message result on any failure.
    pub fn price_rare(&mut self, item: &ParsedItem, rates: &HashMap<String, f64>) -> PriceResult {
        let title = if item.name.trim().is_empty() { item.base_type.as_str() } else { item.name.as_str() };
        let msg = |line: &str| PriceResult { source: PriceSource::Trade, ..PriceResult::message(title, line) };
        // both calls must fit before we start: a search without its fetch wastes the limit
        let now = Instant::now();
        if let Err(w) = self.search.can_search(now).and(self.fetch.can_search(now)) {
            return msg(&busy(w));
        }
        self.ensure_stats();
        let Some(stats) = self.stats.as_ref() else {
            return msg("trade stat list not available (offline?)");
        };
        let (query, matched, skipped) = query_and_skipped(item, stats);
        let skipped_line = (skipped > 0).then(|| format!("{skipped} mod line(s) not matched, left out"));
        if matched == 0 {
            return msg("no mod lines recognised for a trade search");
        }

        let search_url = format!("{TRADE_API}/search/{}", url_part(&self.league));
        let body = match self.call(Lim::Search, &search_url, Some(&query)) {
            Call::Body(b) => b,
            Call::Fail(line) => return msg(&line),
        };
        let Ok(found) = serde_json::from_str::<Value>(&body) else {
            return msg("trade: unreadable search answer");
        };
        let ids: Vec<&str> = found["result"].as_array().map(|a| a.iter().filter_map(Value::as_str).take(10).collect()).unwrap_or_default();
        let total = found["total"].as_u64().unwrap_or(ids.len() as u64);
        let finish = |mut r: PriceResult| {
            r.title = title.to_string();
            r.lines.extend(skipped_line.clone());
            r
        };
        let (Some(qid), false) = (found["id"].as_str(), ids.is_empty()) else {
            return finish(summarize_listings(&json!({ "result": [] }), 0, rates));
        };

        let fetch_url = format!("{TRADE_API}/fetch/{}?query={}", ids.join(","), url_part(qid));
        let body = match self.call(Lim::Fetch, &fetch_url, None) {
            Call::Body(b) => b,
            Call::Fail(line) => return finish(msg(&format!("{total} listed; {line}"))),
        };
        match serde_json::from_str::<Value>(&body) {
            Ok(listings) => finish(summarize_listings(&listings, total, rates)),
            Err(_) => finish(msg(&format!("{total} listed; trade: unreadable fetch answer"))),
        }
    }
}


// ======================= v2 (owner: trade2, HIGH). Tests: tests/v2_trade.rs =======================
// Rules on top of v1: 20 rows = 1 search + 2 fetches (check the search AND 2 fetch slots before sending);
// exchange has its own limiter (policy trade-exchange-request-limit, default EXCHANGE_RULES); a 429 on any
// endpoint stops ALL trade calls. Never retry. Never keep / send the Set-Cookie POESESSID. No seller data.

/// Exchange limits seen in recon (own policy).
pub const DEFAULT_EXCHANGE_RULES: &str = "5:15:60,10:90:300,30:300:1800";
/// Rows of one v2 search (2 fetches of 10).
pub const V2_ROWS: usize = 20;

/// `"sort"` value: Cheapest = {"price":"asc"}, Newest = {"indexed":"desc"}.
pub fn sort_json(sort: Sort) -> Value {
    match sort {
        Sort::Cheapest => json!({ "price": "asc" }),
        Sort::Newest => json!({ "indexed": "desc" }),
    }
}

/// Exact trade names (trade names are case-sensitive; OCR is upper case).
// shortcut: the items list is the one baked in at build time (Covens, 2026-11-15); names added by a later league
// fall back to `title_name`. Upgrade: download /api/trade/data/items once per run if new uniques show up wrong.
const ITEMS_JSON: &str = include_str!("../samples/api/trade-data-items.json");

#[derive(Default)]
struct ItemNames {
    /// Plain base/gem/map entries: key -> (exact type, discriminator).
    types: HashMap<String, (String, Option<String>)>,
    /// Unique names: key -> exact name + every (type, discriminator) it exists on (legacy versions left out).
    uniques: HashMap<String, (String, Vec<(String, Option<String>)>)>,
    /// Entries known only by their text (transfigured gems "Arc of Oscillating"): key -> (type, discriminator).
    alt: HashMap<String, (String, String)>,
}

/// Lookup key: lower case, U+2019 -> ', spaces collapsed.
fn name_key(s: &str) -> String {
    s.replace(['\u{2019}', '\u{2018}'], "'").to_lowercase().split_whitespace().collect::<Vec<_>>().join(" ")
}

fn names_from_json(json: &str) -> ItemNames {
    let mut n = ItemNames::default();
    let Ok(v) = serde_json::from_str::<Value>(json) else { return n };
    let entries = v["result"].as_array().into_iter().flatten().flat_map(|g| g["entries"].as_array().into_iter().flatten());
    for e in entries {
        let Some(ty) = e["type"].as_str() else { continue };
        let disc = e["disc"].as_str().map(String::from);
        match (e["name"].as_str(), e["text"].as_str()) {
            (Some(name), _) => {
                let u = n.uniques.entry(name_key(name)).or_insert_with(|| (name.to_string(), Vec::new()));
                if disc.as_deref() != Some("legacy") {
                    u.1.push((ty.to_string(), disc));
                }
            }
            (None, Some(text)) => {
                if let Some(d) = disc {
                    n.alt.entry(name_key(text)).or_insert((ty.to_string(), d));
                }
            }
            (None, None) => {
                n.types.entry(name_key(ty)).or_insert((ty.to_string(), disc));
            }
        }
    }
    n
}

fn item_names() -> &'static ItemNames {
    static NAMES: std::sync::OnceLock<ItemNames> = std::sync::OnceLock::new();
    NAMES.get_or_init(|| names_from_json(ITEMS_JSON))
}

/// Fallback for names not in the list: title case with the small words lower case ("Voice of the Storm").
fn title_name(s: &str) -> String {
    const SMALL: [&str; 9] = ["of", "the", "and", "to", "in", "at", "for", "on", "a"];
    let t = title_case(&s.replace(['\u{2019}', '\u{2018}'], "'"));
    t.split_whitespace()
        .enumerate()
        .map(|(i, w)| if i > 0 && SMALL.contains(&w.to_lowercase().as_str()) { w.to_lowercase() } else { w.to_string() })
        .collect::<Vec<_>>()
        .join(" ")
}

/// query.type value: "Simple Robe", or {"option","discriminator"} when the trade site has one ("Map" / "map").
fn type_value(ty: &str, disc: Option<&str>) -> Value {
    match disc {
        Some(d) => json!({ "option": ty, "discriminator": d }),
        None => json!(ty),
    }
}

/// A base / gem / map type as the trade site spells it.
fn type_query(base: &str) -> Value {
    match item_names().types.get(&name_key(base)) {
        Some((ty, disc)) => type_value(ty, disc.as_deref()),
        None => json!(title_name(base)),
    }
}

/// Body shared by every v2 search: status online, empty stat group, sale_type priced, sort.
fn base_query(sort: Sort) -> Value {
    json!({
        "query": {
            "status": { "option": "online" },
            "stats": [ { "type": "and", "filters": [] } ],
            "filters": { "trade_filters": { "filters": { "sale_type": { "option": "priced" } } } }
        },
        "sort": sort_json(sort)
    })
}

/// Line -> stat for every implicit then explicit line (local stats for weapon/armour, like v1). Finished code.
pub fn mod_matches(item: &ParsedItem, stats: &StatIndex) -> Vec<ModMatch> {
    let local = is_local(category_for(item));
    let lines = item.implicits.iter().map(|l| (l, "implicit")).chain(item.explicits.iter().map(|l| (l, "explicit")));
    lines.map(|(l, g)| ModMatch { line: l.clone(), group: g.to_string(), stat: stats.match_line(l, g, local) }).collect()
}

/// Rare search body from the window rows: only ENABLED rows, each {"id", "value":{"min"}} (no "value" when
/// min is None); rarity "rare", category (else query.type = title-cased base), status online, sale_type priced,
/// sort from `sort_json`. Same shape as samples/api/v2/trade-search-newest-request.json.
pub fn rare_query(rows: &[FilterRow], category: Option<&str>, base_type: &str, sort: Sort) -> Value {
    let mut filters: Vec<Value> = Vec::new();
    for r in rows.iter().filter(|r| r.enabled) {
        if filters.iter().any(|f| f["id"] == r.stat_id.as_str()) {
            continue; // the game sums identical stats; a second row is an OCR repeat
        }
        let mut f = json!({ "id": r.stat_id });
        if let Some(min) = r.min.filter(|m| m.is_finite()) {
            f["value"] = json!({ "min": min });
        }
        filters.push(f);
    }
    let mut q = base_query(sort);
    q["query"]["stats"][0]["filters"] = json!(filters);
    let mut type_filters = json!({ "rarity": { "option": "rare" } });
    match category {
        Some(c) => type_filters["category"] = json!({ "option": c }),
        None if !base_type.trim().is_empty() => q["query"]["type"] = type_query(base_type),
        None => {}
    }
    q["query"]["filters"]["type_filters"] = json!({ "filters": type_filters });
    q
}

/// Unique search: query.name + query.type (exact names from the trade items list; trade names are case-sensitive),
/// rarity "unique", status online, sale_type priced, sort.
pub fn unique_query(name: &str, base_type: &str, sort: Sort) -> Value {
    let mut q = base_query(sort);
    q["query"]["filters"]["type_filters"] = json!({ "filters": { "rarity": { "option": "unique" } } });
    let known = item_names().uniques.get(&name_key(name));
    if !name.trim().is_empty() {
        q["query"]["name"] = json!(known.map_or_else(|| title_name(name), |u| u.0.clone()));
    }
    // the base read from the screen if this unique exists on it, else the list's base (OCR slip), else as read
    let bk = name_key(base_type);
    match known.and_then(|u| u.1.iter().find(|(t, _)| name_key(t) == bk).or(u.1.first())) {
        Some((ty, disc)) => q["query"]["type"] = type_value(ty, disc.as_deref()),
        None if !base_type.trim().is_empty() => q["query"]["type"] = type_query(base_type),
        None => {}
    }
    q
}

/// Gem search: query.type = gem name; misc_filters gem_level.min / quality.min when known;
/// misc_filters corrupted.option "true"/"false"; status online, sale_type priced, sort.
/// Transfigured gems ("Arc of Oscillating") go as type + discriminator, like the trade site.
pub fn gem_query(name: &str, level: Option<u32>, quality: Option<u32>, corrupted: bool, sort: Sort) -> Value {
    let mut q = base_query(sort);
    q["query"]["type"] = match item_names().alt.get(&name_key(name)) {
        Some((ty, disc)) => type_value(ty, Some(disc)),
        None => type_query(name),
    };
    let mut misc = json!({ "corrupted": { "option": if corrupted { "true" } else { "false" } } });
    if let Some(l) = level {
        misc["gem_level"] = json!({ "min": l });
    }
    if let Some(qu) = quality {
        misc["quality"] = json!({ "min": qu });
    }
    q["query"]["filters"]["misc_filters"] = json!({ "filters": misc });
    q
}

/// Map search: query.type = map base (exact name, else title-cased); map_filters map_tier min = max = tier when
/// known; "Blighted ..." / "Blight-ravaged ..." -> the plain base + map_blighted / map_uberblighted;
/// status online, sale_type priced, sort.
pub fn map_query(base_type: &str, tier: Option<u32>, sort: Sort) -> Value {
    let mut q = base_query(sort);
    let key = name_key(base_type);
    let mut map = json!({});
    let base = if let Some(rest) = key.strip_prefix("blight-ravaged ") {
        map["map_uberblighted"] = json!({ "option": "true" });
        rest
    } else if let Some(rest) = key.strip_prefix("blighted ") {
        map["map_blighted"] = json!({ "option": "true" });
        rest
    } else {
        key.as_str()
    };
    if !base.is_empty() {
        q["query"]["type"] = type_query(base);
    }
    if let Some(t) = tier {
        map["map_tier"] = json!({ "min": t, "max": t });
    }
    if map.as_object().is_some_and(|m| !m.is_empty()) {
        q["query"]["filters"]["map_filters"] = json!({ "filters": map });
    }
    q
}

/// Days since 1970-01-01 for a civil date (H. Hinnant's days_from_civil).
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// RFC 3339 UTC time -> unix seconds. Accepts "2026-11-16T10:15:29Z" (search/fetch) and
/// "2026-11-16T10:13:38+00:00" (exchange), other offsets too. None = not a time.
pub fn parse_indexed(s: &str) -> Option<i64> {
    let s = s.trim();
    let b = s.as_bytes();
    if b.len() < 20 || b[4] != b'-' || b[7] != b'-' || !matches!(b[10], b'T' | b't' | b' ') || b[13] != b':' || b[16] != b':' {
        return None;
    }
    let num = |r: std::ops::Range<usize>| digits(s.get(r));
    let (y, mo, d, h, mi, sec) = (num(0..4)?, num(5..7)?, num(8..10)?, num(11..13)?, num(14..16)?, num(17..19)?);
    let leap = (y % 4 == 0 && y % 100 != 0) || y % 400 == 0;
    let month_days = [31, if leap { 29 } else { 28 }, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31];
    if !(1..=12).contains(&mo) || d < 1 || d > month_days[(mo - 1) as usize] || h > 23 || mi > 59 || sec > 60 {
        return None;
    }
    let mut rest = s.get(19..)?;
    if let Some(frac) = rest.strip_prefix('.') {
        let n = frac.bytes().take_while(u8::is_ascii_digit).count();
        if n == 0 {
            return None;
        }
        rest = &frac[n..];
    }
    let offset = match rest.as_bytes() {
        [b'Z' | b'z'] => 0,
        [sign @ (b'+' | b'-'), _, _, b':', _, _] => {
            let (oh, om) = (digits(rest.get(1..3))?, digits(rest.get(4..6))?);
            if oh > 23 || om > 59 {
                return None;
            }
            let o = oh * 3600 + om * 60;
            if *sign == b'-' { -o } else { o }
        }
        _ => return None,
    };
    Some(days_from_civil(y, mo, d) * 86_400 + h * 3600 + mi * 60 + sec - offset)
}

/// A number made of ASCII digits only ("+1" or " 1" would also parse as a number).
fn digits(d: Option<&str>) -> Option<i64> {
    let d = d?;
    (!d.is_empty() && d.bytes().all(|c| c.is_ascii_digit())).then(|| d.parse().ok())?
}

/// "20", "+20%", "20 (Max)" -> 20.
fn lead_num(s: &str) -> Option<u32> {
    let s = s.trim().trim_start_matches('+');
    let n = s.bytes().take_while(u8::is_ascii_digit).count();
    s[..n].parse().ok()
}

fn as_u32(v: &Value) -> Option<u32> {
    v.as_u64().and_then(|n| u32::try_from(n).ok())
}

/// Fetch response (samples/api/v2/trade-fetch-newest.json) -> rows in the given order. Null entries and
/// listings without a price are skipped. Reads only price, indexed, stackSize, ilvl, gem level/quality.
pub fn parse_listings(fetch_json: &Value) -> Vec<Listing> {
    let results = fetch_json["result"].as_array().map(|a| a.as_slice()).unwrap_or_default();
    results
        .iter()
        .filter_map(|r| {
            let listing = &r["listing"];
            let price = &listing["price"];
            let amount = price["amount"].as_f64().filter(|a| a.is_finite() && *a > 0.0)?;
            let currency = price["currency"].as_str().filter(|c| !c.is_empty())?;
            let item = &r["item"];
            // gem level = property type 5, quality = type 6 (as Awakened reads them)
            let prop = |t: u64| -> Option<u32> {
                let p = item["properties"].as_array()?.iter().find(|p| p["type"].as_u64() == Some(t))?;
                lead_num(p["values"][0][0].as_str()?)
            };
            Some(Listing {
                price_amount: amount,
                price_currency: currency.to_string(),
                indexed: listing["indexed"].as_str().and_then(parse_indexed),
                stack_size: as_u32(&item["stackSize"]),
                item_level: as_u32(&item["ilvl"]),
                gem_level: prop(5),
                gem_quality: prop(6),
            })
        })
        .collect()
}

/// Bulk exchange body: {"query":{"status":{"option":"online"},"have":[have],"want":[want]},"sort":{"have":"asc"},
/// "engine":"new"} (= samples/api/v2/trade-exchange-divine-for-chaos-request.json).
pub fn exchange_query(want: &str, have: &str) -> Value {
    json!({
        "query": { "status": { "option": "online" }, "have": [have], "want": [want] },
        "sort": { "have": "asc" },
        "engine": "new"
    })
}

/// Exchange response (`result` is a MAP) -> BulkSet: only listings with exactly 1 offer paying in `have`;
/// rate = exchange.amount / item.amount; drop rates below 50% of `ninja_rate` (bait, counted in `dropped`);
/// sort by rate; insert the marker row {rate: ninja_rate, market: true} where it fits. No ninja rate: no filter,
/// no marker.
pub fn parse_exchange(json: &Value, want: &str, have: &str, ninja_rate: Option<f64>) -> BulkSet {
    let ninja = ninja_rate.filter(|r| r.is_finite() && *r > 0.0);
    let listings: Vec<&Value> = json["result"].as_object().map(|m| m.values().collect()).unwrap_or_default();
    let mut rows: Vec<BulkOffer> = listings
        .iter()
        .filter_map(|l| {
            let listing = &l["listing"];
            let [offer] = listing["offers"].as_array()?.as_slice() else { return None };
            let (pay, get) = (&offer["exchange"], &offer["item"]);
            if pay["currency"].as_str() != Some(have) || get["currency"].as_str().is_some_and(|c| c != want) {
                return None;
            }
            let rate = pay["amount"].as_f64()? / get["amount"].as_f64().filter(|a| *a > 0.0)?;
            (rate.is_finite() && rate > 0.0).then(|| BulkOffer {
                rate,
                stock: as_u32(&get["stock"]).unwrap_or(0),
                indexed: listing["indexed"].as_str().and_then(parse_indexed),
                market: false,
            })
        })
        .collect();
    let before = rows.len();
    if let Some(n) = ninja {
        rows.retain(|o| o.rate >= n * 0.5);
    }
    let dropped = before - rows.len();
    rows.sort_by(|a, b| a.rate.total_cmp(&b.rate));
    rows.truncate(V2_ROWS);
    let note = rows.is_empty().then(|| "no bulk offers".to_string());
    if let Some(n) = ninja {
        let at = rows.iter().position(|o| o.rate >= n).unwrap_or(rows.len());
        rows.insert(at, BulkOffer { rate: n, market: true, ..Default::default() });
    }
    BulkSet {
        want: want.to_string(),
        have: have.to_string(),
        total: json["total"].as_u64().unwrap_or(listings.len() as u64),
        rows,
        dropped,
        note,
    }
}

impl TradeClient {
    /// The stat list (downloaded once, else the saved copy). None = not available.
    pub fn stat_index(&mut self) -> Option<&StatIndex> {
        self.ensure_stats();
        self.stats.as_ref()
    }

    /// v2 search: 1 search + up to 2 fetches (V2_ROWS rows) with `query` (from rare/unique/gem/map_query).
    /// Any failure / limit -> rows so far + `note` ("trade busy, try again in N s", ...). Never retried.
    pub fn search_listings(&mut self, query: &Value, sort: Sort) -> ListingSet {
        let mut set = ListingSet { sort, ..Default::default() };
        if !query.is_object() {
            set.note = Some("trade: nothing to search for".into());
            return set;
        }
        let mut query = query.clone();
        query["sort"] = sort_json(sort); // the rows' sort label always matches what was asked
        let key = reuse_key(&self.league, &query);
        if let Some((k, at, last)) = &self.last {
            if *k == key && at.elapsed() < REUSE {
                return last.clone();
            }
        }
        // the search AND both fetches must fit before the first call: a search without its fetches wastes the limit
        let now = Instant::now();
        let mut fetch2 = self.fetch.clone();
        fetch2.record_hit(now);
        let waits = [self.search.can_search(now), fetch2.can_search(now)];
        if let Some(w) = waits.iter().filter_map(|r| r.err()).max() {
            set.note = Some(busy(w));
            return set;
        }

        let url = format!("{TRADE_API}/search/{}", url_part(&self.league));
        let found = match self.call(Lim::Search, &url, Some(&query)) {
            Call::Body(b) => b,
            Call::Fail(line) => {
                set.note = Some(line);
                return set;
            }
        };
        let Ok(found) = serde_json::from_str::<Value>(&found) else {
            set.note = Some("trade: unreadable search answer".into());
            return set;
        };
        let ids: Vec<String> = found["result"].as_array().map(|a| a.iter().filter_map(Value::as_str).take(V2_ROWS).map(url_part).collect()).unwrap_or_default();
        set.total = found["total"].as_u64().unwrap_or(ids.len() as u64);
        let mut ok = true;
        if let (Some(qid), false) = (found["id"].as_str(), ids.is_empty()) {
            for chunk in ids.chunks(10) {
                let url = format!("{TRADE_API}/fetch/{}?query={}", chunk.join(","), url_part(qid));
                let line = match self.call(Lim::Fetch, &url, None) {
                    Call::Body(b) => match serde_json::from_str::<Value>(&b) {
                        Ok(v) => {
                            set.rows.extend(parse_listings(&v));
                            continue;
                        }
                        Err(_) => "trade: unreadable fetch answer".to_string(),
                    },
                    Call::Fail(line) => line,
                };
                set.note = Some(line);
                ok = false;
                break; // never retried; the rows so far stay
            }
        }
        if set.rows.is_empty() && set.note.is_none() {
            set.note = Some("no matches".into());
        }
        if ok {
            self.last = Some((key, Instant::now(), set.clone()));
        }
        set
    }

    /// v2 bulk exchange (1 POST, own limiter). See `parse_exchange`.
    pub fn exchange(&mut self, want: &str, have: &str, ninja_rate: Option<f64>) -> BulkSet {
        let fail = |note: String| BulkSet { want: want.into(), have: have.into(), note: Some(note), ..Default::default() };
        if want.trim().is_empty() || have.trim().is_empty() {
            return fail("bulk prices: no trade id".into());
        }
        let url = format!("{TRADE_API}/exchange/{}", url_part(&self.league));
        match self.call(Lim::Exchange, &url, Some(&exchange_query(want, have))) {
            Call::Body(b) => match serde_json::from_str::<Value>(&b) {
                Ok(v) => parse_exchange(&v, want, have, ninja_rate),
                Err(_) => fail("trade: unreadable exchange answer".into()),
            },
            Call::Fail(line) => fail(line),
        }
    }
}

// ======================= v4 timeless jewels (owner of this block: B3, MEDIUM) =======================
// B3 may also change `call`'s non-2xx branch ONLY to read a 400 body and answer TOO_COMPLEX for error code 2.
// Nothing else above this block changes.

/// Note for a search the trade site refuses as too complex (HTTP 400, error code 2: too many filters).
pub const TOO_COMPLEX: &str = "too many seeds for one trade search";

/// One search + fetch of up to `max_items` raw items (fetch `result[]` entries, null ones skipped).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct RawSearch {
    /// Search id from the POST answer (for https://www.pathofexile.com/trade/search/<league>/<id>).
    pub id: Option<String>,
    pub total: u64,
    /// Fetch `result[]` entries ({"id","listing","item"}), in order. Seller fields are never read or logged.
    pub items: Vec<Value>,
    /// Same notes as ListingSet ("trade busy, try again in N s", "no matches", TOO_COMPLEX, ...). None = all fine.
    pub note: Option<String>,
}

impl TradeClient {
    /// Like `search_listings` (limiters for the search + every fetch checked first, never retried), but returns the
    /// search id and the raw fetch entries. `max_items` <= V2_ROWS. `query` is used as is (its own "sort").
    pub fn search_items(&mut self, query: &Value, max_items: usize) -> RawSearch {
        let mut set = RawSearch::default();
        if !query.is_object() {
            set.note = Some("trade: nothing to search for".into());
            return set;
        }
        let max_items = max_items.min(V2_ROWS);
        // the search AND every fetch must fit before the first call: a search without its fetches wastes the limit
        let now = Instant::now();
        let mut fetch = self.fetch.clone();
        for _ in 1..max_items.div_ceil(10) {
            fetch.record_hit(now);
        }
        let fetch_wait = if max_items > 0 { fetch.can_search(now) } else { Ok(()) };
        if let Some(w) = [self.search.can_search(now), fetch_wait].iter().filter_map(|r| r.err()).max() {
            set.note = Some(busy(w));
            return set;
        }

        let url = format!("{TRADE_API}/search/{}", url_part(&self.league));
        let found = match self.call(Lim::Search, &url, Some(query)) {
            Call::Body(b) => b,
            Call::Fail(line) => {
                set.note = Some(line);
                return set;
            }
        };
        let Ok(found) = serde_json::from_str::<Value>(&found) else {
            set.note = Some("trade: unreadable search answer".into());
            return set;
        };
        set.id = found["id"].as_str().filter(|s| !s.is_empty()).map(str::to_string);
        let ids: Vec<String> = found["result"].as_array().map(|a| a.iter().filter_map(Value::as_str).take(max_items).map(url_part).collect()).unwrap_or_default();
        set.total = found["total"].as_u64().unwrap_or(ids.len() as u64);
        if let (Some(qid), false) = (set.id.clone(), ids.is_empty()) {
            for chunk in ids.chunks(10) {
                let url = format!("{TRADE_API}/fetch/{}?query={}", chunk.join(","), url_part(&qid));
                let line = match self.call(Lim::Fetch, &url, None) {
                    Call::Body(b) => match serde_json::from_str::<Value>(&b) {
                        Ok(v) => {
                            set.items.extend(v["result"].as_array().into_iter().flatten().filter(|e| e.is_object()).cloned());
                            continue;
                        }
                        Err(_) => "trade: unreadable fetch answer".to_string(),
                    },
                    Call::Fail(line) => line,
                };
                set.note = Some(line);
                break; // never retried; the items so far stay
            }
        }
        if set.items.is_empty() && set.note.is_none() {
            set.note = Some("no matches".into());
        }
        set
    }
}

/// A 400 answer body with error code 2 = "Query is too complex" (too many filters).
fn too_complex(body: &str) -> bool {
    serde_json::from_str::<Value>(body).is_ok_and(|v| v["error"]["code"].as_u64() == Some(2))
}

/// URL-encode one path part (league name, search id) the way the trade calls do.
pub(crate) fn url_encode(s: &str) -> String {
    url_part(s)
}

#[cfg(test)]
mod v4_tests {
    use super::*;

    #[test]
    fn v4_too_complex_body() {
        assert!(too_complex(include_str!("../samples/jewel/search-40-filters-too-complex.json")));
        assert!(!too_complex(r#"{"error":{"code":1,"message":"x"}}"#));
        assert!(!too_complex("not json"));
    }

    #[test]
    fn v4_search_items_bad_query_and_busy() {
        let mut c = TradeClient::new("Standard");
        assert_eq!(c.search_items(&Value::Null, 10).note.as_deref(), Some("trade: nothing to search for"));
        let now = Instant::now();
        for _ in 0..5 {
            c.search.record_hit(now);
        }
        let r = c.search_items(&json!({"query": {}}), 10);
        assert!(r.note.unwrap().starts_with("trade busy"), "no network call when the limiter says wait");
        assert!(r.items.is_empty() && r.id.is_none());
    }
}

/// How long an unchanged "Search again" reuses the last result instead of a new search.
const REUSE: Duration = Duration::from_secs(30);

/// B47: the reuse key holds the league too (same query, other league = other listings).
fn reuse_key(league: &str, query: &Value) -> String {
    format!("{league}\n{query}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn categories() {
        let it = |class: Option<&str>, base: &str| ParsedItem { item_class: class.map(Into::into), base_type: base.into(), ..Default::default() };
        assert_eq!(category_for(&it(Some("THRUSTING ONE HANDED SWORD"), "JEWELLED FOIL")), Some("weapon.rapier"));
        assert_eq!(category_for(&it(None, "TWO-STONE RING")), Some("accessory.ring"));
        assert_eq!(category_for(&it(None, "GOLDEN PLATE")), Some("armour.chest"));
        assert_eq!(category_for(&it(None, "LEATHER BELT")), Some("accessory.belt"));
        assert_eq!(category_for(&it(None, "LARGE CLUSTER JEWEL")), Some("jewel.cluster"));
        assert_eq!(category_for(&it(None, "")), None);
        let mut odd = it(None, "STRANGE THING");
        assert_eq!(category_for(&odd), None);
        odd.properties = vec!["EVASION RATING: 300".into()];
        assert_eq!(category_for(&odd), Some("armour"));
        assert!(is_local(Some("armour.boots")) && is_local(Some("weapon.wand")));
        assert!(!is_local(Some("armour.quiver")) && !is_local(Some("accessory.ring")) && !is_local(None));
    }

    /// B6: every non-unique armour base in the sample items list gets its own slot category.
    #[test]
    fn every_sample_armour_base_has_a_slot() {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/samples/api/trade-data-items.json");
        let v: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        let mut bad = Vec::new();
        for g in v["result"].as_array().unwrap() {
            let want = match g["id"].as_str() {
                Some("armour") => "armour.",
                Some("accessory") => "accessory.",
                Some("jewel") => "jewel",
                _ => continue,
            };
            for e in g["entries"].as_array().unwrap().iter().filter(|e| e["flags"]["unique"] != true) {
                let base = e["type"].as_str().unwrap().to_uppercase();
                let item = ParsedItem { base_type: base.clone(), properties: vec!["ARMOUR: 100".into()], ..Default::default() };
                match category_for(&item) {
                    Some(c) if c.starts_with(want) && c != "armour" => {}
                    other => bad.push(format!("{base} -> {other:?}")),
                }
            }
        }
        assert!(bad.is_empty(), "bases without a slot category: {bad:?}");
        let it = |b: &str| category_for(&ParsedItem { base_type: b.into(), ..Default::default() });
        assert_eq!(it("CARNAL ARMOUR"), Some("armour.chest"));
        assert_eq!(it("SILKEN WRAP"), Some("armour.chest"));
        assert_eq!(it("GOLDEN WREATH"), Some("armour.helmet"));
        assert_eq!(it("RUNIC CREST"), Some("armour.shield"));
        assert_eq!(it("HYPNOTIC EYE JEWEL"), Some("jewel.abyss"));
        assert_eq!(it("COBALT JEWEL"), Some("jewel.base"));
    }

    /// B21: a huge Retry-After must not panic and must still lock.
    #[test]
    fn stale_state_lockout_not_reused() {
        // B53: a header-less 429 after a 3600 s lockout ended must not lock for 3600 s again
        let t = Instant::now();
        let mut l = RateLimiter::new();
        l.update("5:10:60,15:60:120", "6:10:3600", t);
        let later = t + Duration::from_secs(4000);
        l.on_429(None, later);
        let w = l.can_search(later).expect_err("locked");
        assert!(w <= Duration::from_secs(NO_RETRY_MAX), "stale lockout reused: {w:?}");
        // a lockout still running is kept (only the time left)
        let mut l = RateLimiter::new();
        l.update("5:10:60", "6:10:3600", t);
        l.on_429(None, t + Duration::from_secs(600));
        let w = l.can_search(t + Duration::from_secs(600)).expect_err("locked");
        assert!(w > Duration::from_secs(2900) && w <= Duration::from_secs(3000), "{w:?}");
    }

    #[test]
    fn huge_retry_after_does_not_overflow() {
        let t = Instant::now();
        let mut l = RateLimiter::new();
        l.on_429(Some(u64::MAX), t);
        let w = l.can_search(t).expect_err("locked");
        assert!(w <= Duration::from_secs(2 * 3600), "clamped to 2 h, got {w:?}");
        let mut l = RateLimiter::new();
        l.update("5:10:60", "1:10:4294967295", t);
        assert!(l.can_search(t).is_err());
    }

    /// B5 through the query: literal numbers are not rolled values.
    #[test]
    fn query_min_ignores_literal_numbers() {
        let idx = StatIndex::from_json(r##"{"result":[{"entries":[{"id":"explicit.stat_int","text":"#% increased Evasion Rating per 10 Intelligence"}]}]}"##).unwrap();
        let item = ParsedItem { base_type: "STRANGE THING".into(), explicits: vec!["5% INCREASED EVASION RATING PER 10 INTELLIGENCE".into()], ..Default::default() };
        let q = build_query(&item, &idx);
        assert_eq!(q["query"]["stats"][0]["filters"][0]["value"]["min"], 4.0, "{q}");
    }

    #[test]
    fn min_values() {
        assert_eq!(min_value(&[38.0]), Some(32.0));
        assert_eq!(min_value(&[10.0, 20.0]), Some(12.0));
        assert_eq!(min_value(&[0.5]), Some(0.4));
        assert_eq!(min_value(&[-10.0]), None);
        assert_eq!(min_value(&[]), None);
    }

    #[test]
    fn title_and_url() {
        assert_eq!(title_case("TWO-STONE RING"), "Two-Stone Ring");
        assert_eq!(url_part("Hardcore Covens"), "Hardcore%20Covens");
    }

    #[test]
    fn unknown_base_uses_type_and_skips_count() {
        let idx = StatIndex::from_json(r#"{"result":[{"entries":[{"id":"explicit.stat_3","text":"+# to maximum Life"}]}]}"#).unwrap();
        let item = ParsedItem { base_type: "STRANGE THING".into(), explicits: vec!["+50 TO MAXIMUM LIFE".into(), "XQZ".into()], ..Default::default() };
        let (q, matched, skipped) = query_and_skipped(&item, &idx);
        assert_eq!((matched, skipped), (1, 1));
        assert_eq!(q["query"]["type"], "Strange Thing");
        assert!(q["query"]["filters"]["type_filters"]["filters"].get("category").is_none());
        assert_eq!(q["query"]["stats"][0]["filters"][0]["value"]["min"], 42.0);
    }

    #[test]
    fn limiter_wait_and_fetch_defaults() {
        let t = Instant::now();
        let mut l = RateLimiter::new();
        l.update(DEFAULT_FETCH_RULES, "", t);
        for _ in 0..12 {
            l.record_hit(t);
        }
        let w = l.can_search(t).expect_err("12 in 4 s");
        assert!(w <= Duration::from_secs(4));
        // a response without a state header must not wipe our own hits
        l.update("", "", t);
        assert!(l.can_search(t).is_err());
        // state without rules keeps the known rules
        l.update("", "1:4:0", t + Duration::from_secs(5));
        assert!(l.can_search(t + Duration::from_secs(5)).is_ok());
    }

    #[test]
    fn v2_exact_names() {
        assert_eq!(title_name("VOICE OF THE STORM"), "Voice of the Storm");
        assert_eq!(title_name("KAOM\u{2019}S HEART"), "Kaom's Heart");
        // in the list: exact spelling, small words included
        let q = gem_query("HERALD OF ASH", None, None, false, Sort::Cheapest);
        assert_eq!(q["query"]["type"], "Herald of Ash");
        let q = gem_query("ARC OF OSCILLATING", Some(20), None, false, Sort::Cheapest);
        assert_eq!(q["query"]["type"], json!({"option": "Arc", "discriminator": "alt_y"}), "transfigured gem");
        let q = unique_query("VOICE OF THE STORM", "LAPIS AMULET", Sort::Cheapest);
        assert_eq!((q["query"]["name"].as_str(), q["query"]["type"].as_str()), (Some("Voice of the Storm"), Some("Lapis Amulet")));
        // same name on several bases: the base read wins; a misread base -> the list's base
        let q = unique_query("PRECURSOR'S EMBLEM", "TWO-STONE RING", Sort::Cheapest);
        assert_eq!(q["query"]["type"], "Two-Stone Ring");
        let q = unique_query("TABULA RASA", "SIMPLE R0BE", Sort::Cheapest);
        assert_eq!(q["query"]["type"], "Simple Robe");
        // unique map: type with the trade site's discriminator
        let q = unique_query("ACTON'S NIGHTMARE", "MAP", Sort::Cheapest);
        assert_eq!(q["query"]["type"], json!({"option": "Map", "discriminator": "map"}));
        // not in the list: careful title case
        let q = unique_query("NEW THING OF DOOM", "", Sort::Cheapest);
        assert_eq!(q["query"]["name"], "New Thing of Doom");
        assert!(q["query"].get("type").is_none());
        // blighted maps: the plain base + the blight filter
        let q = map_query("BLIGHTED CEMETERY MAP", Some(16), Sort::Cheapest);
        assert_eq!(q["query"]["type"], "Cemetery Map");
        assert_eq!(q["query"]["filters"]["map_filters"]["filters"]["map_blighted"]["option"], "true");
        let q = map_query("BLIGHT-RAVAGED MAP", None, Sort::Cheapest);
        assert_eq!(q["query"]["type"], json!({"option": "Map", "discriminator": "map"}));
        assert_eq!(q["query"]["filters"]["map_filters"]["filters"]["map_uberblighted"]["option"], "true");
    }

    #[test]
    fn v2_indexed_edges() {
        assert_eq!(parse_indexed("2024-02-29T00:00:00Z"), Some(1_709_164_800));
        assert_eq!(parse_indexed("2025-02-29T00:00:00Z"), None, "no leap day");
        assert_eq!(parse_indexed("2026-11-16T10:15:29-01:00"), Some(1_794_824_129 + 3600));
        assert_eq!(parse_indexed("2026-11-16T10:15:29+0100"), None);
        assert_eq!(parse_indexed("2026-11-16T10:15:29"), None, "no zone");
        assert_eq!(parse_indexed("2026-11-16T10:15:29.Z"), None);
        assert_eq!(parse_indexed("2026-11-16T10:15:29+0\u{e9}:00"), None, "no panic on non-ASCII");
        assert_eq!(parse_indexed("+026-11-16T10:15:29Z"), None);
        assert_eq!(lead_num("+20%"), Some(20));
        assert_eq!(lead_num("21 (Max)"), Some(21));
        assert_eq!(lead_num("x"), None);
    }

    #[test]
    fn v2_listing_gem_props_and_rare_dedup() {
        let j = json!({"result": [{"listing": {"price": {"amount": 2, "currency": "divine"}}, "item": {"ilvl": 84, "properties": [
            {"name": "Level", "values": [["21 (Max)", 0]], "type": 5}, {"name": "Quality", "values": [["+23%", 1]], "type": 6}]}}]});
        let r = &parse_listings(&j)[0];
        assert_eq!((r.gem_level, r.gem_quality, r.item_level, r.indexed), (Some(21), Some(23), Some(84), None));
        let row = |id: &str| FilterRow { stat_id: id.into(), enabled: true, min: Some(f64::NAN), ..Default::default() };
        let q = rare_query(&[row("explicit.a"), row("explicit.a")], None, "", Sort::Cheapest);
        assert_eq!(q["query"]["stats"][0]["filters"], json!([{"id": "explicit.a"}]), "repeat dropped, NaN min left out");
        assert!(q["query"].get("type").is_none());
    }

    #[test]
    fn v2_exchange_edges() {
        let set = parse_exchange(&json!({"result": {}}), "divine", "chaos", Some(0.0));
        assert!(set.rows.is_empty() && set.note.is_some(), "bad ninja rate: no marker: {set:?}");
        let set = parse_exchange(&json!({"result": []}), "divine", "chaos", Some(100.0));
        assert_eq!((set.rows.len(), set.rows[0].market, set.total), (1, true, 0), "result not a map: only the marker");
    }

    /// The limiters are checked before any network: these never send a request.
    #[test]
    fn v2_client_limits_without_network() {
        let t = Instant::now();
        let mut c = TradeClient::new("Covens");
        // 11 of 12 fetch slots used: room for 1 fetch, not the 2 a v2 search needs
        for _ in 0..11 {
            c.fetch.record_hit(t);
        }
        let q = unique_query("TABULA RASA", "SIMPLE ROBE", Sort::Cheapest);
        let s = c.search_listings(&q, Sort::Newest);
        assert!(s.note.as_deref().is_some_and(|n| n.starts_with("trade busy, try again in")), "{s:?}");
        assert_eq!(s.sort, Sort::Newest);

        // a 429 elsewhere also locks the exchange (call() locks all three; same here by hand)
        let mut c = TradeClient::new("Covens");
        c.exchange.on_429(Some(30), Instant::now());
        let b = c.exchange("divine", "chaos", Some(120.0));
        assert!(b.note.as_deref().is_some_and(|n| n.starts_with("trade busy")), "{b:?}");
        assert!(c.search_listings(&Value::Null, Sort::Cheapest).note.is_some());

        // unchanged "Search again" reuses the last result (the stored body has the sort set)
        let mut c = TradeClient::new("Covens");
        let mut sent = q.clone();
        sent["sort"] = sort_json(Sort::Cheapest);
        let cached = ListingSet { total: 3, note: Some("cached".into()), ..Default::default() };
        c.last = Some((reuse_key("Covens", &sent), Instant::now(), cached.clone()));
        assert_eq!(c.search_listings(&q, Sort::Cheapest), cached);
    }

    /// B47: after a league change the same query is NOT answered from the old league's result.
    #[test]
    fn v2r1_reuse_key_includes_league() {
        let q = unique_query("TABULA RASA", "SIMPLE ROBE", Sort::Cheapest);
        let cached = ListingSet { total: 3, note: Some("cached".into()), ..Default::default() };
        let mut c = TradeClient::new("Covens");
        c.search.on_429(Some(30), Instant::now()); // locked: a real search would only say "busy", never hit the net
        let first = c.search_listings(&q, Sort::Cheapest);
        assert!(first.note.as_deref().is_some_and(|n| n.starts_with("trade busy")), "{first:?}");
        // pretend the last good search was this query in Covens
        let mut sent = q.clone();
        sent["sort"] = sort_json(Sort::Cheapest);
        c.last = Some((reuse_key("Covens", &sent), Instant::now(), cached.clone()));
        assert_eq!(c.search_listings(&q, Sort::Cheapest), cached, "same league: reused");
        c.league = "Standard".into();
        let other = c.search_listings(&q, Sort::Cheapest);
        assert_ne!(other, cached, "other league must not get the Covens rows");
        assert!(other.note.as_deref().is_some_and(|n| n.starts_with("trade busy")), "{other:?}");
    }

    /// crash-4: a 429 without Retry-After never locks for the 1-hour search rule lockout.
    #[test]
    fn v2r1_429_without_retry_after_is_short() {
        let t = Instant::now();
        // own endpoint, default search rules (largest rule lockout 3600 s): capped
        let mut l = RateLimiter::new();
        l.update(DEFAULT_SEARCH_RULES, "", t);
        l.on_429(None, t);
        let w = l.can_search(t).expect_err("locked");
        assert!(w <= Duration::from_secs(NO_RETRY_MAX), "own endpoint capped, got {w:?}");
        // an active state lockout of the endpoint itself still wins (it already locked in update)
        let mut l = RateLimiter::new();
        l.update(DEFAULT_SEARCH_RULES, "6:10:900", t);
        l.on_429(None, t);
        assert!(l.can_search(t + Duration::from_secs(899)).is_err());
        // the other endpoints: fixed short lock, not their own rule lockouts
        let mut c = TradeClient::new("Covens");
        c.lock_all_429(Lim::Exchange, None, t);
        for (name, lim) in [("search", &c.search), ("fetch", &c.fetch), ("exchange", &c.exchange)] {
            let w = lim.can_search(t).expect_err(name);
            assert!(w <= Duration::from_secs(NO_RETRY_MAX), "{name} locked for {w:?}");
        }
        assert!(c.search.can_search(t + Duration::from_secs(NO_RETRY_OTHER + 1)).is_ok(), "search free after 60 s");
        assert!(c.fetch.can_search(t + Duration::from_secs(NO_RETRY_OTHER + 1)).is_ok(), "fetch free after 60 s");
        // a Retry-After is used as is for all three
        let mut c = TradeClient::new("Covens");
        c.lock_all_429(Lim::Search, Some(120), t);
        assert!(c.fetch.can_search(t + Duration::from_secs(119)).is_err() && c.fetch.can_search(t + Duration::from_secs(121)).is_ok());
    }

    /// Live: 1 search + up to 2 fetches + 1 exchange. `cargo test --lib trade::tests::v2_live -- --ignored`
    #[test]
    #[ignore]
    fn v2_live() {
        let mut c = TradeClient::new("Covens");
        let s = c.search_listings(&unique_query("TABULA RASA", "SIMPLE ROBE", Sort::Cheapest), Sort::Cheapest);
        eprintln!("search: total {} rows {} note {:?} first {:?}", s.total, s.rows.len(), s.note, s.rows.first());
        assert!(s.note.is_none() && !s.rows.is_empty() && s.rows.len() <= V2_ROWS);
        let b = c.exchange("divine", "chaos", Some(120.0));
        eprintln!("exchange: total {} rows {} dropped {} note {:?}", b.total, b.rows.len(), b.dropped, b.note);
        assert!(b.note.is_none() || b.rows.iter().any(|o| o.market));
    }

    #[test]
    fn summary_text() {
        let rates = HashMap::from([("chaos".to_string(), 1.0), ("divine".to_string(), 100.0)]);
        let l = |a: f64, c: &str| json!({"listing": {"price": {"amount": a, "currency": c}, "account": {"name": "Secret"}}});
        let j = json!({"result": [l(2.0, "divine"), l(3.0, "chaos"), l(1.0, "chaos"), l(5.0, "chaos"), l(4.0, "chaos"), l(9.0, "chaos"), {"listing": null}]});
        let r = summarize_listings(&j, 77, &rates);
        assert_eq!((r.chaos_min, r.chaos_max), (Some(1.0), Some(9.0)));
        let text = r.lines.join(" | ");
        assert!(text.contains("Cheapest: 1c, 3c, 4c, 5c, 9c") && text.contains("77 listed") && !text.contains("Secret"), "{text}");
        assert!(!r.low_confidence);
        let r = summarize_listings(&json!({"result": [l(1.0, "mystery")]}), 1, &rates);
        assert!(r.lines[0].contains("no matches") && r.chaos_min.is_none());
        assert!(summarize_listings(&Value::Null, 0, &rates).lines[0].contains("no matches"));
    }
}

// ======================= B72 heist contracts / blueprints (owner of this block: heist builder) =======================
// Filter ids from /api/trade/data/filters (cached samples/api/trade-data-filters.json): heist_filters.heist_<job>
// (min/max), heist_wings, heist_max_wings; map_filters.area_level (min/max). Live-checked: samples/api/heist-*.json.

/// Similar area level, the trade site's own contract brackets (static "Heist" group): 68-72, 73-77, 78-82, 83+.
pub fn heist_area_range(level: u32) -> (u32, Option<u32>) {
    match level {
        0..=72 => (level.min(68), Some(72)),
        73..=77 => (73, Some(77)),
        78..=82 => (78, Some(82)),
        _ => (83, None),
    }
}

/// Contract / blueprint search: query.type = the base ("Contract: Underbelly"), each job at its exact level,
/// blueprint wings (revealed min, total exact), area level in its bracket; status online, sale_type priced, sort.
pub fn heist_query(h: &crate::heist::HeistItem, sort: Sort) -> Value {
    let mut q = base_query(sort);
    q["query"]["type"] = type_query(&h.base);
    let mut heist = json!({});
    for (job, lvl) in &h.jobs {
        let id = format!("heist_{}", job.to_lowercase().replace([' ', '-'], "_"));
        heist[id] = json!({ "min": lvl, "max": lvl });
    }
    if let Some((revealed, total)) = h.wings {
        heist["heist_wings"] = json!({ "min": revealed });
        heist["heist_max_wings"] = json!({ "min": total, "max": total });
    }
    if heist.as_object().is_some_and(|m| !m.is_empty()) {
        q["query"]["filters"]["heist_filters"] = json!({ "filters": heist });
    }
    if let Some(l) = h.area_level {
        let area = match heist_area_range(l) {
            (lo, Some(hi)) => json!({ "min": lo, "max": hi }),
            (lo, None) => json!({ "min": lo }),
        };
        q["query"]["filters"]["map_filters"] = json!({ "filters": { "area_level": area } });
    }
    q
}

/// Heist target as read (OCR upper case) -> (exact name from the trade items list, else title case; the base
/// when the target is a unique item, e.g. a replica).
pub fn heist_target(read: &str) -> (String, Option<String>) {
    let n = item_names();
    if let Some((name, bases)) = n.uniques.get(&name_key(read)) {
        return (name.clone(), bases.first().map(|(t, _)| t.clone()));
    }
    match n.types.get(&name_key(read)) {
        Some((ty, _)) => (ty.clone(), None),
        None => (title_name(read), None),
    }
}

#[cfg(test)]
mod heist_tests {
    use super::*;
    use crate::heist::HeistItem;

    #[test]
    fn area_brackets() {
        assert_eq!(heist_area_range(68), (68, Some(72)));
        assert_eq!(heist_area_range(72), (68, Some(72)));
        assert_eq!(heist_area_range(60), (60, Some(72)));
        assert_eq!(heist_area_range(75), (73, Some(77)));
        assert_eq!(heist_area_range(82), (78, Some(82)));
        assert_eq!(heist_area_range(83), (83, None));
    }

    #[test]
    fn query_shape() {
        let h = HeistItem { base: "Contract: Underbelly".into(), jobs: vec![("Counter-Thaumaturgy".into(), 1)], area_level: Some(83), ..Default::default() };
        let q = heist_query(&h, Sort::Cheapest);
        assert_eq!(q["query"]["type"], "Contract: Underbelly");
        assert_eq!(q["query"]["filters"]["heist_filters"]["filters"]["heist_counter_thaumaturgy"], json!({"min": 1, "max": 1}));
        assert_eq!(q["query"]["filters"]["map_filters"]["filters"]["area_level"], json!({"min": 83}));
        assert_eq!(q["sort"], json!({"price": "asc"}));
        assert!(q["query"]["filters"]["type_filters"].is_null(), "no rarity filter: contracts of any rarity");
        let b = HeistItem { base: "Blueprint: Bunker".into(), wings: Some((1, 4)), ..Default::default() };
        let q = heist_query(&b, Sort::Newest);
        assert_eq!(q["query"]["filters"]["heist_filters"]["filters"], json!({"heist_wings": {"min": 1}, "heist_max_wings": {"min": 4, "max": 4}}));
        assert!(q["query"]["filters"]["map_filters"].is_null());
    }

    /// The quick view of a contract with no network: ninja offline, trade locked by a 429 -> no call is sent.
    #[test]
    fn contract_quick_view_offline() {
        let off: crate::types::FetchFn = Box::new(|_: &str| Err(crate::types::AppError::Network("off".into())));
        let mut trade = TradeClient::new("Covens");
        trade.lock_all_429(Lim::Search, Some(120), Instant::now());
        let mut p = crate::pricing::Pricer { ninja: crate::ninja::NinjaCache::new("Covens", off), trade };
        let it = crate::types::ParsedItem {
            rarity: crate::types::Rarity::Rare,
            name: "TORMENT BOND".into(),
            base_type: "CONTRACT: UNDERBELLY".into(),
            properties: vec!["HEIST TARGET: MIRROR OF TEKLATIPITZI (HIGH VALUE)".into(), "AREA LEVEL: 68".into()],
            requirements: vec!["REQUIRES DEMOLITION (LEVEL )".into()],
            ..Default::default()
        };
        assert_eq!(crate::pricing::route(&it), crate::pricing::Route::Heist, "never the rare window");
        let v = crate::pricing::price_quick_in(&it, &mut p, true);
        assert_eq!(v.title, "TORMENT BOND");
        assert_eq!(v.lines[..2], ["Demolition 1, area level 68-72".to_string(), "Target: Mirror of Teklatipitzi - target not priced".into()]);
        assert!(v.lines[2].starts_with("trade busy"), "{:?}", v.lines);
        assert!(matches!(&v.rows, crate::v2types::QuickRows::Listings(s) if s.rows.is_empty()));
        let v = crate::pricing::price_quick_in(&it, &mut p, false);
        assert_eq!(v.lines[1], format!("Target: Mirror of Teklatipitzi - {}", crate::pricing::NO_NINJA_LEAGUE));
    }

    #[test]
    fn target_names() {
        assert_eq!(heist_target("MIRROR OF TEKLATIPITZI"), ("Mirror of Teklatipitzi".to_string(), None));
        assert_eq!(heist_target("SOME NEW IDOL").0, "Some New Idol");
    }
}

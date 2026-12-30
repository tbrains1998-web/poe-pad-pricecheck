//! poe.ninja prices (owner: ninja builder). Endpoints/fields/pitfalls: recon/prices.md section 2 + 5.
//!
//! URLs (exact shape; tests map them to samples/api/ninja-{exchange|item|currency}-{Type}.json):
//!   exchange: {NINJA_BASE}/poe1/api/economy/exchange/current/overview?league={L}&type={T}
//!   item:     {NINJA_BASE}/poe1/api/economy/stash/current/item/overview?league={L}&type={T}
//!   currency: {NINJA_BASE}/poe1/api/economy/stash/current/currency/overview?league={L}&type={T}
//! League is URL-encoded (space -> %20).
//!
//! Rules:
//! - Fetch a category lazily (only when an item needs it), cache it in memory for 30 min. One GET per
//!   category per 30 min at most, never per key press. Fetch errors -> treat as "no data" for this press.
//! - Names match case-insensitively; normalise U+2019 to ASCII apostrophe.
//! - Currency/Fragment: exchange overview first (manager decision, BUGS.md: the real bulk market); the stash
//!   currency overview (`chaosEquivalent`) only for names the exchange lacks. Exchange lines with
//!   volumePrimaryValue < LOW_VOLUME are low confidence. Divine rate = exchange `core.rates.divine` (manager decision, BUGS.md).
//!   Exchange: join lines[].id -> items[].id for the name; price = primaryValue (chaos).
//! - Uniques: links 6/5 pick that line; else the `links: null` line. Several variants and no way to tell ->
//!   chaos_min/max = range, add a line containing "variant?".
//! - Gems: exact gemLevel + gemQuality (None = 0/no quality line) + corrupted, else nearest lower level.
//! - low_confidence = listingCount < 5 (item overview); add a line saying so.
//! - Display price with `pricing::format_chaos`.

use crate::pricing::format_chaos;
use crate::types::{FetchFn, ParsedItem, PriceResult, PriceSource, Rarity};
use serde_json::Value;
use std::collections::HashMap;
use std::time::{Duration, Instant};

pub const NINJA_BASE: &str = "https://poe.ninja";

const CACHE_TTL: Duration = Duration::from_secs(30 * 60);
/// A failed fetch is retried on a later press, but not more than once a minute.
const ERROR_TTL: Duration = Duration::from_secs(60);
const LOW_LISTINGS: u64 = 5;
/// Exchange lines trading less than this (volumePrimaryValue) are marked low confidence.
const LOW_VOLUME: f64 = 50.0;
/// Hard cap on poe.ninja GETs for one key press (route sources + the divine rate). Enforced in `category()`.
const MAX_GETS_PER_PRESS: u32 = 4;
/// Conquerors whose influenced maps poe.ninja lists as "Drox Map (Tier 16)".
const CONQUERORS: [&str; 4] = ["al-hezmin", "baran", "drox", "veritania"];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Exchange,
    Item,
    Currency,
}
type Src = (Kind, &'static str);

const CUR_CURRENCY: Src = (Kind::Currency, "Currency");
const EX_CURRENCY: Src = (Kind::Exchange, "Currency");
const CUR_FRAGMENT: Src = (Kind::Currency, "Fragment");
const EX_FRAGMENT: Src = (Kind::Exchange, "Fragment");
const EX_CARD: Src = (Kind::Exchange, "DivinationCard");

/// One price line from any of the three endpoints. Names are normalised (see `norm`).
#[derive(Clone, Debug, Default)]
struct Line {
    name: String,
    base: String,
    variant: Option<String>,
    links: Option<u32>,
    gem_level: Option<u32>,
    gem_quality: Option<u32>,
    corrupted: bool,
    chaos: f64,
    listings: Option<u64>,
    /// Exchange `volumePrimaryValue`.
    volume: Option<f64>,
    trade_id: Option<String>,
    /// Item overview `levelRequired` (BaseType / Wombgift lines): the price is for item level >= this.
    level_req: Option<u32>,
}

#[derive(Default)]
struct Category {
    lines: Vec<Line>,
    /// Chaos per divine from exchange `core.rates.divine`.
    divine_chaos: Option<f64>,
}

pub struct NinjaCache {
    pub league: String,
    fetch: FetchFn,
    /// url -> (fetched at, parsed data; None = fetch/parse failed)
    cache: HashMap<String, (Instant, Option<Category>)>,
    /// GETs still allowed in this press; reset by the public entry points.
    gets_left: u32,
}

/// Lower case, U+2018/U+2019 -> ', whitespace collapsed.
fn norm(s: &str) -> String {
    let folded: String = s
        .replace(['\u{2019}', '\u{2018}'], "'")
        .to_lowercase()
        .chars()
        // "Black Mórrigan", "Mjölner": OCR may or may not keep the accent, so fold it on both sides.
        .map(|c| match c {
            'á' | 'à' | 'â' | 'ä' => 'a',
            'é' | 'è' | 'ê' | 'ë' => 'e',
            'í' | 'ì' | 'î' | 'ï' => 'i',
            'ó' | 'ò' | 'ô' | 'ö' => 'o',
            'ú' | 'ù' | 'û' | 'ü' => 'u',
            c => c,
        })
        .collect();
    folded.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn has_word(s: &str, w: &str) -> bool {
    s.split(|c: char| !(c.is_alphanumeric() || c == '\'' || c == '-')).any(|x| x == w)
}

/// Every number (digits, '.') -> "#", so "+2 to x" matches poe.ninja's "+# to x".
fn hash_nums(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if c.is_ascii_digit() || (c == '.' && out.ends_with('#')) {
            if !out.ends_with('#') {
                out.push('#');
            }
        } else {
            out.push(c);
        }
    }
    out
}

fn url_encode(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => (b as char).to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}

fn url_for(league: &str, (kind, ty): Src) -> String {
    let path = match kind {
        Kind::Exchange => "exchange/current/overview",
        Kind::Item => "stash/current/item/overview",
        Kind::Currency => "stash/current/currency/overview",
    };
    format!("{NINJA_BASE}/poe1/api/economy/{path}?league={}&type={ty}", url_encode(league))
}

fn num(v: &Value) -> Option<f64> {
    v.as_f64().filter(|f| f.is_finite() && *f >= 0.0)
}
fn small(v: &Value) -> Option<u32> {
    v.as_u64().and_then(|n| u32::try_from(n).ok())
}

fn parse_category(kind: Kind, body: &str) -> Option<Category> {
    let v: Value = serde_json::from_str(body).ok()?;
    let empty = vec![];
    let lines = v["lines"].as_array().unwrap_or(&empty);
    let mut cat = Category::default();
    match kind {
        Kind::Exchange => {
            let names: HashMap<&str, &str> = v["items"]
                .as_array()
                .unwrap_or(&empty)
                .iter()
                .filter_map(|i| Some((i["id"].as_str()?, i["name"].as_str()?)))
                .collect();
            for l in lines {
                let (Some(id), Some(chaos)) = (l["id"].as_str(), num(&l["primaryValue"])) else { continue };
                let Some(name) = names.get(id) else { continue };
                let volume = num(&l["volumePrimaryValue"]);
                cat.lines.push(Line { name: norm(name), chaos, volume, trade_id: Some(id.to_string()), ..Default::default() });
            }
            cat.divine_chaos = num(&v["core"]["rates"]["divine"]).filter(|r| *r > 0.0).map(|r| 1.0 / r);
        }
        Kind::Currency => {
            let ids: HashMap<String, &str> = v["currencyDetails"]
                .as_array()
                .unwrap_or(&empty)
                .iter()
                .filter_map(|d| Some((norm(d["name"].as_str()?), d["tradeId"].as_str()?)))
                .collect();
            for l in lines {
                let (Some(name), Some(chaos)) = (l["currencyTypeName"].as_str(), num(&l["chaosEquivalent"])) else { continue };
                let name = norm(name);
                let trade_id = ids.get(&name).map(|s| s.to_string());
                let listings = [&l["receive"], &l["pay"]].iter().filter_map(|s| s["listing_count"].as_u64()).max();
                cat.lines.push(Line { name, chaos, trade_id, listings, ..Default::default() });
            }
        }
        Kind::Item => {
            for l in lines {
                let (Some(name), Some(chaos)) = (l["name"].as_str(), num(&l["chaosValue"])) else { continue };
                cat.lines.push(Line {
                    name: norm(name),
                    base: l["baseType"].as_str().map(norm).unwrap_or_default(),
                    variant: l["variant"].as_str().filter(|s| !s.is_empty()).map(String::from),
                    links: small(&l["links"]).filter(|n| *n > 0),
                    gem_level: small(&l["gemLevel"]),
                    gem_quality: small(&l["gemQuality"]),
                    corrupted: l["corrupted"].as_bool().unwrap_or(false),
                    chaos,
                    listings: l["listingCount"].as_u64(),
                    volume: None,
                    trade_id: None,
                    level_req: small(&l["levelRequired"]).filter(|n| *n > 0),
                });
            }
        }
    }
    Some(cat)
}

/// Unique beast names as poe.ninja lists them (Beast overview, itemClass 3), already `norm`ed.
/// shortcut: fixed list from the Covens sample; a new unique beast still works when the class line is read.
const UNIQUE_BEASTS: [&str; 5] = [
    "black morrigan",
    "farrul, first of the plains",
    "fenumus, first of the night",
    "craiceann, first of the deep",
    "saqawal, first of the sky",
];

/// Beasts by class line ("CAPTURED BEAST") or a unique beast name. Also used by `pricing::route`, so rare
/// beasts go to poe.ninja's Beast list instead of trade.
pub fn is_beast(item: &ParsedItem) -> bool {
    has_word(&norm(item.item_class.as_deref().unwrap_or("")), "beast") || UNIQUE_BEASTS.contains(&norm(&item.name).as_str())
}

/// Which categories to look in for this item, in order. At most 3 sources; with the divine rate one press
/// costs at most MAX_GETS_PER_PRESS (4) GETs, and `category()` enforces that cap.
fn sources(item: &ParsedItem) -> Vec<Src> {
    use Kind::*;
    let base = norm(if item.base_type.trim().is_empty() { &item.name } else { &item.base_type });
    let b = base.as_str();
    let w = |x: &str| has_word(b, x);
    let class = norm(item.item_class.as_deref().unwrap_or(""));
    let cw = |x: &str| has_word(&class, x);
    // Viscera (this league's body-part items) by the class line, whatever rarity colour they show.
    // shortcut: the tooltip's class text for these is unverified (ninja itemType Head/Torso/Upper Limb...).
    if cw("viscera") || ["head", "torso", "upper limb", "lower limb"].contains(&class.as_str()) {
        return vec![(Item, "Viscera")];
    }
    // Before the rarity match: unique beasts show the unique colour, corpses the currency frame.
    if is_beast(item) {
        return vec![(Item, "Beast")];
    }
    let corpse_word = has_word(&norm(&item.name), "corpse") || w("corpse");
    if cw("corpse") || cw("corpses") || (item.rarity == Rarity::Currency && corpse_word) {
        return vec![(Item, "Corpse")];
    }
    if b.contains("valdo map") {
        return vec![(Item, "ValdoMap")];
    }
    if b.ends_with("cluster jewel") && matches!(item.rarity, Rarity::Normal | Rarity::Magic) {
        return vec![(Item, "ClusterJewel")];
    }
    match item.rarity {
        Rarity::Gem => return vec![(Item, "SkillGem"), (Item, "ImbuedGem")],
        Rarity::DivinationCard => return vec![(Exchange, "DivinationCard")],
        Rarity::Unique => {
            return if w("map") {
                vec![(Item, "UniqueMap")]
            } else if w("flask") {
                vec![(Item, "UniqueFlask")]
            } else if w("jewel") {
                vec![(Item, "UniqueJewel")]
            } else if w("tincture") {
                vec![(Item, "UniqueTincture")]
            } else if w("relic") {
                vec![(Item, "UniqueRelic")]
            } else if ["ring", "amulet", "belt", "talisman", "sash", "vise"].iter().any(|x| w(x)) {
                vec![(Item, "UniqueAccessory")]
            } else if w("quiver") || item.item_class.is_some() {
                vec![(Item, "UniqueWeapon"), (Item, "UniqueArmour")]
            } else {
                // armour has no class line; weapon/accessory as fallback in case the class line was missed
                vec![(Item, "UniqueArmour"), (Item, "UniqueWeapon"), (Item, "UniqueAccessory")]
            };
        }
        _ => {}
    }
    let is_map = w("map");
    if is_map {
        // magic names keep "Blighted" in the name even when the base guess drops it
        let nb = format!("{} {b}", norm(&item.name));
        return vec![if has_word(&nb, "blight-ravaged") {
            (Item, "BlightRavagedMap")
        } else if has_word(&nb, "blighted") {
            (Item, "BlightedMap")
        } else {
            (Item, "Map")
        }];
    }
    if w("wombgift") {
        return vec![(Item, "Wombgift")];
    }
    if matches!(item.rarity, Rarity::Magic | Rarity::Rare) {
        return vec![];
    }
    let starts = |x: &str| b.starts_with(x);
    let one = |t: &'static str| vec![(Exchange, t)];
    if starts("vial of") {
        vec![(Item, "Vial")]
    } else if w("incubator") {
        vec![(Item, "Incubator")]
    } else if b.ends_with("'s memory") {
        vec![(Item, "Memory")]
    } else if w("scarab") {
        one("Scarab")
    } else if w("essence") || b == "remnant of corruption" {
        one("Essence")
    } else if w("fossil") {
        one("Fossil")
    } else if w("resonator") {
        one("Resonator")
    } else if b.ends_with(" oil") {
        one("Oil")
    } else if b.contains("delirium orb") {
        one("DeliriumOrb")
    } else if starts("omen of") {
        one("Omen")
    } else if starts("tattoo of") {
        one("Tattoo")
    } else if w("astrolabe") && !w("amulet") {
        one("Astrolabe")
    } else if starts("runegraft") {
        one("Runegraft")
    } else if starts("allflame ember") {
        one("AllflameEmber")
    } else if w("thread") {
        one("Thread")
    } else if b.contains("enshrouding crystal") {
        one("EnshroudingCrystal")
    } else if w("ducat") {
        one("Ducat")
    } else if ["burial medallion", "astragali", "exotic coinage", "scrap metal"].contains(&b) {
        one("Artifact")
    } else if w("invitation") {
        vec![(Item, "Invitation")]
    } else if ["splinter", "fragment", "emblem", "breachstone", "key", "vessel", "simulacrum", "writ"].iter().any(|x| w(x))
        // conqueror crests are "Drox's Crest"; "Runic Crest" is a shield base
        || b.ends_with("'s crest")
        || b.contains("offering to the goddess")
        || b.contains("zorath's eye")
        || b.starts_with("an audience with")
        || starts("sacrifice at")
        || starts("mortal ")
    {
        vec![EX_FRAGMENT, CUR_FRAGMENT]
    } else if item.stack_size.is_some() {
        // Stacked: currency or a divination card (detect never gives the card colour, parse says Currency).
        vec![EX_CURRENCY, CUR_CURRENCY, EX_CARD]
    } else if item.rarity == Rarity::Normal {
        vec![EX_FRAGMENT, CUR_FRAGMENT, (Item, "BaseType")]
    } else {
        vec![EX_CURRENCY, CUR_CURRENCY, CUR_FRAGMENT]
    }
}

/// Best gem line: corrupted state, then exact/nearest-lower level, then exact/nearest-lower quality.
fn best_gem<'a>(lines: &'a [Line], item: &ParsedItem) -> Option<&'a Line> {
    let il = item.gem_level.unwrap_or(1) as i64;
    let iq = item.quality.unwrap_or(0) as i64;
    lines.iter().max_by_key(|l| {
        let lv = l.gem_level.unwrap_or(1) as i64;
        let q = l.gem_quality.unwrap_or(0) as i64;
        (
            l.corrupted == item.corrupted,
            lv == il,
            lv <= il,
            if lv <= il { lv } else { -lv },
            q == iq,
            q <= iq,
            if q <= iq { q } else { -q },
        )
    })
}

fn label(l: &Line) -> String {
    l.variant.clone().unwrap_or_else(|| "plain".to_string())
}

/// Every text row of the item, `norm`ed: mods, properties and the raw rows (parse drops enchant blocks).
fn mod_rows(item: &ParsedItem) -> Vec<String> {
    item.implicits.iter().chain(&item.explicits).chain(&item.properties).chain(&item.raw_rows).map(|r| norm(r)).collect()
}

/// The conqueror named in a map's mods ("Area is influenced by Drox, the Warlord"), if any.
/// shortcut: matches the name anywhere in the mod rows; the exact in-game wording is unverified.
fn conqueror(item: &ParsedItem) -> Option<&'static str> {
    let rows: Vec<String> = item.implicits.iter().chain(&item.explicits).map(|r| norm(r)).collect();
    CONQUERORS.into_iter().find(|c| rows.iter().any(|r| has_word(r, c)))
}

/// Cluster jewel lines (same base) narrowed by the read enchant: "Adds N Passive Skills" -> variant
/// "N passives", "Added Small Passive Skills grant: X" -> line name X (", " joins two grants).
/// Nothing readable -> all lines of the base (the caller shows a range).
fn cluster_hits(item: &ParsedItem, lines: &[Line]) -> Vec<Line> {
    let rows = mod_rows(item);
    let passives = rows.iter().find_map(|r| {
        let rest = r.split("adds ").nth(1)?;
        let n: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
        if rest[n.len()..].trim_start().starts_with("passive skill") { n.parse::<u32>().ok() } else { None }
    });
    let mut set = lines.to_vec();
    if let Some(n) = passives {
        let v = format!("{n} passives");
        let s: Vec<Line> = set.iter().filter(|l| l.variant.as_deref() == Some(v.as_str())).cloned().collect();
        if !s.is_empty() {
            set = s;
        }
    }
    // whole grant text only: "10% increased damage" must not match "minions deal 10% increased damage"
    let granted_row = |p: &str| rows.iter().any(|r| r == p || r.ends_with(&format!(": {p}")));
    let granted: Vec<Line> = set.iter().filter(|l| l.name.split(", ").all(granted_row)).cloned().collect();
    if !granted.is_empty() {
        set = granted;
    }
    set
}

impl NinjaCache {
    pub fn new(league: &str, fetch: FetchFn) -> NinjaCache {
        NinjaCache { league: league.to_string(), fetch, cache: HashMap::new(), gets_left: MAX_GETS_PER_PRESS }
    }

    /// Cached category data; fetches at most once per CACHE_TTL (failures once per ERROR_TTL), and at
    /// most `gets_left` times per press (over the cap: stale data if any, else None, nothing cached).
    fn category(&mut self, src: Src) -> Option<&Category> {
        let url = url_for(&self.league, src);
        let now = Instant::now();
        let fresh = match self.cache.get(&url) {
            Some((at, Some(_))) => now.duration_since(*at) < CACHE_TTL,
            Some((at, None)) => now.duration_since(*at) < ERROR_TTL,
            None => false,
        };
        if !fresh && self.gets_left == 0 {
            return self.cache.get(&url).and_then(|(_, d)| d.as_ref());
        }
        if !fresh {
            self.gets_left -= 1;
            let mut data = (self.fetch)(&url).ok().and_then(|body| parse_category(src.0, &body));
            // Only these overviews bucket prices by item level; elsewhere levelRequired is the wear requirement.
            if !["BaseType", "Wombgift", "ClusterJewel"].contains(&src.1) {
                data.iter_mut().flat_map(|c| c.lines.iter_mut()).for_each(|l| l.level_req = None);
            }
            self.cache.insert(url.clone(), (now, data));
        }
        self.cache.get(&url).and_then(|(_, d)| d.as_ref())
    }

    /// First source (in route order) that has lines named like the item. Stash currency lines with
    /// fewer than LOW_LISTINGS listings are only used when no later source has the item.
    fn find(&mut self, item: &ParsedItem, srcs: &[Src]) -> Option<Vec<Line>> {
        let name = norm(&item.name);
        let base = norm(&item.base_type);
        let unique = item.rarity == Rarity::Unique;
        let tier = crate::parse::map_tier(item);
        let conq = conqueror(item);
        let mut thin: Option<Vec<Line>> = None;
        for &src in srcs {
            let Some(cat) = self.category(src) else { continue };
            let pick = |f: &dyn Fn(&Line) -> bool| -> Vec<Line> { cat.lines.iter().filter(|l| f(l)).cloned().collect() };
            if src.1 == "ClusterJewel" {
                let hits = cluster_hits(item, &pick(&|l| l.base == base));
                return (!hits.is_empty()).then_some(hits);
            }
            if src.1 == "ValdoMap" {
                // lines are "map name + reward (variant)"; the random name rarely repeats, the reward does
                let rows = mod_rows(item);
                let by_reward = pick(&|l| l.variant.as_deref().is_some_and(|v| rows.iter().any(|r| r.contains(&norm(v)))));
                let named: Vec<Line> = by_reward.iter().filter(|l| l.name == name).cloned().collect();
                let hits = if !named.is_empty() { named } else if !by_reward.is_empty() { by_reward } else { pick(&|l| l.name == name) };
                return (!hits.is_empty()).then_some(hits);
            }
            // generic maps are listed as "Map (Tier 16)" / "Blighted Map (Tier 16)" / "Blight-ravaged Map (Tier 16)"
            let generic = match src.1 {
                "Map" => Some("map"),
                "BlightedMap" => Some("blighted map"),
                "BlightRavagedMap" => Some("blight-ravaged map"),
                _ => None,
            };
            let mut hits = vec![];
            // conqueror-influenced maps: "Drox Vaal Temple Map" or "Drox Map (Tier 16)"
            if let (Some(c), Some(g)) = (conq, generic) {
                let own = [format!("{c} {name}"), format!("{c} {base}")];
                hits = pick(&|l| own.contains(&l.name));
                if let (true, Some(t)) = (hits.is_empty(), tier) {
                    let key = format!("{c} {g} (tier {t})");
                    hits = pick(&|l| l.name == key);
                }
            }
            if hits.is_empty() {
                hits = pick(&|l| (!name.is_empty() && l.name == name) || (!unique && !base.is_empty() && l.name == base));
            }
            if let (true, Some(g), Some(t)) = (hits.is_empty(), generic, tier) {
                let key = format!("{g} (tier {t})");
                hits = pick(&|l| l.name == key);
            }
            if hits.is_empty() {
                continue;
            }
            if src.0 == Kind::Currency && hits.iter().all(|l| l.listings.is_some_and(|n| n < LOW_LISTINGS)) {
                thin.get_or_insert(hits);
                continue;
            }
            // uniques: same name on other bases (e.g. replicas share names rarely) -> prefer the read base
            if unique && !base.is_empty() && hits.iter().any(|l| l.base == base) {
                return Some(hits.into_iter().filter(|l| l.base == base || l.base.is_empty()).collect());
            }
            return Some(hits);
        }
        thin
    }

    /// Price via poe.ninja. None = this item is not in poe.ninja's data (or the category is empty / failed).
    pub fn price_item(&mut self, item: &ParsedItem) -> Option<PriceResult> {
        self.gets_left = MAX_GETS_PER_PRESS;
        let srcs = sources(item);
        let title = if item.name.trim().is_empty() { item.base_type.clone() } else { item.name.clone() };
        let generic_map = srcs.iter().any(|s| ["Map", "BlightedMap", "BlightRavagedMap"].contains(&s.1));
        let Some(hits) = self.find(item, &srcs) else {
            // say why instead of the general "no price": generic map lines are per tier
            return (generic_map && crate::parse::map_tier(item).is_none())
                .then(|| PriceResult::message(&title, "map tier not read, no price"));
        };
        let mut notes: Vec<String> = vec![];
        let mut extra: Vec<(u32, f64)> = vec![];

        let chosen: Vec<Line> = if item.rarity == Rarity::Gem {
            let g = best_gem(&hits, item)?.clone();
            let exact = g.gem_level.unwrap_or(1) == item.gem_level.unwrap_or(1)
                && g.gem_quality.unwrap_or(0) == item.quality.unwrap_or(0)
                && g.corrupted == item.corrupted;
            if !exact {
                notes.push(format!("nearest: {}", label(&g)));
            }
            vec![g]
        } else {
            let want = item.links.filter(|n| *n >= 5);
            let mut set: Vec<Line> = hits.iter().filter(|l| l.links == want).cloned().collect();
            if set.is_empty() && want.is_some() {
                notes.push(format!("no {}-link price, unlinked shown", want.unwrap_or(0)));
                set = hits.iter().filter(|l| l.links.is_none()).cloned().collect();
            }
            if set.is_empty() && want.is_some() {
                set = hits.clone();
            }
            // Links are not on the controller tooltip: show the linked prices as extra lines.
            if want.is_none() {
                for n in [6, 5] {
                    let min = hits.iter().filter(|l| l.links == Some(n)).map(|l| l.chaos).fold(f64::INFINITY, f64::min);
                    if min.is_finite() {
                        extra.push((n, min));
                    }
                }
            }
            // Bases: prefer the plain line over influence variants (no influence read). Uniques keep every
            // line: the plain line is just one more variant (Voices: plain / 3 passives / 5 passives).
            if item.rarity != Rarity::Unique && set.iter().any(|l| l.variant.is_none()) && set.iter().any(|l| l.variant.is_some()) {
                set.retain(|l| l.variant.is_none());
            }
            // Variants named after a mod (Viscera: "+# to maximum number of Spectres"): pick by the read mods.
            let mods: Vec<String> = item.implicits.iter().chain(&item.explicits).map(|m| hash_nums(&norm(m))).collect();
            let by_mod: Vec<Line> = set
                .iter()
                .filter(|l| l.variant.as_deref().is_some_and(|v| v.split(" / ").all(|p| mods.contains(&hash_nums(&norm(p))))))
                .cloned()
                .collect();
            if !by_mod.is_empty() {
                set = by_mod;
            }
            set
        };

        let div = self.divine_rate();
        let fmt = |c: f64| format_chaos(c, div);
        let unpriced = |lines: Vec<String>| {
            Some(PriceResult { title: title.clone(), lines, low_confidence: true, source: PriceSource::Ninja, ..Default::default() })
        };

        // Only 5L/6L lines and no unlinked one: never show a linked price as the item's own price.
        if chosen.is_empty() {
            let mut lines: Vec<String> = extra.iter().map(|(n, c)| format!("{n}-link: {}", fmt(*c))).collect();
            lines.push("no unlinked price".to_string());
            return unpriced(lines);
        }

        // BaseType/Wombgift prices are per item level bucket ("only if item level >= N").
        let mut chosen = chosen;
        if chosen.iter().any(|l| l.level_req.is_some()) {
            let lowest = chosen.iter().filter_map(|l| l.level_req).min().unwrap_or(0);
            match item.item_level {
                Some(il) => match chosen.iter().filter_map(|l| l.level_req).filter(|r| *r <= il).max() {
                    Some(best) => chosen.retain(|l| l.level_req == Some(best)),
                    None => return unpriced(vec![format!("no price below item level {lowest}")]),
                },
                None => {
                    chosen.sort_by_key(|l| l.level_req);
                    let lines = chosen
                        .iter()
                        .take(4)
                        .map(|l| match &l.variant {
                            Some(v) => format!("item level {}+ ({v}): {}", l.level_req.unwrap_or(0), fmt(l.chaos)),
                            None => format!("item level {}+: {}", l.level_req.unwrap_or(0), fmt(l.chaos)),
                        })
                        .collect();
                    return unpriced(lines);
                }
            }
        }

        // Divine Orb: its value is the conversion rate itself; show chaos, not "1.0 div".
        let is_divine = item.rarity != Rarity::Unique && norm(&item.name) == "divine orb";
        if is_divine {
            if let Some(d) = div {
                chosen.iter_mut().for_each(|l| l.chaos = d);
            }
        }
        let min = chosen.iter().map(|l| l.chaos).fold(f64::INFINITY, f64::min);
        let max = chosen.iter().map(|l| l.chaos).fold(0.0, f64::max);
        if !min.is_finite() {
            return None;
        }
        let single = (max - min).abs() < 1e-9;
        let mut lines = vec![];
        if single {
            lines.push(if is_divine { format_chaos(min, None) } else { fmt(min) });
            if let Some(n) = item.stack_size.filter(|n| *n > 1) {
                lines.push(format!("stack of {n}: {}", fmt(min * n as f64)));
            }
        } else {
            lines.push(format!("{} - {}", fmt(min), fmt(max)));
            let mut by = chosen.clone();
            by.sort_by(|a, b| b.chaos.total_cmp(&a.chaos));
            let list: Vec<String> = by.iter().take(4).map(|l| format!("{} {}", label(l), fmt(l.chaos))).collect();
            lines.push(format!("variant? {}", list.join(", ")));
        }
        lines.extend(notes);
        // a linked price equal to the shown price says nothing new
        extra.retain(|(_, c)| !(single && (c - min).abs() < 1e-9));
        lines.extend(extra.into_iter().map(|(n, c)| format!("{n}-link: {}", fmt(c))));
        // thin data: every chosen line has < 5 listings (exchange/currency lines carry no count)
        let counts: Vec<u64> = chosen.iter().filter_map(|l| l.listings).collect();
        let s = |n: u64| if n == 1 { "" } else { "s" };
        let mut low = !counts.is_empty() && counts.len() == chosen.len() && counts.iter().all(|n| *n < LOW_LISTINGS);
        if low {
            let most = counts.iter().max().copied().unwrap_or(0);
            lines.push(format!("low confidence ({most} listing{})", s(most)));
        } else if let Some(n) = chosen.iter().filter(|l| !single && l.variant.is_none()).find_map(|l| l.listings.filter(|n| *n < LOW_LISTINGS)) {
            // a range whose plain end rests on a few listings (Voices plain: 2)
            low = true;
            lines.push(format!("low confidence (plain: {n} listing{})", s(n)));
        } else if !is_divine && chosen.iter().all(|l| l.volume.is_some_and(|v| v < LOW_VOLUME)) {
            low = true;
            lines.push("low confidence (few trades)".to_string());
        }
        if let (true, Some(c)) = (generic_map, conqueror(item)) {
            if !chosen.iter().all(|l| l.name.starts_with(c)) {
                lines.push(format!("{c} influence: plain map price shown"));
            }
        }
        Some(PriceResult { title, lines, chaos_min: Some(min), chaos_max: Some(max), low_confidence: low, source: PriceSource::Ninja })
    }

    /// v2 (owner: quickprice): trade static id of a bulk item (currency, fragment, essence, card, ...) from the
    /// poe.ninja exchange lines (`items[].id` = trade id), for the bulk exchange `want`. None = not a bulk item.
    pub fn exchange_id(&mut self, item: &ParsedItem) -> Option<String> {
        self.gets_left = MAX_GETS_PER_PRESS;
        let srcs: Vec<Src> = sources(item).into_iter().filter(|s| s.0 == Kind::Exchange).collect();
        self.find(item, &srcs)?.into_iter().find_map(|l| l.trade_id)
    }

    /// Trade currency id (e.g. "alch", "divine", from currencyDetails[].tradeId) -> value in chaos.
    /// Always contains "chaos" -> 1.0. Used to convert trade listing prices.
    /// Manager decision (B29): every conversion uses the poe.ninja EXCHANGE value first; the stash value
    /// (enough listings, then thin) only fills ids exchange lacks. "divine" = exchange core rate.
    /// Item prices of currency itself follow the same order (see `sources`).
    pub fn chaos_rates(&mut self) -> HashMap<String, f64> {
        self.gets_left = MAX_GETS_PER_PRESS;
        let mut out = HashMap::new();
        for (src, thin) in [(EX_CURRENCY, true), (CUR_CURRENCY, false), (CUR_CURRENCY, true)] {
            if let Some(cat) = self.category(src) {
                for l in &cat.lines {
                    let enough = thin || !l.listings.is_some_and(|n| n < LOW_LISTINGS);
                    if let (Some(id), true) = (&l.trade_id, enough) {
                        out.entry(id.clone()).or_insert(l.chaos);
                    }
                }
            }
        }
        if let Some(d) = self.divine_rate() {
            out.insert("divine".to_string(), d);
        }
        out.insert("chaos".to_string(), 1.0);
        out
    }

    /// Chaos value of one Divine Orb: exchange `core.rates.divine` (what the poe.ninja site shows),
    /// then the exchange Divine line, then the stash currency overview.
    pub fn divine_chaos(&mut self) -> Option<f64> {
        self.gets_left = MAX_GETS_PER_PRESS;
        self.divine_rate()
    }

    /// `divine_chaos` inside a press: uses the GETs left in this press.
    fn divine_rate(&mut self) -> Option<f64> {
        let ok = |c: &f64| *c > 0.0;
        if let Some(cat) = self.category(EX_CURRENCY) {
            if let Some(c) = cat.divine_chaos.or_else(|| cat.lines.iter().find(|l| l.trade_id.as_deref() == Some("divine")).map(|l| l.chaos)).filter(ok) {
                return Some(c);
            }
        }
        self.category(CUR_CURRENCY).and_then(|c| c.lines.iter().find(|l| l.name == "divine orb")).map(|l| l.chaos).filter(ok)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::AppError;
    use std::sync::{Arc, Mutex};

    fn it(rarity: Rarity, name: &str, base: &str) -> ParsedItem {
        ParsedItem { rarity, name: name.into(), base_type: base.into(), ..Default::default() }
    }

    #[test]
    fn url_shape_and_encoding() {
        assert_eq!(
            url_for("Hardcore Covens", (Kind::Item, "UniqueArmour")),
            "https://poe.ninja/poe1/api/economy/stash/current/item/overview?league=Hardcore%20Covens&type=UniqueArmour"
        );
    }

    #[test]
    fn norm_quotes_case_space() {
        assert_eq!(norm("  RALAKESH\u{2019}S   IMPATIENCE "), "ralakesh's impatience");
    }

    #[test]
    fn routing() {
        assert_eq!(sources(&it(Rarity::Unique, "X", "GOLD RING"))[0].1, "UniqueAccessory");
        assert_eq!(sources(&it(Rarity::Unique, "X", "RINGMAIL COAT"))[0].1, "UniqueArmour");
        let mut w = it(Rarity::Unique, "X", "CALLING WAND");
        w.item_class = Some("WAND".into());
        assert_eq!(sources(&w)[0].1, "UniqueWeapon");
        assert_eq!(sources(&it(Rarity::Currency, "WINGED AMBUSH SCARAB", "WINGED AMBUSH SCARAB")), vec![(Kind::Exchange, "Scarab")]);
        assert_eq!(sources(&it(Rarity::Currency, "AZURE OIL", "AZURE OIL"))[0].1, "Oil");
        assert_eq!(sources(&it(Rarity::Normal, "NIGHTMARE MAP", "NIGHTMARE MAP")), vec![(Kind::Item, "Map")]);
        assert!(sources(&it(Rarity::Magic, "X", "IRON RING")).is_empty());
        assert!(sources(&it(Rarity::Unknown, "DIVINE ORB", "DIVINE ORB")).len() <= 3);
    }

    #[test]
    fn fetch_error_is_none_and_not_hammered() {
        let n = Arc::new(Mutex::new(0));
        let n2 = n.clone();
        let mut c = NinjaCache::new("Covens", Box::new(move |_u: &str| {
            *n2.lock().unwrap() += 1;
            Err(AppError::Network("down".into()))
        }));
        let card = it(Rarity::DivinationCard, "A CHILLING WIND", "A CHILLING WIND");
        assert!(c.price_item(&card).is_none());
        assert!(c.price_item(&card).is_none());
        // one GET for the card category; the second press within ERROR_TTL reuses the failed entry
        assert_eq!(*n.lock().unwrap(), 1);
        assert_eq!(c.chaos_rates().get("chaos"), Some(&1.0));
    }

    #[test]
    fn bad_json_and_bad_numbers_no_panic() {
        assert!(parse_category(Kind::Item, "nope").is_none());
        let c = parse_category(Kind::Item, r#"{"lines":[{"name":"A","chaosValue":"x"},{"name":"B","chaosValue":3,"links":6}]}"#).unwrap();
        assert_eq!(c.lines.len(), 1);
        assert_eq!(c.lines[0].links, Some(6));
    }

    #[test]
    fn stack_line_and_link_extras() {
        let body = r#"{"lines":[{"name":"Foo","baseType":"Bar","chaosValue":10,"listingCount":50},
            {"name":"Foo","baseType":"Bar","chaosValue":500,"links":6,"listingCount":9}]}"#;
        let mut c = NinjaCache::new("L", Box::new(move |u: &str| {
            if u.contains("UniqueArmour") { Ok(body.to_string()) } else { Err(AppError::NotFound(u.into())) }
        }));
        let r = c.price_item(&it(Rarity::Unique, "FOO", "BAR")).unwrap();
        assert_eq!(r.chaos_min, Some(10.0));
        assert!(r.lines.iter().any(|l| l == "6-link: 500c"), "{:?}", r.lines);
        assert!(!r.low_confidence);
    }

    /// Serves samples/api/ninja-*.json like tests/common::sample_fetch, logs every URL.
    fn samples() -> (NinjaCache, Arc<Mutex<Vec<String>>>) {
        let log = Arc::new(Mutex::new(vec![]));
        let l2 = log.clone();
        let f: FetchFn = Box::new(move |u: &str| {
            l2.lock().unwrap().push(u.to_string());
            let kind = if u.contains("/exchange/") { "exchange" } else if u.contains("/item/") { "item" } else { "currency" };
            let ty = u.split("type=").nth(1).unwrap_or("");
            std::fs::read_to_string(format!("{}/samples/api/ninja-{kind}-{ty}.json", env!("CARGO_MANIFEST_DIR")))
                .map_err(|_| AppError::NotFound(u.into()))
        });
        (NinjaCache::new("Covens", f), log)
    }

    fn fake(bodies: Vec<(&'static str, &'static str)>) -> NinjaCache {
        NinjaCache::new("L", Box::new(move |u: &str| {
            bodies.iter().find(|(k, _)| u.contains(k)).map(|(_, b)| b.to_string()).ok_or_else(|| AppError::NotFound(u.into()))
        }))
    }

    fn map(rarity: Rarity, name: &str, base: &str, tier: u32) -> ParsedItem {
        let mut m = it(rarity, name, base);
        m.properties = vec![format!("MAP TIER: {tier}")];
        m
    }

    #[test]
    fn b1_card_read_as_currency_or_normal_is_priced_within_3_gets() {
        for r in [Rarity::Currency, Rarity::Normal, Rarity::Unknown] {
            let (mut c, log) = samples();
            let mut card = it(r, "A CHILLING WIND", "A CHILLING WIND");
            card.stack_size = Some(1);
            let p = c.price_item(&card).unwrap_or_else(|| panic!("{r:?}: no price"));
            assert!((p.chaos_min.unwrap() - 3.46).abs() < 0.01, "{r:?} {:?}", p.chaos_min);
            assert!(log.lock().unwrap().len() <= 3, "{:?}", log.lock().unwrap());
        }
    }

    #[test]
    fn b4_white_magic_blighted_maps_by_tier() {
        let (mut c, _) = samples();
        let cases = [
            (map(Rarity::Normal, "CEMETERY MAP", "CEMETERY MAP", 16), 2.0),
            (map(Rarity::Magic, "ABHORRENT CEMETERY MAP OF EXPOSURE", "CEMETERY MAP", 14), 1.0),
            (map(Rarity::Normal, "BLIGHTED CEMETERY MAP", "BLIGHTED CEMETERY MAP", 16), 4.0),
            (map(Rarity::Magic, "ABHORRENT BLIGHTED CEMETERY MAP", "CEMETERY MAP", 1), 6.0),
            (map(Rarity::Normal, "BLIGHT-RAVAGED CEMETERY MAP", "BLIGHT-RAVAGED CEMETERY MAP", 16), 12.0),
            (map(Rarity::Rare, "STRANGE TIDE", "CEMETERY MAP", 7), 0.59),
            (map(Rarity::Normal, "NIGHTMARE MAP", "NIGHTMARE MAP", 16), 65.0),
        ];
        for (m, want) in cases {
            let p = c.price_item(&m).unwrap_or_else(|| panic!("no price for {}", m.name));
            assert!((p.chaos_min.unwrap() - want).abs() < 0.01, "{}: {:?}", m.name, p.chaos_min);
        }
        // B31: no tier read -> no guess, but say why
        let p = c.price_item(&it(Rarity::Normal, "CEMETERY MAP", "CEMETERY MAP")).unwrap();
        assert_eq!((p.chaos_min, p.lines[0].contains("map tier not read")), (None, true), "{:?}", p.lines);
    }

    #[test]
    fn b7_white_base_needs_item_level() {
        let (mut c, _) = samples();
        let mut q = it(Rarity::Normal, "ARTILLERY QUIVER", "ARTILLERY QUIVER");
        let p = c.price_item(&q).unwrap();
        assert_eq!(p.chaos_min, None, "ilvl unknown: no price as if 84");
        assert_eq!(p.lines, vec!["item level 84+: 58.2 div".to_string()]);
        assert!(p.low_confidence);
        q.item_level = Some(86);
        assert_eq!(c.price_item(&q).unwrap().chaos_min, Some(7272.0));
        q.item_level = Some(80);
        let p = c.price_item(&q).unwrap();
        assert_eq!(p.chaos_min, None);
        assert!(p.lines[0].contains("84"), "{:?}", p.lines);
    }

    #[test]
    fn b11_rates_from_exchange_core_and_thin_stash_falls_back() {
        let (mut c, _) = samples();
        let d = c.divine_chaos().unwrap();
        assert!((d - 1.0 / 0.008005).abs() < 0.01, "{d}");
        let r = c.chaos_rates();
        assert!((r["divine"] - d).abs() < 1e-9);
        assert!((r["alch"] - 0.01472).abs() < 1e-9, "B29: exchange value for conversions");
        // stash line with 2 listings -> exchange value
        let mut c = fake(vec![
            ("currency/overview", r#"{"lines":[{"currencyTypeName":"Orb of Annulment","chaosEquivalent":2.8,"receive":{"listing_count":2}},
                {"currencyTypeName":"Exalted Orb","chaosEquivalent":9,"receive":{"listing_count":50}}],
                "currencyDetails":[{"name":"Orb of Annulment","tradeId":"annul"},{"name":"Exalted Orb","tradeId":"exalted"}]}"#),
            ("exchange/current/overview", r#"{"core":{"rates":{"divine":0.01}},"items":[{"id":"annul","name":"Orb of Annulment"},{"id":"exalted","name":"Exalted Orb"}],
                "lines":[{"id":"annul","primaryValue":5.5},{"id":"exalted","primaryValue":7}]}"#),
        ]);
        assert_eq!(c.price_item(&it(Rarity::Currency, "ORB OF ANNULMENT", "ORB OF ANNULMENT")).unwrap().chaos_min, Some(5.5));
        assert_eq!(c.price_item(&it(Rarity::Currency, "EXALTED ORB", "EXALTED ORB")).unwrap().chaos_min, Some(7.0), "B39");
        let r = c.chaos_rates();
        assert_eq!((r["annul"], r["exalted"], r["divine"]), (5.5, 7.0, 100.0), "B29: exchange first for conversions");
    }

    #[test]
    fn b29_stash_only_fills_ids_exchange_lacks() {
        let mut c = fake(vec![
            ("currency/overview", r#"{"lines":[{"currencyTypeName":"Exalted Orb","chaosEquivalent":9,"receive":{"listing_count":50}},
                {"currencyTypeName":"Orb of Fusing","chaosEquivalent":0.4,"receive":{"listing_count":50}}],
                "currencyDetails":[{"name":"Exalted Orb","tradeId":"exalted"},{"name":"Orb of Fusing","tradeId":"fusing"}]}"#),
            ("exchange/current/overview", r#"{"core":{"rates":{"divine":0.01}},"items":[{"id":"exalted","name":"Exalted Orb"}],
                "lines":[{"id":"exalted","primaryValue":7}]}"#),
        ]);
        let r = c.chaos_rates();
        assert_eq!((r["exalted"], r["fusing"]), (7.0, 0.4));
        // B39: a currency item's own price follows the same order
        assert_eq!(c.price_item(&it(Rarity::Currency, "EXALTED ORB", "EXALTED ORB")).unwrap().chaos_min, Some(7.0));
        assert_eq!(c.price_item(&it(Rarity::Currency, "ORB OF FUSING", "ORB OF FUSING")).unwrap().chaos_min, Some(0.4));
    }

    #[test]
    fn b39_exchange_low_volume_is_low_confidence() {
        let mut c = fake(vec![("exchange/current/overview", r#"{"core":{"rates":{"divine":0.01}},
            "items":[{"id":"a","name":"Rare Orb"},{"id":"b","name":"Busy Orb"}],
            "lines":[{"id":"a","primaryValue":40,"volumePrimaryValue":12},{"id":"b","primaryValue":2,"volumePrimaryValue":900}]}"#)]);
        let p = c.price_item(&it(Rarity::Currency, "RARE ORB", "RARE ORB")).unwrap();
        assert_eq!(p.chaos_min, Some(40.0));
        assert!(p.low_confidence && p.lines.iter().any(|l| l == "low confidence (few trades)"), "{:?}", p.lines);
        let p = c.price_item(&it(Rarity::Currency, "BUSY ORB", "BUSY ORB")).unwrap();
        assert!(!p.low_confidence, "{:?}", p.lines);
    }

    #[test]
    fn b24_unique_plain_plus_variants_gives_range() {
        let (mut c, _) = samples();
        let p = c.price_item(&it(Rarity::Unique, "VOICES", "LARGE CLUSTER JEWEL")).unwrap();
        assert_eq!((p.chaos_min, p.chaos_max), (Some(872.6), Some(22482.0)), "{:?}", p.lines);
        let all = p.lines.join(" | ");
        assert!(all.contains("variant?") && all.contains("5 passives") && all.contains("plain"), "{all}");
        assert!(p.low_confidence && all.contains("low confidence (plain: 2 listings)"), "{all}");
        // bases keep preferring the plain line over influence variants
        let mut c = fake(vec![("BaseType", r#"{"lines":[{"name":"Foo Ring","baseType":"Foo Ring","chaosValue":3,"listingCount":50},
            {"name":"Foo Ring","baseType":"Foo Ring","variant":"Shaper","chaosValue":90,"listingCount":50}]}"#)]);
        let p = c.price_item(&it(Rarity::Normal, "FOO RING", "FOO RING")).unwrap();
        assert_eq!((p.chaos_min, p.chaos_max), (Some(3.0), Some(3.0)));
    }

    #[test]
    fn b26_beasts_corpses_valdo_clusters() {
        let (mut c, _) = samples();
        // unique beast, no class line read; OCR may drop the accent
        let p = c.price_item(&it(Rarity::Unique, "BLACK MORRIGAN", "")).unwrap();
        assert_eq!(p.chaos_min, Some(265.0));
        assert_eq!(sources(&it(Rarity::Unique, "FARRUL, FIRST OF THE PLAINS", "")), vec![(Kind::Item, "Beast")]);
        let mut rare = it(Rarity::Rare, "WILD BRISTLE MATRON", "");
        rare.item_class = Some("CAPTURED BEAST".into());
        assert_eq!(c.price_item(&rare).unwrap().chaos_min, Some(150.0));
        // corpse: currency frame, "corpse" in the base
        let corpse = it(Rarity::Currency, "PERFECT WARLORD", "CORPSE");
        assert_eq!(sources(&corpse), vec![(Kind::Item, "Corpse")]);
        assert_eq!(c.price_item(&corpse).unwrap().chaos_min, Some(90.0));
        // Valdo map: by reward
        let mut v = it(Rarity::Unique, "FAR EDGE", "VALDO MAP");
        v.explicits = vec!["REWARD: FOIL MAGEBLOOD".into()];
        assert_eq!(c.price_item(&v).unwrap().chaos_min, Some(15756.0));
        v.name = "SOME OTHER NAME".into();
        let p = c.price_item(&v).unwrap();
        assert_eq!(p.chaos_max, Some(15756.0));
        assert!(p.chaos_min < p.chaos_max, "other map, same reward: range");
        // cluster jewel by enchant + passives + item level
        let mut j = it(Rarity::Magic, "X LARGE CLUSTER JEWEL", "LARGE CLUSTER JEWEL");
        j.item_level = Some(84);
        j.raw_rows = vec!["ADDS 12 PASSIVE SKILLS".into(), "ADDED SMALL PASSIVE SKILLS GRANT: MINIONS DEAL 10% INCREASED DAMAGE".into()];
        assert_eq!(c.price_item(&j).unwrap().chaos_min, Some(1394.0));
        // nothing readable -> range over the base
        j.raw_rows.clear();
        let p = c.price_item(&j).unwrap();
        assert!(p.chaos_min < p.chaos_max, "{:?}", p.lines);
        assert!(p.lines.join(" ").contains("variant?"), "{:?}", p.lines);
    }

    #[test]
    fn b30_at_most_4_gets_per_press() {
        let log = Arc::new(Mutex::new(Vec::<String>::new()));
        let l2 = log.clone();
        let mut c = NinjaCache::new("L", Box::new(move |u: &str| {
            l2.lock().unwrap().push(u.to_string());
            if u.contains("UniqueAccessory") {
                Ok(r#"{"lines":[{"name":"Foo","baseType":"Bar","chaosValue":10,"listingCount":50}]}"#.to_string())
            } else {
                Err(AppError::Network("down".into()))
            }
        }));
        // classless unique found in the 3rd source; exchange divine rate fails; the stash fallback would be GET 5
        let p = c.price_item(&it(Rarity::Unique, "FOO", "BAR")).unwrap();
        assert_eq!(p.chaos_min, Some(10.0));
        let urls = log.lock().unwrap().clone();
        assert_eq!(urls.len(), 4, "{urls:?}");
        // the next press may use the skipped source
        log.lock().unwrap().clear();
        let _ = c.divine_chaos();
        let urls = log.lock().unwrap().clone();
        assert_eq!(urls.len(), 1, "{urls:?}");
    }

    #[test]
    fn b31_influenced_map() {
        let (mut c, _) = samples();
        let mut m = map(Rarity::Normal, "CEMETERY MAP", "CEMETERY MAP", 16);
        m.implicits = vec!["AREA IS INFLUENCED BY DROX, THE WARLORD".into()];
        assert_eq!(c.price_item(&m).unwrap().chaos_min, Some(19.0));
        let mut m = map(Rarity::Normal, "CEMETERY MAP", "CEMETERY MAP", 15);
        m.implicits = vec!["AREA IS INFLUENCED BY DROX, THE WARLORD".into()];
        let p = c.price_item(&m).unwrap();
        assert!(p.lines.iter().any(|l| l.contains("drox influence")), "{:?}", p.lines);
    }

    #[test]
    fn b32_runic_crest_is_a_base_not_a_fragment() {
        assert_eq!(sources(&it(Rarity::Normal, "RUNIC CREST", "RUNIC CREST")).last(), Some(&(Kind::Item, "BaseType")));
        assert_eq!(sources(&it(Rarity::Normal, "ASTROLABE AMULET", "ASTROLABE AMULET")).last(), Some(&(Kind::Item, "BaseType")));
        assert_eq!(sources(&it(Rarity::Normal, "DROX'S CREST", "DROX'S CREST")), vec![EX_FRAGMENT, CUR_FRAGMENT]);
    }

    #[test]
    fn b13_b23_only_linked_lines_are_not_the_base_price() {
        let mut c = fake(vec![("UniqueArmour", r#"{"lines":[{"name":"Tabula Rasa","baseType":"Simple Robe","chaosValue":10,"links":6,"listingCount":56}]}"#)]);
        let p = c.price_item(&it(Rarity::Unique, "TABULA RASA", "SIMPLE ROBE")).unwrap();
        assert_eq!(p.chaos_min, None);
        assert_eq!(p.lines, vec!["6-link: 10c".to_string(), "no unlinked price".to_string()]);
        assert!(p.low_confidence);
        // B23: a 6-link price equal to the main price is not repeated
        let mut c = fake(vec![("UniqueArmour", r#"{"lines":[{"name":"Foo","baseType":"Bar","chaosValue":10,"listingCount":50},
            {"name":"Foo","baseType":"Bar","chaosValue":10,"links":6,"listingCount":50}]}"#)]);
        assert_eq!(c.price_item(&it(Rarity::Unique, "FOO", "BAR")).unwrap().lines, vec!["10c".to_string()]);
    }

    #[test]
    fn b14_misc_categories_routed() {
        let cls = |r, n: &str, class: &str| {
            let mut i = it(r, n, n);
            i.item_class = Some(class.into());
            sources(&i)
        };
        assert_eq!(cls(Rarity::Normal, "WILD BRAMBLEBACK", "CAPTURED BEAST"), vec![(Kind::Item, "Beast")]);
        assert_eq!(cls(Rarity::Normal, "PERFECT WARLORD", "CORPSE"), vec![(Kind::Item, "Corpse")]);
        assert_eq!(cls(Rarity::Unique, "COVEN QUEEN'S CROWN", "VISCERA"), vec![(Kind::Item, "Viscera")]);
        for (n, t) in [("LAVISH WOMBGIFT", "Wombgift"), ("VIAL OF AWAKENING", "Vial"), ("DIVINE INCUBATOR", "Incubator"), ("ALVA'S MEMORY", "Memory")] {
            assert_eq!(sources(&it(Rarity::Normal, n, n)), vec![(Kind::Item, t)], "{n}");
        }
        let (mut c, log) = samples();
        let mut w = it(Rarity::Normal, "LAVISH WOMBGIFT", "LAVISH WOMBGIFT");
        w.item_level = Some(80);
        assert_eq!(c.price_item(&w).unwrap().chaos_min, Some(1.0));
        let mut v = it(Rarity::Unique, "COVEN QUEEN'S CROWN", "COVEN QUEEN'S CROWN");
        v.item_class = Some("VISCERA".into());
        v.implicits = vec!["+2 TO MAXIMUM NUMBER OF SPECTRES".into()];
        assert_eq!(c.price_item(&v).unwrap().chaos_min, Some(7272.0), "variant picked by its mod");
        assert!(log.lock().unwrap().iter().filter(|u| !u.contains("type=Currency")).count() <= 3);
    }

    #[test]
    fn b22_divine_orb_shows_chaos() {
        let (mut c, _) = samples();
        let mut d = it(Rarity::Currency, "DIVINE ORB", "DIVINE ORB");
        d.stack_size = Some(3);
        let p = c.price_item(&d).unwrap();
        assert_eq!(p.lines[0], "125c", "{:?}", p.lines);
        assert!((p.chaos_min.unwrap() - 124.92).abs() < 0.01);
    }

    #[test]
    fn gem_nearest_lower_level() {
        let mk = |lv, q| Line { gem_level: Some(lv), gem_quality: q, chaos: lv as f64, ..Default::default() };
        let lines = vec![mk(1, None), mk(16, None), mk(20, None), mk(20, Some(20))];
        let mut g = it(Rarity::Gem, "X", "X");
        g.gem_level = Some(18);
        assert_eq!(best_gem(&lines, &g).unwrap().gem_level, Some(16));
        g.gem_level = Some(20);
        g.quality = Some(23);
        assert_eq!(best_gem(&lines, &g).unwrap().gem_quality, Some(20));
    }

    #[test]
    fn exchange_id_for_bulk_items_only() {
        let (mut c, _) = samples();
        let mut card = it(Rarity::Currency, "A CHILLING WIND", "A CHILLING WIND");
        card.stack_size = Some(1);
        let mut div = it(Rarity::Currency, "DIVINE ORB", "DIVINE ORB");
        div.stack_size = Some(1);
        let ess = it(Rarity::Currency, "DEAFENING ESSENCE OF DOUBT", "DEAFENING ESSENCE OF DOUBT");
        assert_eq!(c.exchange_id(&div).as_deref(), Some("divine"));
        assert_eq!(c.exchange_id(&ess).as_deref(), Some("deafening-essence-of-doubt"));
        assert_eq!(c.exchange_id(&card).as_deref(), Some("a-chilling-wind"));
        assert_eq!(c.exchange_id(&it(Rarity::Unique, "THE COVENANT", "SPIDERSILK ROBE")), None);
        assert_eq!(c.exchange_id(&it(Rarity::Normal, "", "SIMPLE ROBE")), None);
    }
}

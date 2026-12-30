//! Heist contracts and blueprints (B72, owner: heist builder). User decision: a contract or blueprint = trade search
//! by base type ("Contract: Underbelly") + required job(s) + similar area level, cheapest listings like rares, PLUS
//! one line with the heist target's poe.ninja price. Shown in the QUICK popup (pricing::Route::Heist).

use crate::ninja::NinjaCache;
use crate::pricing::{self, Pricer};
use crate::trade;
use crate::types::{ParsedItem, PriceResult, Rarity};
use crate::v2types::{QuickRows, QuickView, Sort};

/// The 9 heist locations as the trade site spells them ("Contract: <loc>" / "Blueprint: <loc>").
const LOCATIONS: [&str; 9] =
    ["Bunker", "Records Office", "Laboratory", "Prohibited Library", "Mansion", "Smuggler's Den", "Repository", "Tunnels", "Underbelly"];
/// The 9 jobs; trade filter id = "heist_" + lower case with '_' for spaces and '-'.
pub const JOBS: [&str; 9] =
    ["Lockpicking", "Brute Force", "Perception", "Demolition", "Counter-Thaumaturgy", "Trap Disarmament", "Agility", "Deception", "Engineering"];

#[derive(Debug, Clone, PartialEq, Default)]
pub struct HeistItem {
    /// Trade base type, e.g. "Contract: Underbelly" / "Blueprint: Bunker".
    pub base: String,
    /// Required jobs as (name from JOBS, level 1-5).
    pub jobs: Vec<(String, u32)>,
    pub area_level: Option<u32>,
    /// Heist target as read (upper case), without the "(High Value)" tail. Contracts only.
    pub target: Option<String>,
    /// Blueprint "Wings Revealed: a/b" -> (a, b).
    pub wings: Option<(u32, u32)>,
}

/// Letters and digits only, upper case (OCR drops / adds spaces, colons, apostrophes).
fn key(t: &str) -> String {
    t.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_uppercase).collect()
}

/// "Contract: Underbelly" / "Blueprint: Underbelly" when `text` (name + base) names one; unique contracts
/// ("Contract: The Twins") and everything else -> None.
pub fn heist_base(text: &str) -> Option<String> {
    let k = key(text);
    for kind in ["Contract", "Blueprint"] {
        if let Some(i) = k.find(&key(kind)) {
            let rest = &k[i + kind.len()..];
            if let Some(loc) = LOCATIONS.iter().find(|l| rest.contains(&key(l))) {
                return Some(format!("{kind}: {loc}"));
            }
        }
    }
    None
}

/// Level after "<JOB> (LEVEL" in a row: digits 1-5; nothing / I / L / | -> 1 (OCR drops the thin "1", red
/// when the job is not met); anything else -> None.
fn job_level(row: &str, job: &str) -> Option<Option<u32>> {
    let k: String = row.chars().filter(|c| c.is_alphanumeric() || matches!(c, '(' | ')' | '|')).flat_map(char::to_uppercase).collect();
    let at = k.find(&key(job))? + key(job).len();
    let after = k[at..].strip_prefix('(').unwrap_or(&k[at..]);
    let tail = after.strip_prefix("LEVEL")?;
    let tok: String = tail.chars().take_while(|c| *c != ')' && *c != '(').collect();
    Some(if tok.is_empty() || matches!(tok.as_str(), "I" | "L" | "|") {
        Some(1)
    } else {
        tok.parse::<u32>().ok().filter(|n| (1..=5).contains(n))
    })
}

/// All whole numbers in `t`.
fn nums(t: &str) -> Vec<u32> {
    t.split(|c: char| !c.is_ascii_digit()).filter_map(|s| s.parse().ok()).collect()
}

/// Contract / blueprint facts from the parsed rows. None when the item is not a contract or blueprint.
pub fn read_heist(item: &ParsedItem) -> Option<HeistItem> {
    if item.rarity == Rarity::Unique {
        return None;
    }
    let base = heist_base(&format!("{} {}", item.name, item.base_type))?;
    let mut h = HeistItem { base, ..Default::default() };
    let rows = item.properties.iter().chain(&item.requirements).chain(&item.implicits).chain(&item.explicits);
    for t in rows {
        let k = key(t);
        if k.starts_with("AREALEVEL") {
            h.area_level = nums(t).first().copied();
        } else if k.starts_with("HEISTTARGET") {
            let v = t.split_once(':').map_or(&t[..], |(_, v)| v);
            let v = v.split('(').next().unwrap_or(v).trim();
            h.target = (!v.is_empty()).then(|| v.to_string());
        } else if k.starts_with("WINGSREVEALED") {
            if let [a, b, ..] = nums(t)[..] {
                h.wings = Some((a, b));
            }
        }
        for job in JOBS {
            if h.jobs.iter().any(|(j, _)| j == job) {
                continue;
            }
            if let Some(Some(l)) = job_level(t, job) {
                h.jobs.push((job.to_string(), l));
            }
        }
    }
    Some(h)
}

/// Short line saying what was searched: "Demolition 1, area level 68-72".
fn search_line(h: &HeistItem) -> String {
    let mut parts: Vec<String> = h.jobs.iter().map(|(j, l)| format!("{j} {l}")).collect();
    if let Some((a, b)) = h.wings {
        parts.push(format!("wings {a}/{b}"));
    }
    if let Some(l) = h.area_level {
        parts.push(match trade::heist_area_range(l) {
            (lo, Some(hi)) => format!("area level {lo}-{hi}"),
            (lo, None) => format!("area level {lo}+"),
        });
    }
    if parts.is_empty() {
        "any job and level".to_string()
    } else {
        parts.join(", ")
    }
}

/// "Target: Mirror of Teklatipitzi ~12.5 div" from poe.ninja, or "... - target not priced".
/// `ninja` None = a league poe.ninja does not track: no lookup, says so.
pub fn target_line(target: &str, ninja: Option<&mut NinjaCache>) -> String {
    let (name, unique_base) = trade::heist_target(target);
    let Some(ninja) = ninja else {
        return format!("Target: {name} - {}", pricing::NO_NINJA_LEAGUE);
    };
    // shortcut: poe.ninja has no heist-target list (none in the 2026-11 samples); currency-like targets are looked
    // up in the currency lists, replica / unique targets in the unique lists. Most targets say "not priced".
    let fake = match unique_base {
        Some(b) => ParsedItem { rarity: Rarity::Unique, name: name.clone(), base_type: b, ..Default::default() },
        None => ParsedItem { rarity: Rarity::Currency, name: name.clone(), base_type: name.clone(), ..Default::default() },
    };
    match ninja.price_item(&fake).and_then(|r| r.chaos_min).filter(|c| c.is_finite() && *c > 0.0) {
        Some(c) => format!("Target: {name} ~{}", pricing::format_chaos(c, ninja.divine_chaos())),
        None => format!("Target: {name} - target not priced"),
    }
}

/// Quick popup for a contract / blueprint: one trade search (base + jobs + area level, cheapest first) and the
/// target line. Never panics; trade notes ("no matches", "trade busy ...") become a line.
pub fn price_heist(item: &ParsedItem, p: &mut Pricer, ninja_prices: bool) -> QuickView {
    let title = if item.name.trim().is_empty() { item.base_type.clone() } else { item.name.clone() };
    let Some(h) = read_heist(item) else {
        return QuickView::from_result(&PriceResult::message(&title, "not a heist contract"), item.rarity);
    };
    let mut lines = vec![search_line(&h)];
    if let Some(t) = &h.target {
        lines.push(target_line(t, ninja_prices.then_some(&mut p.ninja)));
    }
    let set = p.trade.search_listings(&trade::heist_query(&h, Sort::Cheapest), Sort::Cheapest);
    if let Some(n) = &set.note {
        lines.push(if n.to_lowercase().starts_with("trade") { n.clone() } else { format!("trade: {n}") });
    }
    QuickView { title, rarity: item.rarity, price: None, lines, rows: QuickRows::Listings(set), ..Default::default() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base_names() {
        assert_eq!(heist_base("TORMENT BOND CONTRACT: UNDERBELLY").as_deref(), Some("Contract: Underbelly"));
        assert_eq!(heist_base("CONTRACT SMUGGLERS DEN").as_deref(), Some("Contract: Smuggler's Den"));
        assert_eq!(heist_base("X BLUEPRINT: RECORDS OFFICE").as_deref(), Some("Blueprint: Records Office"));
        assert_eq!(heist_base("CONTRACT: THE TWINS VENGEFUL CONTRACT"), None, "unique contract");
        assert_eq!(heist_base("TORMENT BOND TWO-STONE RING"), None);
    }

    #[test]
    fn job_levels() {
        assert_eq!(job_level("REQUIRES DEMOLITION (LEVEL 3)", "Demolition"), Some(Some(3)));
        assert_eq!(job_level("REQUIRES DEMOLITION (LEVEL )", "Demolition"), Some(Some(1)), "lost red 1");
        assert_eq!(job_level("REQUIRES DEMOLITION (LEVEL I)", "Demolition"), Some(Some(1)));
        assert_eq!(job_level("REQUIRES TRAP DISARMAMENT (LEVEL 2)", "Trap Disarmament"), Some(Some(2)));
        assert_eq!(job_level("REQUIRES COUNTER THAUMATURGY (LEVEL 4)", "Counter-Thaumaturgy"), Some(Some(4)));
        assert_eq!(job_level("REQUIRES DEMOLITION (LEVEL 9)", "Demolition"), Some(None));
        assert_eq!(job_level("REQUIRES DEMOLITION (LEVEL 2), LOCKPICKING (LEVEL 4)", "Lockpicking"), Some(Some(4)));
        assert_eq!(job_level("AREA LEVEL: 68", "Demolition"), None);
    }
}

//! "What do you want?" list + best-seed search (owner: B2, HIGH).
//! - Keystones from keystones.json (`include_str!` of data/timeless/keystones.json), current names before legacy,
//!   in plain words; a keystone answer is "any seed works" (the name decides it).
//! - Then notables / effects from `TimelessData::entries` (replacement notables + additions, no keystones twice).
//! - Best seeds: PoB TreeTab.lua:2541-2700 rules: skip class starts, sockets, keystones; jewels 2-6 look up notables
//!   only, Glorious Vanity looks up every node in the radius; score = sum of weight (GV: weight x roll).

use super::data::TimelessData;
use super::{Conqueror, EntryKind, Jewel, Keystone, NodeEffect, NodeKind, SeedHit, SeedMatch, SocketId, TreeData, Want, WantItem};
use std::collections::HashMap;

const KEYSTONES_JSON: &str = include_str!("../../data/timeless/keystones.json");

/// keystones.json rows (23). Empty only if the shipped file is broken.
pub fn keystones() -> Vec<Keystone> {
    serde_json::from_str(KEYSTONES_JSON).unwrap_or_default()
}

/// The full "What do you want?" list: keystones first, then notables / effects.
pub fn catalogue(data: &TimelessData) -> Vec<WantItem> {
    let mut rows = keystones();
    rows.sort_by_key(|k| k.legacy); // stable: file order (by jewel) kept inside each group
    let mut list: Vec<WantItem> = rows
        .iter()
        .filter_map(|k| {
            let c = Conqueror::from_name(&k.conqueror)?;
            let old = if c.legacy() { " (old name, only on old jewels)" } else { "" };
            Some(WantItem {
                label: k.plain.trim().trim_end_matches('.').to_string(),
                detail: format!("{}, {}{old} - keystone {} - any seed works", c.jewel().name(), c.name(), k.keystone),
                jewel: c.jewel(),
                want: Want::Keystone(c),
            })
        })
        .collect();

    // Effects: one row per id, grouped by jewel, then replacement notables / additions / small passives, A-Z.
    let mut seen: HashMap<&str, usize> = HashMap::new();
    let mut effects: Vec<(Jewel, u8, WantItem)> = Vec::new();
    for e in data.entries() {
        let Some(jewel) = e.jewel.filter(|&j| Jewel::from_pob_id(&e.id) == Some(j)) else { continue }; // no Abyss
        if e.kind == EntryKind::Keystone || e.id.contains("_keystone_") || !searchable(jewel, &e.id) {
            continue;
        }
        if let Some(&i) = seen.get(e.id.as_str()) {
            // same id in both GV lists (e.g. vaal_small_life): one row, it matches both
            effects[i].2.detail = format!("{} - {}, small passives or added to notables", jewel.name(), e.name);
            continue;
        }
        let (order, where_) = match e.kind {
            EntryKind::Notable => (0, "replaces a notable"),
            EntryKind::Addition if jewel == Jewel::GloriousVanity => (1, "added to notables"),
            EntryKind::Addition => (1, "added to a notable"),
            _ => (2, "replaces a small passive"),
        };
        let text = e.lines.iter().map(|l| plain_ranges(l.trim())).filter(|l| !l.is_empty()).collect::<Vec<_>>().join("; ");
        let label = if text.is_empty() { e.name.trim().to_string() } else { text };
        seen.insert(e.id.as_str(), effects.len());
        effects.push((
            jewel,
            order,
            WantItem { label, detail: format!("{} - {}, {where_}", jewel.name(), e.name), jewel, want: Want::Effect(e.id.clone()) },
        ));
    }
    effects.sort_by(|a, b| (a.0, a.1).cmp(&(b.0, b.1)).then_with(|| a.2.label.to_lowercase().cmp(&b.2.label.to_lowercase())));
    list.extend(effects.into_iter().map(|e| e.2));
    // M-o: two rows with the same words (Lethal Pride and Brutal Restraint "4% increased maximum Life") get the jewel name
    let mut count: HashMap<String, usize> = HashMap::new();
    for w in &list {
        *count.entry(w.label.to_lowercase()).or_default() += 1;
    }
    for w in &mut list {
        if count[&w.label.to_lowercase()] > 1 {
            w.label = format!("{} ({})", w.label, w.jewel.name());
        }
    }
    list
}

/// PoB roll ranges in plain form: "(7-12)% increased Fire Damage" -> "7-12% increased Fire Damage" (M-p).
fn plain_ranges(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut rest = line;
    while let Some(open) = rest.find('(') {
        out.push_str(&rest[..open]);
        let after = &rest[open + 1..];
        match after.find(')') {
            Some(close) if after[..close].contains('-') && after[..close].chars().all(|c| c.is_ascii_digit() || matches!(c, '-' | '.')) => {
                out.push_str(&after[..close]);
                rest = &after[close + 1..];
            }
            _ => {
                out.push('(');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

/// Entries a seed search can ever find: jewels 2-6 only change notables (small passives get a fixed effect, the
/// finder never looks at them); GV "Might / Legacy of the Vaal" is only a name, the search matches its additions.
fn searchable(jewel: Jewel, id: &str) -> bool {
    if jewel == Jewel::GloriousVanity {
        !id.starts_with("vaal_notable_random_")
    } else {
        id.contains("_notable")
    }
}

/// true = only the jewel name matters ("any seed works"): a keystone.
pub fn any_seed_works(want: &Want) -> bool {
    matches!(want, Want::Keystone(_))
}

/// Best `max` seeds of `jewel` in `socket` for `wants` (legion id, weight), best score first; seeds with score 0
/// are left out. Missing data / unknown socket -> empty.
pub fn best_seeds(data: &mut TimelessData, tree: &TreeData, jewel: Jewel, socket: SocketId, wants: &[(String, f64)], max: usize) -> Vec<SeedHit> {
    // one weight per id (a want listed twice: the last weight wins)
    let weights: HashMap<&str, f64> =
        wants.iter().filter(|(id, _)| Jewel::from_pob_id(id) == Some(jewel)).map(|(id, w)| (id.as_str(), *w)).collect();
    if max == 0 || weights.is_empty() || data.ensure(jewel).is_err() {
        return Vec::new();
    }
    let gv = jewel == Jewel::GloriousVanity;
    let nodes: Vec<_> = tree
        .nodes_in_radius(socket)
        .into_iter()
        .filter(|n| n.kind == NodeKind::Notable || (gv && n.kind == NodeKind::Small))
        .cloned()
        .collect();
    let seeds: Vec<u32> = jewel.seeds().collect();
    let mut hits: Vec<SeedHit> = seeds.iter().map(|&seed| SeedHit { seed, score: 0.0, matches: Vec::new() }).collect();
    for node in &nodes {
        for hit in hits.iter_mut() {
            let Some(ne) = data.effect(jewel, hit.seed, None, node) else { continue };
            for e in &ne.effects {
                let Some(&w) = weights.get(e.id.as_str()) else { continue };
                // PoB: GV scores weight x first roll (sortedStats[1]); jewels 2-6 score the weight
                hit.score += if gv { w * e.rolls.first().copied().unwrap_or(1.0) } else { w };
                hit.matches.push(SeedMatch { node: node.id, node_name: node.name.clone(), effect_id: e.id.clone(), text: change_text(&node.name, &ne) });
            }
        }
    }
    hits.retain(|h| h.score > 0.0 && !h.matches.is_empty());
    hits.sort_by(|a, b| b.score.total_cmp(&a.score).then(a.seed.cmp(&b.seed)));
    hits.truncate(max);
    hits
}

/// One line for what a jewel does to a node: "Instability -> Voll's Coup: 15% increased Attack Speed" (replaced) or
/// "Instability + 20% increased Armour" (added).
pub(crate) fn change_text(node_name: &str, ne: &NodeEffect) -> String {
    let lines = ne.effects.iter().flat_map(|e| e.lines.iter()).map(|l| l.trim()).filter(|l| !l.is_empty()).collect::<Vec<_>>().join("; ");
    if !ne.replaced {
        return format!("{node_name} + {}", if lines.is_empty() { "nothing" } else { &lines });
    }
    let name = if ne.name.is_empty() { ne.effects.first().map(|e| e.name.as_str()).unwrap_or("") } else { ne.name.as_str() };
    match (name.is_empty(), lines.is_empty()) {
        (_, true) => format!("{node_name} -> {} (no stats)", if name.is_empty() { "nothing" } else { name }),
        (true, false) => format!("{node_name} -> {lines}"),
        (false, false) => format!("{node_name} -> {name}: {lines}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::jewel::Effect;

    fn eff(id: &str, name: &str, lines: &[&str]) -> Effect {
        Effect { id: id.into(), name: name.into(), lines: lines.iter().map(|s| s.to_string()).collect(), rolls: vec![] }
    }

    #[test]
    fn change_text_forms() {
        let added = NodeEffect { node: 1, replaced: false, name: String::new(), effects: vec![eff("k", "Armour", &["20% increased Armour"])] };
        assert_eq!(change_text("Instability", &added), "Instability + 20% increased Armour");
        let rep = NodeEffect { node: 1, replaced: true, name: "Voll's Coup".into(), effects: vec![eff("e", "Voll's Coup", &["15% increased Attack Speed"])] };
        assert_eq!(change_text("Instability", &rep), "Instability -> Voll's Coup: 15% increased Attack Speed");
        let blank = NodeEffect { node: 1, replaced: true, name: String::new(), effects: vec![eff("eternal_small_blank", "Price of Glory", &[])] };
        assert_eq!(change_text("Strength", &blank), "Strength -> Price of Glory (no stats)");
    }

    #[test]
    fn plain_ranges_forms() {
        assert_eq!(plain_ranges("(7-12)% increased Fire Damage"), "7-12% increased Fire Damage");
        assert_eq!(plain_ranges("+(25-35) to Strength and (0.2-0.4)% of x"), "+25-35 to Strength and 0.2-0.4% of x");
        assert_eq!(plain_ranges("Regenerate 1% (of Life) per second"), "Regenerate 1% (of Life) per second");
        assert_eq!(plain_ranges("odd (12"), "odd (12");
    }

    #[test]
    fn searchable_rules() {
        assert!(searchable(Jewel::ElegantHubris, "eternal_notable_shock_1"));
        assert!(!searchable(Jewel::ElegantHubris, "eternal_small_blank"));
        assert!(!searchable(Jewel::LethalPride, "karui_small_strength"));
        assert!(searchable(Jewel::MilitantFaith, "templar_notable_devotion"));
        assert!(!searchable(Jewel::MilitantFaith, "templar_devotion_node"));
        assert!(searchable(Jewel::GloriousVanity, "vaal_small_life"));
        assert!(!searchable(Jewel::GloriousVanity, "vaal_notable_random_offense"));
    }

    #[test]
    fn keystones_parse_and_order() {
        let k = keystones();
        assert_eq!(k.len(), 23);
        let list = catalogue(&TimelessData::default());
        assert_eq!(list.len(), 23, "no data -> keystones only");
        assert!(list[..18].iter().all(|w| matches!(w.want, Want::Keystone(c) if !c.legacy())));
    }
}

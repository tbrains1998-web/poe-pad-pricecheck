//! Trade stat list (api/trade/data/stats) -> lookup of an OCR mod line (owner: trade builder).
//! recon/prices.md section 4: numbers -> "#" (leading "+" stays text), match case-insensitively.
//! Only a '#' in the API text is a rolled value; a literal number there ("for 4 seconds") must match the line.
//! `local == true` (weapon/armour) and a "<template> (Local)" entry exists in that group -> use it.
//! "#% increased Physical Damage" has no (Local) entry: it IS the weapon one (explicit.stat_1509134228).

use crate::types::{AppError, Result};
use std::collections::HashMap;

#[derive(Debug, Clone, PartialEq)]
pub struct StatMatch {
    /// Full trade id incl. group prefix, e.g. "explicit.stat_1589917703".
    pub id: String,
    /// Template text from the stats list, e.g. "Minions deal #% increased Damage".
    pub text: String,
    /// Numbers from the line in order ("Adds 10 to 20 ..." -> [10, 20]).
    pub values: Vec<f64>,
}

#[derive(Debug, Clone)]
struct Entry {
    id: String,
    text: String,
    local: bool,
    /// Template (lower case) still has its '+' signs: preferred over an entry that only matches without them.
    plus_key: String,
    /// One per '#' in the key: None = '#' in the API text (a rolled value), Some(v) = a literal number in the
    /// API text ("for 4 seconds", "per 10 Intelligence") that the line must repeat exactly.
    slots: Vec<Option<f64>>,
}

pub struct StatIndex {
    /// (group, template lower case without '+' and without " (local)") -> entries in list order.
    by_key: HashMap<(String, String), Vec<Entry>>,
}

/// Lower case, U+2019 -> ', dashes -> '-', spaces collapsed; numbers -> '#' (returned in order).
/// A '-' right before a digit (not after a letter/digit) is a minus sign; '+' stays text.
#[cfg(test)]
fn template(line: &str) -> (String, Vec<f64>) {
    let (key, slots) = tokens(line);
    (key, slots.into_iter().flatten().collect())
}

/// Like `template`, but one slot per '#' in the key: None for a '#' already in the text (API template),
/// Some(v) for a number. The key is the same for "# seconds" and "4 seconds", so a line finds its candidates.
fn tokens(line: &str) -> (String, Vec<Option<f64>>) {
    let s: String = line
        .trim()
        .chars()
        .map(|c| match c {
            '\u{2019}' | '\u{2018}' => '\'',
            '\u{2013}' | '\u{2014}' | '\u{2212}' => '-',
            c => c,
        })
        .flat_map(char::to_lowercase)
        .collect();
    let s = s.split_whitespace().collect::<Vec<_>>().join(" ");
    let chars: Vec<char> = s.chars().collect();
    let (mut out, mut values, mut i) = (String::new(), Vec::new(), 0);
    while i < chars.len() {
        let c = chars[i];
        let prev_word = i > 0 && chars[i - 1].is_alphanumeric();
        let minus = c == '-' && !prev_word && chars.get(i + 1).is_some_and(|n| n.is_ascii_digit());
        if c == '#' {
            values.push(None);
            out.push('#');
            i += 1;
        } else if c.is_ascii_digit() || minus {
            let start = i;
            i += 1;
            while i < chars.len() && (chars[i].is_ascii_digit() || (chars[i] == '.' && chars.get(i + 1).is_some_and(|n| n.is_ascii_digit()))) {
                i += 1;
            }
            let num: String = chars[start..i].iter().collect();
            // always one slot per '#' in the key (NaN never equals a literal and is dropped from values)
            values.push(Some(num.parse::<f64>().unwrap_or(f64::NAN)));
            out.push('#');
        } else {
            out.push(c);
            i += 1;
        }
    }
    (out, values)
}

fn strip_plus(t: &str) -> String {
    t.replace("+#", "#")
}

impl StatIndex {
    /// Build from the JSON text of api/trade/data/stats (samples/api/trade-data-stats.json).
    pub fn from_json(json: &str) -> Result<StatIndex> {
        let v: serde_json::Value = serde_json::from_str(json)?;
        let groups = v["result"].as_array().ok_or_else(|| AppError::Parse("stats json: no result list".into()))?;
        let mut by_key: HashMap<(String, String), Vec<Entry>> = HashMap::new();
        for g in groups {
            let Some(entries) = g["entries"].as_array() else { continue };
            for e in entries {
                let (Some(id), Some(text)) = (e["id"].as_str(), e["text"].as_str()) else { continue };
                // shortcut: option stats (pick lists) and multi-line stats are not matched; OCR gives one line per row
                if e.get("option").is_some() || text.contains('\n') {
                    continue;
                }
                let group = id.split('.').next().unwrap_or("").to_string();
                let (mut key, slots) = tokens(text);
                let local = key.ends_with(" (local)");
                if local {
                    key.truncate(key.len() - " (local)".len());
                }
                let entry = Entry { id: id.to_string(), text: text.to_string(), local, plus_key: key.clone(), slots };
                by_key.entry((group, strip_plus(&key))).or_default().push(entry);
            }
        }
        if by_key.is_empty() {
            return Err(AppError::Parse("stats json: no stat entries".into()));
        }
        Ok(StatIndex { by_key })
    }

    /// `group`: "explicit" | "implicit" | "crafted" | "fractured" | "enchant" | "pseudo".
    /// None if the line has no matching stat.
    pub fn match_line(&self, line: &str, group: &str, local: bool) -> Option<StatMatch> {
        let (key, nums) = tokens(line);
        if key.is_empty() {
            return None;
        }
        let nums: Vec<f64> = nums.into_iter().flatten().collect();
        let cands = self.by_key.get(&(group.to_lowercase(), strip_plus(&key)))?;
        // a literal number in the template must be the same on the line ("4 seconds" is not "10 seconds")
        let fits = |e: &Entry| e.slots.len() == nums.len() && e.slots.iter().zip(&nums).all(|(s, n)| s.is_none_or(|v| v == *n));
        // score: wanted locality first, then literal slots matched (more specific than '#'), then exact '+', then list order
        let best = cands
            .iter()
            .enumerate()
            .filter(|(_, e)| fits(e))
            .max_by_key(|(i, e)| {
                let literals = e.slots.iter().filter(|s| s.is_some()).count();
                ((e.local == local) as u8, literals, (e.plus_key == key) as u8, std::cmp::Reverse(*i))
            })?
            .1;
        // only numbers on a '#' are rolled values; literal ones belong to the stat text
        let values = best.slots.iter().zip(&nums).filter(|(s, n)| s.is_none() && n.is_finite()).map(|(_, n)| *n).collect();
        Some(StatMatch { id: best.id.clone(), text: best.text.clone(), values })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const J: &str = r##"{"result":[{"id":"explicit","entries":[
        {"id":"explicit.stat_1","text":"#% increased Attack Speed","type":"explicit"},
        {"id":"explicit.stat_2","text":"#% increased Attack Speed (Local)","type":"explicit"},
        {"id":"explicit.stat_3","text":"+# to maximum Life","type":"explicit"},
        {"id":"explicit.stat_4","text":"#% increased Damage per 10 Devotion","type":"explicit"},
        {"id":"explicit.stat_5","text":"Two\nlines","type":"explicit"},
        {"id":"explicit.stat_6","text":"Allocates #","type":"explicit","option":{"options":[]}},
        {"id":"explicit.stat_7","text":"Only Local thing (Local)","type":"explicit"}
    ]}]}"##;

    #[test]
    fn template_numbers() {
        assert_eq!(template("Adds 10 to 20  Physical Damage"), ("adds # to # physical damage".into(), vec![10.0, 20.0]));
        assert_eq!(template("+32 TO MAXIMUM MANA"), ("+# to maximum mana".into(), vec![32.0]));
        assert_eq!(template("0.5% of X"), ("#% of x".into(), vec![0.5]));
        assert_eq!(template("-10% to Y"), ("#% to y".into(), vec![-10.0]));
        assert_eq!(template("Physical Damage: 20-36").1, vec![20.0, 36.0]);
        assert_eq!(template("CAN\u{2019}T"), ("can't".into(), vec![]));
    }

    #[test]
    fn local_plus_and_skips() {
        let i = StatIndex::from_json(J).unwrap();
        let id = |l: &str, loc| i.match_line(l, "explicit", loc).map(|m| m.id);
        assert_eq!(id("10% INCREASED ATTACK SPEED", true).as_deref(), Some("explicit.stat_2"));
        assert_eq!(id("10% INCREASED ATTACK SPEED", false).as_deref(), Some("explicit.stat_1"));
        assert_eq!(id("+50 to maximum Life", false).as_deref(), Some("explicit.stat_3"));
        assert_eq!(id("50 to maximum Life", false).as_deref(), Some("explicit.stat_3"), "'+' optional");
        assert_eq!(id("5% increased Damage per 10 Devotion", false).as_deref(), Some("explicit.stat_4"));
        assert_eq!(id("Allocates 5", false), None);
        assert_eq!(id("Only Local thing", false).as_deref(), Some("explicit.stat_7"), "only a Local entry: use it");
        assert_eq!(i.match_line("10% increased Attack Speed", "implicit", true), None);
    }

    #[test]
    fn literal_numbers_in_template() {
        let j = r##"{"result":[{"id":"explicit","entries":[
            {"id":"explicit.stat_4s","text":"#% chance to gain Onslaught for 4 seconds on Kill"},
            {"id":"explicit.stat_10s","text":"#% chance to gain Onslaught for 10 seconds on Kill"},
            {"id":"explicit.stat_int","text":"#% increased Evasion Rating per 10 Intelligence"}
        ]}]}"##;
        let i = StatIndex::from_json(j).unwrap();
        let m = |l: &str| i.match_line(l, "explicit", false);
        let on10 = m("20% CHANCE TO GAIN ONSLAUGHT FOR 10 SECONDS ON KILL").unwrap();
        assert_eq!((on10.id.as_str(), on10.values.clone()), ("explicit.stat_10s", vec![20.0]));
        assert_eq!(m("20% chance to gain Onslaught for 4 seconds on Kill").unwrap().id, "explicit.stat_4s");
        assert_eq!(m("20% chance to gain Onslaught for 7 seconds on Kill"), None, "no stat with 7 s");
        assert_eq!(m("5% INCREASED EVASION RATING PER 10 INTELLIGENCE").unwrap().values, vec![5.0]);
        assert_eq!(m("5% increased Evasion Rating per 12 Intelligence"), None);
    }

    /// Same cases on the real stats list (samples/api), where both Onslaught stats exist.
    #[test]
    fn literal_numbers_on_sample_list() {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/samples/api/trade-data-stats.json");
        let i = StatIndex::from_json(&std::fs::read_to_string(path).unwrap()).unwrap();
        let m = |l: &str| i.match_line(l, "explicit", false).unwrap();
        let on10 = m("20% CHANCE TO GAIN ONSLAUGHT FOR 10 SECONDS ON KILL");
        assert_eq!((on10.id.as_str(), on10.values.clone()), ("explicit.stat_2453026567", vec![20.0]));
        assert_eq!(m("20% CHANCE TO GAIN ONSLAUGHT FOR 4 SECONDS ON KILL").id, "explicit.stat_3023957681");
        let ev = m("5% INCREASED EVASION RATING PER 10 INTELLIGENCE");
        assert_eq!((ev.id.as_str(), ev.values.clone()), ("explicit.stat_810772344", vec![5.0]));
    }

    /// B25: "Pierce 2" fits both the literal-2 entry and the all-'#' entry; the literal one is more specific.
    #[test]
    fn literal_entry_beats_hash_entry() {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/samples/api/trade-data-stats.json");
        let i = StatIndex::from_json(&std::fs::read_to_string(path).unwrap()).unwrap();
        let p2 = i.match_line("PROJECTILES PIERCE 2 ADDITIONAL TARGETS", "explicit", false).unwrap();
        assert_eq!((p2.id.as_str(), p2.values.clone()), ("explicit.stat_3640956958", vec![]));
        let p3 = i.match_line("PROJECTILES PIERCE 3 ADDITIONAL TARGETS", "explicit", false).unwrap();
        assert_eq!((p3.id.as_str(), p3.values.clone()), ("explicit.stat_2067062068", vec![3.0]));
    }

    #[test]
    fn bad_json_is_error() {
        assert!(StatIndex::from_json("not json").is_err());
        assert!(StatIndex::from_json("{}").is_err());
        assert!(StatIndex::from_json(r#"{"result":[]}"#).is_err());
    }
}

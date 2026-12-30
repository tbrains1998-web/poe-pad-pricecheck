//! Explain a timeless jewel read from an item tooltip (owner: B2, HIGH).
//! OCR text is UPPER CASE (match case-insensitively). The seed line is the jewel's `seed_sentence` with the number;
//! the number may be grouped with '.' or ',' or a space ("134.460", "134,460"); OCR 'O' -> '0'.
//! Long lines (Militant Faith) may wrap over two rows: look in `explicits`, then `raw_rows` joined.

use super::data::TimelessData;
use super::search::{change_text, keystones};
use super::{Conqueror, Explain, Jewel, JewelInfo, NodeKind, SocketId, TreeData};
use crate::types::ParsedItem;

/// Jewel + seed + conqueror from a parsed tooltip. None = not a timeless jewel or no seed number read.
pub fn read_jewel(item: &ParsedItem) -> Option<JewelInfo> {
    let named = std::iter::once(&item.name).chain(&item.header).find_map(|s| Jewel::from_name(s));
    // name unreadable: the seed sentence alone still says which jewel it is (each jewel has its own)
    let candidates: Vec<Jewel> = match named {
        Some(j) => vec![j],
        None => Jewel::ALL.to_vec(),
    };
    for text in [join(&item.explicits), join(&item.raw_rows)] {
        for &jewel in &candidates {
            if let Some((seed, conqueror)) = find_sentence(jewel, &text) {
                return Some(JewelInfo { jewel, seed, conqueror });
            }
        }
    }
    None
}

/// Rows joined with one space, lower case, runs of spaces squeezed (wrapped lines become one).
fn join(rows: &[String]) -> String {
    rows.iter().flat_map(|r| r.split_whitespace()).collect::<Vec<_>>().join(" ").to_lowercase()
}

/// Seed + conqueror from `text` (lower case) holding `jewel`'s seed sentence.
fn find_sentence(jewel: Jewel, text: &str) -> Option<(u32, Option<Conqueror>)> {
    let sentence = jewel.seed_sentence().to_lowercase();
    let (before, rest) = sentence.split_once('#')?;
    let middle = rest.split("{}").next().unwrap_or("").trim();
    let before = before.trim();
    // the number sits between `before` and `middle`; if OCR broke the words before it, `middle` still finds it
    let (num_text, after) = if let Some(p) = text.find(before) {
        let tail = &text[p + before.len()..];
        match tail.find(middle) {
            Some(m) => (&tail[..m], &tail[m + middle.len()..]),
            None => (tail, ""),
        }
    } else {
        let m = text.find(middle)?;
        // 'o' = 0 and 'i' / 'l' = a leading 1 to parse_seed, so they do not end the number
        (text[..m].rsplit(|c: char| c.is_alphabetic() && !matches!(c, 'o' | 'i' | 'l')).next().unwrap_or(""), &text[m + middle.len()..])
    };
    let seed = parse_seed(num_text)?;
    let conqueror = after.split(|c: char| !c.is_alphanumeric()).find(|w| !w.is_empty()).and_then(Conqueror::from_name);
    Some((seed, conqueror))
}

/// A seed number from OCR text: "134460", "134.460", "134,460", "134 460", "13446O", "I34460" -> 134460. None = no number.
pub fn parse_seed(text: &str) -> Option<u32> {
    let chars: Vec<char> = text.chars().collect();
    let start = chars.iter().position(|c| c.is_ascii_digit())?;
    let digit = |c: char| c.is_ascii_digit() || c == 'O' || c == 'o';
    let mut out = String::new();
    // OCR reads a leading 1 as I / l / | ("I34460"): only right before the digits and not inside a word
    let one_like = |i: usize| matches!(chars[i], 'I' | 'i' | 'l' | '|') && (i == 0 || !chars[i - 1].is_alphanumeric());
    if start > 0 && one_like(start - 1) {
        out.push('1');
    }
    let mut i = start;
    while i < chars.len() {
        let c = chars[i];
        if digit(c) {
            out.push(if c.is_ascii_digit() { c } else { '0' });
        } else if !(matches!(c, '.' | ',' | ' ') && chars.get(i + 1).is_some_and(|n| n.is_ascii_digit())) {
            break; // a separator only counts with a real digit right after it ("5760 oins" is not 57600)
        }
        i += 1;
    }
    out.parse().ok()
}

/// Plain words: what the name (keystone) does, what the seed does. With `socket` (and the tree): the notables in
/// its radius and what this seed turns them into. Missing data -> lines say so (never panics).
pub fn explain(info: &JewelInfo, data: &mut TimelessData, tree: Option<&TreeData>, socket: Option<SocketId>) -> Explain {
    let jewel = info.jewel;
    let title = match info.conqueror {
        Some(c) => format!("{} - {} {}", jewel.name(), c.name(), info.seed),
        None => format!("{} {}", jewel.name(), info.seed),
    };
    let mut lines = Vec::new();

    // the name -> keystone
    match info.conqueror {
        Some(c) => match keystones().into_iter().find(|k| Conqueror::from_name(&k.conqueror) == Some(c)) {
            Some(k) => {
                lines.push(format!("Name {}: keystone {} - {}", c.name(), k.keystone, k.plain));
                if c.legacy() {
                    lines.push(format!("{} is an old name: only on old jewels.", c.name()));
                }
            }
            None => lines.push(format!("Name {}: keystone text missing.", c.name())),
        },
        None => lines.push("Name not read: the keystone is unknown (the name decides it, not the seed).".into()),
    }

    // the seed
    if jewel.seed_offset(info.seed).is_none() {
        let (lo, hi) = jewel.seed_range();
        let step = if jewel.seed_step() > 1 { format!(", steps of {}", jewel.seed_step()) } else { String::new() };
        lines.push(format!("Seed {} is not a valid {} seed ({lo}-{hi}{step}): maybe misread.", info.seed, jewel.name()));
    } else {
        match (tree, socket) {
            (Some(t), Some(s)) => socket_lines(info, data, t, s, &mut lines),
            _ => {
                lines.push(format!("Seed {}: {}", info.seed, seed_summary(jewel)));
                lines.push("Pick a socket to see what this seed does to the passives near it.".into());
            }
        }
    }
    Explain { title, lines, info: Some(*info) }
}

/// What the seed does to the passives around `socket`: one line per notable / keystone, one line for the smalls.
fn socket_lines(info: &JewelInfo, data: &mut TimelessData, tree: &TreeData, socket: SocketId, lines: &mut Vec<String>) {
    let nodes = tree.nodes_in_radius(socket);
    if nodes.is_empty() {
        lines.push(format!("Socket {socket} is not a timeless jewel socket."));
        return;
    }
    if data.ensure(info.jewel).is_err() {
        lines.push("Timeless data missing: cannot show what the seed does here.".into());
        return;
    }
    let mut smalls: Vec<(String, usize)> = Vec::new();
    for n in nodes {
        let Some(ne) = data.effect(info.jewel, info.seed, info.conqueror, n) else { continue };
        if n.kind == NodeKind::Small {
            // group the small passives: same change -> "3x ..."
            let key = if info.jewel == Jewel::GloriousVanity {
                ne.effects.iter().map(|e| e.name.as_str()).collect::<Vec<_>>().join(" + ")
            } else {
                let t = change_text("", &ne);
                t.trim_start().trim_start_matches("+ ").trim_start_matches("-> ").to_string()
            };
            match smalls.iter_mut().find(|(k, _)| *k == key) {
                Some(g) => g.1 += 1,
                None => smalls.push((key, 1)),
            }
        } else if n.kind == NodeKind::Keystone {
            // the keystone text is already in the first line: name only
            let new = if ne.name.is_empty() { ne.effects.first().map(|e| e.name.as_str()).unwrap_or("?") } else { ne.name.as_str() };
            lines.push(format!("{} (keystone) -> {new}", n.name));
        } else {
            lines.push(change_text(&n.name, &ne));
        }
    }
    if !smalls.is_empty() {
        let parts: Vec<String> = smalls.iter().map(|(k, c)| format!("{c}x {k}")).collect();
        lines.push(format!("Small passives: {}", parts.join(", ")));
    }
}

/// Short plain words for what a seed of this jewel does (no socket picked).
fn seed_summary(jewel: Jewel) -> &'static str {
    match jewel {
        Jewel::GloriousVanity => "changes every passive in the radius: notables become Vaal notables, small passives get new Vaal stats.",
        Jewel::LethalPride => "adds one bonus to each notable in the radius; small passives get +4 Strength (+2 on Strength/Dex/Int nodes).",
        Jewel::BrutalRestraint => "adds one bonus to each notable in the radius; small passives get +4 Dexterity (+2 on Strength/Dex/Int nodes).",
        Jewel::MilitantFaith => "gives each notable in the radius +5 Devotion or turns it into a Templar notable; small passives give +5 Devotion (Strength/Dex/Int nodes become +10 Devotion).",
        Jewel::ElegantHubris => "turns each notable in the radius into an Eternal Empire notable; small passives become empty (Price of Glory).",
        Jewel::HeroicTragedy => "turns each notable in the radius into a Kalguuran notable; small passives give 2% increased Ward (1% on Strength/Dex/Int nodes).",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_seed_stops_at_words() {
        assert_eq!(parse_seed("5760 coins"), Some(5760));
        assert_eq!(parse_seed(" 1.234 dekhara"), Some(1234));
        assert_eq!(parse_seed("99999999999"), None, "overflow");
        assert_eq!(parse_seed("O"), None);
        // M-a: a leading I / l / | is a 1, but not the end of a word
        for t in ["I34460", "l34460", "|34460", " i34.460 coins"] {
            assert_eq!(parse_seed(t), Some(134460), "{t:?}");
        }
        assert_eq!(parse_seed("nail 5760"), Some(5760));
        assert_eq!(parse_seed("nail5760"), Some(5760), "l inside a word is not a 1");
        // r2 minor: after a separator only a real digit goes on ("oins" = OCR-broken "coins")
        assert_eq!(parse_seed(" 5760 oins to commemorate caspiro"), Some(5760));
        assert_eq!(parse_seed("5760,o"), Some(5760));
        assert_eq!(parse_seed("13446O"), Some(134460));
    }

    #[test]
    fn sentence_with_a_leading_i_for_1() {
        assert_eq!(find_sentence(Jewel::ElegantHubris, "commissioned i34460 coins to commemorate caspiro"), Some((134460, Some(Conqueror::Caspiro))));
        assert_eq!(find_sentence(Jewel::ElegantHubris, "c0mmissi0ned i34460 coins to commemorate caspiro"), Some((134460, Some(Conqueror::Caspiro))));
    }

    #[test]
    fn sentence_found_without_the_words_before_the_number() {
        let t = "c0mmissi0ned 134.460 coins to commemorate caspiro passives in radius";
        assert_eq!(find_sentence(Jewel::ElegantHubris, t), Some((134460, Some(Conqueror::Caspiro))));
    }

    #[test]
    fn bad_seed_says_so() {
        let i = JewelInfo { jewel: Jewel::ElegantHubris, seed: 2010, conqueror: None };
        let e = explain(&i, &mut TimelessData::default(), None, None);
        assert!(e.lines.iter().any(|l| l.contains("not a valid Elegant Hubris seed")), "{e:?}");
    }
}

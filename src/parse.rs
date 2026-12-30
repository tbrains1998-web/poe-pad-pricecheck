//! OCR rows -> ParsedItem (owner: parse builder).
//! Rows whose centre y is inside `item_box.plate` are the header. Body rows are split into blocks by
//! `item_box.separators_y`, then by text rules (a "REQUIRES ..." row is always its own block), so a missing
//! separator around the requirements does not break the sections. Block order on screen: properties /
//! requirements / implicits / explicits / flavour (uniques); any block can be missing.
//! Text is UPPER CASE from OCR: keywords are matched case-insensitively (and ignoring spaces); section lines
//! are cleaned (trim, single spaces, 'O'->'0' inside numbers); `raw_rows` keeps the input text unchanged.
//! Rarity: `hint` unless the text says otherwise ("STACK SIZE" = currency, 2 header lines = rare/unique,
//! gem "LEVEL: n" property with an Unknown/Normal hint = gem).

use crate::types::{ItemBox, OcrRow, ParsedItem, Rarity};

// CONTRACT-ISSUE: ParsedItem has no map tier field. The "MAP TIER: n" row stays in `properties`;
// `map_tier()` below reads it. The manager may add a field to types.rs later.

pub fn parse_rows(rows: &[OcrRow], item_box: &ItemBox, hint: Rarity) -> ParsedItem {
    let mut item = ParsedItem { rarity: hint, raw_rows: rows.iter().map(|r| r.text.clone()).collect(), ..Default::default() };
    let lines = join_same_line(rows);
    if lines.is_empty() {
        return item;
    }

    // --- header / body ---
    let plate = &item_box.plate;
    let (header, body): (Vec<Line>, Vec<Line>) = if plate.w > 0 && plate.h > 0 {
        let header = lines.iter().filter(|l| l.cy >= plate.y as f32 && l.cy < plate.bottom() as f32).cloned().collect();
        let body = lines.iter().filter(|l| l.cy >= plate.bottom() as f32).cloned().collect();
        (header, body)
    } else {
        // No plate: first 1 (2 for rare/unique) rows, stopping at a row that looks like body text.
        let want = if matches!(hint, Rarity::Rare | Rarity::Unique) { 2 } else { 1 };
        let n = lines.iter().take(want).take_while(|l| !l.text.contains(':') && !is_requires(&l.text)).count().max(1);
        (lines[..n].to_vec(), lines[n..].to_vec())
    };
    item.header = header.iter().take(2).map(|l| l.text.clone()).collect();

    // --- body blocks: by separators, then by text rules ---
    let mut blocks: Vec<Vec<String>> = Vec::new();
    let mut cur: Option<usize> = None;
    for l in &body {
        let idx = item_box.separators_y.iter().filter(|&&s| (s as f32) < l.cy).count();
        if cur != Some(idx) {
            blocks.push(Vec::new());
            cur = Some(idx);
        }
        if let Some(b) = blocks.last_mut() {
            b.push(l.text.clone());
        }
    }
    let blocks = split_by_text(blocks);

    // --- properties / requirements / rest ---
    let req = blocks.iter().position(|b| b.first().is_some_and(|t| is_requires(t)));
    let (props_end, rest_start) = match req {
        Some(r) => {
            item.requirements = blocks[r].clone();
            (r, r + 1)
        }
        None if blocks.first().is_some_and(|b| looks_like_properties(b)) => (1, 1),
        None => (0, 0),
    };
    item.properties = blocks[..props_end].concat();

    // --- meta rows anywhere in the body ---
    let mut unidentified = false;
    for t in body.iter().map(|l| &l.text) {
        let k = key(t);
        if k.starts_with("ITEMLEVEL") {
            item.item_level = first_uint(t);
        } else if k == "CORRUPTED" {
            item.corrupted = true;
        } else if k == "UNIDENTIFIED" {
            unidentified = true;
        } else if k.starts_with("SOCKETS:") {
            item.links = links_from_sockets(t);
        } else if k.starts_with("STACKSIZE") {
            item.stack_size = first_uint(t);
        }
    }
    let mut rest: Vec<Vec<String>> = blocks[rest_start..]
        .iter()
        .map(|b| b.iter().filter(|t| !is_meta(t)).cloned().collect::<Vec<_>>())
        .filter(|b| !b.is_empty())
        .collect();
    drop_usage_text(&mut rest);
    // B72: contracts / blueprints end with orange flavour text (no colour here): a last block with digits in fewer
    // than half its rows is flavour, never mods. Usage text ("GIVE THIS CONTRACT TO ADIYAH ...") went above.
    let heist = crate::heist::heist_base(&item.header.join(" ")).is_some();
    if heist && !rest.is_empty() && rest.last().is_some_and(|b| b.iter().filter(|t| t.chars().any(|c| c.is_ascii_digit())).count() * 2 < b.len()) {
        item.flavour = rest.pop().unwrap_or_default();
    }

    // --- properties: class line, quality, gem level ---
    // a gem "LEVEL: n" row marks a gem even when OCR dropped the n (a lone "1"); the level then stays None
    let (mut gem_level, mut gem_row) = (None, false);
    for t in &item.properties {
        let k = key(t);
        if k.starts_with("QUALITY") {
            // "QUALITY (ATTACK MODIFIERS): +20%" -> number after the last ':'
            let tail = t.rsplit_once(':').map(|(_, v)| v).unwrap_or(t);
            item.quality = first_uint(tail).or_else(|| first_uint(t));
        } else if k.starts_with("LEVEL") && k[5..].starts_with(|c: char| c == ':' || c.is_ascii_digit()) {
            gem_level = first_uint(t);
            gem_row = true;
        }
    }

    // --- rarity ---
    let has_stack = item.stack_size.is_some();
    item.rarity = match hint {
        Rarity::DivinationCard => hint,
        _ if has_stack => Rarity::Currency,
        Rarity::Unknown | Rarity::Normal | Rarity::Magic | Rarity::Currency | Rarity::Gem if item.header.len() >= 2 => Rarity::Rare,
        Rarity::Unknown | Rarity::Normal if gem_row => Rarity::Gem,
        Rarity::Unknown if !rest.is_empty() => Rarity::Magic,
        Rarity::Unknown => Rarity::Normal,
        h => h,
    };
    if item.rarity == Rarity::Gem {
        item.gem_level = gem_level;
    }
    if matches!(item.rarity, Rarity::Normal | Rarity::Magic | Rarity::Rare | Rarity::Unique) {
        item.item_class = item
            .properties
            .first()
            .filter(|t| !t.contains(':') && !t.contains(',') && !t.chars().any(|c| c.is_ascii_digit()))
            .cloned();
    }

    // --- mods ---
    match item.rarity {
        Rarity::Gem | Rarity::Currency | Rarity::DivinationCard => {}
        _ if unidentified => item.implicits = rest.pop().unwrap_or_default(),
        Rarity::Normal => item.implicits = rest.pop().unwrap_or_default(),
        r => {
            if r == Rarity::Unique && rest.len() >= 2 {
                item.flavour = rest.pop().unwrap_or_default();
            }
            item.explicits = rest.pop().unwrap_or_default();
            // Earlier blocks (enchants) are left out on purpose: no way to tell them apart by text.
            item.implicits = rest.pop().unwrap_or_default();
        }
    }

    // --- name / base ---
    item.name = item.header.first().cloned().unwrap_or_default();
    item.base_type = match item.rarity {
        Rarity::Rare | Rarity::Unique => item.header.get(1).cloned().unwrap_or_else(|| item.name.clone()),
        Rarity::Magic => magic_base(&item.name),
        Rarity::Normal => strip_prefix_ci(&item.name, "SUPERIOR ").unwrap_or(&item.name).to_string(),
        _ => item.name.clone(),
    };
    item
}

/// Map tier from a "MAP TIER: 16" property row, if any.
pub fn map_tier(item: &ParsedItem) -> Option<u32> {
    item.properties.iter().find(|t| key(t).starts_with("MAPTIER")).and_then(|t| first_uint(t))
}

#[derive(Debug, Clone)]
struct Line {
    text: String,
    cy: f32,
}

/// Clean every row and join pieces of the same screen line (OCR splits wide rows), in x order.
fn join_same_line(rows: &[OcrRow]) -> Vec<Line> {
    let mut rs: Vec<&OcrRow> = rows.iter().filter(|r| !r.text.trim().is_empty()).collect();
    rs.sort_by(|a, b| a.rect.cy().total_cmp(&b.rect.cy()).then(a.rect.x.cmp(&b.rect.x)));
    let mut groups: Vec<Vec<&OcrRow>> = Vec::new();
    for r in rs {
        let same = groups.last().and_then(|g| g.first()).is_some_and(|f| {
            let min_h = (f.rect.h.min(r.rect.h) as f32).max(1.0);
            (f.rect.cy() - r.rect.cy()).abs() < 0.5 * min_h
        });
        match groups.last_mut() {
            Some(g) if same => g.push(r),
            _ => groups.push(vec![r]),
        }
    }
    groups
        .into_iter()
        .filter_map(|mut g| {
            g.sort_by_key(|r| r.rect.x);
            let cy = g.iter().map(|r| r.rect.cy()).sum::<f32>() / g.len() as f32;
            let text = clean(&g.iter().map(|r| r.text.as_str()).collect::<Vec<_>>().join(" "));
            (!text.is_empty()).then_some(Line { text, cy })
        })
        .collect()
}

/// A "REQUIRES ..." row starts its own block; the next row that is not a wrapped part of it starts another.
fn split_by_text(blocks: Vec<Vec<String>>) -> Vec<Vec<String>> {
    let mut out: Vec<Vec<String>> = Vec::new();
    for b in blocks {
        let mut cur: Vec<String> = Vec::new();
        let mut in_req = false;
        for t in b {
            if is_requires(&t) || (in_req && !is_req_continuation(&t)) {
                if !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                }
                in_req = is_requires(&t);
            }
            cur.push(t);
        }
        if !cur.is_empty() {
            out.push(cur);
        }
    }
    out
}

fn clean(s: &str) -> String {
    let s: String = s
        .chars()
        .map(|c| match c {
            '\u{2018}' | '\u{2019}' | '`' => '\'',
            '\u{2013}' | '\u{2014}' => '-',
            c => c,
        })
        .collect();
    s.split_whitespace().map(fix_number_token).collect::<Vec<_>>().join(" ")
}

/// "1O%" -> "10%", "2O-36" -> "20-36": only in tokens that have a digit and no letters except O.
fn fix_number_token(t: &str) -> String {
    let has_digit = t.chars().any(|c| c.is_ascii_digit());
    if has_digit && t.chars().filter(|c| c.is_alphabetic()).all(|c| c == 'O' || c == 'o') {
        t.replace(['O', 'o'], "0")
    } else {
        t.to_string()
    }
}

/// Upper case, spaces removed: tolerant keyword match ("STACKSIZE" when OCR drops a space).
fn key(t: &str) -> String {
    t.chars().filter(|c| !c.is_whitespace()).flat_map(char::to_uppercase).collect()
}

fn is_requires(t: &str) -> bool {
    key(t).starts_with("REQUIRE")
}

/// Second line of a wrapped requirements row, e.g. "134 INT".
fn is_req_continuation(t: &str) -> bool {
    let mut any = false;
    for tok in t.split([' ', ',', '.']).filter(|s| !s.is_empty()) {
        any = true;
        let up = tok.to_uppercase();
        let ok = up.chars().all(|c| c.is_ascii_digit())
            || matches!(up.as_str(), "LEVEL" | "STR" | "DEX" | "INT" | "(GEM)" | "(UNMET)");
        if !ok {
            return false;
        }
    }
    any
}

fn looks_like_properties(b: &[String]) -> bool {
    !b.is_empty() && b.iter().filter(|t| t.contains(':')).count() * 2 >= b.len()
}

/// Rows that are not mods: item level, sockets, corrupted, influence, trade notes...
fn is_meta(t: &str) -> bool {
    let k = key(t);
    ["ITEMLEVEL", "SOCKETS:", "NOTE:", "STACKSIZE"].iter().any(|p| k.starts_with(p))
        || matches!(
            k.as_str(),
            "CORRUPTED"
                | "MIRRORED"
                | "SPLIT"
                | "UNIDENTIFIED"
                | "SHAPERITEM"
                | "ELDERITEM"
                | "CRUSADERITEM"
                | "HUNTERITEM"
                | "REDEEMERITEM"
                | "WARLORDITEM"
                | "SEARINGEXARCHITEM"
                | "EATEROFWORLDSITEM"
                | "SYNTHESISEDITEM"
                | "FRACTUREDITEM"
        )
}

/// Start of the fixed "how to use" text shown last on jewels, maps, flasks, gems, currency... (letters and
/// digits only, so OCR spacing / "RIGHT-CLICK" do not matter).
/// "GIVETHIS": heist contracts / blueprints ("GIVE THIS CONTRACT TO ADIYAH IN THE ROGUE HARBOUR ...", B72).
const USAGE_STARTS: [&str; 8] =
    ["PLACEIN", "PLACETHIS", "TRAVELTOTHIS", "RIGHTCLICK", "SHIFTCLICK", "CANBEUSEDINAPERSONAL", "MAPSCANONLYBEUSED", "GIVETHIS"];
/// Phrases that mark a usage row even when it is a wrapped middle part.
const USAGE_PARTS: [&str; 4] = ["RIGHTCLICKTO", "SHIFTCLICKTO", "PERSONALMAPDEVICE", "MAPSCANONLYBEUSEDONCE"];

fn is_usage(t: &str) -> bool {
    let k: String = t.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_uppercase).collect();
    USAGE_STARTS.iter().any(|p| k.starts_with(p)) || USAGE_PARTS.iter().any(|p| k.contains(p))
}

/// Usage text is always the last section: cut from its first usage row on (the rows after it are wrapped
/// parts of the same text), drop blocks left empty, repeat for a stray separator. The usage row may sit in the
/// second-to-last block when a stray separator split off a wrapped tail with no marker ("BELT. REFILLS ...").
fn drop_usage_text(blocks: &mut Vec<Vec<String>>) {
    loop {
        let n = blocks.len();
        let Some((b, i)) = (n.saturating_sub(2)..n).find_map(|b| blocks[b].iter().position(|t| is_usage(t)).map(|i| (b, i))) else {
            break;
        };
        blocks.truncate(b + 1);
        blocks[b].truncate(i);
        if blocks[b].is_empty() {
            blocks.pop();
        }
    }
}

/// First whole number in `s`; commas between digits are thousand separators ("1,234/5,000" -> 1234).
fn first_uint(s: &str) -> Option<u32> {
    let cs: Vec<char> = s.chars().collect();
    let start = cs.iter().position(|c| c.is_ascii_digit())?;
    let mut digits = String::new();
    let mut i = start;
    while i < cs.len() {
        if cs[i].is_ascii_digit() {
            digits.push(cs[i]);
        } else if !(cs[i] == ',' && cs.get(i + 1).is_some_and(|c| c.is_ascii_digit())) {
            break;
        }
        i += 1;
    }
    digits.parse().ok()
}

/// "SOCKETS: B-B-B-B-B-B" -> Some(6); fewer than 5 linked -> None.
fn links_from_sockets(t: &str) -> Option<u32> {
    let groups = t.split_once(':').map(|(_, v)| v)?;
    let max = groups
        .split_whitespace()
        .map(|g| g.split('-').filter(|s| !s.is_empty()).count() as u32)
        .max()?;
    (max >= 5).then_some(max)
}

fn strip_prefix_ci<'a>(s: &'a str, prefix: &str) -> Option<&'a str> {
    s.get(..prefix.len()).filter(|p| p.eq_ignore_ascii_case(prefix)).map(|_| &s[prefix.len()..])
}

/// Magic map prefix words (possessive ones like "OVERLORD'S" are caught by the 'S rule).
const MAP_PREFIXES: [&str; 36] = [
    "ABHORRENT", "ANARCHIC", "ARMOURED", "BIPEDAL", "BURNING", "CAPRICIOUS", "CEREMONIAL", "CHAINING",
    "CONFLAGRATING", "DEMONIC", "EMANANT", "ENTHRALLED", "FEASTING", "FECUND", "FERAL", "FLEET", "FREEZING",
    "GRASPING", "HAUNTING", "HEXPROOF", "HEXWARDED", "IMPALING", "IMPERVIOUS", "MIRRORED", "PRISMATIC",
    "PROFANE", "PUNISHING", "SAVAGE", "SHOCKING", "SKELETAL", "SLITHERING", "SPLITTING", "STALWART", "TWINNED",
    "UNSTOPPABLE", "UNWAVERING",
];

/// Magic name -> base: drop the " OF ..." suffix, then one prefix word.
/// shortcut: guesses the base length (2 words, 3 for flasks/cluster jewels); a 1-word base or an item
/// without a prefix keeps/loses a word. Upgrade: match against the trade items base list when one is loaded.
fn magic_base(name: &str) -> String {
    let mut words: Vec<&str> = name.split(' ').filter(|w| !w.is_empty()).collect();
    if let Some(m) = words.iter().rposition(|w| w.eq_ignore_ascii_case("MAP")) {
        // Maps: the base ends at "MAP" (suffixes never hold it, bases can: "LAIR OF THE HYDRA MAP").
        let has_suffix = m + 1 < words.len();
        words.truncate(m + 1);
        if let Some(b) = words.iter().position(|w| w.eq_ignore_ascii_case("BLIGHTED") || w.eq_ignore_ascii_case("BLIGHT-RAVAGED")) {
            return words[b..].join(" ");
        }
        // A magic item has a prefix or a suffix: no suffix -> the first word is a prefix.
        // shortcut: with a suffix only known prefix words are dropped; an unknown one stays in the base
        // (ninja prices generic maps by tier, so only special maps need the exact base).
        let first = words[0].to_uppercase();
        if words.len() >= 3 && (!has_suffix || first.ends_with("'S") || MAP_PREFIXES.contains(&first.as_str())) {
            words.remove(0);
        }
        return words.join(" ");
    }
    if let Some(i) = words.iter().position(|w| w.eq_ignore_ascii_case("OF")) {
        if i > 0 {
            words.truncate(i);
        }
    }
    let joined = words.join(" ").to_uppercase();
    let three = ["LIFE FLASK", "MANA FLASK", "HYBRID FLASK", "CLUSTER JEWEL"].iter().any(|e| joined.ends_with(e));
    if words.len() > if three { 3 } else { 2 } {
        words.remove(0);
    }
    words.join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::Rect;

    fn row(t: &str, x: i32, cy: i32) -> OcrRow {
        OcrRow { text: t.into(), rect: Rect::new(x, cy - 7, t.len() as i32 * 7, 14) }
    }
    fn plate() -> Rect {
        Rect::new(286, 41, 377, 43)
    }
    /// Rows centred at x 475, one per 19 px from y 100 (header at 53/73 when two lines).
    fn screen(header: &[&str], body: &[&str]) -> Vec<OcrRow> {
        let hy: &[i32] = if header.len() >= 2 { &[53, 73] } else { &[62] };
        let mut v: Vec<OcrRow> = header.iter().zip(hy).map(|(t, y)| row(t, 475 - t.len() as i32 * 7 / 2, *y)).collect();
        for (i, t) in body.iter().enumerate() {
            v.push(row(t, 475 - t.len() as i32 * 7 / 2, 100 + 19 * i as i32));
        }
        v
    }
    fn bx(seps: &[i32]) -> ItemBox {
        ItemBox { plate: plate(), body: Rect::new(286, 84, 377, 300), rarity_hint: Rarity::Unknown, separators_y: seps.to_vec() }
    }
    const WAND_BODY: [&str; 11] = [
        "WAND",
        "QUALITY: +5%",
        "PHYSICAL DAMAGE: 2O-36",
        "CRITICAL STRIKE CHANCE: 8.00%",
        "ATTACKS PER SECOND: 1.50",
        "REQUIRES LEVEL 49, 81 INT",
        "MINIONS DEAL 13% INCREASED DAMAGE",
        "48% INCREASED PHYSICAL DAMAGE",
        "GAIN 7 MANA PER ENEMY KILLED",
        "MINIONS DEAL 38% INCREASED DAMAGE",
        "MINIONS HAVE 6% INCREASED ATTACK AND CAST SPEED",
    ];

    #[test]
    fn no_separators_falls_back_to_text_rules() {
        let p = parse_rows(&screen(&["MORBID WEAVER", "CALLING WAND"], &WAND_BODY), &bx(&[]), Rarity::Unknown);
        assert_eq!(p.rarity, Rarity::Rare);
        assert_eq!(p.base_type, "CALLING WAND");
        assert_eq!(p.item_class.as_deref(), Some("WAND"));
        assert_eq!(p.properties.len(), 5);
        assert_eq!(p.properties[2], "PHYSICAL DAMAGE: 20-36", "O->0 inside numbers");
        assert_eq!(p.requirements, vec!["REQUIRES LEVEL 49, 81 INT"]);
        assert!(p.implicits.is_empty());
        assert_eq!(p.explicits.len(), 5, "implicit merged into explicits without a separator");
    }

    #[test]
    fn missing_separator_around_requirements() {
        // only the implicit/explicit separator found (y between rows 6 and 7 = 100+19*6.5)
        let p = parse_rows(&screen(&["MORBID WEAVER", "CALLING WAND"], &WAND_BODY), &bx(&[223]), Rarity::Rare);
        assert_eq!(p.requirements.len(), 1);
        assert_eq!(p.implicits, vec!["MINIONS DEAL 13% INCREASED DAMAGE"]);
        assert_eq!(p.explicits.len(), 4);
    }

    #[test]
    fn split_row_pieces_are_joined_and_cleaned() {
        let mut rows = screen(&["MORBID WEAVER", "CALLING WAND"], &["WAND"]);
        // requires line split into 3 OCR pieces, given out of order
        rows.push(row("81 INT", 560, 139));
        rows.push(row("REQUIRES  LEVEL 49", 330, 139));
        rows.push(row("(GEM),", 470, 140));
        rows.push(row("  MINIONS DEAL 1O% INCREASED DAMAGE ", 350, 158));
        let p = parse_rows(&rows, &bx(&[130, 149]), Rarity::Rare);
        assert_eq!(p.requirements, vec!["REQUIRES LEVEL 49 (GEM), 81 INT"]);
        assert_eq!(p.explicits, vec!["MINIONS DEAL 10% INCREASED DAMAGE"]);
        assert_eq!(p.raw_rows.len(), 7, "raw rows unchanged");
    }

    #[test]
    fn wrapped_requirements_stay_together() {
        let body = ["PHYSICAL DAMAGE: 5-9", "REQUIRES LEVEL 70, 58 DEX,", "134 INT", "+20 TO MAXIMUM LIFE"];
        let p = parse_rows(&screen(&["GRIM BANE", "SPIKED GLOVES"], &body), &bx(&[]), Rarity::Rare);
        assert_eq!(p.requirements.len(), 2);
        assert_eq!(p.explicits, vec!["+20 TO MAXIMUM LIFE"]);
        assert_eq!(p.item_class, None);
    }

    #[test]
    fn meta_rows_and_magic_base() {
        let body = ["QUALITY: +20%", "REQUIRES LEVEL 60", "SOCKETS: B-B-B-B-B R", "ITEM LEVEL: 84", "+80 TO MAXIMUM LIFE", "CORRUPTED"];
        let p = parse_rows(&screen(&["HALE ASTRAL PLATE OF THE WHALE"], &body), &bx(&[109, 128, 147, 166, 185]), Rarity::Magic);
        assert_eq!(p.rarity, Rarity::Magic);
        assert_eq!(p.base_type, "ASTRAL PLATE");
        assert_eq!(p.quality, Some(20));
        assert_eq!(p.item_level, Some(84));
        assert_eq!(p.links, Some(5));
        assert!(p.corrupted);
        assert_eq!(p.explicits, vec!["+80 TO MAXIMUM LIFE"]);
        assert!(p.implicits.is_empty());
    }

    #[test]
    fn magic_base_rules() {
        assert_eq!(magic_base("THIRSTY CALLING WAND"), "CALLING WAND");
        assert_eq!(magic_base("CALLING WAND OF THE BEAR"), "CALLING WAND");
        assert_eq!(magic_base("EXPERIMENTER'S DIVINE LIFE FLASK OF HEAT"), "DIVINE LIFE FLASK");
    }

    #[test]
    fn map_tier_and_unknown_gem() {
        let p = parse_rows(&screen(&["STRAND MAP"], &["MAP TIER: 16", "ITEM QUANTITY: +50%"]), &bx(&[]), Rarity::Normal);
        assert_eq!(map_tier(&p), Some(16));
        let g = parse_rows(&screen(&["RAISE ZOMBIE"], &["MINION, SPELL", "LEVEL: 2O (MAX)", "QUALITY: +2O%"]), &bx(&[]), Rarity::Unknown);
        assert_eq!(g.rarity, Rarity::Gem);
        assert_eq!(g.gem_level, Some(20));
        assert_eq!(g.quality, Some(20));
        assert_eq!(g.item_class, None);
    }

    #[test]
    fn stack_size_thousands_and_no_plate() {
        let rows = vec![row("CHAOS ORB", 440, 20), row("STACK SIZE: 1,234/5,000", 400, 50)];
        let p = parse_rows(&rows, &ItemBox::default(), Rarity::Normal);
        assert_eq!(p.rarity, Rarity::Currency);
        assert_eq!(p.name, "CHAOS ORB");
        assert_eq!(p.stack_size, Some(1234));
    }

    const JEWEL_MODS: [&str; 2] = ["+12% TO LIGHTNING RESISTANCE", "10% INCREASED MAXIMUM ENERGY SHIELD"];

    /// B27: flask usage text split by a stray separator; the tail row has no usage marker of its own.
    #[test]
    fn split_flask_usage_tail_is_dropped() {
        let mods = ["25% INCREASED LIFE RECOVERED", "IMMUNITY TO BLEEDING DURING EFFECT"];
        let body = ["QUALITY: +20%", "RECOVERS 1200 LIFE OVER 3 SECONDS", mods[0], mods[1], "RIGHT CLICK TO DRINK. CAN ONLY HOLD CHARGES WHILE IN", "BELT. REFILLS AS YOU KILL MONSTERS."];
        // separators after the property rows, before the usage text, and a stray one inside it
        let p = parse_rows(&screen(&["EXPERIMENTER'S DIVINE LIFE FLASK OF HEAT"], &body), &bx(&[128, 166, 185]), Rarity::Magic);
        assert_eq!(p.explicits, mods.to_vec(), "{p:?}");
        assert!(p.implicits.is_empty(), "{:?}", p.implicits);
    }

    #[test]
    fn wrapped_usage_block_is_dropped() {
        // usage text wraps over 2 screen rows, own block (separator at 132)
        let body = [JEWEL_MODS[0], JEWEL_MODS[1], "PLACE INTO AN ALLOCATED JEWEL SOCKET ON THE PASSIVE", "SKILL TREE. RIGHT CLICK TO REMOVE FROM THE SOCKET."];
        let p = parse_rows(&screen(&["GRIM SPARK", "COBALT JEWEL"], &body), &bx(&[132]), Rarity::Rare);
        assert_eq!(p.explicits, JEWEL_MODS.to_vec());
        assert!(p.implicits.is_empty(), "{:?}", p.implicits);
    }

    #[test]
    fn usage_rows_cut_when_separator_missing() {
        let body = [JEWEL_MODS[0], JEWEL_MODS[1], "PLACE INTO AN ALLOCATED JEWEL SOCKET ON THE PASSIVE", "SKILL TREE. RIGHT CLICK TO REMOVE FROM THE SOCKET."];
        let p = parse_rows(&screen(&["GRIM SPARK", "COBALT JEWEL"], &body), &bx(&[]), Rarity::Rare);
        assert_eq!(p.explicits, JEWEL_MODS.to_vec());
        // a stray separator inside the wrapped text
        let p = parse_rows(&screen(&["GRIM SPARK", "COBALT JEWEL"], &body), &bx(&[132, 151]), Rarity::Rare);
        assert_eq!(p.explicits, JEWEL_MODS.to_vec());
        assert!(p.implicits.is_empty(), "{:?}", p.implicits);
    }

    #[test]
    fn white_jewel_unknown_hint_is_normal_without_mods() {
        let body = ["PLACE INTO AN ALLOCATED JEWEL SOCKET ON THE PASSIVE", "SKILL TREE. RIGHT-CLICK TO REMOVE FROM THE SOCKET."];
        let p = parse_rows(&screen(&["COBALT JEWEL"], &body), &bx(&[]), Rarity::Unknown);
        assert_eq!(p.rarity, Rarity::Normal);
        assert!(p.implicits.is_empty() && p.explicits.is_empty(), "{p:?}");
    }

    #[test]
    fn magic_map_base_rules() {
        assert_eq!(magic_base("COLD RIVER MAP OF EXPOSURE"), "COLD RIVER MAP", "suffix only: no prefix to drop");
        assert_eq!(magic_base("FECUND COLD RIVER MAP OF EXPOSURE"), "COLD RIVER MAP");
        assert_eq!(magic_base("FECUND STRAND MAP OF EXPOSURE"), "STRAND MAP");
        assert_eq!(magic_base("OVERLORD'S STRAND MAP"), "STRAND MAP");
        assert_eq!(magic_base("SAVAGE TOXIC SEWER MAP"), "TOXIC SEWER MAP", "no suffix: first word is a prefix");
        assert_eq!(magic_base("STRAND MAP OF EXPOSURE"), "STRAND MAP");
        assert_eq!(magic_base("LAIR OF THE HYDRA MAP OF BALANCE"), "LAIR OF THE HYDRA MAP");
        assert_eq!(magic_base("TWINNED LAIR OF THE HYDRA MAP"), "LAIR OF THE HYDRA MAP");
        assert_eq!(magic_base("FECUND BLIGHTED COLD RIVER MAP OF EXPOSURE"), "BLIGHTED COLD RIVER MAP");
        assert_eq!(magic_base("Fecund Vaal Temple Map"), "Vaal Temple Map");
    }

    #[test]
    fn junk_does_not_panic() {
        let rows = vec![row("", 0, 0), row("   ", 5, 5), row("LEVEL", 0, 300), row("QUALITY", 0, 320), row("99999999999999", 0, 340)];
        let p = parse_rows(&rows, &bx(&[i32::MIN, i32::MAX]), Rarity::Unknown);
        assert!(p.name.is_empty());
        assert_eq!(first_uint("99999999999999"), None);
    }
}

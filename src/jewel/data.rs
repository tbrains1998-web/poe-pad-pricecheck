//! Timeless jewel lookup tables (owner: B1, HIGH). See recon/jewel/data/FORMAT.md (sections 2-8).
//! - `load` reads legion.json + node_index.json only; a jewel's zlib table is inflated on first use (`ensure`),
//!   Glorious Vanity only when a GV lookup is asked (5 parts joined as raw bytes, then ONE inflate).
//! - Jewels 2-6: byte = table[index * seed_count + offset], notables only (index < size_notable); small passives
//!   get the fixed effects of FORMAT.md section 7. GV: variable-length entries (length table + blocks, section 5).
//! - local byte -> global id via local_to_global[jewel]; global < ADDITIONS = addition, else node[global - ADDITIONS].
//! - Elegant Hubris: the caller passes the IN-GAME seed; `Jewel::seed_offset` does the /20.
//! - Keystones come from the conqueror (`Conqueror::keystone_pob_id`), never from the seed.
//! The file-format structs below (`LegionFile`, `IndexFile`) are shared only with src/bin/jewel_convert.rs (also
//! B1), so B1 may change them; everything else `pub` here is contract.

use super::{Conqueror, Effect, EntryKind, Jewel, LegionEntry, NodeEffect, NodeKind, TreeNode};
use crate::types::{AppError, Result};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::io::Read;
use std::path::{Path, PathBuf};

/// `data.timelessJewelAdditions`: global ids below this are additions, the rest are nodes.
pub const ADDITIONS: u16 = 337;
/// Converter outputs in `data_folder()`.
pub const LEGION_FILE: &str = "legion.json";
pub const INDEX_FILE: &str = "node_index.json";

/// One stat of a legion entry (LegionPassives.lua `stats[key]`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct StatInfo {
    pub min: f64,
    pub max: f64,
    /// 1-based roll position in a GV entry.
    pub index: u32,
    pub fmt: String,
}

/// One LegionPassives.lua entry (additions[i] or nodes[i]).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct LegionRaw {
    pub id: String,
    /// `dn`
    pub name: String,
    /// `sd` (text with "(7-12)" ranges)
    pub lines: Vec<String>,
    /// `sortedStats`
    pub sorted_stats: Vec<String>,
    pub stats: HashMap<String, StatInfo>,
    /// `ks` / `not` (nodes only; false for additions)
    #[serde(default)]
    pub keystone: bool,
    #[serde(default)]
    pub notable: bool,
}

/// legion.json = LegionPassives.lua as JSON (arrays 0-based: additions[global], nodes[global - ADDITIONS]).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct LegionFile {
    pub additions: Vec<LegionRaw>,
    pub nodes: Vec<LegionRaw>,
}

/// node_index.json = NodeIndexMapping.lua as JSON.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct IndexFile {
    /// Rows 0..size_notable are notables (454).
    pub size_notable: u32,
    /// tree node id -> (row index, GV byte size).
    pub nodes: HashMap<u32, (u32, u32)>,
    /// [jewel pob_id - 1] -> local byte -> global id (missing byte = the byte itself).
    pub local_to_global: Vec<HashMap<u8, u16>>,
}

/// Glorious Vanity: where each node's block starts, plus per-node prefix sums of the entry lengths (made on use).
#[derive(Default)]
struct GvIndex {
    /// Number of rows in the length table (1937).
    rows: usize,
    /// Byte offset of each row's block in the unpacked table.
    block_start: Vec<usize>,
    /// row -> start of each seed's entry inside the block (blocks are < 64 KB: max 28781 bytes in 3.30).
    prefix: HashMap<usize, Vec<u32>>,
}

/// All timeless data. Tables inflate lazily, so `&mut self` for lookups.
#[derive(Default)]
pub struct TimelessData {
    dir: PathBuf,
    legion: LegionFile,
    index: IndexFile,
    entries: Vec<LegionEntry>,
    /// legion id -> global id (additions 0..337, nodes 337..)
    by_id: HashMap<String, u16>,
    tables: HashMap<Jewel, Vec<u8>>,
    gv: GvIndex,
}

impl TimelessData {
    /// Read legion.json + node_index.json from `dir` (`jewel::data_folder()`). No zlib work yet.
    pub fn load(dir: &Path) -> Result<TimelessData> {
        let mut legion: LegionFile = serde_json::from_str(&std::fs::read_to_string(dir.join(LEGION_FILE))?)?;
        for r in legion.additions.iter_mut().chain(legion.nodes.iter_mut()) {
            r.name = r.name.trim().to_string(); // PoB has "Mana " etc. (M-p)
        }
        let index: IndexFile = serde_json::from_str(&std::fs::read_to_string(dir.join(INDEX_FILE))?)?;
        if legion.additions.len() != ADDITIONS as usize || legion.nodes.is_empty() {
            return Err(AppError::Parse(format!("{LEGION_FILE}: {} additions (expected {ADDITIONS})", legion.additions.len())));
        }
        if index.local_to_global.len() < Jewel::ALL.len() || index.size_notable == 0 || index.nodes.is_empty() {
            return Err(AppError::Parse(format!("{INDEX_FILE}: incomplete")));
        }
        let mut by_id = HashMap::new();
        let mut entries = Vec::with_capacity(legion.additions.len() + legion.nodes.len());
        for (i, r) in legion.additions.iter().chain(&legion.nodes).enumerate() {
            by_id.entry(r.id.clone()).or_insert(i as u16);
            let kind = if i < ADDITIONS as usize {
                EntryKind::Addition
            } else if r.keystone {
                EntryKind::Keystone
            } else if r.notable {
                EntryKind::Notable
            } else {
                EntryKind::Small
            };
            entries.push(LegionEntry { id: r.id.clone(), name: r.name.clone(), lines: r.lines.clone(), kind, jewel: Jewel::from_pob_id(&r.id) });
        }
        Ok(TimelessData { dir: dir.to_path_buf(), legion, index, entries, by_id, ..Default::default() })
    }

    /// Inflate `jewel`'s table once (~0.3 s GV, ~0.02 s others). Err = file missing / broken.
    pub fn ensure(&mut self, jewel: Jewel) -> Result<()> {
        if self.tables.contains_key(&jewel) {
            return Ok(());
        }
        if self.index.nodes.is_empty() {
            return Err(AppError::NotFound("timeless data not loaded".into()));
        }
        let mut packed = Vec::new();
        for f in jewel.data_files() {
            packed.extend(std::fs::read(self.dir.join(f)).map_err(|e| AppError::Io(format!("{f}: {e}")))?);
        }
        let mut raw = Vec::new();
        flate2::read::ZlibDecoder::new(packed.as_slice())
            .read_to_end(&mut raw)
            .map_err(|e| AppError::Parse(format!("{}: inflate failed: {e}", jewel.name())))?;
        let s = jewel.seed_count();
        if jewel == Jewel::GloriousVanity {
            self.gv = gv_index(&raw, self.index.nodes.values().map(|v| v.0 as usize + 1).max().unwrap_or(0), s)?;
        } else if raw.len() < self.index.size_notable as usize * s {
            return Err(AppError::Parse(format!("{}: table too short ({} bytes)", jewel.name(), raw.len())));
        }
        self.tables.insert(jewel, raw);
        Ok(())
    }

    /// What `jewel` with in-game `seed` does to `node`. `conqueror` is only used for keystone nodes.
    /// None = node not changed (socket, mastery, class start, keystone without conqueror), bad seed, or no data.
    pub fn effect(&mut self, jewel: Jewel, seed: u32, conqueror: Option<Conqueror>, node: &TreeNode) -> Option<NodeEffect> {
        let off = jewel.seed_offset(seed)?;
        if self.entries.is_empty() {
            return None;
        }
        match node.kind {
            NodeKind::Socket | NodeKind::Mastery | NodeKind::ClassStart => None,
            NodeKind::Keystone => {
                let c = conqueror.filter(|c| c.jewel() == jewel)?;
                let e = self.keystone(c)?;
                Some(NodeEffect { node: node.id, replaced: true, name: e.name.clone(), effects: vec![e] })
            }
            NodeKind::Small if jewel != Jewel::GloriousVanity => self.small_fixed(jewel, node),
            NodeKind::Small | NodeKind::Notable => {
                let row = self.index.nodes.get(&node.id)?.0 as usize;
                if jewel == Jewel::GloriousVanity {
                    self.ensure(jewel).ok()?;
                    return self.gv_effect(row, off, node.id);
                }
                if row >= self.index.size_notable as usize {
                    return None; // jewels 2-6 only store notables
                }
                self.ensure(jewel).ok()?;
                let byte = *self.tables.get(&jewel)?.get(row * jewel.seed_count() + off)?;
                let global = self.global(jewel, byte);
                let raw = self.raw(global)?;
                let e = fixed_effect(raw);
                let replaced = global >= ADDITIONS;
                Some(NodeEffect { node: node.id, replaced, name: if replaced { e.name.clone() } else { String::new() }, effects: vec![e] })
            }
        }
    }

    /// The keystone a conqueror name gives (text from legion.json).
    pub fn keystone(&self, conqueror: Conqueror) -> Option<Effect> {
        let g = *self.by_id.get(&conqueror.keystone_pob_id())?;
        Some(fixed_effect(self.raw(g)?))
    }

    /// Every legion entry (raw text), for the "what do you want" list.
    pub fn entries(&self) -> &[LegionEntry] {
        &self.entries
    }

    // ------------------------------------------------------------ private

    fn global(&self, jewel: Jewel, byte: u8) -> u16 {
        self.index.local_to_global.get(jewel.pob_id() as usize - 1).and_then(|m| m.get(&byte)).copied().unwrap_or(byte as u16)
    }

    fn raw(&self, global: u16) -> Option<&LegionRaw> {
        if global < ADDITIONS {
            self.legion.additions.get(global as usize)
        } else {
            self.legion.nodes.get((global - ADDITIONS) as usize)
        }
    }

    fn raw_by_id(&self, id: &str) -> Option<&LegionRaw> {
        self.raw(*self.by_id.get(id)?)
    }

    /// Small passives of jewels 2-6 (PoB PassiveSpec.lua:1389-1428). "Attribute" = node named Strength / Dexterity /
    /// Intelligence (tattoos are not on the tree picture).
    fn small_fixed(&self, jewel: Jewel, node: &TreeNode) -> Option<NodeEffect> {
        let attr = matches!(node.name.as_str(), "Strength" | "Dexterity" | "Intelligence");
        let (id, replaced) = match jewel {
            Jewel::LethalPride => (if attr { "karui_attribute_strength" } else { "karui_small_strength" }, false),
            Jewel::BrutalRestraint => (if attr { "maraketh_attribute_dex" } else { "maraketh_small_dex" }, false),
            // CONTRACT-ISSUE: these 2 ids start with "kalguuran", so `Jewel::from_pob_id` (mod.rs) gives None for them
            // (their LegionEntry.jewel is None too). Minor: only the small Ward effects.
            Jewel::HeroicTragedy => (if attr { "kalguuran_attribute_ward" } else { "kalguuran_small_ward" }, false),
            Jewel::MilitantFaith if attr => ("templar_devotion_node", true),
            Jewel::MilitantFaith => ("templar_small_devotion", false),
            Jewel::ElegantHubris => ("eternal_small_blank", true),
            Jewel::GloriousVanity => return None,
        };
        let e = fixed_effect(self.raw_by_id(id)?);
        Some(NodeEffect { node: node.id, replaced, name: if replaced { e.name.clone() } else { String::new() }, effects: vec![e] })
    }

    /// Glorious Vanity entry for (row, seed offset) (FORMAT.md section 5, PassiveSpec.lua:1290-1350).
    fn gv_effect(&mut self, row: usize, off: usize, node: u32) -> Option<NodeEffect> {
        let s = Jewel::GloriousVanity.seed_count();
        let t = self.tables.get(&Jewel::GloriousVanity)?;
        if row >= self.gv.rows || off >= s {
            return None;
        }
        if !self.gv.prefix.contains_key(&row) {
            let lens = t.get(row * s..(row + 1) * s)?;
            let mut p = Vec::with_capacity(s);
            let mut acc = 0u32;
            for &l in lens {
                p.push(acc);
                acc += l as u32;
            }
            self.gv.prefix.insert(row, p);
        }
        let len = *t.get(row * s + off)? as usize;
        let start = self.gv.block_start[row] + self.gv.prefix[&row][off] as usize;
        let r = t.get(start..start + len)?;
        match len {
            2 | 3 => {
                let raw = self.raw(self.global(Jewel::GloriousVanity, r[0]))?;
                let rolls = &r[1..];
                let mut e = Effect { id: raw.id.clone(), name: raw.name.clone(), lines: Vec::new(), rolls: Vec::new() };
                let roll_of = |st: &StatInfo| rolls.get((st.index as usize).wrapping_sub(1)).map_or(st.min, |b| *b as f64);
                for (i, line) in raw.lines.iter().enumerate() {
                    let stat = raw.sorted_stats.get(i).and_then(|k| raw.stats.get(k).map(|st| (k, st)));
                    e.lines.push(match stat {
                        Some((k, st)) => fill_stat(line, k, st, roll_of(st)),
                        None => line.clone(),
                    });
                }
                e.rolls = raw.sorted_stats.iter().filter_map(|k| raw.stats.get(k)).map(roll_of).collect();
                Some(NodeEffect { node, replaced: true, name: raw.name.clone(), effects: vec![e] })
            }
            6 | 8 => {
                let h = len / 2;
                let ids: Vec<u16> = r[..h].iter().map(|b| self.global(Jewel::GloriousVanity, *b)).collect();
                let bias: i32 = ids.iter().map(|&g| if g <= 21 { 1 } else { -1 }).sum();
                let (nid, fallback) =
                    if bias >= 0 { ("vaal_notable_random_offense", "Might of the Vaal") } else { ("vaal_notable_random_defence", "Legacy of the Vaal") };
                let name = self.raw_by_id(nid).map_or(fallback.to_string(), |n| n.name.clone());
                // same addition twice = rolls added up, first-seen order
                let mut sums: Vec<(u16, f64)> = Vec::new();
                for (g, roll) in ids.iter().zip(&r[h..]) {
                    match sums.iter_mut().find(|x| x.0 == *g) {
                        Some(x) => x.1 += *roll as f64,
                        None => sums.push((*g, *roll as f64)),
                    }
                }
                let mut effects = Vec::new();
                for (g, v) in sums {
                    let Some(raw) = (g < ADDITIONS).then(|| self.raw(g)).flatten() else { continue };
                    let lines = raw
                        .lines
                        .iter()
                        .map(|l| raw.sorted_stats.iter().filter_map(|k| raw.stats.get(k).map(|st| (k, st))).fold(l.clone(), |l, (k, st)| fill_stat(&l, k, st, v)))
                        .collect();
                    effects.push(Effect { id: raw.id.clone(), name: raw.name.clone(), lines, rolls: vec![v; raw.sorted_stats.len().max(1)] });
                }
                (!effects.is_empty()).then_some(NodeEffect { node, replaced: true, name, effects })
            }
            _ => None,
        }
    }
}

/// GV unpacked layout: [rows * seeds length bytes][row 0 block][row 1 block]...
fn gv_index(raw: &[u8], rows: usize, seeds: usize) -> Result<GvIndex> {
    let table = rows * seeds;
    if rows == 0 || raw.len() < table {
        return Err(AppError::Parse("Glorious Vanity: table too short".into()));
    }
    let mut block_start = Vec::with_capacity(rows);
    let mut at = table;
    for row in raw[..table].chunks_exact(seeds) {
        block_start.push(at);
        at += row.iter().map(|&b| b as usize).sum::<usize>();
    }
    if at != raw.len() {
        return Err(AppError::Parse(format!("Glorious Vanity: blocks end at {at}, file has {} bytes", raw.len())));
    }
    Ok(GvIndex { rows, block_start, prefix: HashMap::new() })
}

/// Fixed-text entry (jewels 2-6, keystones): lines as in the data, no rolls.
fn fixed_effect(raw: &LegionRaw) -> Effect {
    Effect { id: raw.id.clone(), name: raw.name.clone(), lines: raw.lines.clone(), rolls: Vec::new() }
}

/// PoB replaceHelperFunc: a range gets the roll; fixed text whose number differs (GV additions added up) gets
/// its number swapped.
fn fill_stat(line: &str, key: &str, st: &StatInfo, roll: f64) -> String {
    if st.min != st.max {
        return fill_roll(line, key, &st.fmt, roll);
    }
    let roll = scaled(key, &st.fmt, roll);
    if st.min != roll {
        let old = fmt_num(st.min);
        let mut i = 0;
        while let Some(p) = line[i..].find(&old).map(|p| p + i) {
            let end = p + old.len();
            let digit = |c: Option<char>| c.is_some_and(|c| c.is_ascii_digit() || c == '.');
            if !digit(line[..p].chars().next_back()) && !digit(line[end..].chars().next()) {
                return format!("{}{}{}", &line[..p], fmt_num(roll), &line[end..]);
            }
            i = end;
        }
    }
    line.to_string()
}

fn fmt_num(v: f64) -> String {
    let r = (v * 10000.0).round() / 10000.0;
    format!("{}", if r == 0.0 { 0.0 } else { r })
}

/// Put a roll into a ranged stat text ("(7-12)% increased Fire Damage", roll 9 -> "9% increased Fire Damage").
/// `fmt == "g"` + key with per_minute -> roll/60 (1 decimal), permyriad -> /100, `_ms` -> /1000 (FORMAT.md section 6).
pub fn fill_roll(text: &str, key: &str, fmt: &str, roll: f64) -> String {
    match find_range(text) {
        Some((a, b)) => format!("{}{}{}", &text[..a], fmt_num(scaled(key, fmt, roll)), &text[b..]),
        None => text.to_string(),
    }
}

/// Raw roll -> shown number (FORMAT.md section 6).
fn scaled(key: &str, fmt: &str, roll: f64) -> f64 {
    if fmt == "g" {
        if key.contains("per_minute") {
            (roll / 60.0 * 10.0).round() / 10.0
        } else if key.contains("permyriad") {
            roll / 100.0
        } else if key.contains("_ms") {
            roll / 1000.0
        } else {
            roll
        }
    } else {
        roll
    }
}

/// Byte span of the first "(a-b)" range ("(7-12)", "(0.3-0.5)", "(-3--1)").
fn find_range(text: &str) -> Option<(usize, usize)> {
    let b = text.as_bytes();
    let number = |mut i: usize| -> Option<usize> {
        if b.get(i) == Some(&b'-') {
            i += 1;
        }
        let st = i;
        while b.get(i).is_some_and(|c| c.is_ascii_digit() || *c == b'.') {
            i += 1;
        }
        (i > st).then_some(i)
    };
    for (p, _) in text.match_indices('(') {
        let Some(i) = number(p + 1) else { continue };
        if b.get(i) != Some(&b'-') {
            continue;
        }
        let Some(j) = number(i + 1) else { continue };
        if b.get(j) == Some(&b')') {
            return Some((p, j + 1));
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn range_and_numbers() {
        assert_eq!(find_range("a (-3--1) b"), Some((2, 9)));
        assert_eq!(find_range("(no range) (5)"), None);
        assert_eq!(fill_roll("+(12-16) to Strength", "base_strength", "d", 14.0), "+14 to Strength");
        let st = StatInfo { min: 5.0, max: 5.0, index: 1, fmt: "d".into() };
        assert_eq!(fill_stat("5% increased maximum Energy Shield", "k", &st, 8.0), "8% increased maximum Energy Shield");
        assert_eq!(fill_stat("+15 to 5", "k", &st, 8.0), "+15 to 8");
        assert_eq!(fill_stat("+5 to Devotion", "k", &st, 5.0), "+5 to Devotion");
        let leech = StatInfo { min: 0.2, max: 0.2, index: 2, fmt: "g".into() };
        assert_eq!(fill_stat("0.2% of Physical Damage Leeched as Life", "x_permyriad", &leech, 20.0), "0.2% of Physical Damage Leeched as Life");
    }

    #[test]
    fn gv_layout_checks() {
        // 2 rows x 3 seeds: lengths [2,0,3] [2,2,2] -> blocks of 5 and 6 bytes
        let mut raw = vec![2, 0, 3, 2, 2, 2];
        raw.extend([0u8; 11]);
        let g = gv_index(&raw, 2, 3).unwrap();
        assert_eq!(g.block_start, [6, 11]);
        raw.push(0);
        assert!(gv_index(&raw, 2, 3).is_err());
        assert!(gv_index(&[1, 2], 2, 3).is_err());
    }
}

//! v4 timeless jewel finder: shared types (owner: foundation; builders never change this file).
//! Owners of the sub modules: see CONTRACTS.md "v4 jewel finder contract".
//! Data: Path of Building (MIT) timeless tables, game data (c) Grinding Gear Games. Files in `data_folder()`:
//!   GloriousVanity.zip.part0..4 (one zlib stream, join then inflate), LethalPride.zip, BrutalRestraint.zip,
//!   MilitantFaith.zip, ElegantHubris.zip, HeroicTragedy.zip (each one zlib stream, NOT a zip archive),
//!   legion.json + node_index.json (made by src/bin/jewel_convert.rs from pob/*.lua), tree.json (tree-compact shape),
//!   keystones.json (23 rows, recon/jewel/trade/keystones.json).

pub mod data;
pub mod explain;
pub mod search;
pub mod trade_jewel;
pub mod tree;

use serde::Deserialize;
use std::path::PathBuf;

/// Folder with the timeless data: `<exe dir>/data/timeless` when it exists (installed app), else the project's
/// `data/timeless` - but only for an exe inside the project folder (cargo run / tests). An installed exe never falls
/// back to the build machine's project folder (M-i): it gets its own (missing) folder, so "timeless data missing"
/// shows and the log names the folder.
pub fn data_folder() -> PathBuf {
    folder_for(std::env::current_exe().ok().as_deref(), std::path::Path::new(env!("CARGO_MANIFEST_DIR")))
}

fn folder_for(exe: Option<&std::path::Path>, project: &std::path::Path) -> PathBuf {
    let dev = project.join("data").join("timeless");
    let Some(dir) = exe.and_then(|e| e.parent()).map(|p| p.join("data").join("timeless")) else { return dev };
    // case-insensitive, whole folder names: "d:\claude\x" is in "D:\claude\x", "D:\claude\x2" is not
    let low = |p: &std::path::Path| p.to_string_lossy().to_lowercase().replace('/', "\\");
    let root = low(project).trim_end_matches('\\').to_string() + "\\";
    let in_project = exe.is_some_and(|e| low(e).starts_with(&root));
    if dir.is_dir() || !in_project {
        dir
    } else {
        dev
    }
}

// ---------------------------------------------------------------- jewels + conquerors

/// The 6 PoE1 timeless jewels (no Abyss jewels).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Jewel {
    GloriousVanity,
    LethalPride,
    BrutalRestraint,
    MilitantFaith,
    ElegantHubris,
    HeroicTragedy,
}

impl Jewel {
    pub const ALL: [Jewel; 6] =
        [Jewel::GloriousVanity, Jewel::LethalPride, Jewel::BrutalRestraint, Jewel::MilitantFaith, Jewel::ElegantHubris, Jewel::HeroicTragedy];

    /// PoB jewel type id 1..6 (index into `localIdToGlobalId`).
    pub fn pob_id(self) -> u8 {
        self as u8 + 1
    }

    /// Item name as in game / on trade ("Elegant Hubris").
    pub fn name(self) -> &'static str {
        match self {
            Jewel::GloriousVanity => "Glorious Vanity",
            Jewel::LethalPride => "Lethal Pride",
            Jewel::BrutalRestraint => "Brutal Restraint",
            Jewel::MilitantFaith => "Militant Faith",
            Jewel::ElegantHubris => "Elegant Hubris",
            Jewel::HeroicTragedy => "Heroic Tragedy",
        }
    }

    /// Case-insensitive item name -> jewel ("ELEGANT HUBRIS" from OCR works).
    pub fn from_name(s: &str) -> Option<Jewel> {
        let s = s.trim();
        Jewel::ALL.into_iter().find(|j| j.name().eq_ignore_ascii_case(s))
    }

    /// Prefix of this jewel's PoB legion ids ("vaal" -> "vaal_notable_block_2").
    pub fn pob_type(self) -> &'static str {
        match self {
            Jewel::GloriousVanity => "vaal",
            Jewel::LethalPride => "karui",
            Jewel::BrutalRestraint => "maraketh",
            Jewel::MilitantFaith => "templar",
            Jewel::ElegantHubris => "eternal",
            Jewel::HeroicTragedy => "kalguur",
        }
    }

    /// Jewel of a PoB legion id by its prefix ("eternal_notable_shock_1" -> Elegant Hubris).
    pub fn from_pob_id(id: &str) -> Option<Jewel> {
        let prefix = id.split('_').next()?;
        Jewel::ALL.into_iter().find(|j| j.pob_type() == prefix)
    }

    /// Seed range as the number shown IN GAME / on trade (inclusive). Elegant Hubris: 2000..=160000.
    pub fn seed_range(self) -> (u32, u32) {
        match self {
            Jewel::GloriousVanity | Jewel::HeroicTragedy => (100, 8000),
            Jewel::LethalPride => (10000, 18000),
            Jewel::BrutalRestraint => (500, 8000),
            Jewel::MilitantFaith => (2000, 10000),
            Jewel::ElegantHubris => (2000, 160000),
        }
    }

    /// In-game seeds go in steps of this (Elegant Hubris: multiples of 20 only).
    pub fn seed_step(self) -> u32 {
        if self == Jewel::ElegantHubris {
            20
        } else {
            1
        }
    }

    /// Number of seeds = rows per node in the PoB table (GV/EH/HT 7901, LP/MF 8001, BR 7501).
    pub fn seed_count(self) -> usize {
        let (lo, hi) = self.seed_range();
        ((hi - lo) / self.seed_step() + 1) as usize
    }

    /// In-game seed -> row offset in the PoB table (`seed - min`, EH: `seed/20 - 100`).
    /// None = out of range, or (EH) not a multiple of 20.
    pub fn seed_offset(self, seed: u32) -> Option<usize> {
        let (lo, hi) = self.seed_range();
        let step = self.seed_step();
        (seed >= lo && seed <= hi && seed % step == 0).then(|| ((seed - lo) / step) as usize)
    }

    /// All valid in-game seeds, low to high.
    pub fn seeds(self) -> impl Iterator<Item = u32> {
        let (lo, hi) = self.seed_range();
        (lo..=hi).step_by(self.seed_step() as usize)
    }

    /// Seed sentence on the jewel / trade text with '#' for the number
    /// ("Commissioned # coins to commemorate {}"); `{}` = conqueror name.
    pub fn seed_sentence(self) -> &'static str {
        match self {
            Jewel::GloriousVanity => "Bathed in the blood of # sacrificed in the name of {}",
            Jewel::LethalPride => "Commanded leadership over # warriors under {}",
            Jewel::BrutalRestraint => "Denoted service of # dekhara in the akhara of {}",
            Jewel::MilitantFaith => "Carved to glorify # new faithful converted by High Templar {}",
            Jewel::ElegantHubris => "Commissioned # coins to commemorate {}",
            Jewel::HeroicTragedy => "Remembrancing # songworthy deeds by the line of {}",
        }
    }

    /// Conquerors of this jewel: current ones first, then legacy.
    pub fn conquerors(self) -> Vec<Conqueror> {
        let mut v: Vec<Conqueror> = Conqueror::ALL.into_iter().filter(|c| c.jewel() == self).collect();
        v.sort_by_key(|c| c.legacy());
        v
    }

    /// Data file names in `data_folder()`, in join order (GV = 5 parts glued together, then one inflate).
    pub fn data_files(self) -> &'static [&'static str] {
        match self {
            Jewel::GloriousVanity => &[
                "GloriousVanity.zip.part0",
                "GloriousVanity.zip.part1",
                "GloriousVanity.zip.part2",
                "GloriousVanity.zip.part3",
                "GloriousVanity.zip.part4",
            ],
            Jewel::LethalPride => &["LethalPride.zip"],
            Jewel::BrutalRestraint => &["BrutalRestraint.zip"],
            Jewel::MilitantFaith => &["MilitantFaith.zip"],
            Jewel::ElegantHubris => &["ElegantHubris.zip"],
            Jewel::HeroicTragedy => &["HeroicTragedy.zip"],
        }
    }
}

/// The name on a timeless jewel (decides its keystone; the seed never does). 18 current + 5 legacy.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Conqueror {
    // Glorious Vanity
    Xibaqua,
    Doryani,
    /// Renamed "Mazcotl" in 3.30; the trade site still says Ahuana (`from_name("Mazcotl")` = Ahuana).
    Ahuana,
    Zerphi,
    // Lethal Pride
    Kaom,
    Rakiata,
    Akoya,
    Kiloava,
    // Brutal Restraint
    Asenath,
    Nasima,
    Balbala,
    Deshret,
    // Militant Faith
    Dominus,
    Avarius,
    Maxarius,
    Venarius,
    // Elegant Hubris
    Cadiro,
    Victario,
    Caspiro,
    Chitus,
    // Heroic Tragedy
    Vorana,
    Uhtred,
    Medved,
}

impl Conqueror {
    pub const ALL: [Conqueror; 23] = [
        Conqueror::Xibaqua,
        Conqueror::Doryani,
        Conqueror::Ahuana,
        Conqueror::Zerphi,
        Conqueror::Kaom,
        Conqueror::Rakiata,
        Conqueror::Akoya,
        Conqueror::Kiloava,
        Conqueror::Asenath,
        Conqueror::Nasima,
        Conqueror::Balbala,
        Conqueror::Deshret,
        Conqueror::Dominus,
        Conqueror::Avarius,
        Conqueror::Maxarius,
        Conqueror::Venarius,
        Conqueror::Cadiro,
        Conqueror::Victario,
        Conqueror::Caspiro,
        Conqueror::Chitus,
        Conqueror::Vorana,
        Conqueror::Uhtred,
        Conqueror::Medved,
    ];

    /// Name as on trade / in keystones.json ("Ahuana", not "Mazcotl").
    pub fn name(self) -> &'static str {
        match self {
            Conqueror::Xibaqua => "Xibaqua",
            Conqueror::Doryani => "Doryani",
            Conqueror::Ahuana => "Ahuana",
            Conqueror::Zerphi => "Zerphi",
            Conqueror::Kaom => "Kaom",
            Conqueror::Rakiata => "Rakiata",
            Conqueror::Akoya => "Akoya",
            Conqueror::Kiloava => "Kiloava",
            Conqueror::Asenath => "Asenath",
            Conqueror::Nasima => "Nasima",
            Conqueror::Balbala => "Balbala",
            Conqueror::Deshret => "Deshret",
            Conqueror::Dominus => "Dominus",
            Conqueror::Avarius => "Avarius",
            Conqueror::Maxarius => "Maxarius",
            Conqueror::Venarius => "Venarius",
            Conqueror::Cadiro => "Cadiro",
            Conqueror::Victario => "Victario",
            Conqueror::Caspiro => "Caspiro",
            Conqueror::Chitus => "Chitus",
            Conqueror::Vorana => "Vorana",
            Conqueror::Uhtred => "Uhtred",
            Conqueror::Medved => "Medved",
        }
    }

    /// Case-insensitive; "Mazcotl" -> Ahuana.
    pub fn from_name(s: &str) -> Option<Conqueror> {
        let s = s.trim();
        if s.eq_ignore_ascii_case("mazcotl") {
            return Some(Conqueror::Ahuana);
        }
        Conqueror::ALL.into_iter().find(|c| c.name().eq_ignore_ascii_case(s))
    }

    pub fn jewel(self) -> Jewel {
        use Conqueror::*;
        match self {
            Xibaqua | Doryani | Ahuana | Zerphi => Jewel::GloriousVanity,
            Kaom | Rakiata | Akoya | Kiloava => Jewel::LethalPride,
            Asenath | Nasima | Balbala | Deshret => Jewel::BrutalRestraint,
            Dominus | Avarius | Maxarius | Venarius => Jewel::MilitantFaith,
            Cadiro | Victario | Caspiro | Chitus => Jewel::ElegantHubris,
            Vorana | Uhtred | Medved => Jewel::HeroicTragedy,
        }
    }

    /// Old name: still on old jewels and on trade, not offered by PoB's finder.
    pub fn legacy(self) -> bool {
        matches!(self, Conqueror::Zerphi | Conqueror::Kiloava | Conqueror::Deshret | Conqueror::Venarius | Conqueror::Chitus)
    }

    /// Trade stat id, e.g. "explicit.pseudo_timeless_jewel_caspiro" (value = the in-game seed number).
    pub fn trade_stat_id(self) -> String {
        format!("explicit.pseudo_timeless_jewel_{}", self.name().to_ascii_lowercase())
    }

    /// PoB legion node id of the keystone this name gives ("eternal_keystone_3_v2").
    pub fn keystone_pob_id(self) -> String {
        use Conqueror::*;
        let n = match self {
            Xibaqua | Kaom | Deshret | Venarius | Cadiro | Vorana => "1",
            Zerphi | Rakiata | Asenath | Dominus | Victario | Uhtred => "2",
            Doryani | Kiloava | Nasima | Avarius | Chitus | Medved => "3",
            Ahuana => "2_v2",
            Akoya | Caspiro => "3_v2",
            Balbala | Maxarius => "1_v2",
        };
        format!("{}_keystone_{n}", self.jewel().pob_type())
    }
}

// ---------------------------------------------------------------- effects (data.rs output)

/// One PoB legion entry (an "addition" or a "node") with its text filled in.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Effect {
    /// PoB legion id: "karui_notable_add_armour", "eternal_notable_shock_1", "vaal_keystone_1", ...
    pub id: String,
    /// PoB display name (`dn`), e.g. "Supreme Ostentation", "Might of the Vaal".
    pub name: String,
    /// Stat lines with the rolls put in ("+20% increased Armour"); fixed text as is.
    pub lines: Vec<String>,
    /// Raw rolls in `sortedStats` order (Glorious Vanity only; empty for fixed text). Used as search weight.
    pub rolls: Vec<f64>,
}

/// What a timeless jewel (jewel + seed [+ conqueror for keystones]) does to ONE tree node.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct NodeEffect {
    /// Tree node id.
    pub node: u32,
    /// true = the node is REPLACED (its name changes to `name`, its own stats are gone);
    /// false = `effects` are ADDED on top of the node's own stats (`name` is empty).
    pub replaced: bool,
    /// New node name when replaced ("Might of the Vaal" for GV 6/8-byte entries), else "".
    pub name: String,
    /// Replaced: [the new node] (GV 6/8: its 3-4 additions, same id twice = rolls added up).
    /// Added: [the addition] (Lethal Pride, Brutal Restraint, Militant Faith devotion, fixed small effects).
    pub effects: Vec<Effect>,
}

/// Kind of a PoB legion entry (for the "what do you want" list).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntryKind {
    /// Added on top of a notable (or small passive).
    Addition,
    /// A replacement notable.
    Notable,
    Keystone,
    /// A replacement small passive.
    Small,
}

/// One entry of LegionPassives (raw text: ranges like "(7-12)%" kept).
#[derive(Debug, Clone, PartialEq)]
pub struct LegionEntry {
    pub id: String,
    pub name: String,
    pub lines: Vec<String>,
    pub kind: EntryKind,
    /// From the id prefix (`Jewel::from_pob_id`).
    pub jewel: Option<Jewel>,
}

// ---------------------------------------------------------------- tree shapes (tree.rs fills them)

/// Tree node id of a jewel socket.
pub type SocketId = u32;

/// Node kinds as in tree.json ("small", "notable", "keystone", "socket", "mastery", "classStart").
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum NodeKind {
    Small,
    Notable,
    Keystone,
    Socket,
    Mastery,
    ClassStart,
}

/// A main-tree passive node (tree coordinates, y down, same units as the jewel radius).
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct TreeNode {
    pub id: u32,
    pub name: String,
    pub kind: NodeKind,
    pub x: f32,
    pub y: f32,
}

/// Line between two nodes; `arc` = (centre x, centre y, radius) when it is drawn as an orbit arc.
#[derive(Debug, Clone, PartialEq)]
pub struct Edge {
    pub a: u32,
    pub b: u32,
    pub arc: Option<(f32, f32, f32)>,
}

/// A main-tree jewel socket that takes a timeless jewel (21 in 3.30).
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Socket {
    pub id: SocketId,
    pub x: f32,
    pub y: f32,
    /// Outer large cluster socket.
    pub outer: bool,
    /// Small / notable / keystone ids within the Large radius (1800), sorted.
    pub nodes_in_radius: Vec<u32>,
}

/// Compact passive tree (tree.json). Built by `tree::TreeData::from_json`.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct TreeData {
    /// Sorted by id.
    pub nodes: Vec<TreeNode>,
    pub edges: Vec<Edge>,
    pub sockets: Vec<Socket>,
    /// Timeless jewel (Large) radius, 1800.
    pub radius: f32,
}

// ---------------------------------------------------------------- finder (search.rs / explain.rs)

/// A keystones.json row (23: 18 current + 5 legacy).
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Keystone {
    /// "Elegant Hubris"
    pub jewel: String,
    pub conqueror: String,
    /// "Supreme Ostentation"
    pub keystone: String,
    /// Plain words ("Ignore attribute requirements; ...").
    pub plain: String,
    pub stat_id: String,
    pub legacy: bool,
    /// Exact game text lines.
    pub keystone_text: Vec<String>,
    pub pob_id: String,
    pub trade_text: String,
}

/// What the user wants from a jewel.
#[derive(Debug, Clone, PartialEq)]
pub enum Want {
    /// A keystone: only the name matters, any seed works.
    Keystone(Conqueror),
    /// A PoB legion entry id (replacement notable or addition), e.g. "eternal_notable_shock_1".
    Effect(String),
}

/// One row of the "What do you want?" list.
#[derive(Debug, Clone, PartialEq)]
pub struct WantItem {
    /// Plain words shown in the list ("Ignore attribute requirements").
    pub label: String,
    /// Second line: "Elegant Hubris, Caspiro - any seed works" / the effect text.
    pub detail: String,
    pub jewel: Jewel,
    pub want: Want,
}

/// One node in a socket's radius that gives a wanted effect for a seed.
#[derive(Debug, Clone, PartialEq)]
pub struct SeedMatch {
    pub node: u32,
    /// Tree name of the node that changes.
    pub node_name: String,
    /// Legion id of the wanted effect it gives.
    pub effect_id: String,
    /// Text shown ("Instability -> +30% chance to Shock").
    pub text: String,
}

/// One seed of a best-seeds search, best first.
#[derive(Debug, Clone, PartialEq)]
pub struct SeedHit {
    /// In-game seed number (Elegant Hubris: multiple of 20).
    pub seed: u32,
    /// Sum of weights (GV: weight x roll, like PoB's finder).
    pub score: f64,
    pub matches: Vec<SeedMatch>,
}

/// A timeless jewel read from an item tooltip.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct JewelInfo {
    pub jewel: Jewel,
    /// In-game seed number (as shown on the jewel).
    pub seed: u32,
    /// None = name not read (the keystone is then unknown).
    pub conqueror: Option<Conqueror>,
}

/// Plain-words answer for a jewel the user holds (hold B on it).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Explain {
    /// "Elegant Hubris - Caspiro 134460"
    pub title: String,
    pub lines: Vec<String>,
    pub info: Option<JewelInfo>,
}

// ---------------------------------------------------------------- trade (trade_jewel.rs)

/// Trade answer for a jewel search: the cheapest listings and the browser link.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct JewelPrice {
    /// Cheapest first (at most a few rows).
    pub rows: Vec<crate::v2types::Listing>,
    /// Matches on trade.
    pub total: u64,
    /// https://www.pathofexile.com/trade/search/<league>/<id>
    pub url: Option<String>,
    /// "trade busy, try again in N s", "no matches", `trade::TOO_COMPLEX`, ...
    pub note: Option<String>,
}

/// Trade answer for a list of seeds (one search, at most `trade_jewel::MAX_FILTERS` filters).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct SeedPrices {
    /// (seed, conqueror on that jewel, cheapest listing of that seed + conqueror), only what was found, cheapest first.
    pub cheapest: Vec<(u32, Conqueror, crate::v2types::Listing)>,
    /// Seeds that fit in the search (the first N of the list asked for).
    pub searched: usize,
    /// Listings actually fetched (R1, C5): a searched seed missing from them is "not in the cheapest N" when
    /// fetched < total, not "not listed".
    pub fetched: usize,
    pub total: u64,
    pub url: Option<String>,
    pub note: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seeds_match_pob_tables() {
        let counts: Vec<usize> = Jewel::ALL.iter().map(|j| j.seed_count()).collect();
        assert_eq!(counts, [7901, 8001, 7501, 8001, 7901, 7901]); // FORMAT.md section 3
        assert_eq!(Jewel::ElegantHubris.seed_offset(2000), Some(0));
        assert_eq!(Jewel::ElegantHubris.seed_offset(134460), Some(134460 / 20 - 100));
        assert_eq!(Jewel::ElegantHubris.seed_offset(2010), None);
        assert_eq!(Jewel::LethalPride.seed_offset(9999), None);
        assert_eq!(Jewel::LethalPride.seed_offset(18000), Some(8000));
        assert_eq!(Jewel::ElegantHubris.seeds().count(), 7901);
        assert_eq!(Jewel::from_name("ELEGANT HUBRIS"), Some(Jewel::ElegantHubris));
        assert_eq!(Jewel::from_pob_id("kalguur_notable_19"), Some(Jewel::HeroicTragedy));
    }

    // M-i: an installed exe (outside the project) never uses the project's data folder
    #[test]
    fn data_folder_has_no_dev_fallback_outside_the_project() {
        use std::path::Path;
        let project = Path::new(r"D:\claude\poe-pad-pricecheck");
        let dev = project.join("data").join("timeless");
        let installed = Path::new(r"D:\Apps\NoSuchPoePad\app.exe");
        assert_eq!(folder_for(Some(installed), project), Path::new(r"D:\Apps\NoSuchPoePad").join("data").join("timeless"));
        let built = Path::new(r"d:\claude\poe-pad-pricecheck\target\release\app.exe");
        assert_eq!(folder_for(Some(built), project), dev, "cargo run / tests: project folder (case-insensitive)");
        let twin = Path::new(r"D:\claude\poe-pad-pricecheck2\app.exe");
        assert_ne!(folder_for(Some(twin), project), dev, "a folder that only starts with the same name is not the project");
        assert_eq!(folder_for(None, project), dev);
        assert!(data_folder().join("keystones.json").is_file(), "tests run inside the project: real data");
    }

    #[test]
    fn conquerors_match_keystones_json() {
        let rows: Vec<Keystone> = serde_json::from_str(&std::fs::read_to_string(data_folder().join("keystones.json")).unwrap()).unwrap();
        assert_eq!(rows.len(), Conqueror::ALL.len());
        for r in &rows {
            let c = Conqueror::from_name(&r.conqueror).unwrap();
            assert_eq!(c.jewel().name(), r.jewel);
            assert_eq!(c.legacy(), r.legacy, "{}", r.conqueror);
            assert_eq!(c.keystone_pob_id(), r.pob_id);
            assert_eq!(c.trade_stat_id(), r.stat_id);
            assert_eq!(c.jewel().seed_sentence().replace("{}", c.name()), r.trade_text);
        }
        assert_eq!(Conqueror::from_name("MAZCOTL"), Some(Conqueror::Ahuana));
        assert_eq!(Jewel::HeroicTragedy.conquerors().len(), 3);
        assert!(!Jewel::ElegantHubris.conquerors()[0].legacy() && Jewel::ElegantHubris.conquerors()[3].legacy());
    }
}

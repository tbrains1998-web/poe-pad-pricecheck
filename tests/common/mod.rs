//! Shared test helpers (owner: foundation). No network here.
#![allow(dead_code)]

use poe_pad_pricecheck::*;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

pub fn samples() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("samples")
}

pub fn api(name: &str) -> String {
    std::fs::read_to_string(samples().join("api").join(name)).unwrap_or_else(|e| panic!("sample {name}: {e}"))
}

pub fn api_json(name: &str) -> serde_json::Value {
    serde_json::from_str(&api(name)).unwrap()
}

pub fn load_rgba(name: &str) -> image::RgbaImage {
    image::open(samples().join(name)).unwrap_or_else(|e| panic!("image {name}: {e}")).to_rgba8()
}

pub fn frame_from(img: image::RgbaImage) -> Frame {
    let (w, h) = img.dimensions();
    Frame::from_rgba(w, h, img.into_raw())
}

/// samples/inventory-rare-wand.jpg as a BGRA frame (1456x819, a 1.758x downscale of 2560x1440).
pub fn wand_frame() -> Frame {
    frame_from(load_rgba("inventory-rare-wand.jpg"))
}

/// Copy `src` into `dst` at (x, y) (clipped).
pub fn paste(dst: &mut Frame, src: &Frame, x: i32, y: i32) {
    for sy in 0..src.height as i32 {
        for sx in 0..src.width as i32 {
            let (dx, dy) = (x + sx, y + sy);
            if dx < 0 || dy < 0 || dx >= dst.width as i32 || dy >= dst.height as i32 {
                continue;
            }
            let s = ((sy as u32 * src.width + sx as u32) * 4) as usize;
            let d = ((dy as u32 * dst.width + dx as u32) * 4) as usize;
            dst.bgra[d..d + 4].copy_from_slice(&src.bgra[s..s + 4]);
        }
    }
}

/// Lower case, all whitespace removed: "small whitespace diffs" do not matter.
pub fn norm(s: &str) -> String {
    s.chars().filter(|c| !c.is_whitespace()).flat_map(char::to_lowercase).collect()
}

pub fn norm_all(v: &[String]) -> Vec<String> {
    v.iter().map(|s| norm(s)).collect()
}

pub fn assert_lines_eq(got: &[String], want: &[&str], what: &str) {
    let w: Vec<String> = want.iter().map(|s| norm(s)).collect();
    assert_eq!(norm_all(got), w, "{what}: got {got:?}");
}

// ---------- the sample wand box (measured on samples/inventory-rare-wand.jpg) ----------

pub const WAND_PLATE: Rect = Rect { x: 286, y: 41, w: 377, h: 43 };
pub const WAND_SEPARATORS: [i32; 3] = [186, 211, 236];

/// Ground truth rows, as Windows OCR gives them (UPPER CASE).
pub const WAND_ROWS: [&str; 13] = [
    "MORBID WEAVER",
    "CALLING WAND",
    "WAND",
    "QUALITY: +5%",
    "PHYSICAL DAMAGE: 20-36",
    "CRITICAL STRIKE CHANCE: 8.00%",
    "ATTACKS PER SECOND: 1.50",
    "REQUIRES LEVEL 49 (GEM), 48 STR (GEM), 81 INT",
    "MINIONS DEAL 13% INCREASED DAMAGE",
    "48% INCREASED PHYSICAL DAMAGE",
    "GAIN 7 MANA PER ENEMY KILLED",
    "MINIONS DEAL 38% INCREASED DAMAGE",
    "MINIONS HAVE 6% INCREASED ATTACK AND CAST SPEED",
];
/// Row centre y on the sample, same order as WAND_ROWS.
const WAND_ROW_CY: [i32; 13] = [53, 73, 100, 118, 137, 155, 174, 198, 223, 248, 267, 285, 303];

/// A centred row of `text` around y = cy (frame coords; ~7 px per character like the sample).
pub fn row_at(text: &str, cx: i32, cy: i32) -> OcrRow {
    let w = text.len() as i32 * 7;
    OcrRow { text: text.to_string(), rect: Rect::new(cx - w / 2, cy - 7, w, 14) }
}

pub fn wand_box() -> ItemBox {
    ItemBox {
        plate: WAND_PLATE,
        body: Rect::new(286, 84, 377, 234),
        rarity_hint: Rarity::Rare,
        separators_y: WAND_SEPARATORS.to_vec(),
    }
}

pub fn wand_rows() -> Vec<OcrRow> {
    WAND_ROWS.iter().zip(WAND_ROW_CY).map(|(t, cy)| row_at(t, 475, cy)).collect()
}

// ---------- Ctrl+C item text (trade fetch extended.text) -> rows like the screen shows ----------

pub fn b64decode(s: &str) -> Vec<u8> {
    let val = |c: u8| -> Option<u32> {
        Some(match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            _ => return None,
        } as u32)
    };
    let (mut out, mut acc, mut bits) = (Vec::new(), 0u32, 0);
    for v in s.bytes().filter_map(val) {
        acc = (acc << 6) | v;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    out
}

/// Item text of the trade fetch sample listing whose item name is `name`.
pub fn fetch_item_text(name: &str) -> String {
    let j = api_json("trade-fetch-response.json");
    let item = j["result"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| &r["item"])
        .find(|i| i["name"] == name)
        .unwrap_or_else(|| panic!("{name} not in trade-fetch-response.json"));
    String::from_utf8(b64decode(item["extended"]["text"].as_str().unwrap())).unwrap()
}

pub struct ScreenItem {
    pub rows: Vec<OcrRow>,
    pub item_box: ItemBox,
    pub rarity: Rarity,
}

/// Turn Ctrl+C text into what the controller tooltip + OCR give:
/// "Item Class"/"Rarity" lines dropped, "Sockets:"/"Item Level:" blocks dropped (not on the screen sample),
/// "Requirements:" block -> one "Requires Level 72, 242 Int" row, "(augmented)"-style suffixes dropped,
/// UPPER CASE, header rows inside the plate, a separator y between body blocks.
pub fn ctrl_c_to_screen(text: &str) -> ScreenItem {
    let lines: Vec<&str> = text.lines().map(|l| l.trim_end()).collect();
    let mut blocks: Vec<Vec<String>> = vec![vec![]];
    for l in lines {
        if l == "--------" {
            blocks.push(vec![]);
        } else if !l.is_empty() {
            blocks.last_mut().unwrap().push(l.to_string());
        }
    }
    let mut rarity = Rarity::Unknown;
    let mut header = vec![];
    for l in &blocks[0] {
        if let Some(r) = l.strip_prefix("Rarity: ") {
            rarity = match r {
                "Normal" => Rarity::Normal,
                "Magic" => Rarity::Magic,
                "Rare" => Rarity::Rare,
                "Unique" => Rarity::Unique,
                "Gem" => Rarity::Gem,
                "Currency" => Rarity::Currency,
                "Divination Card" => Rarity::DivinationCard,
                _ => Rarity::Unknown,
            };
        } else if !l.starts_with("Item Class: ") {
            header.push(l.clone());
        }
    }
    let strip = |s: &str| {
        let mut s = s.to_string();
        for suf in [" (augmented)", " (unmet)", " (implicit)", " (crafted)", " (fractured)", " (enchant)"] {
            s = s.replace(suf, "");
        }
        s
    };
    let mut body: Vec<Vec<String>> = vec![];
    for b in &blocks[1..] {
        if b.is_empty() || b[0].starts_with("Sockets:") || b[0].starts_with("Item Level:") {
            continue;
        }
        if b[0] == "Requirements:" {
            let mut parts = vec![];
            for l in &b[1..] {
                let l = strip(l);
                if let Some(v) = l.strip_prefix("Level: ") {
                    parts.insert(0, format!("Level {v}"));
                } else if let Some((k, v)) = l.split_once(": ") {
                    parts.push(format!("{v} {k}"));
                }
            }
            body.push(vec![format!("Requires {}", parts.join(", "))]);
        } else {
            body.push(b.iter().map(|l| strip(l)).collect());
        }
    }
    let up = |s: &str| s.to_uppercase();
    let plate = WAND_PLATE;
    let mut rows = vec![];
    let hy: Vec<i32> = if header.len() >= 2 { vec![53, 73] } else { vec![62] };
    for (t, cy) in header.iter().zip(hy) {
        rows.push(row_at(&up(t), 475, cy));
    }
    let (mut cy, mut seps) = (100, vec![]);
    for (i, b) in body.iter().enumerate() {
        if i > 0 {
            seps.push(cy - 6);
            cy += 6;
        }
        for t in b {
            rows.push(row_at(&up(t), 475, cy));
            cy += 19;
        }
    }
    let item_box = ItemBox { plate, body: Rect::new(286, 84, 377, cy - 84), rarity_hint: rarity, separators_y: seps };
    ScreenItem { rows, item_box, rarity }
}

// ---------- poe.ninja / league fetch served from samples/api ----------

/// Fetch fn for NinjaCache / current_league: serves samples/api files, logs every URL asked for.
/// ninja URLs -> ninja-{exchange|item|currency}-{type}.json (league must be Covens), leagues URLs ->
/// api-leagues.json / ninja-leagues.json. Anything else -> NotFound.
pub fn sample_fetch() -> (FetchFn, Arc<Mutex<Vec<String>>>) {
    let log = Arc::new(Mutex::new(Vec::new()));
    let log2 = log.clone();
    let f: FetchFn = Box::new(move |url: &str| {
        log2.lock().unwrap().push(url.to_string());
        let file = if url == league::GGG_LEAGUES_URL {
            "api-leagues.json".to_string()
        } else if url == league::NINJA_LEAGUES_URL {
            "ninja-leagues.json".to_string()
        } else {
            let kind = if url.contains("/poe1/api/economy/exchange/current/overview?") {
                "exchange"
            } else if url.contains("/poe1/api/economy/stash/current/item/overview?") {
                "item"
            } else if url.contains("/poe1/api/economy/stash/current/currency/overview?") {
                "currency"
            } else {
                return Err(AppError::NotFound(url.to_string()));
            };
            if !url.starts_with(ninja::NINJA_BASE) || !url.contains("league=Covens") {
                return Err(AppError::NotFound(url.to_string()));
            }
            let ty = url.split("type=").nth(1).unwrap_or("").split('&').next().unwrap_or("");
            format!("ninja-{kind}-{ty}.json")
        };
        std::fs::read_to_string(samples().join("api").join(&file)).map_err(|_| AppError::NotFound(file))
    });
    (f, log)
}

pub fn item(rarity: Rarity, name: &str, base: &str) -> ParsedItem {
    ParsedItem { rarity, name: name.into(), base_type: base.into(), ..Default::default() }
}

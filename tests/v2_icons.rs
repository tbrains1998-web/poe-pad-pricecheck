//! v2 checklist: icons (owner: foundation; icons builder makes these pass). No network.
mod common;
use common::*;
use poe_pad_pricecheck::icons::{self, StaticData};
use serde_json::Value;

fn statics() -> StaticData {
    StaticData::from_json(&api("trade-data-static.json")).expect("static json")
}

/// Image path of `id` straight from the sample file.
fn sample_path(id: &str) -> String {
    let v = api_json("trade-data-static.json");
    v["result"].as_array().unwrap().iter().flat_map(|g| g["entries"].as_array().unwrap()).find(|e| e["id"] == id).unwrap()["image"].as_str().unwrap().to_string()
}

#[test]
fn id_to_url_from_static_sample() {
    let s = statics();
    assert_eq!(s.image_url("chaos"), Some(format!("{}{}", icons::CDN, sample_path("chaos"))));
    let div = s.image_url("divine").expect("divine url");
    assert!(div.starts_with("https://web.poecdn.com/gen/image/") && div.ends_with("CurrencyModValues.png"), "{div}");
    assert!(s.image_url("chaos").unwrap().ends_with("CurrencyRerollRare.png"));
    assert_eq!(s.image_url("no-such-id"), None);
    assert!(s.entry("sep").is_none(), "separators are skipped");
    assert_eq!(s.entry("alch").map(|e| e.text.as_str()), Some("Orb of Alchemy"));
}

#[test]
fn entries_without_image() {
    let v: Value = api_json("trade-data-static.json");
    let cards = v["result"].as_array().unwrap().iter().find(|g| g["id"] == "Cards").unwrap();
    let card = cards["entries"].as_array().unwrap().iter().find(|e| e["id"] != "sep" && e.get("image").is_none()).expect("a card without image");
    let id = card["id"].as_str().unwrap();
    let s = statics();
    assert!(s.entry(id).is_some(), "{id} is known");
    assert_eq!(s.image_url(id), None, "{id} has no image -> fallback text");
}

#[test]
fn name_to_id_case_insensitive() {
    let s = statics();
    assert_eq!(s.id_for_name("DIVINE ORB").as_deref(), Some("divine"));
    assert_eq!(s.id_for_name("orb of alchemy").as_deref(), Some("alch"));
    assert_eq!(s.id_for_name("  Chaos Orb ").as_deref(), Some("chaos"));
    assert_eq!(s.id_for_name("NOT AN ITEM"), None);
    assert_eq!(s.id_for_name(""), None);
}

#[test]
fn fallback_texts() {
    assert_eq!(icons::fallback_text("chaos"), "c");
    assert_eq!(icons::fallback_text("divine"), "div");
    assert_eq!(icons::fallback_text("exalted"), "ex");
    assert_eq!(icons::fallback_text("alch"), "alch");
}

#[test]
fn baked_icons_decode_premultiplied() {
    for id in ["chaos", "divine"] {
        let img = icons::decode_png(icons::baked(id).expect("baked")).expect("decodes");
        assert_eq!((img.width, img.height), (48, 48), "{id}");
        assert_eq!(img.bgra_premul.len(), 48 * 48 * 4);
        assert!(img.bgra_premul.chunks_exact(4).all(|p| p[0] <= p[3] && p[1] <= p[3] && p[2] <= p[3]), "{id}: colour <= alpha (premultiplied)");
        assert!(img.bgra_premul.chunks_exact(4).any(|p| p[3] == 0) && img.bgra_premul.chunks_exact(4).any(|p| p[3] == 255), "{id}: soft alpha kept");
    }
    // the baked chaos is the sample file: B and R swapped from the PNG's RGBA
    let raw = image::load_from_memory(icons::baked("chaos").unwrap()).unwrap().to_rgba8();
    let img = icons::decode_png(icons::baked("chaos").unwrap()).unwrap();
    let (x, y) = (24u32, 24u32);
    let p = raw.get_pixel(x, y).0;
    let i = ((y * 48 + x) * 4) as usize;
    if p[3] == 255 {
        assert_eq!(&img.bgra_premul[i..i + 4], &[p[2], p[1], p[0], 255]);
    }
    assert!(icons::baked("exalted").is_none());
    assert!(icons::decode_png(b"not a png").is_none());
}

#[test]
fn cache_file_stays_in_the_icons_folder() {
    let dir = std::path::PathBuf::from(r"C:\data");
    assert_eq!(icons::cache_file(&dir, "chaos"), dir.join("icons").join("chaos.png"));
    let evil = icons::cache_file(&dir, r"..\..\Windows/evil");
    assert_eq!(evil.parent(), Some(dir.join("icons").as_path()), "{evil:?}");
    let name = evil.file_name().unwrap().to_string_lossy().to_string();
    assert!(!name.contains("..") && !name.contains('/') && !name.contains('\\') && name.ends_with(".png"), "{name}");
}

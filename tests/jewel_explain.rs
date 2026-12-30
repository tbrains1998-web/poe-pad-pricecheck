//! v4 checklist: read a timeless jewel from a tooltip + explain it (owner: foundation; B2 makes these pass).
//! OCR rows are UPPER CASE; seed numbers may be grouped ("134.460") and OCR may read 0 as 'O'. No network.
mod common;
mod jewel_common;
use common::*;
use jewel_common::*;
use poe_pad_pricecheck::jewel::data::TimelessData;
use poe_pad_pricecheck::jewel::explain::{explain, parse_seed, read_jewel};
use poe_pad_pricecheck::jewel::*;
use poe_pad_pricecheck::*;

#[test]
fn parse_seed_forms() {
    for s in ["134460", "134.460", "134,460", "134 460", "13446O", " 134460 "] {
        assert_eq!(parse_seed(s), Some(134460), "{s:?}");
    }
    assert_eq!(parse_seed("3456"), Some(3456));
    assert_eq!(parse_seed("5760"), Some(5760));
    for s in ["", "COINS", "-"] {
        assert_eq!(parse_seed(s), None, "{s:?}");
    }
}

/// A tooltip as parse.rs gives it: name + base in the plate, the mod rows in `explicits`, every row in `raw_rows`.
fn jewel_item(name: &str, mods: &[&str]) -> ParsedItem {
    let mut raw = vec![name.to_string(), "TIMELESS JEWEL".into(), "LIMITED TO: 1 HISTORIC".into(), "RADIUS: LARGE".into()];
    raw.extend(mods.iter().map(|s| s.to_string()));
    ParsedItem {
        rarity: Rarity::Unique,
        name: name.into(),
        base_type: "TIMELESS JEWEL".into(),
        header: vec![name.into(), "TIMELESS JEWEL".into()],
        properties: vec!["LIMITED TO: 1 HISTORIC".into(), "RADIUS: LARGE".into()],
        explicits: mods.iter().map(|s| s.to_string()).collect(),
        raw_rows: raw,
        ..Default::default()
    }
}

fn info(jewel: Jewel, seed: u32, c: Option<Conqueror>) -> JewelInfo {
    JewelInfo { jewel, seed, conqueror: c }
}

#[test]
fn reads_elegant_hubris_with_dot_grouping() {
    let it = jewel_item(
        "ELEGANT HUBRIS",
        &["COMMISSIONED 134.460 COINS TO COMMEMORATE CASPIRO", "PASSIVES IN RADIUS ARE CONQUERED BY THE ETERNAL EMPIRE", "HISTORIC"],
    );
    assert_eq!(read_jewel(&it), Some(info(Jewel::ElegantHubris, 134460, Some(Conqueror::Caspiro))));
}

#[test]
fn reads_glorious_vanity_doryani() {
    let it = jewel_item(
        "GLORIOUS VANITY",
        &["BATHED IN THE BLOOD OF 3456 SACRIFICED IN THE NAME OF DORYANI", "PASSIVES IN RADIUS ARE CONQUERED BY THE VAAL", "HISTORIC"],
    );
    assert_eq!(read_jewel(&it), Some(info(Jewel::GloriousVanity, 3456, Some(Conqueror::Doryani))));
    // mixed case (Ctrl+C text) works too
    let it = jewel_item("Glorious Vanity", &["Bathed in the blood of 3456 sacrificed in the name of Doryani"]);
    assert_eq!(read_jewel(&it), Some(info(Jewel::GloriousVanity, 3456, Some(Conqueror::Doryani))));
}

#[test]
fn reads_every_jewel_sentence() {
    let cases = [
        ("LETHAL PRIDE", "COMMANDED LEADERSHIP OVER 12345 WARRIORS UNDER KAOM", Jewel::LethalPride, 12345, Conqueror::Kaom),
        ("BRUTAL RESTRAINT", "DENOTED SERVICE OF 1234 DEKHARA IN THE AKHARA OF ASENATH", Jewel::BrutalRestraint, 1234, Conqueror::Asenath),
        ("MILITANT FAITH", "CARVED TO GLORIFY 2000 NEW FAITHFUL CONVERTED BY HIGH TEMPLAR AVARIUS", Jewel::MilitantFaith, 2000, Conqueror::Avarius),
        ("HEROIC TRAGEDY", "REMEMBRANCING 1234 SONGWORTHY DEEDS BY THE LINE OF VORANA", Jewel::HeroicTragedy, 1234, Conqueror::Vorana),
        ("ELEGANT HUBRIS", "COMMISSIONED 5760 COINS TO COMMEMORATE CHITUS", Jewel::ElegantHubris, 5760, Conqueror::Chitus),
        ("GLORIOUS VANITY", "BATHED IN THE BLOOD OF 7999 SACRIFICED IN THE NAME OF MAZCOTL", Jewel::GloriousVanity, 7999, Conqueror::Ahuana),
    ];
    for (name, line, j, seed, c) in cases {
        assert_eq!(read_jewel(&jewel_item(name, &[line])), Some(info(j, seed, Some(c))), "{line}");
    }
}

/// Militant Faith's long line wraps over two OCR rows.
#[test]
fn reads_a_wrapped_militant_faith_line() {
    let it = jewel_item("MILITANT FAITH", &["CARVED TO GLORIFY 9876 NEW FAITHFUL CONVERTED BY", "HIGH TEMPLAR MAXARIUS", "HISTORIC"]);
    assert_eq!(read_jewel(&it), Some(info(Jewel::MilitantFaith, 9876, Some(Conqueror::Maxarius))));
}

#[test]
fn unreadable_name_keeps_the_seed() {
    let it = jewel_item("ELEGANT HUBRIS", &["COMMISSIONED 1344O0 COINS TO COMMEMORATE C4SP1R0"]);
    assert_eq!(read_jewel(&it), Some(info(Jewel::ElegantHubris, 134400, None)));
}

#[test]
fn not_a_timeless_jewel() {
    assert_eq!(read_jewel(&item(Rarity::Rare, "MORBID WEAVER", "CALLING WAND")), None);
    assert_eq!(read_jewel(&jewel_item("ELEGANT HUBRIS", &["HISTORIC"])), None, "no seed number");
    assert_eq!(read_jewel(&ParsedItem::default()), None);
}

/// Real item text (trade fetch, Ctrl+C form) -> screen rows -> parse.rs -> read_jewel.
#[test]
fn reads_the_real_trade_item_through_the_parser() {
    let j: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(samples().join("jewel").join("fetch-caspiro-any.json")).unwrap()).unwrap();
    let text = String::from_utf8(b64decode(j["result"][0]["item"]["extended"]["text"].as_str().unwrap())).unwrap();
    let s = ctrl_c_to_screen(&text);
    let p = parse::parse_rows(&s.rows, &s.item_box, s.rarity);
    assert_eq!(read_jewel(&p), Some(info(Jewel::ElegantHubris, 5760, Some(Conqueror::Caspiro))), "{p:?}");
}

// ---------------------------------------------------------------- explain

fn text(e: &Explain) -> String {
    e.lines.join("\n").to_lowercase()
}

#[test]
fn explain_hubris_caspiro_in_socket_61419() {
    let t = tree();
    let i = info(Jewel::ElegantHubris, 134460, Some(Conqueror::Caspiro));
    let e = explain(&i, &mut data(), Some(&t), Some(61419));
    let title = e.title.to_lowercase();
    assert!(title.contains("elegant hubris") && title.contains("caspiro") && title.contains("134460"), "title {}", e.title);
    assert_eq!(e.info, Some(i));
    let all = text(&e);
    assert!(all.contains("supreme ostentation"), "keystone: {all}");
    // decode_jewel.py: EH 134460 turns Instability into Voll's Coup (15% increased Attack Speed)
    assert!(all.contains("instability") && all.contains("voll's coup"), "notables in radius: {all}");
    assert!(all.contains("wandslinger") && all.contains("virtue gem surgery"), "{all}");
}

#[test]
fn explain_without_a_socket_names_the_keystone() {
    let e = explain(&info(Jewel::GloriousVanity, 3456, Some(Conqueror::Ahuana)), &mut data(), None, None);
    assert!(text(&e).contains("immortal ambition"), "{e:?}");
}

#[test]
fn explain_never_panics_without_data_or_name() {
    let i = info(Jewel::ElegantHubris, 134460, None);
    let e = explain(&i, &mut data(), None, None);
    assert!(!e.lines.is_empty() && e.title.to_lowercase().contains("elegant hubris"), "{e:?}");
    let mut empty = TimelessData::default();
    let e = explain(&info(Jewel::LethalPride, 12000, Some(Conqueror::Kaom)), &mut empty, Some(&tree()), Some(61419));
    assert!(!e.lines.is_empty(), "missing data -> a plain line");
    let e = explain(&info(Jewel::LethalPride, 12000, Some(Conqueror::Kaom)), &mut data(), Some(&tree()), Some(12345));
    assert!(!e.lines.is_empty(), "unknown socket -> no panic");
}

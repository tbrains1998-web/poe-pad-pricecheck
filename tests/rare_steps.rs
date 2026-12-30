//! v4.2 (user): the rare window's "In-game steps" button and the steps it shows (owner: rare window builder).
//! Pure model + text, no Win32. The drawing is checked in src/ui/rare_view.rs (`v42_*`).
mod common;
use common::*;
use poe_pad_pricecheck::rare_model::{category_label, in_game_steps, stat_kind};
use poe_pad_pricecheck::*;
use serde_json::Value;

fn stats_index() -> stats::StatIndex {
    stats::StatIndex::from_json(&api("trade-data-stats.json")).expect("stats json")
}

/// The sample wand (screen rows -> parse) as a rare model in league Covens.
fn wand_model() -> RareModel {
    let item = parse::parse_rows(&wand_rows(), &wand_box(), Rarity::Rare);
    let mods = trade::mod_matches(&item, &stats_index());
    let mut m = RareModel::new(&item, &mods, trade::category_for(&item), Sort::Cheapest);
    m.league = "Covens".into();
    m.leagues = vec!["Covens".into(), "Standard".into()];
    m
}

fn s(v: &[&str]) -> Vec<String> {
    v.iter().map(|t| t.to_string()).collect()
}

#[test]
fn steps_for_the_sample_wand() {
    let m = wand_model();
    assert!(m.rows.iter().all(|r| !r.stat_text.is_empty()), "trade site text kept: {:?}", m.rows);
    assert_eq!(
        in_game_steps(&m),
        s(&[
            "In-game Trade Market:",
            "Item Category: Wand",
            "Item Rarity: Rare",
            "Stat: Minions deal #% increased Damage (implicit), min 11",
            "Stat: #% increased Physical Damage (explicit), min 43",
            "Stat: Gain # Mana per Enemy Killed (explicit), min 7",
            "Stat: Minions deal #% increased Damage (explicit), min 34",
            "Stat: Minions have #% increased Attack and Cast Speed (explicit), min 6",
        ])
    );
}

/// Every stat line is one filter of the search the browser gets (same ids, same mins, same order).
#[test]
fn steps_match_the_browser_search() {
    let mut m = wand_model();
    m.rows[2].enabled = false;
    m.rows[4].min = Some(4.0);
    m.rows[1].min = Some(1.5);
    let q = trade::rare_query(&m.rows, m.category.as_deref(), &m.base_type, m.sort);
    let filters = q["query"]["stats"][0]["filters"].as_array().expect("filters").clone();
    let stat_lines: Vec<String> = in_game_steps(&m).into_iter().filter(|l| l.starts_with("Stat: ")).collect();
    assert_eq!(stat_lines.len(), filters.len(), "{stat_lines:?}");
    for (line, f) in stat_lines.iter().zip(&filters) {
        let id = f["id"].as_str().unwrap();
        let row = m.rows.iter().find(|r| r.stat_id == id).unwrap();
        assert!(line.contains(&format!("{} ({})", row.stat_text, stat_kind(id))), "{line} / {id}");
        match f["value"]["min"].as_f64() {
            Some(min) => assert!(line.ends_with(&format!(", min {min}")), "{line} / {min}"),
            None => assert!(!line.contains(", min"), "{line}"),
        }
    }
    assert!(!stat_lines.iter().any(|l| l.contains("Mana per Enemy")), "unticked row left out");
    assert!(stat_lines.iter().any(|l| l.ends_with("Physical Damage (explicit), min 1.5")), "{stat_lines:?}");
}

#[test]
fn base_type_when_the_search_has_no_category() {
    let m = RareModel {
        base_type: "SOME NEW BASE".into(),
        rows: vec![FilterRow { stat_id: "crafted.stat_1".into(), text: "+50 TO MAXIMUM LIFE".into(), enabled: true, min: Some(45.0), value: Some(50.0), stat_text: "+# to maximum Life".into() }],
        ..Default::default()
    };
    let q = trade::rare_query(&m.rows, None, &m.base_type, m.sort);
    let ty = q["query"]["type"].as_str().expect("type").to_string();
    assert_eq!(
        in_game_steps(&m),
        vec!["In-game Trade Market:".to_string(), format!("Item: {ty}"), "Item Rarity: Rare".into(), "Stat: +# to maximum Life (crafted), min 45".into()],
        "no league line when the model has none"
    );
}

#[test]
fn stat_without_number_and_old_rows_without_text() {
    let m = RareModel {
        category: Some("accessory.ring".into()),
        rows: vec![
            FilterRow { stat_id: "explicit.stat_9".into(), text: "CORRUPTED BLOOD CANNOT BE INFLICTED ON YOU".into(), enabled: true, stat_text: "Corrupted Blood cannot be inflicted on you".into(), ..Default::default() },
            // no trade text kept: the item's own line, numbers as '#'
            FilterRow { stat_id: "fractured.stat_8".into(), text: "+12.5% TO FIRE RESISTANCE".into(), enabled: true, min: Some(11.2), value: Some(12.5), ..Default::default() },
        ],
        ..Default::default()
    };
    let steps = in_game_steps(&m);
    assert_eq!(steps[1], "Item Category: Ring");
    assert_eq!(steps[3], "Stat: Corrupted Blood cannot be inflicted on you (explicit)");
    assert_eq!(steps[4], "Stat: +#% to fire resistance (fractured), min 11.2");
}

#[test]
fn nothing_ticked() {
    let mut m = wand_model();
    m.rows.iter_mut().for_each(|r| r.enabled = false);
    let steps = in_game_steps(&m);
    assert!(!steps.iter().any(|l| l.starts_with("Stat: ")), "{steps:?}");
    assert!(steps.iter().any(|l| l == "No stat ticked: tick at least one"), "{steps:?}");
}

#[test]
fn kinds_from_the_trade_id() {
    for (id, kind) in [
        ("explicit.stat_1509134228", "explicit"),
        ("implicit.stat_1589917703", "implicit"),
        ("crafted.stat_1", "crafted"),
        ("enchant.stat_2", "enchant"),
        ("fractured.stat_3", "fractured"),
        ("pseudo.pseudo_total_life", "pseudo"),
        ("scourge.stat_4", "scourge"),
    ] {
        assert_eq!(stat_kind(id), kind);
    }
}

/// Labels are the trade site's own (samples/api/trade-data-filters.json), for every category the app searches.
#[test]
fn category_labels_match_the_trade_site() {
    let filters: Value = serde_json::from_str(&api("trade-data-filters.json")).expect("filters json");
    let groups = filters["result"].as_array().expect("result");
    let type_f = groups.iter().find(|g| g["id"] == "type_filters").expect("type_filters");
    let cat = type_f["filters"].as_array().unwrap().iter().find(|f| f["id"] == "category").expect("category");
    let site: Vec<(String, String)> = cat["option"]["options"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|o| Some((o["id"].as_str()?.to_string(), o["text"].as_str()?.to_string())))
        .collect();
    let mut known = 0;
    for (id, text) in &site {
        if category_label(id) != id {
            assert_eq!(category_label(id), text, "{id}");
            known += 1;
        }
    }
    // every category trade::category_for can return
    for id in [
        "weapon.wand", "weapon.bow", "weapon.claw", "weapon.basedagger", "weapon.runedagger", "weapon.basesword", "weapon.rapier",
        "weapon.oneaxe", "weapon.basemace", "weapon.sceptre", "weapon.basestaff", "weapon.warstaff", "weapon.twosword",
        "weapon.twoaxe", "weapon.twomace", "weapon.rod", "jewel.cluster", "jewel.abyss", "jewel.base", "jewel",
        "accessory.amulet", "accessory.ring", "accessory.belt", "accessory.trinket", "armour.quiver", "armour.boots",
        "armour.gloves", "armour.helmet", "armour.shield", "armour.chest", "armour",
    ] {
        assert_ne!(category_label(id), id, "{id} has a label");
        assert!(site.iter().any(|(i, t)| i == id && t == category_label(id)), "{id}");
    }
    assert!(known >= 31, "{known}");
    assert_eq!(category_label("something.new"), "something.new", "unknown: the id itself");
}

// ---- the button (R2/L2 move, B tap press: same controls as the other buttons) ----

#[test]
fn steps_button_is_last_and_toggles() {
    let mut m = wand_model();
    let n = m.rows.len();
    assert!(!m.steps, "listings first");
    m.focus = n + 2;
    assert_eq!(m.focused(), Focus::Button(Button::League));
    assert_eq!(m.apply(NavEvent::Down), Action::Redraw);
    assert_eq!(m.focused(), Focus::Button(Button::Steps));
    assert_eq!(m.apply(NavEvent::Down), Action::None, "Steps is the last button");
    assert_eq!((m.apply(NavEvent::RaiseMin), m.apply(NavEvent::LowerMin)), (Action::None, Action::None));
    assert_eq!(m.apply(NavEvent::Press), Action::Redraw);
    assert!(m.steps, "B tap shows the steps");
    let before = m.listings.clone();
    // a search answer while the steps show keeps them on (the user switches back)
    m.set_listings(ListingSet { total: 7, ..Default::default() });
    assert!(m.steps);
    assert_ne!(m.listings, before);
    assert_eq!(m.apply(NavEvent::Press), Action::Redraw);
    assert!(!m.steps, "B tap again shows the listings");
    assert_eq!(m.apply(NavEvent::Close), Action::Close, "hold B still closes");
    // no league list: Steps right after Sort
    let mut nl = RareModel { leagues: vec![], ..wand_model() };
    nl.focus = n + 2;
    assert_eq!(nl.focused(), Focus::Button(Button::Steps));
    nl.focus = 99;
    assert_eq!(nl.focused(), Focus::Button(Button::Steps), "out of range -> the last button");
}

#[test]
fn steps_toggle_while_searching_and_rows_still_work() {
    let mut m = wand_model();
    m.searching = true;
    m.focus = m.rows.len() + 3;
    assert_eq!(m.apply(NavEvent::Press), Action::Redraw, "not a search: works while one runs");
    assert!(m.steps);
    m.focus = 0;
    assert_eq!(m.apply(NavEvent::Press), Action::Redraw);
    assert!(!m.rows[0].enabled, "rows toggle while the steps show");
    assert!(!in_game_steps(&m).iter().any(|l| l.contains("(implicit)")), "and the steps follow the ticks");
    assert_eq!(m.apply(NavEvent::RaiseMin), Action::Redraw);
}

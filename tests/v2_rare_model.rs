//! v2 checklist: rare window model (owner: foundation; interact builder makes these pass). Pure logic, no Win32.
mod common;
use common::*;
use poe_pad_pricecheck::rare_model::{default_min, min_step};
use poe_pad_pricecheck::*;

fn stats_index() -> stats::StatIndex {
    stats::StatIndex::from_json(&api("trade-data-stats.json")).expect("stats json")
}

/// The sample wand (screen rows -> parse, v1 code) as a rare model.
fn wand_model(sort: Sort) -> RareModel {
    let item = parse::parse_rows(&wand_rows(), &wand_box(), Rarity::Rare);
    let mods = trade::mod_matches(&item, &stats_index());
    assert_eq!(mods.len(), 5, "1 implicit + 4 explicits: {mods:?}");
    assert!(mods.iter().all(|m| m.stat.is_some()), "every wand line has a stat: {mods:?}");
    RareModel::new(&item, &mods, trade::category_for(&item), sort)
}

fn row(id: &str, value: Option<f64>) -> FilterRow {
    FilterRow { stat_id: id.into(), text: id.into(), enabled: true, min: value.and_then(default_min), value, ..Default::default() }
}

fn close(a: Option<f64>, b: f64) -> bool {
    a.is_some_and(|a| (a - b).abs() < 1e-9)
}

#[test]
fn rows_from_sample_wand_all_on_with_mins() {
    let m = wand_model(Sort::Newest);
    assert_eq!(norm(&m.title), norm("MORBID WEAVER"));
    assert_eq!(norm(&m.base_type), norm("CALLING WAND"));
    assert_eq!(m.category.as_deref(), Some("weapon.wand"));
    assert_eq!(m.sort, Sort::Newest, "remembered sort is used");
    assert_eq!(m.rows.len(), 5, "{:?}", m.rows);
    assert!(m.unmatched.is_empty());
    assert!(m.rows.iter().all(|r| r.enabled), "all rows start ON");
    let ids: Vec<&str> = m.rows.iter().map(|r| r.stat_id.as_str()).collect();
    assert_eq!(ids[0], "implicit.stat_1589917703");
    assert_eq!(ids[1], "explicit.stat_1509134228");
    assert_eq!(ids[3], "explicit.stat_1589917703");
    let values: Vec<Option<f64>> = m.rows.iter().map(|r| r.value).collect();
    assert_eq!(values, vec![Some(13.0), Some(48.0), Some(7.0), Some(38.0), Some(6.0)]);
    let mins: Vec<Option<f64>> = m.rows.iter().map(|r| r.min).collect();
    assert_eq!(mins, vec![Some(11.0), Some(43.0), Some(7.0), Some(34.0), Some(6.0)], "manager rule round 0: whole <= 9 exact, else floor(value * 0.9)");
    assert_eq!(norm(&m.rows[1].text), norm("48% INCREASED PHYSICAL DAMAGE"));
    assert_eq!(m.focus, 0);
    assert_eq!(m.focused(), Focus::Row(0));
}

#[test]
fn default_min_rule() {
    assert_eq!(default_min(48.0), Some(43.0));
    assert_eq!(default_min(13.0), Some(11.0));
    assert_eq!(default_min(7.0), Some(7.0), "whole values <= 9 stay exact (manager decision)");
    assert_eq!(default_min(15.0), Some(13.0), "average of 'adds 10 to 20'");
    assert_eq!(default_min(1.0), Some(1.0));
    assert!(close(default_min(1.5), 1.3), "decimals keep one place: {:?}", default_min(1.5));
    assert!(close(default_min(0.8), 0.7), "{:?}", default_min(0.8));
    assert_eq!(default_min(0.0), None);
    assert_eq!(default_min(-10.0), None, "lower-is-better rolls are not searched by min");
}

#[test]
fn min_step_rule() {
    assert_eq!(min_step(48.0), 1.0);
    assert_eq!(min_step(12.5), 1.0, ">= 10 always whole steps");
    assert_eq!(min_step(7.0), 1.0, "whole numbers below 10 still step by 1");
    assert_eq!(min_step(9.5), 0.1);
    assert_eq!(min_step(1.5), 0.1);
}

#[test]
fn up_down_clamp_and_buttons() {
    let mut m = wand_model(Sort::Cheapest);
    assert_eq!(m.apply(NavEvent::Up), Action::None, "clamped at the top (no wrap)");
    assert_eq!(m.focus, 0);
    for want in 1..=4 {
        assert_eq!(m.apply(NavEvent::Down), Action::Redraw);
        assert_eq!(m.focused(), Focus::Row(want));
    }
    assert_eq!(m.apply(NavEvent::Down), Action::Redraw);
    assert_eq!(m.focused(), Focus::Button(Button::SearchAgain));
    assert_eq!(m.apply(NavEvent::Down), Action::Redraw);
    assert_eq!(m.focused(), Focus::Button(Button::Sort));
    // v4.2: "In-game steps" is the last button (no league list here: right after Sort)
    assert_eq!(m.apply(NavEvent::Down), Action::Redraw);
    assert_eq!(m.focused(), Focus::Button(Button::Steps));
    assert_eq!(m.apply(NavEvent::Down), Action::None, "clamped at the bottom");
    assert_eq!(m.focused(), Focus::Button(Button::Steps));
    assert_eq!(m.apply(NavEvent::Up), Action::Redraw);
    assert_eq!(m.focused(), Focus::Button(Button::Sort));
    // hold R2/L2 (min change) does nothing on a button
    assert_eq!(m.apply(NavEvent::LowerMin), Action::None);
    assert_eq!(m.apply(NavEvent::RaiseMin), Action::None);
    assert_eq!(m.focused(), Focus::Button(Button::Sort));
    assert_eq!(m.apply(NavEvent::Up), Action::Redraw);
    assert_eq!(m.focused(), Focus::Button(Button::SearchAgain));
    assert_eq!(m.apply(NavEvent::Up), Action::Redraw);
    assert_eq!(m.focused(), Focus::Row(4));
}

#[test]
fn press_toggles_row_and_hold_changes_min() {
    let mut m = wand_model(Sort::Cheapest);
    m.apply(NavEvent::Down);
    assert_eq!(m.focused(), Focus::Row(1));
    assert_eq!(m.apply(NavEvent::Press), Action::Redraw);
    assert!(!m.rows[1].enabled);
    assert!(m.rows.iter().enumerate().all(|(i, r)| i == 1 || r.enabled), "only the focused row changes");
    assert_eq!(m.apply(NavEvent::Press), Action::Redraw);
    assert!(m.rows[1].enabled);
    // 48% phys: min 43, step 1
    assert_eq!(m.apply(NavEvent::RaiseMin), Action::Redraw);
    assert_eq!(m.rows[1].min, Some(44.0));
    m.apply(NavEvent::LowerMin);
    m.apply(NavEvent::LowerMin);
    assert_eq!(m.rows[1].min, Some(42.0));
    assert_eq!(m.rows[1].value, Some(48.0), "the item's own value never changes");
}

#[test]
fn decimal_step_and_floor_at_zero() {
    let mut m = RareModel { rows: vec![row("explicit.a", Some(1.5)), row("explicit.b", Some(1.0)), row("explicit.c", None)], ..Default::default() };
    assert!(close(m.rows[0].min, 1.3));
    assert_eq!(m.apply(NavEvent::RaiseMin), Action::Redraw);
    assert!(close(m.rows[0].min, 1.4), "0.1 step, rounded: {:?}", m.rows[0].min);
    m.apply(NavEvent::LowerMin);
    m.apply(NavEvent::LowerMin);
    assert!(close(m.rows[0].min, 1.2), "{:?}", m.rows[0].min);
    m.apply(NavEvent::Down);
    assert_eq!(m.rows[1].min, Some(1.0), "whole value 1 stays exact");
    assert_eq!(m.apply(NavEvent::LowerMin), Action::Redraw);
    assert_eq!(m.rows[1].min, Some(0.0));
    assert_eq!(m.apply(NavEvent::LowerMin), Action::None, "never below 0");
    assert_eq!(m.rows[1].min, Some(0.0));
    m.apply(NavEvent::Down);
    assert_eq!(m.apply(NavEvent::RaiseMin), Action::None, "row without a number has no min");
    assert_eq!(m.rows[2].min, None);
    assert_eq!(m.apply(NavEvent::Press), Action::Redraw, "but it can still be switched off");
}

#[test]
fn buttons_and_close() {
    let mut m = wand_model(Sort::Cheapest);
    m.focus = 5;
    assert_eq!(m.apply(NavEvent::Press), Action::Search);
    m.focus = 6;
    assert_eq!(m.apply(NavEvent::Press), Action::ToggleSort);
    assert_eq!(m.sort, Sort::Newest, "the model switches the sort itself");
    assert_eq!(m.apply(NavEvent::Press), Action::ToggleSort);
    assert_eq!(m.sort, Sort::Cheapest);
    m.focus = 7;
    assert_eq!(m.apply(NavEvent::Press), Action::Redraw, "v4.2: In-game steps");
    assert!(m.steps);
    for f in [0, 3, 5, 6, 7] {
        m.focus = f;
        assert_eq!(m.apply(NavEvent::Close), Action::Close, "hold B closes from focus {f}");
    }
}

#[test]
fn duplicates_unmatched_and_empty() {
    let st = stats_index();
    let item = ParsedItem {
        rarity: Rarity::Rare,
        name: "DOOM LOOP".into(),
        base_type: "TWO-STONE RING".into(),
        explicits: vec!["+50 TO MAXIMUM LIFE".into(), "+50 TO MAXIMUM LIFE".into(), "XQZ BLORP 12".into()],
        ..Default::default()
    };
    let mods = trade::mod_matches(&item, &st);
    let m = RareModel::new(&item, &mods, trade::category_for(&item), Sort::Cheapest);
    assert_eq!(m.rows.len(), 1, "same stat twice = one row: {:?}", m.rows);
    assert_eq!(m.rows[0].min, Some(45.0));
    assert_eq!(m.unmatched.len(), 1);
    assert_eq!(norm(&m.unmatched[0]), norm("XQZ BLORP 12"));

    let none = RareModel::new(&item, &[], None, Sort::Cheapest);
    assert!(none.rows.is_empty());
    assert_eq!(none.focused(), Focus::Button(Button::SearchAgain), "no rows: focus starts on Search again");
}

#[test]
fn set_listings_clears_searching() {
    let mut m = RareModel { searching: true, status: "searching...".into(), ..Default::default() };
    m.set_listings(ListingSet { total: 3, note: Some("trade busy, try again in 9 s".into()), ..Default::default() });
    assert!(!m.searching);
    assert_eq!(m.status, "trade busy, try again in 9 s");
    assert_eq!(m.listings.total, 3);
    m.set_listings(ListingSet::default());
    assert_eq!(m.status, "");
}

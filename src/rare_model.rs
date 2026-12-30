//! Rare window model: PURE logic, no Win32 (owner: interact, HIGH). Tests: tests/v2_rare_model.rs.
//!
//! Decisions (manager/foundation, tests check them):
//! - Rows: one per matched implicit/explicit line, in item order, duplicate stat ids once (the game sums them).
//!   Unmatched lines go to `unmatched`. ALL rows start enabled (user spec).
//! - value = average of the rolled numbers; min = the value itself for whole numbers <= 9 (one unit is a much
//!   cheaper item there: +2 gem levels -> 2, B48), floor(value * 0.9) for whole numbers >= 10 (48 -> 43),
//!   one decimal floor(value * 9) / 10 when the value has decimals (1.5 -> 1.3). value <= 0 or no number -> min None.
//! - focus: 0..rows.len() = rows, rows.len() = Search again, rows.len() + 1 = Sort, rows.len() + 2 = League
//!   (only when `leagues` is not empty), then "In-game steps" (v4.2, always last). Starts at 0 (or Search again
//!   when there are no rows).
//! - v4.2 Press on In-game steps flips `steps` (the listing area shows the in-game Trade Market steps, `in_game_steps`)
//!   -> Redraw; also while `searching` (it is not a search). A search answer does not switch it back.
//! Controls (user, 2026-11-16; gestures come from pad.rs): R2 tap = Down, L2 tap = Up, B tap = Press,
//! R2 / L2 held = RaiseMin / LowerMin, B held = Close.
//! - Up/Down CLAMP at the ends (no wrap). Moving -> Redraw, at the end -> None.
//! - RaiseMin/LowerMin on a row change `min` by the step: 1 when value >= 10 or value is a whole number, else 0.1.
//!   Result rounded to the step, never below 0. Row without min -> None. Changing min does not search.
//!   On a button they do nothing.
//! - Press on a row toggles `enabled` (Redraw). Press on Search again -> Search. Press on Sort -> `sort` toggled +
//!   ToggleSort. Press on League -> the next of `leagues` (wraps) -> ChangeLeague; one league only -> None.
//!   While `searching`, Press on any button does nothing (no second search, sort / league stay as shown).
//! - Close -> Close.

use crate::types::ParsedItem;
use crate::v2types::{Action, Button, FilterRow, Focus, ListingSet, ModMatch, NavEvent, RareModel, Sort};

/// Float noise guard for floor / whole-number checks (values come from OCR text, at most 2 decimals).
const EPS: f64 = 1e-9;

impl RareModel {
    /// Model for `item` from its stat matches (trade::mod_matches). `category` from trade::category_for.
    pub fn new(item: &ParsedItem, mods: &[ModMatch], category: Option<&str>, sort: Sort) -> RareModel {
        let mut rows: Vec<FilterRow> = Vec::new();
        let mut unmatched = Vec::new();
        for m in mods {
            let Some(stat) = &m.stat else {
                unmatched.push(m.line.clone());
                continue;
            };
            if rows.iter().any(|r| r.stat_id == stat.id) {
                continue;
            }
            let value = (!stat.values.is_empty()).then(|| stat.values.iter().sum::<f64>() / stat.values.len() as f64);
            rows.push(FilterRow {
                stat_id: stat.id.clone(),
                text: m.line.clone(),
                enabled: true,
                min: value.and_then(default_min),
                value,
                stat_text: stat.text.clone(),
            });
        }
        RareModel {
            title: if item.name.trim().is_empty() { item.base_type.clone() } else { item.name.clone() },
            base_type: item.base_type.clone(),
            category: category.map(String::from),
            rows,
            unmatched,
            sort,
            ..Default::default()
        }
    }

    /// What `focus` points at (out of range -> the last button).
    pub fn focused(&self) -> Focus {
        let n = self.rows.len();
        match self.focus {
            f if f < n => Focus::Row(f),
            f if f == n => Focus::Button(Button::SearchAgain),
            f if f == n + 1 => Focus::Button(Button::Sort),
            f if f == n + 2 && !self.leagues.is_empty() => Focus::Button(Button::League),
            _ => Focus::Button(Button::Steps),
        }
    }

    /// Focus index of the last button (In-game steps).
    fn last_focus(&self) -> usize {
        self.rows.len() + if self.leagues.is_empty() { 2 } else { 3 }
    }

    /// One controller step. Changes the model and says what the app must do.
    pub fn apply(&mut self, ev: NavEvent) -> Action {
        let last = self.last_focus();
        self.focus = self.focus.min(last);
        let focus = self.focused();
        match (ev, focus) {
            (NavEvent::Close, _) => Action::Close,
            (NavEvent::Up, _) => self.move_to(self.focus.saturating_sub(1)),
            (NavEvent::Down, _) => self.move_to((self.focus + 1).min(last)),
            (NavEvent::RaiseMin | NavEvent::LowerMin, Focus::Button(_)) => Action::None,
            (NavEvent::RaiseMin | NavEvent::LowerMin, Focus::Row(i)) => {
                let sign = if ev == NavEvent::RaiseMin { 1.0 } else { -1.0 };
                let r = &mut self.rows[i];
                let Some(min) = r.min else { return Action::None };
                let step = min_step(r.value.unwrap_or(min));
                let new = (round_to(min + sign * step, step)).max(0.0);
                if (new - min).abs() < EPS {
                    return Action::None;
                }
                r.min = Some(new);
                Action::Redraw
            }
            (NavEvent::Press, Focus::Row(i)) => {
                self.rows[i].enabled = !self.rows[i].enabled;
                Action::Redraw
            }
            (NavEvent::Press, Focus::Button(Button::Steps)) => {
                self.steps = !self.steps;
                Action::Redraw
            }
            (NavEvent::Press, Focus::Button(_)) if self.searching => Action::None,
            (NavEvent::Press, Focus::Button(Button::SearchAgain)) => Action::Search,
            (NavEvent::Press, Focus::Button(Button::League)) => self.next_league(),
            (NavEvent::Press, Focus::Button(Button::Sort)) => {
                self.sort = self.sort.toggled();
                Action::ToggleSort
            }
        }
    }

    /// A search finished: take its rows, clear `searching`, status = the set's note (or empty).
    pub fn set_listings(&mut self, set: ListingSet) {
        self.searching = false;
        self.status = set.note.clone().unwrap_or_default();
        self.listings = set;
    }

    /// Next league of `leagues`, wrapping. An unknown current league starts at the first entry.
    fn next_league(&mut self) -> Action {
        let n = self.leagues.len();
        if n < 2 {
            return Action::None;
        }
        let at = self.leagues.iter().position(|l| l.eq_ignore_ascii_case(&self.league));
        let l = self.leagues[at.map_or(0, |i| (i + 1) % n)].clone();
        if l == self.league {
            return Action::None;
        }
        self.league = l;
        // the rows shown were for the old league
        self.listings = ListingSet { sort: self.sort, ..Default::default() };
        Action::ChangeLeague
    }

    fn move_to(&mut self, f: usize) -> Action {
        if f == self.focus {
            return Action::None;
        }
        self.focus = f;
        Action::Redraw
    }
}

/// `v` rounded to a multiple of `step` (1 or 0.1).
fn round_to(v: f64, step: f64) -> f64 {
    if step >= 1.0 {
        v.round()
    } else {
        (v * 10.0).round() / 10.0
    }
}

fn is_whole(v: f64) -> bool {
    (v - v.round()).abs() < EPS
}

/// Default search minimum for a rolled value (rule above). None for value <= 0.
pub fn default_min(value: f64) -> Option<f64> {
    if !value.is_finite() || value <= 0.0 {
        return None;
    }
    if !is_whole(value) {
        return Some((value * 9.0 + EPS).floor() / 10.0);
    }
    let v = value.round();
    // v * 9 / 10 instead of v * 0.9: exact for whole numbers (0.9 is not exact in binary)
    Some(if v <= 9.0 { v } else { (v * 9.0 / 10.0 + EPS).floor() })
}

/// RaiseMin / LowerMin step for a row with this value (rule above).
pub fn min_step(value: f64) -> f64 {
    if value >= 10.0 || is_whole(value) {
        1.0
    } else {
        0.1
    }
}

/// Filter kind as the trade site and the in-game Trade Market label a stat: the trade id's group
/// ("explicit.stat_1" -> "explicit", "pseudo.pseudo_total_life" -> "pseudo").
pub fn stat_kind(stat_id: &str) -> &str {
    stat_id.split('.').next().unwrap_or(stat_id)
}

/// Trade category id -> "Item Category" label as the trade site / in-game Trade Market list it
/// (samples/api/trade-data-filters.json). Unknown -> the id itself.
pub fn category_label(id: &str) -> &str {
    const LABELS: &[(&str, &str)] = &[
        ("weapon.wand", "Wand"),
        ("weapon.bow", "Bow"),
        ("weapon.claw", "Claw"),
        ("weapon.basedagger", "Base Dagger"),
        ("weapon.runedagger", "Rune Dagger"),
        ("weapon.basesword", "Base One-Handed Sword"),
        ("weapon.rapier", "Rapier"),
        ("weapon.oneaxe", "One-Handed Axe"),
        ("weapon.basemace", "Base One-Handed Mace"),
        ("weapon.sceptre", "Sceptre"),
        ("weapon.basestaff", "Base Staff"),
        ("weapon.warstaff", "Warstaff"),
        ("weapon.twosword", "Two-Handed Sword"),
        ("weapon.twoaxe", "Two-Handed Axe"),
        ("weapon.twomace", "Two-Handed Mace"),
        ("weapon.rod", "Fishing Rod"),
        ("jewel", "Any Jewel"),
        ("jewel.base", "Base Jewel"),
        ("jewel.abyss", "Abyss Jewel"),
        ("jewel.cluster", "Cluster Jewel"),
        ("accessory.amulet", "Amulet"),
        ("accessory.ring", "Ring"),
        ("accessory.belt", "Belt"),
        ("accessory.trinket", "Trinket"),
        ("armour", "Any Armour"),
        ("armour.chest", "Body Armour"),
        ("armour.boots", "Boots"),
        ("armour.gloves", "Gloves"),
        ("armour.helmet", "Helmet"),
        ("armour.shield", "Shield"),
        ("armour.quiver", "Quiver"),
    ];
    LABELS.iter().find(|(i, _)| *i == id).map_or(id, |(_, l)| l)
}

/// v4.2: what to set in the IN-GAME Trade Market for the search "Search again" sends now (the browser search):
/// built from `trade::rare_query` of the rows, so the ticks, mins, category / base type and rarity match it exactly.
/// The app never types into the game; the user does.
pub fn in_game_steps(m: &RareModel) -> Vec<String> {
    let q = crate::trade::rare_query(&m.rows, m.category.as_deref(), &m.base_type, m.sort);
    let query = &q["query"];
    let mut out = vec!["In-game Trade Market:".to_string()];
    // query.type is "Calling Wand" or {"option": "Map", "discriminator": ..}
    let ty = query["type"].as_str().or(query["type"]["option"].as_str());
    let type_f = &query["filters"]["type_filters"]["filters"];
    match (type_f["category"]["option"].as_str(), ty) {
        (Some(c), _) => out.push(format!("Item Category: {}", category_label(c))),
        (None, Some(t)) => out.push(format!("Item: {t}")),
        (None, None) => {}
    }
    if type_f["rarity"]["option"].as_str() == Some("rare") {
        out.push("Item Rarity: Rare".into());
    }
    let filters = query["stats"][0]["filters"].as_array().cloned().unwrap_or_default();
    if filters.is_empty() {
        out.push(if m.rows.is_empty() { "No stats to search for on this item".into() } else { "No stat ticked: tick at least one".into() });
    }
    for f in &filters {
        let id = f["id"].as_str().unwrap_or_default();
        let text = m.rows.iter().find(|r| r.stat_id == id).map(row_stat_text).unwrap_or_else(|| id.to_string());
        let mut line = format!("Stat: {text} ({})", stat_kind(id));
        if let Some(min) = f["value"]["min"].as_f64() {
            line.push_str(&format!(", min {}", crate::ui::draw::trim_zeros(format!("{min:.2}"))));
        }
        out.push(line);
    }
    // no League line: the in-game market always searches the character's own league
    out
}

/// The trade site's text of a row's stat; without one (a row made before v4.2) the item's own line with every
/// number as '#', lower case ("48% INCREASED ..." -> "#% increased ...").
fn row_stat_text(r: &FilterRow) -> String {
    if !r.stat_text.trim().is_empty() {
        return r.stat_text.clone();
    }
    let mut out = String::new();
    let mut in_num = false;
    for c in r.text.trim().chars() {
        let digit = c.is_ascii_digit() || (in_num && c == '.');
        if digit && !in_num {
            out.push('#');
        } else if !digit {
            out.extend(c.to_lowercase());
        }
        in_num = digit;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use NavEvent::{Close, Down, LowerMin, Press, RaiseMin, Up};

    fn model(rows: usize) -> RareModel {
        let rows = (0..rows).map(|i| FilterRow { stat_id: format!("explicit.{i}"), enabled: true, min: Some(5.0), value: Some(6.0), ..Default::default() }).collect();
        RareModel { rows, ..Default::default() }
    }

    fn with_leagues(rows: usize, league: &str) -> RareModel {
        let leagues = ["Covens", "Hardcore Covens", "Standard"].map(String::from).to_vec();
        RareModel { league: league.into(), leagues, ..model(rows) }
    }

    // user controls: R2/L2 tap move, B tap press, R2/L2 hold change the min, B hold close
    #[test]
    fn gestures_map_to_actions() {
        let mut m = with_leagues(2, "Covens");
        assert_eq!(m.apply(Up), Action::None, "clamped at the top");
        assert_eq!(m.apply(RaiseMin), Action::Redraw);
        assert_eq!(m.rows[0].min, Some(6.0));
        assert_eq!(m.apply(LowerMin), Action::Redraw);
        assert_eq!(m.apply(LowerMin), Action::Redraw);
        assert_eq!(m.rows[0].min, Some(4.0));
        assert_eq!(m.apply(Press), Action::Redraw);
        assert!(!m.rows[0].enabled, "press toggles the row");
        assert_eq!(m.apply(Press), Action::Redraw);
        assert!(m.rows[0].enabled);
        // rows -> Search again -> Sort -> League -> In-game steps, clamped at the bottom
        assert_eq!(m.apply(Down), Action::Redraw);
        for want in [Button::SearchAgain, Button::Sort, Button::League, Button::Steps] {
            assert_eq!(m.apply(Down), Action::Redraw);
            assert_eq!(m.focused(), Focus::Button(want));
            assert_eq!((m.apply(RaiseMin), m.apply(LowerMin)), (Action::None, Action::None), "min keys do nothing on {want:?}");
        }
        assert_eq!(m.apply(Down), Action::None);
        assert_eq!(m.rows.iter().map(|r| r.min).collect::<Vec<_>>(), vec![Some(4.0), Some(5.0)], "buttons never touched a min");
        m.focus = 2;
        assert_eq!(m.apply(Press), Action::Search);
        m.focus = 3;
        assert_eq!(m.apply(Press), Action::ToggleSort);
        assert_eq!(m.sort, Sort::Newest);
        for f in [0, 2, 3, 4] {
            m.focus = f;
            assert_eq!(m.apply(Close), Action::Close, "close from focus {f}");
        }
    }

    #[test]
    fn press_on_league_cycles_and_wraps() {
        let mut m = with_leagues(1, "Covens");
        m.focus = 3;
        assert_eq!(m.focused(), Focus::Button(Button::League));
        m.listings = ListingSet { total: 9, rows: vec![Default::default()], ..Default::default() };
        assert_eq!(m.apply(Press), Action::ChangeLeague);
        assert_eq!(m.league, "Hardcore Covens");
        assert_eq!((m.listings.total, m.listings.rows.len()), (0, 0), "old league rows cleared");
        assert_eq!(m.apply(Press), Action::ChangeLeague);
        assert_eq!(m.league, "Standard");
        assert_eq!(m.apply(Press), Action::ChangeLeague);
        assert_eq!(m.league, "Covens", "wrapped to the first");
        assert_eq!(m.focused(), Focus::Button(Button::League), "cycling does not move the focus");
        // unknown league -> first; case does not matter
        let mut u = with_leagues(0, "Old League");
        u.focus = 2;
        assert_eq!(u.apply(Press), Action::ChangeLeague);
        assert_eq!(u.league, "Covens");
        let mut c = with_leagues(0, "hardcore covens");
        c.focus = 2;
        assert_eq!(c.apply(Press), Action::ChangeLeague);
        assert_eq!(c.league, "Standard");
        // one league (config override): nothing to cycle
        let mut one = RareModel { league: "X".into(), leagues: vec!["X".into()], ..model(0) };
        one.focus = 2;
        assert_eq!(one.apply(Press), Action::None);
        // no league list: no League button (Sort, then In-game steps)
        let mut none = model(0);
        none.focus = 1;
        assert_eq!(none.focused(), Focus::Button(Button::Sort));
        none.focus = 2;
        assert_eq!(none.focused(), Focus::Button(Button::Steps));
    }

    #[test]
    fn searching_ignores_press_on_buttons() {
        let mut m = with_leagues(1, "Covens");
        m.searching = true;
        for f in 1..=3 {
            m.focus = f;
            assert_eq!(m.apply(Press), Action::None, "no second search while one runs (focus {f})");
        }
        assert_eq!((m.sort, m.league.as_str()), (Sort::Cheapest, "Covens"), "sort / league unchanged while searching");
        m.focus = 0;
        assert_eq!(m.apply(Press), Action::Redraw, "rows still toggle while searching");
        assert_eq!(m.apply(RaiseMin), Action::Redraw, "and mins still change");
        assert_eq!(m.apply(Close), Action::Close);
    }

    #[test]
    fn out_of_range_focus_is_clamped() {
        let mut m = model(2);
        m.focus = 99;
        assert_eq!(m.focused(), Focus::Button(Button::Steps));
        assert_eq!(m.apply(Down), Action::None);
        assert_eq!(m.focus, 4);
        assert_eq!(m.apply(Up), Action::Redraw);
        assert_eq!(m.focused(), Focus::Button(Button::Sort));
        let mut l = with_leagues(0, "Covens");
        l.focus = 99;
        assert_eq!(l.focused(), Focus::Button(Button::Steps));
        l.focus = 2;
        assert_eq!(l.focused(), Focus::Button(Button::League));
    }

    #[test]
    fn no_rows_buttons_only() {
        let mut m = model(0);
        assert_eq!(m.focused(), Focus::Button(Button::SearchAgain));
        assert_eq!(m.apply(Up), Action::None);
        assert_eq!(m.apply(Down), Action::Redraw);
        assert_eq!(m.focused(), Focus::Button(Button::Sort));
        assert_eq!(m.apply(Down), Action::Redraw);
        assert_eq!(m.focused(), Focus::Button(Button::Steps));
        assert_eq!(m.apply(Down), Action::None);
    }

    #[test]
    fn min_steps_decimal_whole_and_floor() {
        let row = |min: Option<f64>, value: Option<f64>| FilterRow { min, value, enabled: true, ..Default::default() };
        let mut m = RareModel { rows: vec![row(Some(1.3), Some(1.5)), row(Some(1.0), Some(1.0)), row(None, None)], ..Default::default() };
        assert_eq!(m.apply(RaiseMin), Action::Redraw);
        assert!((m.rows[0].min.unwrap() - 1.4).abs() < 1e-9, "0.1 step: {:?}", m.rows[0].min);
        m.apply(Down);
        assert_eq!(m.apply(LowerMin), Action::Redraw);
        assert_eq!(m.rows[1].min, Some(0.0));
        assert_eq!(m.apply(LowerMin), Action::None, "never below 0");
        m.apply(Down);
        assert_eq!(m.apply(RaiseMin), Action::None, "row without a number has no min");
        assert_eq!(m.apply(Press), Action::Redraw, "but it can still be switched off");
    }

    #[test]
    fn mins_for_tricky_floats() {
        for v in [10.0, 20.0, 30.0, 100.0, 110.0, 1000.0] {
            assert_eq!(default_min(v), Some(v * 9.0 / 10.0), "{v}");
        }
        assert_eq!(default_min(f64::NAN), None);
        // B48: small whole values stay exact (+2 gem levels must not search +1 items), 10 and up lose 10%
        for v in 1..=9 {
            assert_eq!(default_min(v as f64), Some(v as f64), "{v}");
        }
        assert_eq!(default_min(10.0), Some(9.0));
        assert_eq!(default_min(11.0), Some(9.0));
        assert_eq!(default_min(9.0000000001), Some(9.0), "OCR float noise still counts as whole");
        assert_eq!(default_min(4.5), Some(4.0), "decimals keep the 0.9 rule");
        assert_eq!(default_min(12.5), Some(11.2));
        assert_eq!(min_step(12.5), 1.0);
        // average value with decimals >= 10: whole steps, rounded on the first step
        let mut m = RareModel { rows: vec![FilterRow { min: Some(11.2), value: Some(12.5), enabled: true, ..Default::default() }], ..Default::default() };
        assert_eq!(m.apply(RaiseMin), Action::Redraw);
        assert_eq!(m.rows[0].min, Some(12.0));
    }
}

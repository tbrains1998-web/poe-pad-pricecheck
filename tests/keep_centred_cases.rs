//! keep_centred on realistic PoE tooltip layouts (pure, no OCR). Plate geometry from the Dread Shroud
//! sample: centre 1200.5, width 629 -> box x 886..1515, centred = within 37.7 px, rows 24 px tall ~44 px apart.
use poe_pad_pricecheck::*;

const CX: f32 = 1200.5;
const PW: f32 = 629.0;

fn row(t: &str, x: i32, y: i32, w: i32) -> OcrRow {
    OcrRow { text: t.into(), rect: Rect::new(x, y, w, 24) }
}

/// A row centred on the plate, `w` px wide.
fn mid(t: &str, y: i32, w: i32) -> OcrRow {
    row(t, (CX - w as f32 / 2.0) as i32, y, w)
}

fn texts(rows: Vec<OcrRow>) -> Vec<String> {
    ocr::keep_centred(rows, CX, PW).into_iter().map(|r| r.text).collect()
}

fn tooltip_top() -> Vec<OcrRow> {
    vec![mid("DREAD SHROUD", 160, 200), mid("LACQUERED GARB", 200, 240), mid("ENERGY SHIELD: 73", 255, 218)]
}

#[test]
fn centred_only_tooltip_is_unchanged() {
    let mut rows = tooltip_top();
    rows.extend([
        mid("REQUIRES LEVEL 52, 76 DEX, 76 INT", 300, 330),
        mid("+38 TO INTELLIGENCE", 344, 245),
        mid("+109 TO MAXIMUM LIFE", 388, 250),
        mid("+19% TO COLD RESISTANCE", 432, 290),
    ]);
    let want: Vec<String> = rows.iter().map(|r| r.text.clone()).collect();
    assert_eq!(texts(rows), want);
}

#[test]
fn far_off_label_on_same_line_stays_dropped_and_not_glued() {
    let mut rows = tooltip_top();
    rows.extend([
        mid("+38 TO INTELLIGENCE", 300, 245),
        row("DISCARD", 1700, 300, 110),      // right of the box, same line, sorted after the mod
        row("STASH", 300, 344, 80),          // left of the box, same line, sorted before the mod
        mid("+109 TO MAXIMUM LIFE", 344, 250),
    ]);
    let k = texts(rows);
    assert_eq!(k[3..], ["+38 TO INTELLIGENCE", "+109 TO MAXIMUM LIFE"]);
    assert!(k.iter().all(|t| !t.contains("DISCARD") && !t.contains("STASH")), "{k:?}");
}

#[test]
fn split_line_with_left_label_still_joins() {
    // label left of the box sorts first on the line; the two inside pieces after it must still join
    let mut rows = tooltip_top();
    rows.extend([
        row("STASH", 300, 300, 80),
        row("REQUIRES LEVEL 52, 76", 995, 300, 259),
        row("76 INT", 1320, 300, 78),
        mid("+38 TO INTELLIGENCE", 344, 245),
    ]);
    assert_eq!(texts(rows)[3..], ["REQUIRES LEVEL 52, 76 76 INT", "+38 TO INTELLIGENCE"]);
}

/// A far label whose OCR y sits between the two pieces lands between them in (y, x) order.
#[test]
#[ignore = "known gap: an outside row between two inside pieces of one line blocks the join"]
fn split_line_with_label_sorted_between_pieces() {
    let mut rows = tooltip_top();
    rows.extend([
        row("REQUIRES LEVEL 52, 76", 995, 299, 259),
        row("DISCARD", 1700, 300, 110),
        row("76 INT", 1320, 301, 78),
        mid("+38 TO INTELLIGENCE", 344, 245),
    ]);
    assert_eq!(texts(rows)[3..], ["REQUIRES LEVEL 52, 76 76 INT", "+38 TO INTELLIGENCE"]);
}

#[test]
fn lost_first_word_line_inside_box_keeps_the_box_going() {
    // "REQUIRES" lost -> one off-centre piece, inside the box. Without it the gap 279 -> 344 (65 px) > 60 px stop.
    let mut rows = tooltip_top();
    rows.extend([
        row("LEVEL 52, 76 DEX, 76 INT", 1150, 300, 300),
        mid("REFLECTS 5 PHYSICAL DAMAGE TO MELEE AITACKERS", 344, 560),
        mid("+38 TO INTELLIGENCE", 388, 245),
        mid("+109 TO MAXIMUM LIFE", 432, 250),
    ]);
    assert_eq!(
        texts(rows)[3..],
        ["REFLECTS 5 PHYSICAL DAMAGE TO MELEE AITACKERS", "+38 TO INTELLIGENCE", "+109 TO MAXIMUM LIFE"]
    );
}

#[test]
fn junk_far_below_the_box_stops() {
    let mut rows = tooltip_top();
    rows.extend([
        mid("+29% TO LIGHTNING RESISTANCE", 300, 330),
        mid("CHAOS ORB", 700, 120),               // centred junk, big gap -> stop
        row("SOMETHING", 1000, 744, 150),        // inside-box junk after the stop
        mid("EXALTED ORB", 788, 140),
    ]);
    assert_eq!(texts(rows)[3..], ["+29% TO LIGHTNING RESISTANCE"]);
}

#[test]
fn inside_box_junk_far_below_does_not_restart_the_box() {
    let mut rows = tooltip_top();
    rows.extend([mid("+19% TO COLD RESISTANCE", 300, 290), row("JUNK", 900, 600, 100), mid("LATER", 644, 100)]);
    assert_eq!(texts(rows)[3..], ["+19% TO COLD RESISTANCE"]);
}

#[test]
fn long_centred_mod_as_wide_as_plate() {
    let mut rows = tooltip_top();
    rows.extend([
        row("ADDS 10 TO 20 PHYSICAL DAMAGE TO ATTACKS AND SPELLS PER 10 STR", 886, 300, 629),
        row("A MOD 2 PX WIDER THAN THE PLATE ON EACH SIDE", 884, 344, 633),
        mid("+109 TO MAXIMUM LIFE", 388, 250),
    ]);
    assert_eq!(texts(rows).len(), 6);
}

/// The five Dread Shroud mods against the real trade stat list (samples/api), as mod_matches calls it
/// (body armour -> local = true). The OCR typo "AITACKERS" is a separate question: see the assert.
#[test]
fn dread_shroud_mods_match_trade_stats() {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/samples/api/trade-data-stats.json");
    let i = stats::StatIndex::from_json(&std::fs::read_to_string(path).unwrap()).unwrap();
    for l in ["+38 TO INTELLIGENCE", "+109 TO MAXIMUM LIFE", "+19% TO COLD RESISTANCE", "+29% TO LIGHTNING RESISTANCE", "REFLECTS 5 PHYSICAL DAMAGE TO MELEE ATTACKERS"] {
        assert!(i.match_line(l, "explicit", true).is_some(), "{l}");
    }
    // no fuzzy match: the OCR typo line finds no stat (it is just left out of the search)
    assert!(i.match_line("REFLECTS 5 PHYSICAL DAMAGE TO MELEE AITACKERS", "explicit", true).is_none());
}

/// Whole requirements line lost by OCR (no piece at all): ES bottom 279 -> first mod 344 = 65 px > 2.5 x 24.
#[test]
fn fully_lost_line_does_not_end_the_box() {
    let mut rows = tooltip_top();
    rows.push(mid("+38 TO INTELLIGENCE", 344, 245));
    assert_eq!(texts(rows)[3..], ["+38 TO INTELLIGENCE"]);
}

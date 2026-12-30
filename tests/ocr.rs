//! Checklist 2: OCR of the sample box (owner: foundation; vision builder makes these pass).
//! Runs the real Windows OCR (en-US pack must be installed).
mod common;
use common::*;
use poe_pad_pricecheck::*;

fn mta() {
    // the caller of read_box initialises WinRT (app worker does the same); a repeat call just errors
    let _ = unsafe { windows::Win32::System::WinRT::RoInitialize(windows::Win32::System::WinRT::RO_INIT_MULTITHREADED) };
}

#[test]
fn reads_the_13_rows_of_the_sample() {
    mta();
    let rows = ocr::read_box(&wand_frame(), &wand_box()).expect("read_box failed");
    let got: Vec<String> = rows.iter().map(|r| r.text.clone()).collect();
    assert_lines_eq(&got, &WAND_ROWS, "OCR rows");
}

#[test]
fn row_rects_are_in_frame_coords() {
    mta();
    let rows = ocr::read_box(&wand_frame(), &wand_box()).expect("read_box failed");
    assert!(rows.len() >= 2, "too few rows: {rows:?}");
    let name = &rows[0].rect;
    assert!(name.cy() > 41.0 && name.cy() < 84.0, "name row should sit in the plate, got {name:?}");
    assert!((name.cx() - 475.0).abs() < 25.0, "name row should be centred near x 475, got {name:?}");
    let last = rows.last().unwrap().rect;
    assert!(last.bottom() < 330 && last.cy() > 290.0, "last row ~y 303, got {last:?}");
}

fn r(text: &str, x0: i32, y0: i32, x1: i32, y1: i32) -> OcrRow {
    OcrRow { text: text.into(), rect: Rect::new(x0, y0, x1 - x0, y1 - y0) }
}

#[test]
fn merge_joins_split_requires_line() {
    // Windows OCR returned the Requires row as 3 lines, not in x order
    let rows = vec![
        r("48 STR (GEM), 81 INT", 465, 191, 632, 205),
        r("REQUIRES LEVEL 49", 318, 191, 420, 205),
        r("(GEM),", 425, 192, 460, 205),
    ];
    let m = ocr::merge_rows(rows);
    assert_eq!(m.len(), 1, "{m:?}");
    assert_eq!(norm(&m[0].text), norm("REQUIRES LEVEL 49 (GEM), 48 STR (GEM), 81 INT"));
    assert_eq!((m[0].rect.x, m[0].rect.right()), (318, 632));
}

#[test]
fn merge_keeps_far_apart_text_separate() {
    // "Discard" button text far left on the same y must not be glued onto a mod line
    let rows = vec![r("DISCARD", 111, 283, 160, 297), r("MINIONS DEAL 38% INCREASED DAMAGE", 360, 283, 590, 297)];
    let m = ocr::merge_rows(rows);
    assert_eq!(m.len(), 2, "{m:?}");
}

#[test]
fn merge_sorts_top_to_bottom() {
    let rows = vec![r("B", 450, 120, 500, 134), r("A", 450, 100, 500, 114)];
    let m = ocr::merge_rows(rows);
    assert_eq!(m.iter().map(|r| r.text.as_str()).collect::<Vec<_>>(), ["A", "B"]);
}

#[test]
fn keep_centred_drops_side_text_and_stops_at_gap() {
    let rows = vec![
        r("WAND", 455, 93, 495, 107),
        r("SOI..", 160, 110, 200, 124), // background text left of the box
        r("QUALITY: +5%", 430, 111, 520, 125),
        r("GAIN 7 MANA PER ENEMY KILLED", 380, 260, 570, 274), // > 2.5 row heights below -> stop
        r("MINIONS DEAL 38% INCREASED DAMAGE", 360, 278, 590, 292),
    ];
    let k = ocr::keep_centred(rows, 475.0, 377.0);
    let t: Vec<&str> = k.iter().map(|r| r.text.as_str()).collect();
    assert_eq!(t, ["WAND", "QUALITY: +5%"]);
}

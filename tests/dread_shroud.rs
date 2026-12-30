//! Rare body armour from the user's screen (samples/inventory-rare-dread-shroud.png, 1:1 crop of a 2560x1440 game).
//! Bug: only 5 OCR rows came back and the rare window said "no mods matched a trade stat".
mod common;
use common::*;
use poe_pad_pricecheck::*;

fn shroud_frame() -> Frame {
    let crop = frame_from(load_rgba("inventory-rare-dread-shroud.png"));
    let mut f = Frame::from_rgba(2560, 1440, vec![0; 2560 * 1440 * 4]);
    // plate was at (885, 97) in the live capture, (70, 50) in the crop
    paste(&mut f, &crop, 815, 47);
    f
}

#[test]
fn dread_shroud_rows() {
    let _ = unsafe { windows::Win32::System::WinRT::RoInitialize(windows::Win32::System::WinRT::RO_INIT_MULTITHREADED) };
    let f = shroud_frame();
    let b = detect::find_item_box(&f).expect("no item box");
    let rows = ocr::read_box(&f, &b).expect("read_box");
    for r in &rows {
        eprintln!("{:?}", r);
    }
    let p = parse::parse_rows(&rows, &b, b.rarity_hint);
    assert_eq!(p.explicits.len(), 5, "explicits: {p:?}");
    assert!(p.explicits.iter().any(|t| norm(t) == "+109tomaximumlife"), "{p:?}");
    assert_eq!(p.requirements.len(), 1, "the split requires line is joined, not taken as a mod: {p:?}");
}

/// The same split line with no OCR: two off-centre pieces inside the box must not end the box.
#[test]
fn split_line_does_not_stop_the_box() {
    let row = |t: &str, x: i32, y: i32, w: i32| OcrRow { text: t.into(), rect: Rect::new(x, y, w, 24) };
    let rows = vec![
        row("ENERGY SHIELD: 73", 1087, 255, 218),
        row("REQUIRES LEVEL 52, 76", 995, 300, 259),
        row("76 INT", 1320, 300, 78),
        row("+38 TO INTELLIGENCE", 1073, 344, 245),
    ];
    let kept: Vec<String> = ocr::keep_centred(rows, 1200.5, 629.0).into_iter().map(|r| r.text).collect();
    assert_eq!(kept, ["ENERGY SHIELD: 73", "REQUIRES LEVEL 52, 76 76 INT", "+38 TO INTELLIGENCE"]);
}

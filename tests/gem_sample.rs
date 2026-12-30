//! Gem tooltip on a real screen (samples/inventory-gem-bone-offering.jpg, 1456x819 like the wand sample).
//! Bug: holding B on a gem gave "No item box found" (teal header text failed the plate text check).
mod common;
use common::*;
use poe_pad_pricecheck::*;

/// Plate border to border, measured on the sample: x 73..681, y 160..185.
const GEM_PLATE: (i32, i32, i32, i32) = (73, 160, 681, 185);

fn gem_frame() -> Frame {
    frame_from(load_rgba("inventory-gem-bone-offering.jpg"))
}

fn scaled(w: u32, h: u32) -> Frame {
    let img = load_rgba("inventory-gem-bone-offering.jpg");
    frame_from(image::imageops::resize(&img, w, h, image::imageops::FilterType::Lanczos3))
}

fn mta() {
    let _ = unsafe { windows::Win32::System::WinRT::RoInitialize(windows::Win32::System::WinRT::RO_INIT_MULTITHREADED) };
}

fn check_plate(b: &ItemBox, k: f64, tol: f64) {
    let (x0, y0, x1, y1) = GEM_PLATE;
    for (got, want, what) in [(b.plate.x, x0, "left"), (b.plate.y, y0, "top"), (b.plate.right(), x1, "right"), (b.plate.bottom(), y1, "bottom")] {
        let want = want as f64 * k;
        assert!((got as f64 - want).abs() <= tol * k, "{what}: got {got}, want {want:.0} ({b:?})");
    }
}

#[test]
fn gem_plate_found_with_gem_hint() {
    let b = detect::find_item_box(&gem_frame()).expect("no item box found on the gem sample");
    check_plate(&b, 1.0, 10.0);
    assert_eq!(b.rarity_hint, Rarity::Gem, "{b:?}");
    assert!(b.body.bottom() >= 495, "body must reach the usage line (~y 492): {b:?}");
}

#[test]
fn gem_plate_found_at_1440p() {
    let f = scaled(2560, 1440);
    let b = detect::find_item_box(&f).expect("gem plate not found on the 2560x1440 upscale");
    check_plate(&b, 1440.0 / 819.0, 10.0);
    assert_eq!(b.rarity_hint, Rarity::Gem);
}

#[test]
fn gem_plate_found_at_4k() {
    let f = scaled(3840, 2160);
    let b = detect::find_item_box(&f).expect("gem plate not found on the 4K upscale");
    check_plate(&b, 2160.0 / 819.0, 12.0);
}

/// The relative text threshold first made the 1440p wand plate shrink to its 2nd header line (a bright fleck
/// in the plate texture made the full plate look lopsided), so OCR lost "MORBID WEAVER".
#[test]
fn wand_full_two_line_plate_and_name_at_1440p() {
    mta();
    let img = load_rgba("inventory-rare-wand.jpg");
    let f = frame_from(image::imageops::resize(&img, 2560, 1440, image::imageops::FilterType::Lanczos3));
    let b = detect::find_item_box(&f).expect("wand plate at 1440p");
    let k = 1440.0 / 819.0;
    assert!((b.plate.y as f64 - 41.0 * k).abs() <= 5.0 && (b.plate.bottom() as f64 - 84.0 * k).abs() <= 5.0, "{b:?}");
    let rows = ocr::read_box(&f, &b).expect("read_box");
    assert_eq!(rows.first().map(|r| norm(&r.text)), Some(norm("MORBID WEAVER")), "{rows:?}");
}

/// Plate edges of both real samples (and the 1-line wand) over many game heights.
/// cargo test --release --test gem_sample -- --ignored --nocapture
#[test]
#[ignore]
fn sweep_game_heights() {
    let gem = load_rgba("inventory-gem-bone-offering.jpg");
    let wand = load_rgba("inventory-rare-wand.jpg");
    // one-line wand: cut the 2nd header line (rows 55..72) like detect.rs's unit tests
    let mut one = wand.clone();
    for y in 55..wand.height() - 17 {
        for x in 0..wand.width() {
            one.put_pixel(x, y, *wand.get_pixel(x, y + 17));
        }
    }
    let cases = [(&gem, (73, 160, 681, 185)), (&wand, (286, 41, 663, 84)), (&one, (286, 41, 663, 67))];
    let mut bad = vec![];
    for gh in (560u32..=2200).step_by(20) {
        let s = gh as f64 / 819.0;
        for (i, (img, (x0, y0, x1, y1))) in cases.iter().enumerate() {
            let f = frame_from(image::imageops::resize(*img, gh * 1456 / 819, gh, image::imageops::FilterType::Lanczos3));
            let ok = detect::find_item_box(&f).is_some_and(|b| {
                let p = b.plate;
                [(p.x, *x0), (p.right(), *x1), (p.y, *y0), (p.bottom(), *y1)].iter().all(|&(g, w)| (g as f64 / s - w as f64).abs() <= 4.0)
            });
            if !ok {
                bad.push((gh, i));
            }
        }
    }
    assert!(bad.is_empty(), "(height, case 0 gem / 1 wand / 2 one-line wand): {bad:?}");
}

fn read_and_parse(f: &Frame) -> (Vec<OcrRow>, ParsedItem) {
    mta();
    let b = detect::find_item_box(f).expect("no item box");
    let rows = ocr::read_box(f, &b).expect("read_box failed");
    let p = parse::parse_rows(&rows, &b, b.rarity_hint);
    (rows, p)
}

fn check_gem(rows: &[OcrRow], p: &ParsedItem) {
    let texts: Vec<String> = rows.iter().map(|r| norm(&r.text)).collect();
    assert_eq!(texts.first().map(String::as_str), Some("boneoffering"), "header row: {texts:?}");
    assert!(texts.iter().any(|t| t == "level:1"), "LEVEL: 1 row: {texts:?}");
    assert_eq!(p.rarity, Rarity::Gem, "{p:?}");
    assert_eq!(norm(&p.name), "boneoffering", "{p:?}");
    assert_eq!(p.header.len(), 1, "{p:?}");
    assert_eq!(p.gem_level, Some(1), "{p:?}");
    assert_eq!(p.quality, None, "{p:?}");
    let not_usage = |v: &[String]| v.iter().all(|t| !norm(t).starts_with("placeinto"));
    assert!(not_usage(&p.explicits) && not_usage(&p.implicits), "usage text taken as a mod: {p:?}");
}

/// The gem sample's box with OCR-like rows: header in the plate, body rows every 18 px, no separators found.
fn gem_screen(body: &[&str]) -> (Vec<OcrRow>, ItemBox) {
    let (x0, y0, x1, y1) = GEM_PLATE;
    let mut rows = vec![row_at("BONE OFFERING", 377, 172)];
    rows.extend(body.iter().enumerate().map(|(i, t)| row_at(t, 377, 200 + 18 * i as i32)));
    let b = ItemBox { plate: Rect::new(x0, y0, x1 - x0, y1 - y0), body: Rect::new(55, y1, 644, 340), rarity_hint: Rarity::Gem, separators_y: vec![] };
    (rows, b)
}

const GEM_TAIL: [&str; 8] = [
    "CONSUMES A CORPSE, GRANTING ALL OF YOUR MINIONS THE POWER TO BLOCK BOTH",
    "ATTACKS AND SPELLS. THE SKILL CONSUMES OTHER NEARBY CORPSES, INCREASING THE",
    "DURATION FOR EACH CORPSE CONSUMED.",
    "BASE DURATION IS 5.00 SECONDS",
    "GRANTS MINIONS +25% CHANCE TO BLOCK ATTACK DAMAGE",
    "1/15,249",
    "PLACE INTO AN ITEM SOCKET TO GAIN THIS SKILL. IT CAN BE REMOVED AT ANY TIME.",
    "SHIFT CLICK TO UNSOCKET GEMS.",
];

#[test]
fn gem_parse_level_quality_and_tail_rows() {
    let mut body = vec!["MINION, SPELL, DURATION", "LEVEL: 20 (MAX)", "COST: 16 MANA", "CAST TIME: 1.00 SEC", "QUALITY: +23%", "REQUIRES LEVEL 70, 155 INT"];
    body.extend(GEM_TAIL);
    let (rows, b) = gem_screen(&body);
    let p = parse::parse_rows(&rows, &b, Rarity::Gem);
    assert_eq!((p.rarity, p.name.as_str(), p.gem_level, p.quality), (Rarity::Gem, "BONE OFFERING", Some(20), Some(23)), "{p:?}");
    assert!(p.explicits.is_empty() && p.implicits.is_empty() && p.flavour.is_empty(), "{p:?}");
    assert_eq!(p.requirements, vec!["REQUIRES LEVEL 70, 155 INT"]);
    assert_eq!(p.item_level, None, "the experience row is not an item level");
}

#[test]
fn gem_row_without_value_still_a_gem() {
    // OCR dropped the lone "1": still a gem (level unknown) even with no colour hint
    let mut body = vec!["MINION, SPELL, DURATION", "LEVEL:", "COST: 16 MANA", "REQUIRES LEVEL 12, 33 INT"];
    body.extend(GEM_TAIL);
    let (rows, b) = gem_screen(&body);
    for hint in [Rarity::Unknown, Rarity::Normal, Rarity::Gem] {
        let p = parse::parse_rows(&rows, &b, hint);
        assert_eq!((p.rarity, p.gem_level, p.quality), (Rarity::Gem, None, None), "hint {hint:?}: {p:?}");
    }
}

#[test]
fn gem_ocr_and_parse_on_sample() {
    let (rows, p) = read_and_parse(&gem_frame());
    check_gem(&rows, &p);
}

#[test]
fn gem_ocr_and_parse_at_1440p() {
    let (rows, p) = read_and_parse(&scaled(2560, 1440));
    check_gem(&rows, &p);
}

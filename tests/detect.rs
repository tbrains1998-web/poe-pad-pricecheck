//! Checklist 1: find the item box (owner: foundation; vision builder makes these pass).
mod common;
use common::*;
use poe_pad_pricecheck::*;

fn near(got: i32, want: i32, tol: i32, what: &str) {
    assert!((got - want).abs() <= tol, "{what}: got {got}, want {want} +-{tol}");
}

fn check_plate(b: &ItemBox, x0: i32, y0: i32, x1: i32, y1: i32, tol: i32) {
    near(b.plate.x, x0, tol, "plate left");
    near(b.plate.right(), x1, tol, "plate right");
    near(b.plate.y, y0, tol, "plate top");
    near(b.plate.bottom(), y1, tol, "plate bottom");
}

#[test]
fn plate_found_on_sample() {
    let b = detect::find_item_box(&wand_frame()).expect("no item box found on the sample");
    check_plate(&b, 286, 41, 663, 84, 10);
}

#[test]
fn body_and_separators_on_sample() {
    let b = detect::find_item_box(&wand_frame()).expect("no item box found on the sample");
    assert!((80..=95).contains(&b.body.y), "body top {}", b.body.y);
    assert!(b.body.bottom() >= 310, "body must reach the last mod row (~y 310), bottom {}", b.body.bottom());
    assert!(b.body.x <= 290 && b.body.right() >= 660, "body x range {:?}", b.body);
    assert_eq!(b.separators_y.len(), 3, "separators {:?} (want ~{:?})", b.separators_y, WAND_SEPARATORS);
    for (got, want) in b.separators_y.iter().zip(WAND_SEPARATORS) {
        near(*got, want, 4, "separator y");
    }
}

#[test]
fn rarity_hint_rare_on_sample() {
    let f = wand_frame();
    assert_eq!(detect::rarity_from_header(&f, &WAND_PLATE), Rarity::Rare);
    let b = detect::find_item_box(&f).expect("no item box");
    assert_eq!(b.rarity_hint, Rarity::Rare);
}

#[test]
fn rarity_hint_swapped_colours_is_gem() {
    // R<->B swap of the yellow rare text (192,190,92) -> (92,190,192): recon's ratio rules say gem
    let mut f = wand_frame();
    for y in 41..84u32 {
        for x in 286..663u32 {
            let i = ((y * f.width + x) * 4) as usize;
            f.bgra.swap(i, i + 2);
        }
    }
    assert_eq!(detect::rarity_from_header(&f, &WAND_PLATE), Rarity::Gem);
}

#[test]
fn plate_found_when_box_moved_over_game_world() {
    // like recon pipeline_test.py: fill the old spot with game world, paste the box at (900,300)
    let src = wand_frame();
    let patch = src.crop(&Rect::new(285, 40, 381, 279));
    let filler = src.crop(&Rect::new(700, 420, 381, 279));
    let mut f = src.clone();
    paste(&mut f, &filler, 285, 40);
    paste(&mut f, &patch, 900, 300);
    let b = detect::find_item_box(&f).expect("moved box not found");
    check_plate(&b, 901, 301, 1278, 344, 10);
}

#[test]
fn plate_scales_with_resolution_4k() {
    let img = load_rgba("inventory-rare-wand.jpg");
    let big = image::imageops::resize(&img, 3840, 2160, image::imageops::FilterType::Lanczos3);
    let b = detect::find_item_box(&frame_from(big)).expect("plate not found on 4K upscale");
    let k = 3840.0 / 1456.0;
    let s = |v: i32| (v as f64 * k).round() as i32;
    check_plate(&b, s(286), s(41), s(663), s(84), s(12));
}

#[test]
fn no_box_on_empty_frames() {
    let black = Frame { width: 1456, height: 819, bgra: vec![0; 1456 * 819 * 4], screen_x: 0, screen_y: 0 };
    assert!(detect::find_item_box(&black).is_none());
    assert!(detect::find_item_box(&Frame::default()).is_none(), "0x0 frame must give None, not panic");
}

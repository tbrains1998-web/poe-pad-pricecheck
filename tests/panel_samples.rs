//! B66: detect::panel_open on the user's real screenshots (samples/user-shots, controller UI, 2000x1125).
//! TRUE only for the Inventory tab (inventory grid on screen AND the lit tab bar on top); FALSE for the stash view
//! (no tab bar; L2/R2 flip stash tabs there), the Passives tab (R2 = zoom), town, NPC dialog, trade market and a
//! fight video. samples/user-shots is git-ignored (private): every test here skips with a note when a file is missing.
mod common;
use common::*;
use poe_pad_pricecheck::*;

const SHOTS: [(&str, bool); 7] = [
    ("inventory-tab.png", true),
    ("stash-open-tooltip.png", false),
    ("passives-tab.png", false),
    ("town-no-panel.png", false),
    ("npc-dialog-kirac.png", false),
    ("trade-market-timeless.png", false),
    ("fight-effects-video.png", false),
];

/// The user shot, or None (and a note) when it is not in this checkout.
fn shot(name: &str) -> Option<image::RgbaImage> {
    let rel = format!("user-shots/{name}");
    if !samples().join(&rel).exists() {
        println!("note: samples/{rel} missing (git-ignored), skipped");
        return None;
    }
    Some(load_rgba(&rel))
}

fn resized(img: &image::RgbaImage, h: u32) -> Frame {
    let w = (img.width() as u64 * h as u64 / img.height() as u64) as u32;
    frame_from(image::imageops::resize(img, w, h, image::imageops::FilterType::Triangle))
}

/// Paint a dark item-tooltip-like box (lum ~10, light border) over (x, y, w, h) given at 2000x1125.
fn tooltip(f: &mut Frame, x: u32, y: u32, w: u32, h: u32) {
    let s = f.height as f32 / 1125.0;
    let (x0, y0, x1, y1) = ((x as f32 * s) as u32, (y as f32 * s) as u32, ((x + w) as f32 * s) as u32, ((y + h) as f32 * s) as u32);
    for yy in y0..y1.min(f.height) {
        for xx in x0..x1.min(f.width) {
            let edge = yy < y0 + 2 || yy + 2 >= y1 || xx < x0 + 2 || xx + 2 >= x1;
            let v = if edge { 120 } else { 10 };
            let i = ((yy * f.width + xx) * 4) as usize;
            f.bgra[i..i + 3].fill(v);
        }
    }
}

/// Inventory grid of inventory-tab.png (2000x1125): vertical line i at GX + i * GP, horizontal line j at GY + j * GP.
const GX: f32 = 213.6;
const GY: f32 = 693.7;
const GP: f32 = 58.38;
/// Real 1x1 items in that shot (column, row), and its 1x3 sceptre / 1x2 flask (top cell, all at column 10 / 11).
const ITEMS: [(u32, u32); 13] = [(0, 0), (0, 1), (0, 2), (0, 3), (0, 4), (1, 4), (2, 4), (3, 4), (4, 4), (10, 3), (11, 2), (11, 3), (11, 4)];
const SCEPTRE: (u32, u32) = (10, 0);
const FLASK: (u32, u32) = (11, 0);

/// Copy the w x h cell block at `from` of `src` onto `to` of `dst`: the inside only, 2 px clear of the grid lines
/// (a column-0 item's left line is the panel's outer border, not a normal line), so `dst` keeps its own lines.
fn copy_cells(src: &image::RgbaImage, dst: &mut image::RgbaImage, from: (u32, u32), to: (u32, u32), w: u32, h: u32) {
    let at = |c: u32, o: f32| (o + c as f32 * GP).round() as u32 + 2;
    let (sx, sy, dx, dy) = (at(from.0, GX), at(from.1, GY), at(to.0, GX), at(to.1, GY));
    let (cw, ch) = (at(from.0 + w, GX) - 3 - sx, at(from.1 + h, GY) - 3 - sy);
    image::imageops::replace(dst, &*image::imageops::crop_imm(src, sx, sy, cw, ch), dx as i64, dy as i64);
}

/// B68: inventory-tab.png with real item cells copied into empty cells until `pct`% of the 60 cells hold an item
/// (the shot itself is 18/60 full). From 50% on, extra sceptres and flasks hide the lines inside them, like real gear.
fn filled(img: &image::RgbaImage, pct: u32) -> image::RgbaImage {
    let mut out = img.clone();
    let mut used = [[false; 5]; 12];
    for &(c, r) in &ITEMS {
        used[c as usize][r as usize] = true;
    }
    for r in 0..3 {
        used[10][r] = true;
    }
    used[11][0] = true;
    used[11][1] = true;
    let mut n = 18;
    let want = (60 * pct).div_ceil(100);
    let put = |out: &mut image::RgbaImage, used: &mut [[bool; 5]; 12], n: &mut u32, from: (u32, u32), c: u32, r: u32, h: u32| {
        if *n >= want || (r..r + h).any(|rr| rr >= 5 || used[c as usize][rr as usize]) {
            return;
        }
        copy_cells(img, out, from, (c, r), 1, h);
        (r..r + h).for_each(|rr| used[c as usize][rr as usize] = true);
        *n += h;
    };
    if pct >= 50 {
        for c in [2, 6] {
            put(&mut out, &mut used, &mut n, SCEPTRE, c, 0, 3);
            put(&mut out, &mut used, &mut n, FLASK, c + 1, 1, 2);
        }
    }
    // fixed scatter order (step 7 is coprime with 60), so each level fills cells all over the grid
    for i in 0..60u32 {
        let cell = i * 7 % 60;
        put(&mut out, &mut used, &mut n, ITEMS[(i % 13) as usize], cell % 12, cell / 12, 1);
    }
    assert!(n >= want, "filled only {n} of {want} cells");
    out
}

#[test]
fn inventory_tab_found_with_a_filled_inventory() {
    let Some(img) = shot("inventory-tab.png") else { return };
    let mut bad = Vec::new();
    for pct in [25, 50, 75, 100] {
        let full = filled(&img, pct);
        for h in [720, 1125, 1440, 2160] {
            // no tooltip; item tooltips over the lower rows (the controller UI shows them next to the item)
            for (what, tip) in [("no tooltip", None), ("tooltip over the lower-left rows", Some((200, 800, 430, 200))), ("tooltip over the two bottom rows", Some((200, 862, 720, 140)))] {
                let mut f = resized(&full, h);
                if let Some((x, y, w, th)) = tip {
                    tooltip(&mut f, x, y, w, th);
                }
                if !detect::panel_open(&f) {
                    bad.push(format!("{pct}% full, {what}, height {h}"));
                }
            }
        }
    }
    assert!(bad.is_empty(), "Inventory tab not found: {bad:#?}");
}

/// B68: a full inventory of only big items (a 1x3 sceptre over a 1x2 flask in every column): no line inside an item.
#[test]
fn inventory_tab_found_with_only_big_items() {
    let Some(img) = shot("inventory-tab.png") else { return };
    let mut full = img.clone();
    for c in 0..12 {
        copy_cells(&img, &mut full, SCEPTRE, (c, 0), 1, 3);
        copy_cells(&img, &mut full, FLASK, (c, 3), 1, 2);
    }
    for h in [720, 1125, 1440, 2160] {
        assert!(detect::panel_open(&resized(&full, h)), "big items, height {h}");
    }
}

#[test]
fn user_shots_at_their_own_size() {
    for (name, want) in SHOTS {
        let Some(img) = shot(name) else { continue };
        assert_eq!(detect::panel_open(&frame_from(img)), want, "{name}");
    }
}

#[test]
fn user_shots_at_720p_1440p_2160p() {
    for (name, want) in SHOTS {
        let Some(img) = shot(name) else { continue };
        for h in [720, 1440, 2160] {
            assert_eq!(detect::panel_open(&resized(&img, h)), want, "{name} at height {h}");
        }
    }
}

#[test]
fn inventory_tab_with_a_tooltip_over_part_of_the_grid() {
    let Some(img) = shot("inventory-tab.png") else { return };
    for h in [720, 1125, 2160] {
        // over the left column (like the stash shot's tooltip) and over the left half of the top two rows
        let mut f = resized(&img, h);
        tooltip(&mut f, 100, 540, 330, 330);
        assert!(detect::panel_open(&f), "tooltip over the left column, height {h}");
        let mut f = resized(&img, h);
        tooltip(&mut f, 214, 600, 360, 220);
        assert!(detect::panel_open(&f), "tooltip over the top-left rows, height {h}");
    }
}

#[test]
fn inventory_tab_centred_on_a_21_9_screen() {
    // shortcut: assumes PoE centres its 16:9 UI on wider screens (not seen in a real ultrawide shot yet)
    let Some(img) = shot("inventory-tab.png") else { return };
    let mut wide = Frame::from_rgba(2625, 1125, vec![0; 2625 * 1125 * 4]);
    paste(&mut wide, &frame_from(img), 312, 0);
    assert!(detect::panel_open(&wide), "inventory tab, 21:9 with black side bars");
}

#[test]
fn old_samples_still_right() {
    assert!(detect::panel_open(&wand_frame()), "inventory-rare-wand.jpg (tooltip over the equipment)");
    assert!(detect::panel_open(&frame_from(load_rgba("inventory-gem-bone-offering.jpg"))), "inventory-gem-bone-offering.jpg (tooltip down to the grid)");
    assert!(!detect::panel_open(&frame_from(load_rgba("inventory-rare-dread-shroud.png"))), "dread-shroud crop");
    for h in [720, 1440, 2160] {
        assert!(detect::panel_open(&resized(&load_rgba("inventory-rare-wand.jpg"), h)), "wand at height {h}");
        assert!(detect::panel_open(&resized(&load_rgba("inventory-gem-bone-offering.jpg"), h)), "gem at height {h}");
    }
}

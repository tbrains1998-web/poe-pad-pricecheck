//! R3 final check: an open menu must stay open while a tooltip above a bottom-row item hides grid rows 0-3,
//! and still close on the Passives tab and the stash. Uses the git-ignored user shots; skips when missing.
mod common;
use common::*;
use poe_pad_pricecheck::*;

fn shot(name: &str) -> Option<image::RgbaImage> {
    let p = samples().join("user-shots").join(name);
    if !p.exists() {
        eprintln!("note: {name} missing (git-ignored), skipped");
        return None;
    }
    Some(image::open(p).unwrap().to_rgba8())
}

#[test]
fn open_menu_survives_a_tooltip_over_rows_0_to_3() {
    let Some(mut img) = shot("inventory-tab.png") else { return };
    // 2000x1125: k = 1125/819; grid x 213..914, row 4 line at y ~927; dark tooltip box ending 3 px above it
    for y in 560..924 {
        for x in 150..980 {
            img.put_pixel(x, y, image::Rgba([8, 8, 10, 255]));
        }
    }
    for h in [720u32, 1125, 1440, 2160] {
        let f = frame_from(image::imageops::resize(&img, h * 16 / 9, h, image::imageops::FilterType::Triangle));
        assert!(detect::panel_still_open(&f), "keep-open failed at {h}");
    }
}

#[test]
fn keep_open_still_closes_on_passives_and_stash() {
    for name in ["passives-tab.png", "stash-open-tooltip.png", "town-no-panel.png", "fight-effects-video.png"] {
        let Some(img) = shot(name) else { continue };
        for h in [720u32, 1125, 2160] {
            let f = frame_from(image::imageops::resize(&img, h * img.width() / img.height(), h, image::imageops::FilterType::Triangle));
            assert!(!detect::panel_still_open(&f), "{name} kept open at {h}");
        }
    }
}

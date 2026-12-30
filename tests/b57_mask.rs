//! B57: our own windows (rare window, quick popup) look like an item box to find_item_box. The app blacks out the
//! screen rects of its visible windows before detect (detect::mask_screen_rects). These tests use the real window
//! pictures from recon/v2-shots (git-ignored: they show the desktop behind the window) and skip when those are missing.
mod common;
use common::*;
use poe_pad_pricecheck::*;
use std::path::PathBuf;

fn shot(name: &str) -> Frame {
    let p = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("recon").join("v2-shots").join(name);
    frame_from(image::open(&p).unwrap_or_else(|e| panic!("{name}: {e}")).to_rgba8())
}

fn shots_missing() -> bool {
    let missing = !PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("recon").join("v2-shots").exists();
    if missing {
        eprintln!("note: recon/v2-shots missing (git-ignored), skipped");
    }
    missing
}

/// Dark game-like frame (slight noise), placed on the screen at (sx, sy) like a client-cropped capture.
fn dark(w: u32, h: u32, sx: i32, sy: i32) -> Frame {
    let mut rgba = vec![0u8; (w * h * 4) as usize];
    for (i, p) in rgba.chunks_exact_mut(4).enumerate() {
        let v = ((i * 7919) % 61) as u8;
        p.copy_from_slice(&[18 + v, 20 + v, 24 + v, 255]);
    }
    let mut f = Frame::from_rgba(w, h, rgba);
    (f.screen_x, f.screen_y) = (sx, sy);
    f
}

/// Our window pasted at frame (x, y); returns its SCREEN rect (what the app gets from GetWindowRect).
fn put(f: &mut Frame, win: &Frame, x: i32, y: i32) -> Rect {
    paste(f, win, x, y);
    Rect::new(f.screen_x + x, f.screen_y + y, win.width as i32, win.height as i32)
}

#[test]
fn own_window_is_found_without_mask_and_not_with_it() {
    if shots_missing() {
        return;
    }
    // second monitor left of the main one (negative screen x), and a plain one at 0,0
    for (w, h, sx, sy) in [(2560u32, 1440u32, -2560, 0), (3840, 2160, 0, 0)] {
        for name in ["rare-view.png", "rare-view-controls.png", "quick-unique.png"] {
            let win = shot(name);
            let mut f = dark(w, h, sx, sy);
            let r = put(&mut f, &win, w as i32 / 2, 40);
            let unmasked = detect::find_item_box(&f);
            detect::mask_screen_rects(&mut f, &[r]);
            let masked = detect::find_item_box(&f);
            assert!(masked.is_none(), "{name} at {w}x{h}: masked frame still gives a box {masked:?}");
            // the rare window is a false box in every case (re-review: 25/25); the quick popup is checked masked only
            // B71: at 4K our window's ends no longer look like lit ornaments, so only 1440p proves the mask is needed
            if name.starts_with("rare") && h == 1440 {
                assert!(unmasked.is_some(), "{name} at {w}x{h}: expected the unmasked window to be (wrongly) found");
            }
        }
    }
}

#[test]
fn real_item_box_still_found_with_our_window_beside_it() {
    if shots_missing() {
        return;
    }
    for (w, h) in [(2560u32, 1440u32), (3840, 2160)] {
        let big = image::imageops::resize(&load_rgba("inventory-rare-wand.jpg"), w, h, image::imageops::FilterType::Triangle);
        let mut f = frame_from(big);
        (f.screen_x, f.screen_y) = (-(w as i32), 0);
        let k = w as f32 / 1456.0;
        // the rare window right of the plate, the way popup placement puts it (never over the plate)
        let wx = ((WAND_PLATE.right() as f32 + 40.0) * k) as i32;
        let r = put(&mut f, &shot("rare-view.png"), wx, (WAND_PLATE.y as f32 * k) as i32);
        detect::mask_screen_rects(&mut f, &[r]);
        let b = detect::find_item_box(&f).unwrap_or_else(|| panic!("{w}x{h}: real plate lost after the mask"));
        let p = b.plate;
        for (got, want, what) in [(p.x, WAND_PLATE.x, "left"), (p.right(), WAND_PLATE.right(), "right"), (p.y, WAND_PLATE.y, "top")] {
            assert!((got as f32 - want as f32 * k).abs() <= 6.0 * k, "{w}x{h} {what}: {got} want {} ({p:?})", want as f32 * k);
        }
    }
}

#[test]
fn mask_is_clamped_and_uses_screen_offset() {
    let mut f = dark(100, 50, -200, 30);
    // rect half off the frame on the left and top, plus one fully outside and one empty
    detect::mask_screen_rects(&mut f, &[Rect::new(-220, 20, 40, 20), Rect::new(5000, 5000, 10, 10), Rect::new(-150, 40, 0, 0), Rect::new(-1000, -1000, -5, 3)]);
    for y in 0..50u32 {
        for x in 0..100u32 {
            let black = f.rgb(x, y) == [0, 0, 0];
            assert_eq!(black, x < 20 && y < 10, "pixel ({x}, {y})");
        }
    }
    // a short buffer is left alone (no panic)
    let mut bad = Frame { width: 100, height: 100, bgra: vec![9; 10], screen_x: 0, screen_y: 0 };
    detect::mask_screen_rects(&mut bad, &[Rect::new(0, 0, 50, 50)]);
    assert_eq!(bad.bgra, vec![9; 10]);
}

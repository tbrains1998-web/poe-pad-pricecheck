//! OCR of the item box with Windows.Media.Ocr (en-US) (owner: vision builder).
//! Crop: plate x +-3% of plate width, from plate top - 2 to body bottom. Upscale by
//! s = max(1, 2.944 * 819 / frame_height) with Lanczos3, grayscale (copied into B,G,R), recognise.
//! Map word rects back to FRAME coords (divide by s, add crop offset), then merge_rows + keep_centred.
//! A kept row that ends in ':' lost its value: it is re-read on its own (reread_value).
//! Needs RoInitialize(MTA) on the calling thread (app worker does it; tests: call it yourself, it is
//! fine to call again). If the en-US OCR pack is missing return AppError::Ocr with a clear message.

use crate::types::{AppError, Frame, ItemBox, OcrRow, Rect, Result};
use std::cell::RefCell;
use windows::core::HSTRING;
use windows::Globalization::Language;
use windows::Graphics::Imaging::{BitmapPixelFormat, SoftwareBitmap};
use windows::Media::Ocr::OcrEngine;
use windows::Storage::Streams::DataWriter;

thread_local! {
    /// Created on first use per thread (the app has one worker thread), then reused.
    static ENGINE: RefCell<Option<OcrEngine>> = const { RefCell::new(None) };
}

const LEVEL_LO: i32 = 34;
const LEVEL_HI: i32 = 240;

fn ocr_err(e: windows::core::Error) -> AppError {
    AppError::Ocr(format!("Windows OCR: {e}"))
}

fn engine() -> Result<OcrEngine> {
    ENGINE.with(|cell| {
        if let Some(e) = cell.borrow().as_ref() {
            return Ok(e.clone());
        }
        let missing = || {
            AppError::Ocr(
                "the English (United States) OCR language is not installed: Windows Settings > Time & language > \
                 Language & region > add English (United States)"
                    .into(),
            )
        };
        let lang = Language::CreateLanguage(&HSTRING::from("en-US")).map_err(ocr_err)?;
        if !OcrEngine::IsLanguageSupported(&lang).map_err(ocr_err)? {
            return Err(missing());
        }
        let e = OcrEngine::TryCreateFromLanguage(&lang).map_err(|_| missing())?;
        *cell.borrow_mut() = Some(e.clone());
        Ok(e)
    })
}

/// OCR the box; returns the kept rows, top to bottom, rects in frame coords.
pub fn read_box(frame: &Frame, item_box: &ItemBox) -> Result<Vec<OcrRow>> {
    let plate = item_box.plate;
    if plate.w <= 0 || plate.h <= 0 || frame.width == 0 || frame.height == 0 {
        return Ok(Vec::new());
    }
    let pad = (plate.w as f32 * 0.03).round() as i32;
    let top = plate.y - 2;
    let bottom = item_box.body.bottom().max(plate.bottom());
    // UI text size follows the game client height (frame = client), not the plate width: a wide gem plate
    // (608 px vs the wand's 377 at 819 high) got only 1.8x. 2.944 = 1110 / 377 keeps the wand's tuned scale.
    let s = 2.944 * 819.0 / frame.height as f32;
    let rows = recognise(frame, &Rect::new(plate.x - pad, top, plate.w + 2 * pad, bottom - top), s, false)?;
    let mut rows = keep_centred(merge_rows(rows), plate.cx(), plate.w as f32);
    for r in &mut rows {
        if let Some(t) = reread_value(frame, r, s) {
            r.text = t;
        }
    }
    Ok(rows)
}

/// Windows OCR drops a lone narrow value now and then ("LEVEL: 1" -> "LEVEL:", at any scale on the gem sample).
/// For a row that ends in ':' re-read just that line, widened to the right, at a few scales, plain and bold
/// (no single setting works at every game height); return the first text that starts with the same label and has
/// a digit. None = keep the row as it is. Costs nothing on rows that already have their value.
fn reread_value(frame: &Frame, row: &OcrRow, s: f32) -> Option<String> {
    let label = row.text.trim_end();
    if !label.ends_with(':') || row.rect.h <= 0 {
        return None;
    }
    let lk: String = label.chars().filter(|c| !c.is_whitespace()).collect();
    let h = row.rect.h;
    let rect = Rect::new(row.rect.x - h, row.rect.y - h / 2, row.rect.w + 7 * h, 2 * h);
    [(1.5, true), (1.5, false), (2.0, true), (2.0, false), (1.0, true), (1.25, false)].iter().find_map(|&(f, bold)| {
        let got = merge_rows(recognise(frame, &rect, s * f, bold).ok()?);
        got.into_iter().map(|r| r.text).find(|t| {
            let k: String = t.chars().filter(|c| !c.is_whitespace()).collect();
            k.len() > lk.len() && k.starts_with(&lk) && k[lk.len()..].chars().any(|c| c.is_ascii_digit())
        })
    })
}

/// OCR `rect` (frame coords, clipped) upscaled by `s`; raw lines, frame coords.
/// `bold`: thicker strokes and dark text on light (the retry style for a dropped thin "1").
fn recognise(frame: &Frame, rect: &Rect, s: f32, bold: bool) -> Result<Vec<OcrRow>> {
    let crop = frame.crop(rect);
    if crop.width == 0 || crop.height == 0 {
        return Ok(Vec::new());
    }
    let (ox, oy) = (crop.screen_x - frame.screen_x, crop.screen_y - frame.screen_y);

    // gray (ITU-R 601 like PIL's "L"), then upscale so the text is ~3x the 1456x819 sample's size
    let gray: Vec<u8> = crop
        .bgra
        .chunks_exact(4)
        .map(|p| ((p[2] as u32 * 299 + p[1] as u32 * 587 + p[0] as u32 * 114) / 1000) as u8)
        .collect();
    let Some(gray) = image::GrayImage::from_raw(crop.width, crop.height, gray) else {
        return Err(AppError::Ocr("bad crop buffer".into()));
    };
    let max_dim = OcrEngine::MaxImageDimension().unwrap_or(10000).max(1) as f32;
    let s = s.max(1.0).min(max_dim / crop.width.max(crop.height) as f32).max(0.01);
    let (bw, bh) = (((crop.width as f32 * s).round() as u32).max(1), ((crop.height as f32 * s).round() as u32).max(1));
    let mut big = if (bw, bh) == (crop.width, crop.height) {
        gray
    } else {
        image::imageops::resize(&gray, bw, bh, image::imageops::FilterType::Lanczos3)
    };
    if bold {
        // 3x3 cross max filter: a thin "1" is the glyph Windows OCR drops
        let src = big.clone();
        for y in 0..bh {
            for x in 0..bw {
                let mut m = 0u8;
                for (dx, dy) in [(-1i32, 0i32), (1, 0), (0, -1), (0, 1), (0, 0)] {
                    let (nx, ny) = (x as i32 + dx, y as i32 + dy);
                    if nx >= 0 && ny >= 0 && (nx as u32) < bw && (ny as u32) < bh {
                        m = m.max(src.get_pixel(nx as u32, ny as u32)[0]);
                    }
                }
                big.put_pixel(x, y, image::Luma([m]));
            }
        }
    }
    // Levels 34..240 -> 0..255: crushes the dim game world showing through the box body. Measured on the
    // sample + moved/upscaled copies: plain gray misread "MINIONS" in 15 of 21 runs, 30..36 gave 0 errors.
    let mut bgra = Vec::with_capacity((bw * bh * 4) as usize);
    for &g in big.as_raw() {
        let v = ((g as i32 - LEVEL_LO) * 255 / (LEVEL_HI - LEVEL_LO)).clamp(0, 255) as u8;
        let v = if bold { 255 - v } else { v };
        bgra.extend_from_slice(&[v, v, v, 255]);
    }

    let engine = engine()?;
    let dw = DataWriter::new().map_err(ocr_err)?;
    dw.WriteBytes(&bgra).map_err(ocr_err)?;
    let buf = dw.DetachBuffer().map_err(ocr_err)?;
    let sb = SoftwareBitmap::CreateCopyFromBuffer(&buf, BitmapPixelFormat::Bgra8, bw as i32, bh as i32).map_err(ocr_err)?;
    let res = engine.RecognizeAsync(&sb).map_err(ocr_err)?.join().map_err(ocr_err)?;

    // real per-axis scale after rounding
    let (sx, sy) = (bw as f32 / crop.width as f32, bh as f32 / crop.height as f32);
    let mut rows = Vec::new();
    for line in res.Lines().map_err(ocr_err)? {
        let text = line.Text().map_err(ocr_err)?.to_string();
        let text = text.trim();
        if text.is_empty() {
            continue;
        }
        let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
        for word in line.Words().map_err(ocr_err)? {
            let r = word.BoundingRect().map_err(ocr_err)?;
            x0 = x0.min(r.X);
            y0 = y0.min(r.Y);
            x1 = x1.max(r.X + r.Width);
            y1 = y1.max(r.Y + r.Height);
        }
        if x1 < x0 || y1 < y0 {
            continue; // no words
        }
        let (fx0, fy0) = ((x0 / sx).floor() as i32 + ox, (y0 / sy).floor() as i32 + oy);
        let (fx1, fy1) = ((x1 / sx).ceil() as i32 + ox, (y1 / sy).ceil() as i32 + oy);
        rows.push(OcrRow { text: text.to_string(), rect: Rect::new(fx0, fy0, fx1 - fx0, fy1 - fy0) });
    }
    Ok(rows)
}

fn y_overlap(a: &Rect, b: &Rect) -> i32 {
    a.bottom().min(b.bottom()) - a.y.max(b.y)
}

/// Join OCR lines that are one text row: y-ranges overlap > 50% of the smaller height AND the
/// horizontal gap < 1.0 x line height. Joined text is in left-to-right order, single spaces.
/// Output sorted top to bottom. Pure.
pub fn merge_rows(rows: Vec<OcrRow>) -> Vec<OcrRow> {
    let mut rows: Vec<OcrRow> = rows.into_iter().filter(|r| !r.text.trim().is_empty()).collect();
    rows.sort_by_key(|r| (r.rect.y, r.rect.x));
    // 1) same text row = y overlap with the row that started the group
    let mut groups: Vec<Vec<OcrRow>> = Vec::new();
    for r in rows {
        let hit = groups.iter_mut().rev().find(|g| {
            let seed = &g[0].rect;
            y_overlap(seed, &r.rect) as f32 > 0.5 * seed.h.min(r.rect.h) as f32
        });
        match hit {
            Some(g) => g.push(r),
            None => groups.push(vec![r]),
        }
    }
    // 2) inside a row, join x-neighbours with a small gap (keeps far-off text like "DISCARD" separate)
    let mut out = Vec::new();
    for mut g in groups {
        g.sort_by_key(|r| r.rect.x);
        let mut cur: Option<OcrRow> = None;
        for r in g {
            cur = Some(match cur {
                Some(mut c) if ((r.rect.x - c.rect.right()) as f32) < c.rect.h.max(1) as f32 => {
                    let (x0, y0) = (c.rect.x.min(r.rect.x), c.rect.y.min(r.rect.y));
                    let (x1, y1) = (c.rect.right().max(r.rect.right()), c.rect.bottom().max(r.rect.bottom()));
                    c.text = format!("{} {}", c.text.trim(), r.text.trim());
                    c.rect = Rect::new(x0, y0, x1 - x0, y1 - y0);
                    c
                }
                Some(c) => {
                    out.push(c);
                    r
                }
                None => r,
            });
        }
        out.extend(cur);
    }
    for r in &mut out {
        r.text = r.text.split_whitespace().collect::<Vec<_>>().join(" ");
    }
    out.sort_by_key(|r| (r.rect.y, r.rect.x));
    out
}

/// Keep rows whose centre x is within 6% of `plate_w` of `centre_x` (PoE item text is centred);
/// walking down, stop at the first vertical gap > 3.5 row heights after a row inside the box. Pieces of one
/// text line that all sit inside the box are joined first: OCR dropping a middle word ("76 DEX,") splits a
/// line into two off-centre pieces. Input: merged rows sorted top to bottom. Pure.
pub fn keep_centred(rows: Vec<OcrRow>, centre_x: f32, plate_w: f32) -> Vec<OcrRow> {
    let (lo, hi) = (centre_x - plate_w / 2.0, centre_x + plate_w / 2.0);
    let inside = |r: &Rect| r.x as f32 >= lo && r.right() as f32 <= hi;
    let centred = |r: &Rect| (r.cx() - centre_x).abs() < 0.06 * plate_w;
    let mut lines: Vec<OcrRow> = Vec::new();
    for r in rows {
        match lines.last_mut() {
            // a piece that is centred on its own is a whole line: never glue a stray glyph onto it
            Some(l) if !centred(&l.rect) && !centred(&r.rect) && inside(&l.rect) && inside(&r.rect) && y_overlap(&l.rect, &r.rect) as f32 > 0.5 * l.rect.h.min(r.rect.h) as f32 => {
                let (x0, y0) = (l.rect.x.min(r.rect.x), l.rect.y.min(r.rect.y));
                let (x1, y1) = (l.rect.right().max(r.rect.right()), l.rect.bottom().max(r.rect.bottom()));
                l.text = if r.rect.x < l.rect.x { format!("{} {}", r.text, l.text) } else { format!("{} {}", l.text, r.text) };
                l.rect = Rect::new(x0, y0, x1 - x0, y1 - y0);
            }
            _ => lines.push(r),
        }
    }
    let mut keep: Vec<OcrRow> = Vec::new();
    let mut last_bottom: Option<i32> = None;
    let mut last_centred = 0; // off-centre rows bridge one gap after real box text, they never chain
    for r in lines {
        if let Some(b) = last_bottom {
            // 3.5 rows: one line OCR lost completely (~2.7 rows of gap) must not end the box
            if (r.rect.y - b) as f32 > 3.5 * r.rect.h as f32 {
                break;
            }
        }
        if centred(&r.rect) {
            last_bottom = Some(r.rect.bottom());
            last_centred = r.rect.bottom();
            keep.push(r);
        } else if last_bottom.is_some() && ((r.rect.y - last_centred) as f32) < 1.5 * r.rect.h as f32 && inside(&r.rect) {
            // an unreadable line right after box text still counts as box (not far-off UI words below it)
            last_bottom = Some(r.rect.bottom());
        }
    }
    keep
}

#[cfg(test)]
mod tests {
    use super::*;

    fn r(text: &str, x0: i32, y0: i32, x1: i32, y1: i32) -> OcrRow {
        OcrRow { text: text.into(), rect: Rect::new(x0, y0, x1 - x0, y1 - y0) }
    }

    #[test]
    fn merge_every_input_order_of_4_pieces() {
        let pieces = [r("A", 100, 50, 130, 64), r("B", 135, 51, 160, 64), r("C", 165, 50, 200, 65), r("D", 205, 50, 230, 64)];
        // all 24 orders
        let idx = [0usize, 1, 2, 3];
        let mut perms = vec![];
        for a in idx {
            for b in idx {
                for c in idx {
                    for d in idx {
                        let p = [a, b, c, d];
                        if (0..4).all(|i| p.contains(&i)) {
                            perms.push(p);
                        }
                    }
                }
            }
        }
        for p in perms {
            let m = merge_rows(p.iter().map(|&i| pieces[i].clone()).collect());
            assert_eq!(m.len(), 1, "{p:?} {m:?}");
            assert_eq!(m[0].text, "A B C D");
            assert_eq!(m[0].rect, Rect::new(100, 50, 130, 15));
        }
    }

    #[test]
    fn merge_does_not_join_adjacent_text_rows() {
        // rows 19 px apart, 14 px tall: overlap 0 -> separate
        let m = merge_rows(vec![r("ROW1", 400, 100, 500, 114), r("ROW2", 400, 112, 500, 126)]);
        assert_eq!(m.len(), 2, "{m:?}");
    }

    #[test]
    fn merge_handles_empty_and_degenerate() {
        assert!(merge_rows(vec![]).is_empty());
        let m = merge_rows(vec![r("  ", 0, 0, 10, 10), r("X", 0, 0, 0, 0)]);
        assert_eq!(m.len(), 1);
        assert!(keep_centred(vec![], 0.0, 0.0).is_empty());
    }

    #[test]
    fn keep_centred_gap_counts_only_after_a_kept_row() {
        // off-centre row first, far above the centred ones: not a reason to stop
        let rows = vec![r("SIDE", 0, 0, 40, 14), r("NAME", 455, 100, 495, 114), r("BASE", 455, 118, 495, 132)];
        let k = keep_centred(rows, 475.0, 377.0);
        assert_eq!(k.iter().map(|r| r.text.as_str()).collect::<Vec<_>>(), ["NAME", "BASE"]);
    }

    #[test]
    fn read_box_empty_inputs() {
        let f = Frame::default();
        assert!(read_box(&f, &ItemBox::default()).unwrap().is_empty());
    }

    #[test]
    #[ignore] // timing: cargo test --release --lib ocr -- --ignored --nocapture
    fn timing_1440p_detect_plus_ocr() {
        let _ = unsafe { windows::Win32::System::WinRT::RoInitialize(windows::Win32::System::WinRT::RO_INIT_MULTITHREADED) };
        let p = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("samples/inventory-rare-wand.jpg");
        let img = image::open(p).unwrap().to_rgba8();
        let big = image::imageops::resize(&img, 2560, 1440, image::imageops::FilterType::Lanczos3);
        let f = Frame::from_rgba(2560, 1440, big.into_raw());
        for i in 0..3 {
            let t = std::time::Instant::now();
            let b = crate::detect::find_item_box(&f).expect("box");
            let t1 = t.elapsed();
            let rows = read_box(&f, &b).unwrap();
            println!("run {i}: detect {t1:?}, detect+ocr {:?}, {} rows", t.elapsed(), rows.len());
            if i == 0 {
                for r in &rows {
                    println!("  {:?} {}", r.rect, r.text);
                }
            }
        }
    }
}

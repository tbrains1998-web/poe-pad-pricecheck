//! v4 helper window, UI side (foundation tests; builders never edit this file):
//! - HelperModel navigation (B4): menu -> quick picks (v4.1) -> want list -> result, back, close, mouse rows, paging,
//!   seed flow, explain.
//! - detect::panel_open (B6) on the inventory samples (true) and on frames without the top bar (false).
//! - HelperWindow (B6) can be made and closed without a draw.
//! Pad menu-hold, the helper window styles / mouse packing and the jewel routing are unit tests in pad.rs,
//! ui/helper_window.rs and app.rs.
mod common;
use common::*;
use poe_pad_pricecheck::jewel::{Conqueror, Explain, Jewel, JewelInfo, JewelPrice, SeedHit, SeedPrices, Want, WantItem};
use poe_pad_pricecheck::ui::helper_model::*;
use poe_pad_pricecheck::*;

const HUBRIS: Jewel = Jewel::ElegantHubris;
const SHOCK: &str = "eternal_notable_shock_1";

fn want(label: &str, want: Want) -> WantItem {
    WantItem { label: label.into(), detail: String::new(), jewel: HUBRIS, want }
}

/// One keystone (any seed works) + two notables of the same jewel.
fn wants() -> Vec<WantItem> {
    vec![
        want("Ignore attribute requirements", Want::Keystone(Conqueror::Caspiro)),
        want("Shock effect", Want::Effect(SHOCK.into())),
        want("Fire damage", Want::Effect("eternal_notable_fire_1".into())),
    ]
}

/// Menu -> QuickPicks -> "More..." (v4.1) -> the full want list.
fn more(m: &mut HelperModel) {
    assert_eq!(m.apply(NavEvent::Press), HelperAction::Redraw, "menu row 0 = Timeless jewel finder");
    assert_eq!(m.screen(), Screen::QuickPicks);
    for _ in 0..QUICK_PICKS.len() {
        m.apply(NavEvent::Down);
    }
    assert_eq!(m.apply(NavEvent::Press), HelperAction::Redraw, "last row = More...");
}

fn on_want_list() -> HelperModel {
    let mut m = HelperModel::new(wants(), vec![10, 20, 30], "Covens");
    more(&mut m);
    m
}

#[test]
fn menu_to_want_list_to_result_and_back() {
    let mut m = HelperModel::new(wants(), vec![10, 20, 30], "Covens");
    assert_eq!((m.screen(), m.focus, m.row_count()), (Screen::Menu, 0, MENU.len()));
    assert_eq!(m.apply(NavEvent::Press), HelperAction::Redraw);
    // v4.1: the short list first (5 quick picks + More...)
    assert_eq!((m.screen(), m.focus, m.row_count()), (Screen::QuickPicks, 0, QUICK_PICKS.len() + 1));
    for _ in 0..QUICK_PICKS.len() {
        m.apply(NavEvent::Down);
    }
    assert_eq!(m.apply(NavEvent::Press), HelperAction::Redraw);
    assert_eq!((m.screen(), m.focus, m.row_count()), (Screen::WantList, 0, 3));
    // R2 = down, L2 = up, clamped (no wrap)
    m.apply(NavEvent::Up);
    assert_eq!(m.focus, 0, "up at the top stays");
    assert_eq!(m.apply(NavEvent::Down), HelperAction::Redraw);
    m.apply(NavEvent::Down);
    m.apply(NavEvent::Down);
    assert_eq!(m.focus, 2, "down at the bottom stays");
    m.apply(NavEvent::Up);
    m.apply(NavEvent::Up);
    assert_eq!(m.focus, 0);
    // keystone: Result screen + one trade search for "any seed"
    assert_eq!(m.apply(NavEvent::Press), HelperAction::Search(HelperJob::PriceAnySeed { jewel: HUBRIS, conqueror: Conqueror::Caspiro }));
    assert_eq!((m.screen(), m.picked, m.busy), (Screen::Result, Some(0), true));
    assert!(!m.status.is_empty(), "searching... shows");
    assert!(!matches!(m.apply(NavEvent::Press), HelperAction::Search(_)), "busy: no second search");
    let url = "https://www.pathofexile.com/trade/search/Covens/abc";
    let price = JewelPrice { total: 5, url: Some(url.into()), ..Default::default() };
    assert_eq!(m.set_result(HelperResult::Price(price)), HelperAction::Redraw);
    assert!(!m.busy);
    assert_eq!(m.price.as_ref().map(|p| p.total), Some(5));
    assert_eq!(m.row_count(), 1, "Result rows = [Open trade search]");
    assert_eq!(m.apply(NavEvent::Press), HelperAction::OpenTrade(url.into()));
    // hold B = back on sub screens, close on the first
    assert_eq!(m.apply(NavEvent::Close), HelperAction::Redraw);
    assert_eq!(m.screen(), Screen::WantList);
    assert_eq!(m.apply(NavEvent::Close), HelperAction::Redraw);
    assert_eq!((m.screen(), m.focus), (Screen::QuickPicks, QUICK_PICKS.len()), "back on More...");
    assert_eq!(m.apply(NavEvent::Close), HelperAction::Redraw);
    assert_eq!(m.screen(), Screen::Menu);
    assert_eq!(m.apply(NavEvent::Close), HelperAction::Close);
}

/// v4.1: a quick pick goes straight to the keystone Result and its "any seed" price; back = the quick picks.
#[test]
fn quick_pick_goes_straight_to_the_keystone_result() {
    let mut m = HelperModel::new(wants(), vec![10, 20, 30], "Covens");
    m.apply(NavEvent::Press);
    assert_eq!(m.apply(NavEvent::Press), HelperAction::Search(HelperJob::PriceAnySeed { jewel: HUBRIS, conqueror: Conqueror::Caspiro }));
    assert_eq!((m.screen(), m.picked), (Screen::Result, Some(0)));
    m.set_result(HelperResult::Price(JewelPrice { total: 2, url: Some("https://www.pathofexile.com/trade/search/Covens/q".into()), ..Default::default() }));
    assert_eq!(m.apply(NavEvent::Press), HelperAction::OpenTrade("https://www.pathofexile.com/trade/search/Covens/q".into()));
    assert_eq!(m.apply(NavEvent::Close), HelperAction::Redraw);
    assert_eq!((m.screen(), m.focus), (Screen::QuickPicks, 0));
    m.focus = 4;
    assert_eq!(m.apply(NavEvent::Press), HelperAction::Search(HelperJob::PriceAnySeed { jewel: Jewel::LethalPride, conqueror: Conqueror::Kaom }));
}

#[test]
fn notable_socket_pick_and_seed_search() {
    let mut m = on_want_list();
    m.apply(NavEvent::Down);
    assert_eq!(m.apply(NavEvent::Press), HelperAction::Redraw, "notable -> socket pick, no search yet");
    assert_eq!((m.screen(), m.row_count(), m.focus), (Screen::SocketPick, 3, 0), "rows = sockets");
    m.apply(NavEvent::Down);
    assert_eq!(m.focus, 1, "R2 = next socket");
    assert_eq!(m.apply(NavEvent::Press), HelperAction::Redraw);
    assert_eq!((m.screen(), m.socket), (Screen::EffectPick, Some(1)));
    assert!(m.effects.iter().any(|(w, on)| *on && w.want == Want::Effect(SHOCK.into())), "picked effect starts on: {:?}", m.effects);
    assert!(m.effects.iter().all(|(w, _)| !matches!(w.want, Want::Keystone(_)) && w.jewel == HUBRIS), "effects of the same jewel only");
    assert_eq!(m.row_count(), m.effects.len() + 1, "effects + Find best seeds");
    // B on an effect row toggles it
    let first = m.effects[0].1;
    assert_eq!(m.apply(NavEvent::Press), HelperAction::Redraw);
    assert_eq!(m.effects[0].1, !first);
    m.apply(NavEvent::Press);
    for _ in 0..m.row_count() {
        m.apply(NavEvent::Down);
    }
    let HelperAction::Search(HelperJob::FindSeeds { jewel, socket, wants }) = m.apply(NavEvent::Press) else { panic!("Find best seeds: {m:?}") };
    assert_eq!((jewel, socket), (HUBRIS, 20));
    assert!(wants.iter().any(|(id, w)| id == SHOCK && *w > 0.0), "{wants:?}");
    assert!(m.busy);
    // seeds come back -> seed list + one price search for them (best first)
    let hit = |seed, score| SeedHit { seed, score, matches: vec![] };
    let a = m.set_result(HelperResult::Seeds(vec![hit(2020, 3.0), hit(4000, 2.0)]));
    assert_eq!(a, HelperAction::Search(HelperJob::PriceSeeds { jewel: HUBRIS, conqueror: None, seeds: vec![2020, 4000] }));
    assert_eq!((m.screen(), m.hits.len(), m.busy), (Screen::SeedList, 2, true));
    m.set_result(HelperResult::SeedPrices(SeedPrices { searched: 2, ..Default::default() }));
    assert!(!m.busy && m.seed_prices.is_some());
    assert_eq!(m.row_count(), 3, "hits + Open trade search");
    assert_eq!(m.apply(NavEvent::Close), HelperAction::Redraw);
    assert_eq!(m.screen(), Screen::EffectPick, "back one screen");
}

#[test]
fn no_seeds_found_is_not_a_search() {
    let mut m = on_want_list();
    m.apply(NavEvent::Down);
    m.apply(NavEvent::Press);
    m.apply(NavEvent::Press);
    for _ in 0..m.row_count() {
        m.apply(NavEvent::Down);
    }
    assert!(matches!(m.apply(NavEvent::Press), HelperAction::Search(HelperJob::FindSeeds { .. })));
    let a = m.set_result(HelperResult::Seeds(vec![]));
    assert!(!matches!(a, HelperAction::Search(_)), "nothing to price: {a:?}");
    assert!(!m.busy);
    assert!(!m.status.is_empty(), "says no seeds were found");
}

#[test]
fn explain_screen_prices_this_jewel() {
    let info = JewelInfo { jewel: HUBRIS, seed: 134460, conqueror: Some(Conqueror::Caspiro) };
    let e = Explain { title: "Elegant Hubris - Caspiro 134460".into(), lines: vec!["...".into()], info: Some(info) };
    let mut m = HelperModel::for_explain(e, "Covens");
    // manager decision B59: a "What it does near a socket" row after Price on trade
    assert_eq!((m.screen(), m.row_count()), (Screen::Explain, 2), "rows = [Price on trade, What it does near a socket]");
    assert_eq!(m.apply(NavEvent::Press), HelperAction::Search(HelperJob::PriceSeeds { jewel: HUBRIS, conqueror: Some(Conqueror::Caspiro), seeds: vec![134460] }));
    m.set_result(HelperResult::SeedPrices(SeedPrices { searched: 1, url: Some("https://www.pathofexile.com/trade/search/Covens/x".into()), ..Default::default() }));
    assert_eq!(m.row_count(), 3, "then Open trade search");
    let mut m2 = HelperModel::for_explain(Explain::default(), "Covens");
    assert!(!matches!(m2.apply(NavEvent::Press), HelperAction::Search(_)), "no jewel read: nothing to price");
    assert_eq!(m.apply(NavEvent::Close), HelperAction::Close, "Explain is the first screen: hold B closes");
}

#[test]
fn trigger_hold_pages_long_lists() {
    // manager decision M-m: on WantList the hold jumps jewel groups (one group here: to the last row);
    // other lists (EffectPick here) still page 10 rows
    let many: Vec<WantItem> = (0..25).map(|i| want(&format!("effect {i}"), Want::Effect(format!("eternal_notable_{i}")))).collect();
    let mut m = HelperModel::new(many, vec![7], "Covens");
    more(&mut m);
    m.apply(NavEvent::RaiseMin);
    assert_eq!(m.focus, 24, "want list: one jewel group, jump to its end");
    m.apply(NavEvent::LowerMin);
    assert_eq!(m.focus, 0, "and back to its start");
    m.apply(NavEvent::Press); // -> SocketPick
    m.apply(NavEvent::Press); // -> EffectPick: 25 effects + Find best seeds
    m.apply(NavEvent::RaiseMin);
    assert_eq!(m.focus, PAGE);
    m.apply(NavEvent::RaiseMin);
    m.apply(NavEvent::RaiseMin);
    assert_eq!(m.focus, 25, "clamped at the last row (Find best seeds)");
    m.apply(NavEvent::LowerMin);
    assert_eq!(m.focus, 15);
    m.apply(NavEvent::LowerMin);
    m.apply(NavEvent::LowerMin);
    assert_eq!(m.focus, 0);
}

#[test]
fn mouse_hover_click_wheel_back() {
    let mut m = HelperModel::new(wants(), vec![10, 20, 30], "Covens");
    assert_eq!(m.mouse(MouseEvent::Click(0)), HelperAction::Redraw, "click = focus + press");
    assert_eq!(m.screen(), Screen::QuickPicks);
    assert_eq!(m.mouse(MouseEvent::Click(QUICK_PICKS.len())), HelperAction::Redraw, "More...");
    assert_eq!(m.screen(), Screen::WantList);
    assert_eq!(m.mouse(MouseEvent::Hover(2)), HelperAction::Redraw);
    assert_eq!(m.focus, 2);
    assert_eq!(m.mouse(MouseEvent::Hover(2)), HelperAction::None, "same row: no redraw");
    assert_eq!(m.mouse(MouseEvent::Wheel(-1)), HelperAction::Redraw);
    assert_eq!(m.focus, 1);
    m.mouse(MouseEvent::Wheel(-5));
    assert_eq!(m.focus, 0, "wheel clamps");
    assert_eq!(m.mouse(MouseEvent::Click(99)), HelperAction::None, "outside the rows");
    assert_eq!(m.screen(), Screen::WantList);
    assert_eq!(m.mouse(MouseEvent::Click(0)), HelperAction::Search(HelperJob::PriceAnySeed { jewel: HUBRIS, conqueror: Conqueror::Caspiro }));
    assert_eq!(m.mouse(MouseEvent::Back), HelperAction::Redraw, "right click = back");
    assert_eq!(m.screen(), Screen::WantList);
    m.mouse(MouseEvent::Back);
    assert_eq!(m.screen(), Screen::QuickPicks);
    m.mouse(MouseEvent::Back);
    assert_eq!(m.mouse(MouseEvent::Back), HelperAction::Close, "right click on the first screen closes");
}

// ---------------------------------------------------------------- detect::panel_open

fn scaled(name: &str, w: u32, h: u32) -> Frame {
    frame_from(image::imageops::resize(&load_rgba(name), w, h, image::imageops::FilterType::Triangle))
}

#[test]
fn panel_open_on_the_inventory_samples() {
    assert!(detect::panel_open(&wand_frame()), "inventory-rare-wand.jpg: Inventory tab lit");
    assert!(detect::panel_open(&frame_from(load_rgba("inventory-gem-bone-offering.jpg"))), "inventory-gem-bone-offering.jpg");
    for (w, h) in [(1280, 720), (2560, 1440), (3840, 2160)] {
        assert!(detect::panel_open(&scaled("inventory-rare-wand.jpg", w, h)), "wand sample at {w}x{h}");
    }
}

#[test]
fn panel_not_open_without_the_top_bar() {
    assert!(!detect::panel_open(&frame_from(load_rgba("inventory-rare-dread-shroud.png"))), "tooltip crop, no bar");
    let f = wand_frame();
    let cut = (130.0 * f.height as f32 / 819.0) as i32;
    let game_only = f.crop(&Rect::new(0, cut, f.width as i32, f.height as i32 - cut));
    assert!(!detect::panel_open(&game_only), "bar cut off");
    let mut dark = wand_frame();
    let bar = (dark.width * 4 * 130) as usize;
    dark.bgra[..bar].iter_mut().enumerate().filter(|(i, _)| i % 4 != 3).for_each(|(_, b)| *b = 0);
    assert!(!detect::panel_open(&dark), "bar blacked out");
    assert!(!detect::panel_open(&Frame::default()), "empty frame: false, no panic");
    assert!(!detect::panel_open(&Frame::from_rgba(3, 2, vec![255; 24])), "tiny frame");
}

// ---------------------------------------------------------------- helper window

#[test]
fn helper_window_create_and_close_without_a_draw() {
    let mut w = ui::helper_window::HelperWindow::create(0).expect("helper window");
    assert!(!w.is_open());
    assert_eq!(w.hit(5, 5), None, "nothing drawn yet");
    w.close();
    assert!(!w.is_open());
    assert_eq!(ui::helper_window::WM_APP_HELPER_MOUSE, windows::Win32::UI::WindowsAndMessaging::WM_APP + 8);
}

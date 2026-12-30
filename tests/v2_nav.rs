//! v2 checklist: controller gestures in the rare window (owner: foundation). No SDL here.
//! User controls (PLAN "v2 change", 2026-11-16): R2 tap = down, L2 tap = up, B tap = press, R2/L2 hold = raise/lower
//! min (repeats), B hold = close. The B held to open the window only counts after a release.
use poe_pad_pricecheck::pad::{self, NavGestures, B_HOLD, TRIGGER_HOLD, TRIGGER_ON, TRIGGER_REPEAT};
use poe_pad_pricecheck::NavEvent;
use std::time::{Duration, Instant};

const FULL: i16 = i16::MAX;

/// Feed `polls` polls of 30 ms starting at `*t` ms; returns every event.
fn feed(g: &mut NavGestures, t0: Instant, t: &mut u64, polls: u64, b: bool, r2: i16, l2: i16) -> Vec<NavEvent> {
    let mut out = Vec::new();
    for _ in 0..polls {
        out.extend(g.update(b, r2, l2, t0 + Duration::from_millis(*t)));
        *t += 30;
    }
    out
}

#[test]
fn b_held_from_opening_never_counts() {
    let (t0, mut t) = (Instant::now(), 0);
    let mut g = NavGestures::new();
    assert!(feed(&mut g, t0, &mut t, 40, true, 0, 0).is_empty(), "B still held from the hold-to-open");
    assert!(feed(&mut g, t0, &mut t, 1, false, 0, 0).is_empty(), "its release is not a tap");
    assert!(feed(&mut g, t0, &mut t, 3, true, 0, 0).is_empty());
    assert_eq!(feed(&mut g, t0, &mut t, 1, false, 0, 0), vec![NavEvent::Press], "a NEW tap presses");
}

#[test]
fn b_hold_closes_once() {
    let (t0, mut t) = (Instant::now(), 0);
    let mut g = NavGestures::new();
    feed(&mut g, t0, &mut t, 1, false, 0, 0);
    let polls = B_HOLD.as_millis() as u64 / 30 + 40;
    assert_eq!(feed(&mut g, t0, &mut t, polls, true, 0, 0), vec![NavEvent::Close]);
    assert!(feed(&mut g, t0, &mut t, 1, false, 0, 0).is_empty(), "no tap after the hold");
}

#[test]
fn triggers_tap_move_hold_change_min() {
    let (t0, mut t) = (Instant::now(), 0);
    let mut g = NavGestures::new();
    feed(&mut g, t0, &mut t, 1, false, 0, 0);
    feed(&mut g, t0, &mut t, 4, false, FULL, 0);
    assert_eq!(feed(&mut g, t0, &mut t, 1, false, 0, 0), vec![NavEvent::Down], "R2 tap");
    feed(&mut g, t0, &mut t, 4, false, 0, FULL);
    assert_eq!(feed(&mut g, t0, &mut t, 1, false, 0, 0), vec![NavEvent::Up], "L2 tap");
    // hold R2 for TRIGGER_HOLD + 3 repeats: 4 RaiseMin, no tap on release
    let polls = (TRIGGER_HOLD + TRIGGER_REPEAT * 3).as_millis() as u64 / 30 + 2;
    let ev = feed(&mut g, t0, &mut t, polls, false, FULL, 0);
    assert_eq!(ev, vec![NavEvent::RaiseMin; 4]);
    assert!(feed(&mut g, t0, &mut t, 1, false, 0, 0).is_empty());
    let ev = feed(&mut g, t0, &mut t, TRIGGER_HOLD.as_millis() as u64 / 30 + 2, false, 0, FULL);
    assert_eq!(ev, vec![NavEvent::LowerMin]);
}

#[test]
fn half_pressed_trigger_does_nothing() {
    let (t0, mut t) = (Instant::now(), 0);
    let mut g = NavGestures::new();
    feed(&mut g, t0, &mut t, 1, false, 0, 0);
    assert!(feed(&mut g, t0, &mut t, 30, false, TRIGGER_ON, TRIGGER_ON / 2).is_empty());
    assert!(feed(&mut g, t0, &mut t, 1, false, 0, 0).is_empty());
}

#[test]
fn not_in_nav_mode_without_a_pad() {
    assert!(!pad::pad_ready(), "no pad open in tests");
    assert!(!pad::nav_mode());
}

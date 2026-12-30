//! B72: Heist contracts / blueprints. User shot samples/user-shots/heist-contract-stash-masked.png (git-ignored:
//! the OCR test skips when it is missing). Rare contract "TORMENT BOND, CONTRACT: UNDERBELLY" opened the rare window
//! with "no mods matched": flavour + usage lines were taken as mods and there was no contract search.
mod common;
use common::*;
use poe_pad_pricecheck::*;

fn shot_frame(h: u32) -> Option<Frame> {
    let p = samples().join("user-shots").join("heist-contract-stash-masked.png");
    if !p.exists() {
        eprintln!("note: shot missing (git-ignored), skipped");
        return None;
    }
    let img = image::open(p).unwrap().to_rgba8();
    Some(frame_from(image::imageops::resize(&img, h * 16 / 9, h, image::imageops::FilterType::Triangle)))
}

#[test]
fn contract_from_user_shot() {
    let _ = unsafe { windows::Win32::System::WinRT::RoInitialize(windows::Win32::System::WinRT::RO_INIT_MULTITHREADED) };
    for h in [1440u32, 2160] {
        let Some(f) = shot_frame(h) else { return };
        let b = detect::find_item_box(&f).expect("no item box");
        eprintln!("{h}: box {b:?}");
        let rows = ocr::read_box(&f, &b).expect("read_box");
        for r in &rows {
            eprintln!("{h}: {:?}", r);
        }
        let p = parse::parse_rows(&rows, &b, b.rarity_hint);
        eprintln!("{h}: {p:#?}");
        let c = heist::read_heist(&p).unwrap_or_else(|| panic!("{h}: not read as a contract: {p:?}"));
        assert_eq!(norm(&p.name), "tormentbond", "{h}");
        assert_eq!(norm(&p.base_type), "contract:underbelly", "{h}");
        assert_eq!(norm(&c.base), "contract:underbelly", "{h}");
        assert_eq!(c.jobs, vec![("Demolition".to_string(), 1)], "{h}");
        assert_eq!(c.area_level, Some(68), "{h}");
        assert_eq!(norm(c.target.as_deref().unwrap_or("")), "mirrorofteklatipitzi", "{h}");
        let all = format!("{:?} {:?}", p.explicits, p.implicits).to_uppercase();
        for bad in ["GIVE IT TO HER", "QUEEN", "VASTIRI", "LOVES HER", "ADIYAH", "THE HEIST"] {
            assert!(!all.contains(bad), "{h}: flavour/usage text taken as a mod ({bad}): {p:?}");
        }
        assert!(p.explicits.iter().any(|t| norm(t).contains("reducedjobspeed")), "{h}: real mods kept: {p:?}");
    }
}

/// The same contract without the shot: the 1440p OCR rows and box from the user shot (always runs).
fn shot_rows() -> (Vec<OcrRow>, ItemBox) {
    let r = |t: &str, x: i32, y: i32, w: i32, h: i32| OcrRow { text: t.into(), rect: Rect::new(x, y, w, h) };
    let rows = vec![
        r("TORMENT BOND", 479, 419, 211, 24),
        r("CONTRACT: UNDERBELLY", 429, 454, 314, 24),
        r("CLIENT: SELWYN EDDARD", 440, 504, 290, 22),
        r("HEIST TARGET: MIRROR OF TEKLATIPITZI (HIGH VALUE)", 266, 536, 637, 28),
        r("AREA LEVEL: 68", 497, 568, 174, 22),
        r("REQUIRES DEMOLITION (LEVEL )", 395, 601, 379, 27),
        r("ITEM RARITY: +64%", 474, 633, 223, 24),
        r("ALERT LEVEL REDUCTION: +27%", 403, 666, 363, 23),
        r("TIME BEFORE LOCKDOWN: +17%", 398, 698, 373, 23),
        r("MAXIMUM ALIVE REINFORCEMENTS: +27%", 342, 730, 488, 23),
        r("19% REDUCED JOB SPEED", 444, 774, 282, 26),
        r("LOCKDOWN OCCURS IMMEDIATELY WHEN ALERT LEVEL IS FULL", 226, 806, 717, 21),
        r("PLAYERS HAVE 6% LESS ENERGY SHIELD RECOVERY RATE PER 25% ALERT LEVEL", 142, 838, 887, 23),
        r("REINFORCEMENTS HAVE 42% INCREASED ATTACK SPEED", 266, 870, 636, 23),
        r("REINFORCEMENTS HAVE 42% INCREASED CAST SPEED", 283, 902, 603, 23),
        r("REINFORCEMENTS HAVE 26% INCREASED MOVEMENT SPEED", 243, 934, 684, 22),
        r("\"I'LL GIVE TO HER AND TELL HER", 389, 977, 398, 23),
        r("7T ONCE HEID THE REFLECTION OFA QUEEN, AND NOW IT WILL ONCE MORE.", 143, 1009, 881, 28),
        r("ANTON CAN CROSS THE VAST/R/ ON HIS FAMILY FRUITS", 266, 1044, 640, 20),
        r("IF HF THINKS HE LOVES HER LIKE / DO.", 359, 1075, 440, 21),
        r("GIVE THIS CONTRACT TO AD/YAH IN THE ROGUE HARBOUR TO EMBARK ON", 156, 1120, 863, 20),
        r("THE HEIST.", 526, 1151, 119, 21),
    ];
    let b = ItemBox {
        plate: Rect::new(129, 412, 925, 74),
        body: Rect::new(101, 486, 981, 784),
        rarity_hint: Rarity::Rare,
        separators_y: vec![763, 968, 1108],
    };
    (rows, b)
}

#[test]
fn contract_rows_parse() {
    let (rows, b) = shot_rows();
    let p = parse::parse_rows(&rows, &b, b.rarity_hint);
    assert_eq!(p.flavour.len(), 4, "flavour block: {p:?}");
    assert_eq!(p.explicits.len(), 6, "only the 6 real mods: {p:?}");
    assert_eq!(p.implicits.len(), 4, "contract property mods (item rarity, alert level...): {p:?}");
    let c = heist::read_heist(&p).expect("contract");
    assert_eq!(
        c,
        heist::HeistItem {
            base: "Contract: Underbelly".into(),
            jobs: vec![("Demolition".into(), 1)],
            area_level: Some(68),
            target: Some("MIRROR OF TEKLATIPITZI".into()),
            wings: None
        }
    );
    // the query the live check used (samples/api/heist-search-request.json, 20 results, all Demolition 1, area 68-72)
    let mut want = api_json("heist-search-request.json");
    let got = trade::heist_query(&c, Sort::Cheapest);
    want["query"]["filters"]["trade_filters"] = got["query"]["filters"]["trade_filters"].clone();
    assert_eq!(got, want);
    assert_eq!(pricing::route(&p), pricing::Route::Heist);
}

#[test]
fn contract_flavour_without_mods_and_magic_names() {
    // white contract: property block + flavour only
    let (rows, b) = shot_rows();
    let white: Vec<OcrRow> = rows.iter().filter(|r| !(774..=934).contains(&r.rect.y)).cloned().collect();
    let b2 = ItemBox { separators_y: vec![763, 1108], ..b.clone() };
    let p = parse::parse_rows(&white, &b2, Rarity::Rare);
    assert!(p.explicits.iter().chain(&p.implicits).all(|t| !t.contains("QUEEN")), "{p:?}");
    // magic contract name: one header line
    let it = ParsedItem { rarity: Rarity::Magic, name: "TEMPTING CONTRACT: UNDERBELLY OF INSULATION".into(), ..Default::default() };
    assert_eq!(heist::read_heist(&it).map(|h| h.base), Some("Contract: Underbelly".to_string()));
    // unique contracts / other items are not heist-routed
    assert!(heist::read_heist(&item(Rarity::Unique, "CONTRACT: THE TWINS", "VENGEFUL CONTRACT")).is_none());
    assert_eq!(pricing::route(&item(Rarity::Rare, "MORBID WEAVER", "CALLING WAND")), pricing::Route::Trade);
}

#[test]
fn blueprint_wings_and_jobs() {
    let it = ParsedItem {
        rarity: Rarity::Rare,
        name: "GRIM HEIST".into(),
        base_type: "BLUEPRINT: BUNKER".into(),
        properties: vec!["AREA LEVEL: 83".into(), "WINGS REVEALED: 2/4".into()],
        requirements: vec!["REQUIRES LOCKPICKING (LEVEL 3), BRUTE FORCE (LEVEL 2)".into()],
        ..Default::default()
    };
    let h = heist::read_heist(&it).expect("blueprint");
    assert_eq!((h.base.as_str(), h.wings, h.area_level), ("Blueprint: Bunker", Some((2, 4)), Some(83)));
    assert_eq!(h.jobs, vec![("Lockpicking".to_string(), 3), ("Brute Force".to_string(), 2)]);
    let q = trade::heist_query(&h, Sort::Cheapest);
    let f = &q["query"]["filters"]["heist_filters"]["filters"];
    assert_eq!((f["heist_lockpicking"]["min"].as_u64(), f["heist_brute_force"]["max"].as_u64()), (Some(3), Some(2)));
}

#[test]
fn heist_fetch_sample_listings() {
    let rows = trade::parse_listings(&api_json("heist-fetch.json"));
    assert_eq!(rows.len(), 10);
    assert!(rows.iter().all(|l| l.price_amount > 0.0), "{rows:?}");
}

#[test]
fn target_line_from_ninja_samples() {
    let (f, _) = sample_fetch();
    let mut n = ninja::NinjaCache::new("Covens", f);
    assert_eq!(heist::target_line("MIRROR OF TEKLATIPITZI", Some(&mut n)), "Target: Mirror of Teklatipitzi - target not priced");
    // a target that poe.ninja does list is priced (lookup path check; Exalted Orb is not a real heist target)
    let l = heist::target_line("EXALTED ORB", Some(&mut n));
    assert!(l.starts_with("Target: Exalted Orb ~") && l.ends_with('c'), "{l}");
    assert!(heist::target_line("MIRROR OF TEKLATIPITZI", None).contains("no poe.ninja price for this league"));
}

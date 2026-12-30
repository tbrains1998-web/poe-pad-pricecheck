//! v4 checklist: timeless jewel tables + tree (owner: foundation; B1 makes these pass).
//! Expected values: recon/jewel/data/FORMAT.md section 10 (13 cases cross-checked against Vilsol/timeless-jewels)
//! and recon/jewel/data/decode_jewel.py output on the same PoB files. No network.
mod jewel_common;
use jewel_common::*;
use poe_pad_pricecheck::jewel::data::{fill_roll, TimelessData, ADDITIONS};
use poe_pad_pricecheck::jewel::tree::LARGE_RADIUS;
use poe_pad_pricecheck::jewel::*;

// ---------------------------------------------------------------- files

#[test]
fn data_files_are_shipped() {
    let dir = data_folder();
    for j in Jewel::ALL {
        for f in j.data_files() {
            assert!(dir.join(f).is_file(), "missing {f}");
        }
    }
    for f in ["keystones.json", "tree.json", "POB_LICENSE.md"] {
        assert!(dir.join(f).is_file(), "missing {f}");
    }
    // converter input (not shipped to users) and its output (made by `cargo run --bin jewel_convert`)
    for f in ["pob/LegionPassives.lua", "pob/NodeIndexMapping.lua", "pob/tree.lua"] {
        assert!(dir.join(f).is_file(), "missing {f}");
    }
    for f in [poe_pad_pricecheck::jewel::data::LEGION_FILE, poe_pad_pricecheck::jewel::data::INDEX_FILE] {
        assert!(dir.join(f).is_file(), "missing {f}: run `cargo run --release --bin jewel_convert -- data/timeless/pob data/timeless`");
    }
}

#[test]
fn every_jewel_table_inflates() {
    let mut d = data();
    for j in Jewel::ALL {
        d.ensure(j).unwrap_or_else(|e| panic!("ensure({}): {e}", j.name()));
        d.ensure(j).unwrap_or_else(|e| panic!("second ensure({}): {e}", j.name()));
    }
}

#[test]
fn missing_folder_is_an_error_not_a_panic() {
    let dir = std::env::temp_dir().join("poe-pad-no-such-timeless-dir");
    assert!(TimelessData::load(&dir).is_err(), "load from a missing folder must be Err");
    let mut empty = TimelessData::default();
    assert!(empty.ensure(Jewel::LethalPride).is_err());
    assert_eq!(empty.effect(Jewel::LethalPride, 12000, None, &notable(INSTABILITY, "Instability")), None);
    assert_eq!(empty.keystone(Conqueror::Caspiro), None);
}

// ---------------------------------------------------------------- 13 cross-checked cases (FORMAT.md section 10)

/// Jewels 2-6: one effect, fixed text, no rolls.
fn check_fixed(jewel: Jewel, seed: u32, n: &TreeNode, replaced: bool, name: &str, id: &str, want: &[&str]) {
    let e = effect_of(jewel, seed, None, n);
    let what = format!("{} {seed} {}", jewel.name(), n.name);
    assert_eq!(e.node, n.id, "{what}");
    assert_eq!(e.replaced, replaced, "{what}: {e:?}");
    assert_eq!(e.name, name, "{what}: {e:?}");
    assert_eq!(ids(&e), [id], "{what}: {e:?}");
    assert_eq!(lines(&e), strs(want), "{what}: {e:?}");
    assert!(e.effects.iter().all(|x| x.rolls.is_empty()), "{what}: fixed text has no rolls: {e:?}");
}

#[test]
fn gv_2000_instability_rolls() {
    let e = effect_of(Jewel::GloriousVanity, 2000, None, &notable(INSTABILITY, "Instability"));
    assert!(e.replaced, "{e:?}");
    assert_eq!(e.name, "Thaumaturgical Protection");
    assert_eq!(ids(&e), ["vaal_notable_block_2"]);
    assert_eq!(lines(&e), strs(&["8% Chance to Block Spell Damage", "22% increased Defences from Equipped Shield"]));
    assert_eq!(e.effects[0].rolls, [8.0, 22.0]);
}

#[test]
fn gv_2000_eagle_eye_legacy_of_the_vaal() {
    let e = effect_of(Jewel::GloriousVanity, 2000, None, &notable(EAGLE_EYE, "Eagle Eye"));
    assert!(e.replaced, "{e:?}");
    // bias = count(id <= 21) - count(id > 21) = 1 - 2 < 0 -> Legacy (FORMAT.md section 5)
    assert_eq!(e.name, "Legacy of the Vaal");
    assert_eq!(sorted(&ids(&e)), ["vaal_small_critical_strike_multiplier", "vaal_small_lightning_resistance", "vaal_small_mana"]);
    assert_eq!(
        sorted(&lines(&e)),
        sorted(&strs(&["+6% to Critical Strike Multiplier", "5% increased maximum Mana", "+11% to Lightning Resistance"]))
    );
    let mut rolls: Vec<f64> = e.effects.iter().flat_map(|x| x.rolls.clone()).collect();
    rolls.sort_by(f64::total_cmp);
    assert_eq!(rolls, [5.0, 6.0, 11.0]);
}

#[test]
fn lp_12000_instability_and_eagle_eye() {
    check_fixed(Jewel::LethalPride, 12000, &notable(INSTABILITY, "Instability"), false, "", "karui_notable_add_armour", &["20% increased Armour"]);
    check_fixed(
        Jewel::LethalPride,
        12000,
        &notable(EAGLE_EYE, "Eagle Eye"),
        false,
        "",
        "karui_notable_add_totem_placement_speed",
        &["12% increased Totem Placement speed"],
    );
}

#[test]
fn br_2000_instability_and_eagle_eye() {
    check_fixed(
        Jewel::BrutalRestraint,
        2000,
        &notable(INSTABILITY, "Instability"),
        false,
        "",
        "maraketh_notable_add_flask_charges",
        &["10% increased Flask Charges gained"],
    );
    check_fixed(
        Jewel::BrutalRestraint,
        2000,
        &notable(EAGLE_EYE, "Eagle Eye"),
        false,
        "",
        "maraketh_notable_add_projectile_damage",
        &["20% increased Projectile Damage"],
    );
}

#[test]
fn mf_2000_devotion_on_both() {
    for n in [notable(INSTABILITY, "Instability"), notable(EAGLE_EYE, "Eagle Eye")] {
        check_fixed(Jewel::MilitantFaith, 2000, &n, false, "", "templar_notable_devotion", &["+5 to Devotion"]);
    }
}

#[test]
fn eh_2000_is_stored_row_100() {
    // in-game 2000 = PoB seed 100 = row offset 0
    check_fixed(
        Jewel::ElegantHubris,
        2000,
        &notable(INSTABILITY, "Instability"),
        true,
        "Virtue Gem Surgery",
        "eternal_notable_shock_1",
        &["30% increased Effect of Shock"],
    );
    check_fixed(
        Jewel::ElegantHubris,
        2000,
        &notable(EAGLE_EYE, "Eagle Eye"),
        true,
        "Gemling Training",
        "eternal_notable_physical_damage_1",
        &["80% increased Physical Damage"],
    );
}

#[test]
fn ht_2000_instability_and_eagle_eye() {
    check_fixed(
        Jewel::HeroicTragedy,
        2000,
        &notable(INSTABILITY, "Instability"),
        true,
        "Magic Faith",
        "kalguur_notable_19",
        &["12% increased Ward", "8% increased maximum Energy Shield"],
    );
    check_fixed(
        Jewel::HeroicTragedy,
        2000,
        &notable(EAGLE_EYE, "Eagle Eye"),
        true,
        "Starsoaked Time",
        "kalguur_notable_22",
        &["20% faster Restoration of Ward", "20% faster start of Energy Shield Recharge"],
    );
}

// ---------------------------------------------------------------- more Glorious Vanity (decode_jewel.py output)

#[test]
fn gv_128_instability_might_of_the_vaal() {
    // raw [9, 1, 25, 7, 10, 12]: ids 9, 1 <= 21, 25 > 21 -> bias 1 >= 0 -> Might
    let e = effect_of(Jewel::GloriousVanity, 128, None, &notable(INSTABILITY, "Instability"));
    assert!(e.replaced);
    assert_eq!(e.name, "Might of the Vaal");
    assert_eq!(sorted(&ids(&e)), ["vaal_small_armour", "vaal_small_cold_damage", "vaal_small_projectile_damage"]);
    assert_eq!(sorted(&lines(&e)), sorted(&strs(&["7% increased Projectile Damage", "10% increased Cold Damage", "12% increased Armour"])));
}

#[test]
fn gv_109_same_addition_twice_adds_rolls() {
    // raw [27, 29, 27, 3, 2, 5]: energy shield twice (3 + 5)
    let e = effect_of(Jewel::GloriousVanity, 109, None, &notable(INSTABILITY, "Instability"));
    assert!(e.replaced);
    assert_eq!(e.name, "Legacy of the Vaal");
    assert_eq!(e.effects.len(), 2, "same id twice = one effect: {e:?}");
    assert_eq!(sorted(&lines(&e)), sorted(&strs(&["8% increased maximum Energy Shield", "2% Chance to Block Spell Damage"])));
    let es = e.effects.iter().find(|x| x.id == "vaal_small_energy_shield").expect("energy shield effect");
    assert_eq!(es.rolls, [8.0]);
}

#[test]
fn gv_small_passives_come_from_the_table() {
    let e = effect_of(Jewel::GloriousVanity, 2000, None, &small(EVASION_SMALL, "Evasion"));
    assert!(e.replaced);
    assert_eq!(ids(&e), ["vaal_small_projectile_speed"]);
    assert_eq!(lines(&e), ["11% increased Projectile Speed"]);
    assert_eq!(e.effects[0].rolls, [11.0]);
    let e = effect_of(Jewel::GloriousVanity, 2000, None, &small(STRENGTH_SMALL, "Strength"));
    assert_eq!(ids(&e), ["vaal_small_life"]);
    assert_eq!(lines(&e), ["3% increased maximum Life"]);
}

// ---------------------------------------------------------------- small passives of jewels 2-6 (FORMAT.md section 7, PoB rules)

#[test]
fn small_passives_fixed_effects() {
    let attr = small(STRENGTH_SMALL, "Strength");
    let other = small(EVASION_SMALL, "Evasion");
    let case = |j: Jewel, n: &TreeNode, replaced: bool, name: &str, want: &[&str]| {
        let e = effect_of(j, j.seed_range().0, None, n);
        assert_eq!((e.replaced, e.name.as_str()), (replaced, name), "{} {}: {e:?}", j.name(), n.name);
        assert_eq!(lines(&e), strs(want), "{} {}: {e:?}", j.name(), n.name);
    };
    case(Jewel::LethalPride, &attr, false, "", &["+2 to Strength"]);
    case(Jewel::LethalPride, &other, false, "", &["+4 to Strength"]);
    case(Jewel::BrutalRestraint, &attr, false, "", &["+2 to Dexterity"]);
    case(Jewel::BrutalRestraint, &other, false, "", &["+4 to Dexterity"]);
    case(Jewel::MilitantFaith, &attr, true, "Devotion", &["+10 to Devotion"]);
    case(Jewel::MilitantFaith, &other, false, "", &["+5 to Devotion"]);
    case(Jewel::HeroicTragedy, &attr, false, "", &["1% increased Ward"]);
    case(Jewel::HeroicTragedy, &other, false, "", &["2% increased Ward"]);
    for n in [&attr, &other] {
        let e = effect_of(Jewel::ElegantHubris, 2000, None, n);
        assert!(e.replaced && e.name == "Price of Glory", "{e:?}");
    }
}

// ---------------------------------------------------------------- keystones (name decides, seed never)

fn keystone_rows() -> Vec<Keystone> {
    serde_json::from_str(&std::fs::read_to_string(data_folder().join("keystones.json")).unwrap()).unwrap()
}

#[test]
fn keystone_text_for_all_23_conquerors() {
    let d = data();
    for r in keystone_rows() {
        let c = Conqueror::from_name(&r.conqueror).unwrap();
        let k = d.keystone(c).unwrap_or_else(|| panic!("no keystone for {}", r.conqueror));
        assert_eq!(k.id, r.pob_id, "{}", r.conqueror);
        assert_eq!(k.name, r.keystone, "{}", r.conqueror);
        assert_eq!(k.lines, r.keystone_text, "{}", r.conqueror);
    }
}

#[test]
fn keystone_node_follows_the_name_not_the_seed() {
    let ks = node(12128, "Bitter Frost", NodeKind::Keystone);
    for seed in [2000, 134460, 160000] {
        let e = effect_of(Jewel::ElegantHubris, seed, Some(Conqueror::Caspiro), &ks);
        assert!(e.replaced, "{e:?}");
        assert_eq!(e.name, "Supreme Ostentation");
        assert_eq!(ids(&e), ["eternal_keystone_3_v2"]);
        assert_eq!(lines(&e), ["Ignore Attribute Requirements", "Gain no inherent bonuses from Attributes"]);
    }
    // Mazcotl (3.30 name) = Ahuana
    let e = effect_of(Jewel::GloriousVanity, 3456, Conqueror::from_name("Mazcotl"), &ks);
    assert_eq!(e.name, "Immortal Ambition");
    // no name read -> keystone unknown
    assert_eq!(data().effect(Jewel::ElegantHubris, 2000, None, &ks), None);
}

// ---------------------------------------------------------------- nodes a jewel never changes, seed range

#[test]
fn sockets_masteries_class_starts_are_never_changed() {
    let mut d = data();
    for n in [node(2491, "Jewel Socket", NodeKind::Socket), node(89, "Mine Mastery", NodeKind::Mastery), node(44683, "SIX", NodeKind::ClassStart)] {
        for j in Jewel::ALL {
            assert_eq!(d.effect(j, j.seed_range().0, j.conquerors().first().copied(), &n), None, "{} {:?}", j.name(), n.kind);
        }
    }
}

#[test]
fn seed_range_edges() {
    let mut d = data();
    let inst = notable(INSTABILITY, "Instability");
    let ok = [
        (Jewel::GloriousVanity, 100),
        (Jewel::GloriousVanity, 8000),
        (Jewel::LethalPride, 10000),
        (Jewel::LethalPride, 18000),
        (Jewel::BrutalRestraint, 500),
        (Jewel::BrutalRestraint, 8000),
        (Jewel::MilitantFaith, 2000),
        (Jewel::MilitantFaith, 10000),
        (Jewel::ElegantHubris, 2000),
        (Jewel::ElegantHubris, 160000),
        (Jewel::HeroicTragedy, 100),
        (Jewel::HeroicTragedy, 8000),
    ];
    for (j, s) in ok {
        assert!(d.effect(j, s, None, &inst).is_some(), "{} {s} must decode", j.name());
    }
    let bad = [
        (Jewel::GloriousVanity, 99),
        (Jewel::GloriousVanity, 8001),
        (Jewel::LethalPride, 9999),
        (Jewel::LethalPride, 18001),
        (Jewel::BrutalRestraint, 499),
        (Jewel::MilitantFaith, 1999),
        (Jewel::MilitantFaith, 10001),
        (Jewel::ElegantHubris, 1980),
        (Jewel::ElegantHubris, 2010), // not a multiple of 20
        (Jewel::ElegantHubris, 160020),
        (Jewel::ElegantHubris, 100), // the PoB number, not the in-game one
        (Jewel::HeroicTragedy, 8001),
        (Jewel::LethalPride, 0),
        (Jewel::ElegantHubris, u32::MAX),
    ];
    for (j, s) in bad {
        assert_eq!(d.effect(j, s, None, &inst), None, "{} {s} is not a valid seed", j.name());
    }
}

/// An unfilled roll range like "(7-12)" or "(-3--1)".
fn has_range(l: &str) -> bool {
    l.as_bytes().windows(2).any(|w| w[0] == b'(' && (w[1].is_ascii_digit() || w[1] == b'-'))
}

/// Every valid seed of every jewel decodes on a notable, and gives an effect of that jewel.
#[test]
fn every_seed_decodes_to_this_jewels_effects() {
    let mut d = data();
    let inst = notable(INSTABILITY, "Instability");
    for j in Jewel::ALL {
        let mut n = 0;
        for s in j.seeds() {
            let e = d.effect(j, s, None, &inst).unwrap_or_else(|| panic!("{} {s}: no effect", j.name()));
            assert!(!e.effects.is_empty(), "{} {s}: {e:?}", j.name());
            for x in &e.effects {
                assert_eq!(Jewel::from_pob_id(&x.id), Some(j), "{} {s}: effect {} from another jewel", j.name(), x.id);
                assert!(!x.lines.is_empty() && !x.lines.iter().any(|l| has_range(l)), "{} {s}: text not filled: {x:?}", j.name());
            }
            n += 1;
        }
        assert_eq!(n, j.seed_count());
    }
}

// ---------------------------------------------------------------- legion entries + fill_roll

#[test]
fn entries_cover_legion_passives() {
    let d = data();
    let e = d.entries();
    assert_eq!(e.len(), ADDITIONS as usize + 381, "337 additions + 381 nodes (FORMAT.md section 6)");
    let find = |id: &str| e.iter().find(|x| x.id == id).unwrap_or_else(|| panic!("no entry {id}"));
    let a = find("karui_notable_add_armour");
    assert_eq!((a.kind, a.jewel), (EntryKind::Addition, Some(Jewel::LethalPride)));
    let n = find("eternal_notable_shock_1");
    assert_eq!((n.kind, n.jewel, n.name.as_str()), (EntryKind::Notable, Some(Jewel::ElegantHubris), "Virtue Gem Surgery"));
    assert_eq!(find("eternal_keystone_3_v2").kind, EntryKind::Keystone);
    assert_eq!(find("eternal_small_blank").kind, EntryKind::Small);
    // raw text keeps the ranges
    let b = find("vaal_notable_block_2");
    assert!(b.lines.iter().any(|l| l.contains('(')), "raw range kept: {b:?}");
}

#[test]
fn fill_roll_formats() {
    assert_eq!(fill_roll("(7-12)% increased Fire Damage", "fire_damage_+%", "d", 9.0), "9% increased Fire Damage");
    assert_eq!(
        fill_roll("Regenerate (9-16) Life per second", "base_life_regeneration_rate_per_minute", "g", 630.0),
        "Regenerate 10.5 Life per second"
    );
    assert_eq!(
        fill_roll("Minions Leech (0.3-0.5)% of Damage as Life", "minion_life_leech_from_any_damage_permyriad", "g", 40.0),
        "Minions Leech 0.4% of Damage as Life"
    );
    assert_eq!(fill_roll("(1-2) seconds", "some_duration_ms", "g", 1500.0), "1.5 seconds");
    assert_eq!(fill_roll("+5 to Devotion", "base_devotion", "d", 5.0), "+5 to Devotion", "fixed text as is");
}

// ---------------------------------------------------------------- tree (B1: tree.rs)

#[test]
fn tree_has_21_sockets_and_the_large_radius() {
    let t = tree();
    assert_eq!(t.sockets.len(), 21);
    assert_eq!(t.radius, LARGE_RADIUS);
    assert_eq!(t.nodes.len(), 2321);
    assert_eq!(t.edges.len(), 2317);
    assert!(t.edges.iter().any(|e| e.arc.is_some()) && t.edges.iter().any(|e| e.arc.is_none()));
    assert!(t.nodes.windows(2).all(|w| w[0].id < w[1].id), "nodes sorted by id");
    assert_eq!(t.node(INSTABILITY).map(|n| n.name.as_str()), Some("Instability"));
    assert_eq!(t.node(EAGLE_EYE).map(|n| n.kind), Some(NodeKind::Notable));
    assert_eq!(t.node(999_999), None);
    let mut order = t.socket_order();
    assert_eq!(order.len(), 21);
    order.sort();
    let mut ids: Vec<u32> = t.sockets.iter().map(|s| s.id).collect();
    ids.sort();
    assert_eq!(order, ids, "socket_order is every socket once");
}

#[test]
fn socket_61419_radius() {
    let t = tree();
    let r = t.nodes_in_radius(61419);
    assert_eq!(r.len(), 97);
    assert_eq!(r.iter().filter(|n| n.kind == NodeKind::Notable).count(), 22);
    assert_eq!(r.iter().filter(|n| n.kind == NodeKind::Keystone).count(), 4);
    assert!(r.iter().all(|n| matches!(n.kind, NodeKind::Small | NodeKind::Notable | NodeKind::Keystone)));
    assert!(r.windows(2).all(|w| w[0].id < w[1].id), "sorted by id");
    assert!(r.iter().any(|n| n.id == INSTABILITY));
    assert!(t.nodes_in_radius(28475).iter().any(|n| n.id == EAGLE_EYE));
    assert!(t.nodes_in_radius(12345).is_empty(), "unknown socket");
}

/// The radius lists match the geometry (distance to the socket <= 1800) for every socket.
#[test]
fn radius_lists_match_the_geometry() {
    let t = tree();
    assert_eq!(t.sockets.len(), 21);
    for s in &t.sockets {
        let mut geo: Vec<u32> = t
            .nodes
            .iter()
            .filter(|n| matches!(n.kind, NodeKind::Small | NodeKind::Notable | NodeKind::Keystone))
            .filter(|n| (n.x - s.x).hypot(n.y - s.y) <= t.radius)
            .map(|n| n.id)
            .collect();
        geo.sort();
        let got: Vec<u32> = t.nodes_in_radius(s.id).iter().map(|n| n.id).collect();
        assert_eq!(got, geo, "socket {}", s.id);
        assert_eq!(s.nodes_in_radius, geo, "socket {} stored list", s.id);
    }
}

#[test]
fn bad_tree_json_is_an_error() {
    assert!(TreeData::from_json("not json").is_err());
}

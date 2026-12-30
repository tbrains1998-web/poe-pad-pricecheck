//! v4 checklist: "What do you want?" list + best-seed search (owner: foundation; B2 makes these pass, needs B1's data).
//! Expected seeds/scores: worked out from the PoB tables with recon/jewel/data/decode_jewel.py, PoB finder rules
//! (TreeTab.lua:2541-2700: skip class starts, sockets, keystones; jewels 2-6 notables only, GV every node,
//! GV score = weight x roll). No network.
mod jewel_common;
use jewel_common::*;
use poe_pad_pricecheck::jewel::search::{any_seed_works, best_seeds, catalogue, keystones};
use poe_pad_pricecheck::jewel::*;

// ---------------------------------------------------------------- keystones + catalogue

#[test]
fn keystones_are_the_23_rows() {
    let k = keystones();
    assert_eq!(k.len(), 23);
    let file: Vec<Keystone> = serde_json::from_str(&std::fs::read_to_string(data_folder().join("keystones.json")).unwrap()).unwrap();
    assert_eq!(k, file);
}

#[test]
fn ignore_attribute_requirements_is_elegant_hubris_caspiro_any_seed() {
    let list = catalogue(&data());
    let item = list
        .iter()
        .find(|w| w.label.to_lowercase().starts_with("ignore attribute requirements"))
        .unwrap_or_else(|| panic!("no 'Ignore attribute requirements' row in {} rows", list.len()));
    assert_eq!(item.jewel, Jewel::ElegantHubris);
    assert_eq!(item.want, Want::Keystone(Conqueror::Caspiro));
    assert!(any_seed_works(&item.want));
    let d = item.detail.to_lowercase();
    assert!(d.contains("elegant hubris") && d.contains("caspiro") && d.contains("any seed"), "detail: {}", item.detail);
}

#[test]
fn catalogue_keystones_first_current_then_legacy_then_effects() {
    let list = catalogue(&data());
    assert!(list.len() > 23 + 100, "keystones + notables/effects, got {}", list.len());
    let conq: Vec<Conqueror> = list
        .iter()
        .take(23)
        .map(|w| match w.want {
            Want::Keystone(c) => c,
            ref other => panic!("row {} is not a keystone: {other:?}", w.label),
        })
        .collect();
    assert!(conq[..18].iter().all(|c| !c.legacy()), "18 current names first: {conq:?}");
    assert!(conq[18..].iter().all(|c| c.legacy()), "then the 5 legacy names: {conq:?}");
    let mut uniq = conq.clone();
    uniq.sort();
    uniq.dedup();
    assert_eq!(uniq.len(), 23, "each conqueror once");
    for w in &list[..23] {
        let Want::Keystone(c) = w.want else { unreachable!() };
        assert_eq!(w.jewel, c.jewel(), "{}", w.label);
        assert!(!w.label.trim().is_empty());
    }
    // after the keystones: effects only, never a keystone again, every one of a real (non-Abyss) jewel
    let mut ids = vec![];
    for w in &list[23..] {
        let Want::Effect(id) = &w.want else { panic!("keystone after the first 23 rows: {w:?}") };
        assert!(!id.contains("_keystone_"), "keystone twice: {id}");
        assert_eq!(Jewel::from_pob_id(id), Some(w.jewel), "{id}");
        assert!(!w.label.trim().is_empty(), "{id}");
        ids.push(id.as_str());
    }
    for want in ["eternal_notable_shock_1", "kalguur_notable_19", "karui_notable_add_armour", "vaal_notable_block_2"] {
        assert!(ids.contains(&want), "{want} missing from the list");
    }
    assert!(!ids.iter().any(|i| i.starts_with("abyss")), "no Abyss jewels");
}

#[test]
fn only_keystones_are_any_seed() {
    assert!(any_seed_works(&Want::Keystone(Conqueror::Caspiro)));
    assert!(!any_seed_works(&Want::Effect("eternal_notable_shock_1".into())));
}

// ---------------------------------------------------------------- best seeds

fn wants(w: &[(&str, f64)]) -> Vec<(String, f64)> {
    w.iter().map(|(a, b)| (a.to_string(), *b)).collect()
}

fn check_order(hits: &[SeedHit], jewel: Jewel) {
    assert!(hits.windows(2).all(|w| w[0].score >= w[1].score), "best score first");
    for h in hits {
        assert!(h.score > 0.0, "score 0 left out");
        assert!(jewel.seed_offset(h.seed).is_some(), "{} is not an in-game {} seed", h.seed, jewel.name());
        assert!(!h.matches.is_empty(), "seed {}", h.seed);
    }
}

/// Elegant Hubris in socket 61419 (22 notables), shock x2 + physical x1.
#[test]
fn eh_best_seeds_socket_61419() {
    let t = tree();
    let w = wants(&[("eternal_notable_shock_1", 2.0), ("eternal_notable_physical_damage_1", 1.0)]);
    let hits = best_seeds(&mut data(), &t, Jewel::ElegantHubris, 61419, &w, 5);
    assert_eq!(hits.len(), 5, "{hits:?}");
    check_order(&hits, Jewel::ElegantHubris);
    assert_eq!(hits[0].score, 11.0);
    assert_eq!(hits[1].score, 11.0);
    assert_eq!(sorted(&[hits[0].seed, hits[1].seed]), [38040, 133260], "the two best seeds (in-game numbers)");
    assert_eq!(hits[2].score, 10.0);
    for h in &hits {
        let s: f64 = h.matches.iter().map(|m| if m.effect_id == "eternal_notable_shock_1" { 2.0 } else { 1.0 }).sum();
        assert_eq!(s, h.score, "score = sum of weights of the matches, seed {}", h.seed);
        for m in &h.matches {
            assert!(w.iter().any(|(id, _)| *id == m.effect_id), "{m:?}");
            assert_eq!(t.node(m.node).map(|n| n.name.as_str()), Some(m.node_name.as_str()));
            assert!(!m.text.is_empty());
        }
    }
}

#[test]
fn eh_every_scoring_seed_and_seed_2000() {
    let t = tree();
    let w = wants(&[("eternal_notable_shock_1", 2.0), ("eternal_notable_physical_damage_1", 1.0)]);
    let hits = best_seeds(&mut data(), &t, Jewel::ElegantHubris, 61419, &w, 100_000);
    assert_eq!(hits.len(), 5355, "seeds with a score > 0");
    check_order(&hits, Jewel::ElegantHubris);
    let h = hits.iter().find(|h| h.seed == 2000).expect("seed 2000 scores");
    assert_eq!(h.score, 3.0);
    let m = h.matches.iter().find(|m| m.node == INSTABILITY).expect("Instability matches at 2000");
    assert_eq!((m.node_name.as_str(), m.effect_id.as_str()), ("Instability", "eternal_notable_shock_1"));
}

/// Glorious Vanity looks at every node in the radius (smalls too) and scores weight x roll.
#[test]
fn gv_best_seeds_weight_times_roll() {
    let t = tree();
    let w = wants(&[("vaal_small_life", 1.0)]);
    let hits = best_seeds(&mut data(), &t, Jewel::GloriousVanity, 61419, &w, 3);
    assert_eq!(hits.len(), 3);
    check_order(&hits, Jewel::GloriousVanity);
    assert_eq!((hits[0].seed, hits[0].score), (7632, 37.0));
    assert_eq!((hits[1].seed, hits[1].score), (3969, 33.0));
    assert_eq!(hits[2].score, 32.0);
    let all = best_seeds(&mut data(), &t, Jewel::GloriousVanity, 61419, &w, 100_000);
    assert_eq!(all.len(), 7618);
    assert_eq!(all.iter().find(|h| h.seed == 2000).map(|h| h.score), Some(24.0));
}

#[test]
fn best_seeds_empty_cases() {
    let t = tree();
    let w = wants(&[("eternal_notable_shock_1", 1.0)]);
    assert!(best_seeds(&mut data(), &t, Jewel::ElegantHubris, 12345, &w, 5).is_empty(), "unknown socket");
    assert!(best_seeds(&mut data(), &t, Jewel::ElegantHubris, 61419, &[], 5).is_empty(), "no wants");
    assert!(best_seeds(&mut data(), &t, Jewel::ElegantHubris, 61419, &w, 0).is_empty(), "max 0");
    assert!(best_seeds(&mut data(), &t, Jewel::LethalPride, 61419, &w, 5).is_empty(), "effect of another jewel");
    let mut none = poe_pad_pricecheck::jewel::data::TimelessData::default();
    assert!(best_seeds(&mut none, &t, Jewel::ElegantHubris, 61419, &w, 5).is_empty(), "no data");
    // and the same search with data does find something (so the empty answers above mean something)
    assert!(!best_seeds(&mut data(), &t, Jewel::ElegantHubris, 61419, &w, 5).is_empty());
}

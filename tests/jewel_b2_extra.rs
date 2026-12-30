//! Extra B2 checks (owner: B2): catalogue rows are unique and readable, explain text for a real socket.
mod jewel_common;
use jewel_common::*;
use poe_pad_pricecheck::jewel::explain::explain;
use poe_pad_pricecheck::jewel::search::{best_seeds, catalogue};
use poe_pad_pricecheck::jewel::*;

#[test]
fn catalogue_ids_unique_and_no_dead_rows() {
    let list = catalogue(&data());
    let mut ids: Vec<&str> = list.iter().filter_map(|w| if let Want::Effect(id) = &w.want { Some(id.as_str()) } else { None }).collect();
    let n = ids.len();
    ids.sort();
    ids.dedup();
    assert_eq!(ids.len(), n, "one row per id");
    for bad in ["eternal_small_blank", "karui_small_strength", "templar_devotion_node", "vaal_notable_random_offense"] {
        assert!(!ids.contains(&bad), "{bad} can never be found by a seed search");
    }
    assert!(ids.contains(&"vaal_small_life") && ids.contains(&"templar_notable_devotion"));
    for w in &list {
        assert!(!w.label.contains('\n') && !w.detail.is_empty(), "{w:?}");
    }
}

/// Every jewel finds something in socket 61419 for its first notable row, and each match text names the node.
#[test]
fn every_jewel_finds_seeds() {
    let t = tree();
    let list = catalogue(&data());
    for j in Jewel::ALL {
        let Some(Want::Effect(id)) = list.iter().find(|w| w.jewel == j && matches!(w.want, Want::Effect(_))).map(|w| w.want.clone()) else {
            panic!("no effect row for {}", j.name())
        };
        let hits = best_seeds(&mut data(), &t, j, 61419, &[(id.clone(), 1.0)], 3);
        assert!(!hits.is_empty(), "{} {id}", j.name());
        let m = &hits[0].matches[0];
        assert!(m.text.starts_with(&m.node_name), "{m:?}");
    }
}

#[test]
fn explain_lists_smalls_in_one_line() {
    let t = tree();
    for (j, seed, c) in [(Jewel::LethalPride, 12000, Conqueror::Kaom), (Jewel::GloriousVanity, 2000, Conqueror::Doryani)] {
        let e = explain(&JewelInfo { jewel: j, seed, conqueror: Some(c) }, &mut data(), Some(&t), Some(61419));
        println!("{}\n  {}", e.title, e.lines.join("\n  "));
        assert_eq!(e.lines.iter().filter(|l| l.starts_with("Small passives:")).count(), 1, "{e:?}");
    }
}

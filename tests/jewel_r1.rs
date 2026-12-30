//! v4 round 1 fixes (owner: r1 core fixer): M-o / M-p want labels, M-k converter output is stable. No network.
mod jewel_common;
use jewel_common::*;
use poe_pad_pricecheck::jewel::data::{INDEX_FILE, LEGION_FILE};
use poe_pad_pricecheck::jewel::search::catalogue;
use poe_pad_pricecheck::jewel::tree::TREE_FILE;
use poe_pad_pricecheck::jewel::*;
use std::collections::HashSet;

/// M-o: every row of the "What do you want?" list has its own words; M-p: trimmed, no PoB "(7-12)" ranges.
#[test]
fn want_labels_unique_and_plain() {
    let list = catalogue(&data());
    let mut seen = HashSet::new();
    for w in &list {
        assert!(seen.insert(w.label.to_lowercase()), "label twice: {:?}", w.label);
        assert_eq!(w.label, w.label.trim(), "{w:?}");
        assert!(!w.label.contains("(") || !w.label.split('(').skip(1).any(|p| p.starts_with(|c: char| c.is_ascii_digit())), "range left: {:?}", w.label);
        assert!(!w.detail.contains(" ,") && !w.detail.contains("  "), "untrimmed name: {:?}", w.detail);
    }
    let life: Vec<&str> = list.iter().filter(|w| w.label.starts_with("4% increased maximum Life")).map(|w| w.label.as_str()).collect();
    assert!(life.contains(&"4% increased maximum Life (Lethal Pride)") && life.contains(&"4% increased maximum Life (Brutal Restraint)"), "{life:?}");
    assert!(list.iter().any(|w| w.label == "7-12% increased Fire Damage"), "GV small fire damage shown as 7-12%");
}

/// M-k: two converter runs give byte-identical files, equal to the shipped data/timeless files.
#[test]
fn converter_output_is_stable_and_shipped() {
    let pob = data_folder().join("pob");
    let base = std::env::temp_dir().join(format!("jewel_convert_r1_{}", std::process::id()));
    let mut outs = Vec::new();
    for k in 0..2 {
        let out = base.join(k.to_string());
        std::fs::create_dir_all(&out).unwrap();
        let st = std::process::Command::new(env!("CARGO_BIN_EXE_jewel_convert")).arg(&pob).arg(&out).status().unwrap();
        assert!(st.success(), "jewel_convert run {k}");
        outs.push(out);
    }
    for f in [LEGION_FILE, INDEX_FILE, TREE_FILE] {
        let a = std::fs::read(outs[0].join(f)).unwrap();
        assert!(a == std::fs::read(outs[1].join(f)).unwrap(), "{f} differs between two runs");
        assert!(a == std::fs::read(data_folder().join(f)).unwrap(), "{f}: shipped file is not the converter output (re-run it)");
    }
    let _ = std::fs::remove_dir_all(&base);
}

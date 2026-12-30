//! B1 extra check: 360 random (jewel, seed, node) cases decoded by recon/jewel/data/decode_jewel.py (the reference)
//! must decode the same here. Cases file made once with a throwaway script (seed 7, 60 per jewel, smalls + notables).
use poe_pad_pricecheck::jewel::data::TimelessData;
use poe_pad_pricecheck::jewel::{data_folder, Jewel, NodeKind, TreeNode};
use serde::Deserialize;

#[derive(Deserialize)]
struct Case {
    jewel: u8,
    seed: u32,
    node: u32,
    name: String,
    notable: bool,
    /// "ADDED <dn> [<id>]" / "REPLACED by <dn> [<id>]" / "ADDED" (fixed small) / "REPLACED by <dn> (blank)"
    kind: String,
    lines: Vec<String>,
}

#[test]
fn matches_the_python_reference() {
    let cases: Vec<Case> = serde_json::from_str(include_str!("jewel_data_extra_cases.json")).unwrap();
    assert_eq!(cases.len(), 360);
    let mut d = TimelessData::load(&data_folder()).unwrap();
    for c in &cases {
        let j = Jewel::ALL[c.jewel as usize - 1];
        let kind = if c.notable { NodeKind::Notable } else { NodeKind::Small };
        let n = TreeNode { id: c.node, name: c.name.clone(), kind, x: 0.0, y: 0.0 };
        let e = d.effect(j, c.seed, None, &n).unwrap_or_else(|| panic!("{} {} {}: no effect", j.name(), c.seed, c.node));
        let what = format!("{} {} node {} '{}': {:?} vs {:?}", j.name(), c.seed, c.node, c.name, e, c.kind);
        assert_eq!(e.replaced, c.kind.starts_with("REPLACED"), "{what}");
        if let Some(rest) = c.kind.strip_prefix("REPLACED by ") {
            let name = rest.split(" [").next().unwrap().trim_end_matches(" (blank)");
            assert_eq!(e.name, name, "{what}");
        }
        if let Some(id) = c.kind.split('[').nth(1).map(|s| s.trim_end_matches(']')) {
            if !id.starts_with("vaal_notable_random") {
                assert_eq!(e.effects.iter().map(|x| x.id.as_str()).collect::<Vec<_>>(), [id], "{what}");
            }
        }
        let mut got: Vec<String> = e.effects.iter().flat_map(|x| x.lines.clone()).collect();
        let mut want = c.lines.clone();
        got.sort();
        want.sort();
        assert_eq!(got, want, "{what}");
    }
}

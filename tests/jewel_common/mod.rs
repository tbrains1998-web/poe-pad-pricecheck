//! Shared helpers for the v4 jewel tests (owner: foundation). No network.
//! The timeless data is loaded ONCE per test binary (Glorious Vanity is ~52 MB unpacked).
#![allow(dead_code)]

use poe_pad_pricecheck::jewel::data::TimelessData;
use poe_pad_pricecheck::jewel::{data_folder, Effect, Jewel, NodeEffect, NodeKind, TreeData, TreeNode};
use std::sync::{Mutex, MutexGuard, OnceLock};

static DATA: OnceLock<Mutex<TimelessData>> = OnceLock::new();

/// The shared TimelessData (a failed test never poisons it for the others).
pub fn data() -> MutexGuard<'static, TimelessData> {
    DATA.get_or_init(|| Mutex::new(TimelessData::load(&data_folder()).expect("TimelessData::load(data/timeless)")))
        .lock()
        .unwrap_or_else(|e| e.into_inner())
}

pub fn tree() -> TreeData {
    TreeData::load(&data_folder()).expect("TreeData::load(data/timeless)")
}

/// A tree node built by hand (data tests must not depend on tree.rs).
pub fn node(id: u32, name: &str, kind: NodeKind) -> TreeNode {
    TreeNode { id, name: name.into(), kind, x: 0.0, y: 0.0 }
}

pub fn notable(id: u32, name: &str) -> TreeNode {
    node(id, name, NodeKind::Notable)
}

pub fn small(id: u32, name: &str) -> TreeNode {
    node(id, name, NodeKind::Small)
}

/// Tree nodes used by the cross-checked cases (ids from PoB TreeData/3_30/tree.lua).
pub const INSTABILITY: u32 = 20528;
pub const EAGLE_EYE: u32 = 2225;
/// A plain "+10 Strength" small passive and an "Evasion" small passive.
pub const STRENGTH_SMALL: u32 = 476;
pub const EVASION_SMALL: u32 = 94;

/// `data().effect(...)`, with a clear panic when nothing comes back.
pub fn effect_of(jewel: Jewel, seed: u32, conq: Option<poe_pad_pricecheck::jewel::Conqueror>, n: &TreeNode) -> NodeEffect {
    data()
        .effect(jewel, seed, conq, n)
        .unwrap_or_else(|| panic!("{} seed {seed}: no effect on node {} '{}'", jewel.name(), n.id, n.name))
}

pub fn ids(e: &NodeEffect) -> Vec<String> {
    e.effects.iter().map(|x| x.id.clone()).collect()
}

/// All stat lines of all effects, in order.
pub fn lines(e: &NodeEffect) -> Vec<String> {
    e.effects.iter().flat_map(|x: &Effect| x.lines.clone()).collect()
}

pub fn sorted<T: Ord + Clone>(v: &[T]) -> Vec<T> {
    let mut v = v.to_vec();
    v.sort();
    v
}

pub fn strs(v: &[&str]) -> Vec<String> {
    v.iter().map(|s| s.to_string()).collect()
}

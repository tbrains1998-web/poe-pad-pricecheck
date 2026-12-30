//! One-time converter (owner: B1), run again each league when PoB updates its data:
//!   cargo run --release --bin jewel_convert -- <pob dir> <out dir>
//! <pob dir> holds LegionPassives.lua, NodeIndexMapping.lua, tree.lua (copies in data/timeless/pob/);
//! <out dir> = data/timeless. Writes legion.json (jewel::data::LegionFile), node_index.json (jewel::data::IndexFile)
//! and tree.json (tree-compact shape, see jewel/tree.rs; rules of recon/jewel/tree/make_compact.py).

use poe_pad_pricecheck::jewel::data::{IndexFile, LegionFile, LegionRaw, StatInfo, ADDITIONS, INDEX_FILE, LEGION_FILE};
use poe_pad_pricecheck::jewel::tree::{LARGE_RADIUS, TREE_FILE};
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.len() != 2 {
        eprintln!("usage: jewel_convert <pob dir> <out dir>");
        std::process::exit(2);
    }
    if let Err(e) = run(Path::new(&args[0]), Path::new(&args[1])) {
        eprintln!("jewel_convert: {e}");
        std::process::exit(1);
    }
}

/// JSON with every object's keys sorted (M-k): the HashMaps in the file types would give a new key order each run.
/// Going through `Value` sorts them, because serde_json's Map is a BTreeMap (no "preserve_order" feature).
fn stable_json<T: serde::Serialize>(v: &T) -> Result<String, String> {
    serde_json::to_value(v).and_then(|v| serde_json::to_string(&v)).map_err(|e| e.to_string())
}

fn run(pob: &Path, out: &Path) -> Result<(), String> {
    let read = |name: &str| std::fs::read_to_string(pob.join(name)).map_err(|e| format!("{name}: {e}"));

    let legion = convert_legion(&parse_lua(&read("LegionPassives.lua")?)?)?;
    let index = convert_index(&read("NodeIndexMapping.lua")?)?;
    let tree = convert_tree(&parse_lua(&read("tree.lua")?)?)?;

    let write = |name: &str, v: String| std::fs::write(out.join(name), v).map_err(|e| format!("write {name}: {e}"));
    write(LEGION_FILE, stable_json(&legion)?)?;
    write(INDEX_FILE, stable_json(&index)?)?;
    write(TREE_FILE, stable_json(&tree)?)?;
    println!(
        "legion: {} additions + {} nodes; node index: {} nodes ({} notables); tree: {} nodes, {} edges, {} sockets",
        legion.additions.len(),
        legion.nodes.len(),
        index.nodes.len(),
        index.size_notable,
        tree["nodes"].as_array().map_or(0, |a| a.len()),
        tree["edges"].as_array().map_or(0, |a| a.len()),
        tree["sockets"].as_array().map_or(0, |a| a.len()),
    );
    Ok(())
}

// ---------------------------------------------------------------- tiny Lua table-literal reader

#[derive(Debug, Clone, PartialEq)]
enum Key {
    Int(i64),
    Str(String),
}

#[derive(Debug, Clone, PartialEq)]
enum Lua {
    Nil,
    Bool(bool),
    Num(f64),
    Str(String),
    Table(Vec<Lua>, Vec<(Key, Lua)>),
}

impl Lua {
    fn get(&self, name: &str) -> Option<&Lua> {
        match self {
            Lua::Table(_, map) => map.iter().find(|(k, _)| matches!(k, Key::Str(s) if s == name)).map(|(_, v)| v),
            _ => None,
        }
    }

    /// Lua 1-based index (positional or `[i] =`).
    fn geti(&self, i: i64) -> Option<&Lua> {
        match self {
            Lua::Table(arr, map) => {
                if i >= 1 && (i as usize) <= arr.len() {
                    return Some(&arr[i as usize - 1]);
                }
                map.iter().find(|(k, _)| *k == Key::Int(i)).map(|(_, v)| v)
            }
            _ => None,
        }
    }

    /// Integer-keyed entries (positional ones count from 1), sorted by key.
    fn int_entries(&self) -> Vec<(i64, &Lua)> {
        let mut v: Vec<(i64, &Lua)> = Vec::new();
        if let Lua::Table(arr, map) = self {
            v.extend(arr.iter().enumerate().map(|(i, x)| (i as i64 + 1, x)));
            v.extend(map.iter().filter_map(|(k, x)| if let Key::Int(i) = k { Some((*i, x)) } else { None }));
        }
        v.sort_by_key(|e| e.0);
        v
    }

    fn list(&self) -> Vec<&Lua> {
        self.int_entries().into_iter().map(|e| e.1).collect()
    }

    fn str_entries(&self) -> Vec<(&str, &Lua)> {
        match self {
            Lua::Table(_, map) => map.iter().filter_map(|(k, v)| if let Key::Str(s) = k { Some((s.as_str(), v)) } else { None }).collect(),
            _ => Vec::new(),
        }
    }

    fn as_str(&self) -> Option<&str> {
        if let Lua::Str(s) = self {
            Some(s)
        } else {
            None
        }
    }

    fn as_f64(&self) -> Option<f64> {
        match self {
            Lua::Num(n) => Some(*n),
            Lua::Str(s) => s.trim().parse().ok(),
            _ => None,
        }
    }

    /// Python-style truthiness (make_compact.py uses `n.get(...)` as a bool).
    fn truthy(&self) -> bool {
        match self {
            Lua::Nil | Lua::Bool(false) => false,
            Lua::Num(n) => *n != 0.0,
            Lua::Str(s) => !s.is_empty(),
            Lua::Table(a, m) => !a.is_empty() || !m.is_empty(),
            Lua::Bool(true) => true,
        }
    }
}

fn flag(t: &Lua, name: &str) -> bool {
    t.get(name).is_some_and(Lua::truthy)
}

/// Parse the table after the first `return` (PoB's generated data files).
fn parse_lua(text: &str) -> Result<Lua, String> {
    let start = text.find("return").ok_or("no `return` in lua file")? + 6;
    let mut p = Parser { s: text.as_bytes(), i: start };
    p.value()
}

struct Parser<'a> {
    s: &'a [u8],
    i: usize,
}

impl Parser<'_> {
    fn err<T>(&self, what: &str) -> Result<T, String> {
        let end = (self.i + 40).min(self.s.len());
        Err(format!("lua parse error at byte {}: {what} near {:?}", self.i, String::from_utf8_lossy(&self.s[self.i.min(end)..end])))
    }

    fn peek(&self) -> Option<u8> {
        self.s.get(self.i).copied()
    }

    fn ws(&mut self) {
        while let Some(c) = self.peek() {
            if c.is_ascii_whitespace() || c == b',' || c == b';' {
                self.i += 1;
            } else if self.s[self.i..].starts_with(b"--") {
                while self.peek().is_some_and(|c| c != b'\n') {
                    self.i += 1;
                }
            } else {
                break;
            }
        }
    }

    fn value(&mut self) -> Result<Lua, String> {
        self.ws();
        match self.peek() {
            None => self.err("unexpected end"),
            Some(b'{') => self.table(),
            Some(b'"') | Some(b'\'') => self.string().map(Lua::Str),
            Some(c) if c == b'-' || c.is_ascii_digit() || c == b'.' => self.number().map(Lua::Num),
            _ => {
                for (w, v) in [("true", Lua::Bool(true)), ("false", Lua::Bool(false)), ("nil", Lua::Nil)] {
                    if self.s[self.i..].starts_with(w.as_bytes()) {
                        self.i += w.len();
                        return Ok(v);
                    }
                }
                self.err("unknown value")
            }
        }
    }

    fn table(&mut self) -> Result<Lua, String> {
        self.i += 1; // {
        let (mut arr, mut map) = (Vec::new(), Vec::new());
        loop {
            self.ws();
            match self.peek() {
                None => return self.err("unclosed table"),
                Some(b'}') => {
                    self.i += 1;
                    return Ok(Lua::Table(arr, map));
                }
                Some(b'[') => {
                    self.i += 1;
                    let k = match self.value()? {
                        Lua::Str(s) => Key::Str(s),
                        Lua::Num(n) if n.fract() == 0.0 => Key::Int(n as i64),
                        _ => return self.err("bad table key"),
                    };
                    self.ws();
                    if self.peek() != Some(b']') {
                        return self.err("expected ]");
                    }
                    self.i += 1;
                    self.ws();
                    if self.peek() != Some(b'=') {
                        return self.err("expected =");
                    }
                    self.i += 1;
                    map.push((k, self.value()?));
                }
                Some(c) if c.is_ascii_alphabetic() || c == b'_' => {
                    // `name = value`, unless it is a bare true/false/nil value
                    let st = self.i;
                    let mut j = st;
                    while self.s.get(j).is_some_and(|c| c.is_ascii_alphanumeric() || *c == b'_') {
                        j += 1;
                    }
                    let mut k = j;
                    while self.s.get(k).is_some_and(|c| *c == b' ' || *c == b'\t') {
                        k += 1;
                    }
                    if self.s.get(k) == Some(&b'=') && self.s.get(k + 1) != Some(&b'=') {
                        let name = String::from_utf8_lossy(&self.s[st..j]).into_owned();
                        self.i = k + 1;
                        map.push((Key::Str(name), self.value()?));
                    } else {
                        arr.push(self.value()?);
                    }
                }
                Some(_) => arr.push(self.value()?),
            }
        }
    }

    fn string(&mut self) -> Result<String, String> {
        let q = self.s[self.i];
        self.i += 1;
        let mut out = Vec::new();
        loop {
            let Some(c) = self.peek() else { return self.err("unclosed string") };
            self.i += 1;
            if c == q {
                break;
            }
            if c == b'\\' {
                let Some(e) = self.peek() else { return self.err("bad escape") };
                self.i += 1;
                match e {
                    b'n' | b'\n' => out.push(b'\n'),
                    b't' => out.push(b'\t'),
                    b'r' => out.push(b'\r'),
                    b'\r' => {
                        if self.peek() == Some(b'\n') {
                            self.i += 1;
                        }
                        out.push(b'\n');
                    }
                    other => out.push(other),
                }
            } else {
                out.push(c);
            }
        }
        String::from_utf8(out).map_err(|e| format!("bad utf-8 in lua string: {e}"))
    }

    fn number(&mut self) -> Result<f64, String> {
        let st = self.i;
        if self.peek() == Some(b'-') {
            self.i += 1;
        }
        if self.s[self.i..].starts_with(b"0x") || self.s[self.i..].starts_with(b"0X") {
            self.i += 2;
            let h = self.i;
            while self.peek().is_some_and(|c| c.is_ascii_hexdigit()) {
                self.i += 1;
            }
            let v = i64::from_str_radix(std::str::from_utf8(&self.s[h..self.i]).unwrap_or(""), 16).map_err(|e| e.to_string())?;
            return Ok(if self.s[st] == b'-' { -v as f64 } else { v as f64 });
        }
        while let Some(c) = self.peek() {
            let exp_sign = (c == b'-' || c == b'+') && matches!(self.s.get(self.i.wrapping_sub(1)), Some(b'e') | Some(b'E'));
            if c.is_ascii_digit() || c == b'.' || c == b'e' || c == b'E' || exp_sign {
                self.i += 1;
            } else {
                break;
            }
        }
        let t = std::str::from_utf8(&self.s[st..self.i]).unwrap_or("");
        match t.parse::<f64>() {
            Ok(v) => Ok(v),
            Err(_) => self.err("bad number"),
        }
    }
}

// ---------------------------------------------------------------- LegionPassives.lua -> legion.json

fn strings(v: Option<&Lua>) -> Vec<String> {
    v.map(|t| t.list().into_iter().filter_map(|x| x.as_str().map(str::to_string)).collect()).unwrap_or_default()
}

/// PoB cuts a few lines mid-sentence ("... an Endurance, " + "Frenzy or Power Charge"): a line ending in a space
/// goes on with the next one.
fn join_split_lines(lines: Vec<String>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for l in lines {
        match out.last_mut() {
            Some(prev) if prev.ends_with(' ') => prev.push_str(&l),
            _ => out.push(l),
        }
    }
    for l in &mut out {
        *l = l.trim().to_string();
    }
    out
}

fn legion_raw(e: &Lua) -> Result<LegionRaw, String> {
    let id = e.get("id").and_then(Lua::as_str).ok_or("legion entry without id")?.to_string();
    let mut stats = HashMap::new();
    if let Some(st) = e.get("stats") {
        for (k, s) in st.str_entries() {
            let num = |n: &str| s.get(n).and_then(Lua::as_f64).unwrap_or(0.0);
            stats.insert(
                k.to_string(),
                StatInfo {
                    min: num("min"),
                    max: num("max"),
                    index: num("index") as u32,
                    fmt: s.get("fmt").and_then(Lua::as_str).unwrap_or("d").to_string(),
                },
            );
        }
    }
    Ok(LegionRaw {
        name: e.get("dn").and_then(Lua::as_str).unwrap_or("").trim().to_string(),
        lines: join_split_lines(strings(e.get("sd"))),
        sorted_stats: strings(e.get("sortedStats")),
        stats,
        keystone: flag(e, "ks"),
        notable: flag(e, "not"),
        id,
    })
}

fn convert_legion(root: &Lua) -> Result<LegionFile, String> {
    let part = |name: &str| -> Result<Vec<LegionRaw>, String> {
        root.get(name).ok_or(format!("LegionPassives.lua: no {name}"))?.list().into_iter().map(legion_raw).collect()
    };
    let f = LegionFile { additions: part("additions")?, nodes: part("nodes")? };
    if f.additions.len() != ADDITIONS as usize {
        return Err(format!("LegionPassives.lua: {} additions, expected {ADDITIONS} (update data::ADDITIONS)", f.additions.len()));
    }
    Ok(f)
}

// ---------------------------------------------------------------- NodeIndexMapping.lua -> node_index.json

fn convert_index(text: &str) -> Result<IndexFile, String> {
    let mut f = IndexFile { local_to_global: vec![HashMap::new(); 6], ..Default::default() };
    let num = |s: &str| s.trim().parse::<u64>().map_err(|e| format!("NodeIndexMapping.lua: bad number {s:?}: {e}"));
    for line in text.lines().map(str::trim) {
        if let Some(v) = line.strip_prefix("nodeIDList[\"sizeNotable\"] =") {
            f.size_notable = num(v)? as u32;
        } else if let Some(rest) = line.strip_prefix("nodeIDList[\"localIdToGlobalId\"][") {
            // J][A] = B  (skip `[J] = { }` and `[J]["size"] = N`)
            let Some((j, rest)) = rest.split_once("][") else { continue };
            let Some((a, b)) = rest.split_once("] =") else { continue };
            if a.starts_with('"') {
                continue;
            }
            let j = num(j)? as usize;
            if (1..=6).contains(&j) {
                // jewels 7-11 = Abyss, not used
                f.local_to_global[j - 1].insert(num(a)? as u8, num(b)? as u16);
            }
        } else if let Some(rest) = line.strip_prefix("nodeIDList[") {
            // ID] = { index = N, size = S }
            let Some((id, rest)) = rest.split_once(']') else { continue };
            let Ok(id) = id.parse::<u32>() else { continue }; // ["size"] etc.
            let field = |n: &str| -> Result<u64, String> {
                let v = rest.split(n).nth(1).ok_or(format!("node {id}: no {n}"))?;
                num(v.trim_start_matches([' ', '=']).split([',', ' ', '}']).next().unwrap_or(""))
            };
            f.nodes.insert(id, (field("index")? as u32, field("size")? as u32));
        }
    }
    if f.size_notable == 0 || f.nodes.is_empty() || f.local_to_global.iter().any(|m| m.is_empty()) {
        return Err("NodeIndexMapping.lua: sizeNotable / nodes / localIdToGlobalId missing".into());
    }
    Ok(f)
}

// ---------------------------------------------------------------- tree.lua -> tree.json (make_compact.py rules)

/// PoB PassiveTree.lua CalcOrbitAngles.
fn orbit_angles(n: usize) -> Vec<f64> {
    let deg: Vec<f64> = match n {
        16 => vec![0., 30., 45., 60., 90., 120., 135., 150., 180., 210., 225., 240., 270., 300., 315., 330.],
        40 => vec![
            0., 10., 20., 30., 40., 45., 50., 60., 70., 80., 90., 100., 110., 120., 130., 135., 140., 150., 160., 170., 180., 190., 200., 210.,
            220., 225., 230., 240., 250., 260., 270., 280., 290., 300., 310., 315., 320., 330., 340., 350.,
        ],
        _ => (0..n).map(|i| 360.0 * i as f64 / n as f64).collect(),
    };
    deg.into_iter().map(f64::to_radians).collect()
}

fn round1(x: f64) -> f64 {
    format!("{x:.1}").parse().unwrap_or(x)
}

/// Whole numbers as JSON integers (like the Python output), others as floats.
fn num_json(x: f64) -> Value {
    if x.fract() == 0.0 && x.abs() < 1e15 {
        json!(x as i64)
    } else {
        json!(x)
    }
}

fn convert_tree(tree: &Lua) -> Result<Value, String> {
    let c = tree.get("constants").ok_or("tree.lua: no constants")?;
    let nums = |n: &str| -> Vec<f64> { c.get(n).map(|t| t.list().into_iter().filter_map(Lua::as_f64).collect()).unwrap_or_default() };
    let radii = nums("orbitRadii");
    let angles: Vec<Vec<f64>> = nums("skillsPerOrbit").into_iter().map(|n| orbit_angles(n as usize)).collect();
    let groups = tree.get("groups").ok_or("tree.lua: no groups")?;
    let nodes: BTreeMap<u32, &Lua> = tree
        .get("nodes")
        .ok_or("tree.lua: no nodes")?
        .int_entries()
        .into_iter()
        .filter(|(k, _)| *k >= 0)
        .map(|(k, v)| (k as u32, v))
        .collect();
    let int = |n: &Lua, k: &str| n.get(k).and_then(Lua::as_f64).map(|v| v as i64);
    let group_of = |n: &Lua| int(n, "group").and_then(|g| groups.geti(g));

    let mut pos: HashMap<u32, (f64, f64)> = HashMap::new();
    for (&id, n) in &nodes {
        let Some(g) = group_of(n) else { continue };
        let (orbit, oi) = (int(n, "orbit").unwrap_or(0) as usize, int(n, "orbitIndex").unwrap_or(0) as usize);
        let a = *angles.get(orbit).and_then(|v| v.get(oi)).ok_or(format!("node {id}: bad orbit {orbit}/{oi}"))?;
        let r = *radii.get(orbit).ok_or(format!("node {id}: bad orbit {orbit}"))?;
        let gx = g.get("x").and_then(Lua::as_f64).unwrap_or(0.0);
        let gy = g.get("y").and_then(Lua::as_f64).unwrap_or(0.0);
        pos.insert(id, (gx + a.sin() * r, gy - a.cos() * r));
    }
    let kind = |n: &Lua| -> &'static str {
        if n.get("classStartIndex").is_some_and(|v| *v != Lua::Nil) {
            "classStart"
        } else if flag(n, "isMastery") {
            "mastery"
        } else if flag(n, "isJewelSocket") {
            "socket"
        } else if flag(n, "isKeystone") {
            "keystone"
        } else if flag(n, "isNotable") {
            "notable"
        } else {
            "small"
        }
    };
    let keep: HashSet<u32> = nodes
        .iter()
        .filter(|(id, n)| {
            pos.contains_key(id)
                && !flag(n, "ascendancyName")
                && !flag(n, "isProxy")
                && !group_of(n).is_some_and(|g| flag(g, "isProxy"))
                && !flag(n, "isBlighted")
                && !flag(n, "isBloodline")
        })
        .map(|(id, _)| *id)
        .collect();
    let mut kept: Vec<u32> = keep.iter().copied().collect();
    kept.sort();

    let out_nodes: Vec<Value> = kept
        .iter()
        .map(|id| {
            let n = nodes[id];
            let (x, y) = pos[id];
            json!({"id": id, "name": n.get("name").and_then(Lua::as_str).unwrap_or(""), "kind": kind(n), "x": round1(x), "y": round1(y)})
        })
        .collect();

    let mut edges: Vec<Value> = Vec::new();
    let mut seen: HashSet<(u32, u32)> = HashSet::new();
    for &id in &kept {
        let n = nodes[&id];
        let links = n.get("out").map(Lua::list).unwrap_or_default().into_iter().chain(n.get("in").map(Lua::list).unwrap_or_default());
        for o in links {
            let Some(o) = o.as_f64().map(|v| v as u32) else { continue };
            if !keep.contains(&o) {
                continue;
            }
            let k = (id.min(o), id.max(o));
            if seen.contains(&k) {
                continue;
            }
            let (ka, kb) = (kind(n), kind(nodes[&o]));
            if [ka, kb].iter().any(|x| *x == "mastery" || *x == "classStart") {
                continue;
            }
            seen.insert(k);
            let (a, b) = (nodes[&k.0], nodes[&k.1]);
            let orbit = int(a, "orbit").unwrap_or(0);
            if int(a, "group") == int(b, "group") && orbit == int(b, "orbit").unwrap_or(0) && orbit > 0 {
                let g = group_of(a).ok_or("edge without group")?;
                let gx = g.get("x").and_then(Lua::as_f64).unwrap_or(0.0);
                let gy = g.get("y").and_then(Lua::as_f64).unwrap_or(0.0);
                edges.push(json!([k.0, k.1, round1(gx), round1(gy), num_json(radii[orbit as usize])]));
            } else {
                edges.push(json!([k.0, k.1]));
            }
        }
    }

    // sockets: main tree, normal or outer large cluster (expansionJewel size 2); not cluster-inner, not charm
    let large = LARGE_RADIUS as f64;
    let mut sockets: Vec<Value> = Vec::new();
    for sid in tree.get("jewelSlots").ok_or("tree.lua: no jewelSlots")?.list().into_iter().filter_map(Lua::as_f64) {
        let sid = sid as u32;
        let Some(n) = nodes.get(&sid) else { continue };
        let ej = n.get("expansionJewel").filter(|e| e.truthy());
        if !keep.contains(&sid)
            || n.get("name").and_then(Lua::as_str) == Some("Charm Socket")
            || ej.is_some_and(|e| e.get("size").and_then(Lua::as_f64) != Some(2.0))
        {
            continue;
        }
        let (sx, sy) = pos[&sid];
        let inr: Vec<u32> = kept
            .iter()
            .copied()
            .filter(|id| matches!(kind(nodes[id]), "small" | "notable" | "keystone"))
            .filter(|id| {
                let (x, y) = pos[id];
                (x - sx).powi(2) + (y - sy).powi(2) <= large * large
            })
            .collect();
        sockets.push(json!({"id": sid, "x": round1(sx), "y": round1(sy), "outer": ej.is_some(), "nodes_in_radius": inr}));
    }
    if sockets.is_empty() || out_nodes.is_empty() {
        return Err("tree.lua: no nodes / sockets found".into());
    }
    Ok(json!({
        "source": "PathOfBuilding src/TreeData/3_30/tree.lua (MIT code; game data (c) Grinding Gear Games)",
        "timeless_radius": num_json(large),
        "nodes": out_nodes,
        "edges": edges,
        "sockets": sockets,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lua_reader_basics() {
        let t = parse_lua("-- c\nreturn { [\"a\"] = { [1] = \"x\\\ny\", [2] = 'q' }, b = -1.5e2, [7] = true, 3, nil, x = { } }").unwrap();
        assert_eq!(strings(t.get("a")), ["x\ny", "q"]);
        assert_eq!(t.get("b"), Some(&Lua::Num(-150.0)));
        assert_eq!(t.geti(7), Some(&Lua::Bool(true)));
        assert_eq!(t.geti(1), Some(&Lua::Num(3.0)));
        assert!(!t.get("x").unwrap().truthy());
        assert!(parse_lua("return { \"open").is_err());
    }

    #[test]
    fn index_lines() {
        let f = convert_index(
            "nodeIDList = { }\nnodeIDList[\"size\"] = 2\nnodeIDList[\"sizeNotable\"] = 1\nnodeIDList[6] = { index = 0, size = 28419 }\n\
             nodeIDList[\"localIdToGlobalId\"][1][3] = 30\nnodeIDList[\"localIdToGlobalId\"][2][4] = 40\nnodeIDList[\"localIdToGlobalId\"][3][4] = 40\n\
             nodeIDList[\"localIdToGlobalId\"][4][4] = 40\nnodeIDList[\"localIdToGlobalId\"][5][4] = 40\nnodeIDList[\"localIdToGlobalId\"][6][4] = 40\n\
             nodeIDList[\"localIdToGlobalId\"][11][121] = 717\n",
        )
        .unwrap();
        assert_eq!(f.size_notable, 1);
        assert_eq!(f.nodes[&6], (0, 28419));
        assert_eq!(f.local_to_global[0][&3], 30);
        assert_eq!(f.local_to_global.len(), 6);
    }

    #[test]
    fn split_lines_joined() {
        let v = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(join_split_lines(v(&["A", "an Endurance, ", "Frenzy"])), v(&["A", "an Endurance, Frenzy"]));
        assert_eq!(join_split_lines(v(&["A", "B"])), v(&["A", "B"]));
    }
}

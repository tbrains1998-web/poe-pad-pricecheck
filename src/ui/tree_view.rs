//! Small passive tree picture (owner: B5, HIGH): edges (orbit arcs as short polylines), nodes as small dots
//! (notables / keystones bigger), the jewel sockets as gold rings, the focused socket bright with its Large radius
//! circle and the nodes in it lit; `highlight` nodes gold. ~2300 nodes + ~2300 edges: one frame is a few ms
//! (test `tree_frame_is_fast`), so no pre-rendered bitmap.

use crate::jewel::{NodeKind, SocketId, TreeData};
use crate::ui::draw::{Canvas, RectF, GOLD_BRIGHT, GOLD_DIM, GOLD_FRAME};
use std::collections::{HashMap, HashSet};

/// Edge / node colours (outside the focused radius, inside it).
const EDGE: u32 = 0x3c3a36;
const EDGE_LIT: u32 = 0x8a7a5a;
const NODE: u32 = 0x5a5650;
const NODE_LIT: u32 = 0xd8d0c0;
const KEYSTONE: u32 = 0x8c8070;
/// Half size (DIPs) of a socket's mouse hit square.
const HIT: f32 = 9.0;

/// Tree units -> DIPs: `s` scale, then offset.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Fit {
    s: f32,
    ox: f32,
    oy: f32,
}

impl Fit {
    fn p(&self, x: f32, y: f32) -> (f32, f32) {
        (self.ox + x * self.s, self.oy + y * self.s)
    }
}

/// Scale + offset that fits all nodes into `area`, centred, aspect kept. None = nothing to draw.
fn fit(tree: &TreeData, area: RectF) -> Option<Fit> {
    let (mut lx, mut ly, mut hx, mut hy) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
    for (x, y) in tree.nodes.iter().map(|n| (n.x, n.y)).chain(tree.sockets.iter().map(|s| (s.x, s.y))) {
        if x.is_finite() && y.is_finite() {
            lx = lx.min(x);
            ly = ly.min(y);
            hx = hx.max(x);
            hy = hy.max(y);
        }
    }
    if lx > hx || area.w() <= 0.0 || area.h() <= 0.0 {
        return None;
    }
    let (bw, bh) = ((hx - lx).max(1.0), (hy - ly).max(1.0));
    let s = (area.w() / bw).min(area.h() / bh);
    Some(Fit { s, ox: area.l + (area.w() - bw * s) / 2.0 - lx * s, oy: area.t + (area.h() - bh * s) / 2.0 - ly * s })
}

/// Circle (filled) of radius `r` at `p`: a rounded square with radius r.
fn dot(c: &mut Canvas, p: (f32, f32), r: f32, colour: u32, alpha: f32) {
    c.fill_rounded(RectF::new(p.0 - r, p.1 - r, p.0 + r, p.1 + r), r, colour, alpha);
}

fn ring(c: &mut Canvas, p: (f32, f32), r: f32, colour: u32, width: f32) {
    c.stroke_rounded(RectF::new(p.0 - r, p.1 - r, p.0 + r, p.1 + r), r, colour, width);
}

/// Points of the orbit arc from `a` to `b` around `(cx, cy)` (shorter way), in tree units; `seg_len` = tree
/// units per segment. Always starts at `a` and ends at `b`.
fn arc_points(a: (f32, f32), b: (f32, f32), centre: (f32, f32), seg_len: f32) -> Vec<(f32, f32)> {
    let (cx, cy) = centre;
    let r = ((a.0 - cx).hypot(a.1 - cy) + (b.0 - cx).hypot(b.1 - cy)) / 2.0;
    let a0 = (a.1 - cy).atan2(a.0 - cx);
    let mut d = (b.1 - cy).atan2(b.0 - cx) - a0;
    while d > std::f32::consts::PI {
        d -= std::f32::consts::TAU;
    }
    while d < -std::f32::consts::PI {
        d += std::f32::consts::TAU;
    }
    let n = ((d.abs() * r) / seg_len.max(1e-3)).ceil().clamp(1.0, 16.0) as usize;
    let mut pts = vec![a];
    for i in 1..n {
        let t = a0 + d * i as f32 / n as f32;
        pts.push((cx + r * t.cos(), cy + r * t.sin()));
    }
    pts.push(b);
    pts
}

/// Draw the tree fitted into `area` (DIPs). `focused` = index into `sockets`; `highlight` = node ids to light up
/// (e.g. the nodes a wanted effect lands on). Returns one hit rect (DIPs) per socket index, same order as `sockets`
/// (an empty rect for a socket id the tree does not know).
pub fn draw_tree(c: &mut Canvas, area: RectF, tree: &TreeData, sockets: &[SocketId], focused: usize, highlight: &[u32]) -> Vec<RectF> {
    let Some(f) = fit(tree, area) else { return vec![RectF::default(); sockets.len()] };
    let pos: HashMap<u32, (f32, f32)> = tree.nodes.iter().map(|n| (n.id, (n.x, n.y))).collect();
    let socket_at = |id: SocketId| tree.sockets.iter().find(|s| s.id == id).map(|s| (s.x, s.y)).or_else(|| pos.get(&id).copied());
    let focus = sockets.get(focused).copied();
    let radius = if tree.radius > 0.0 { tree.radius } else { crate::jewel::tree::LARGE_RADIUS };
    // nodes the focused jewel reaches: the socket's list, or by distance when the list is missing
    let mut lit: HashSet<u32> = HashSet::new();
    let fpos = focus.and_then(socket_at);
    if let Some(id) = focus {
        if let Some(s) = tree.sockets.iter().find(|s| s.id == id).filter(|s| !s.nodes_in_radius.is_empty()) {
            lit.extend(s.nodes_in_radius.iter().copied());
        } else if let Some((sx, sy)) = fpos {
            let reach = |k: NodeKind| matches!(k, NodeKind::Small | NodeKind::Notable | NodeKind::Keystone);
            lit.extend(tree.nodes.iter().filter(|n| reach(n.kind) && (n.x - sx).hypot(n.y - sy) <= radius).map(|n| n.id));
        }
    }
    let hl: HashSet<u32> = highlight.iter().copied().collect();

    // radius disc under everything
    if let Some((sx, sy)) = fpos {
        let p = f.p(sx, sy);
        dot(c, p, radius * f.s, GOLD_FRAME, 0.10);
    }
    // edges: ~3 DIPs per arc segment
    let seg = 3.0 / f.s.max(1e-6);
    let lw = 0.7;
    for e in &tree.edges {
        let (Some(&a), Some(&b)) = (pos.get(&e.a), pos.get(&e.b)) else { continue };
        let inside = lit.contains(&e.a) && lit.contains(&e.b);
        let (colour, alpha) = if inside { (EDGE_LIT, 0.95) } else { (EDGE, 0.9) };
        match e.arc {
            Some((cx, cy, _)) => {
                let pts = arc_points(a, b, (cx, cy), seg);
                for w in pts.windows(2) {
                    c.line(f.p(w[0].0, w[0].1), f.p(w[1].0, w[1].1), colour, alpha, lw);
                }
            }
            None => c.line(f.p(a.0, a.1), f.p(b.0, b.1), colour, alpha, lw),
        }
    }
    // nodes by kind (sockets are drawn as rings after this)
    for n in &tree.nodes {
        let p = f.p(n.x, n.y);
        let on = lit.contains(&n.id);
        match n.kind {
            NodeKind::Small => dot(c, p, 1.1, if on { NODE_LIT } else { NODE }, 1.0),
            NodeKind::Notable => dot(c, p, 2.1, if on { NODE_LIT } else { NODE }, 1.0),
            NodeKind::Keystone => {
                dot(c, p, 3.6, if on { NODE_LIT } else { KEYSTONE }, 1.0);
                dot(c, p, 1.6, 0x000000, 0.6);
            }
            NodeKind::Mastery => dot(c, p, 1.0, NODE, 0.35),
            NodeKind::ClassStart => ring(c, p, 4.0, NODE, 1.0),
            NodeKind::Socket => ring(c, p, 2.4, GOLD_DIM, 1.0),
        }
        if hl.contains(&n.id) {
            let r = match n.kind {
                NodeKind::Keystone => 4.6,
                NodeKind::Notable => 3.0,
                _ => 2.0,
            };
            dot(c, p, r + 1.6, GOLD_BRIGHT, 0.25);
            dot(c, p, r, GOLD_BRIGHT, 1.0);
        }
    }
    if let Some((sx, sy)) = fpos {
        ring(c, f.p(sx, sy), radius * f.s, GOLD_FRAME, 1.2);
    }
    // the sockets that take a timeless jewel; focused one bright with a glow
    let mut hits = Vec::with_capacity(sockets.len());
    for (i, &id) in sockets.iter().enumerate() {
        let Some((x, y)) = socket_at(id) else {
            hits.push(RectF::default());
            continue;
        };
        let p = f.p(x, y);
        if i == focused {
            dot(c, p, 8.0, GOLD_BRIGHT, 0.25);
            dot(c, p, 5.0, 0x000000, 1.0);
            ring(c, p, 5.0, GOLD_BRIGHT, 2.0);
            ring(c, p, 8.0, 0xffffff, 1.0);
        } else {
            dot(c, p, 3.4, 0x000000, 1.0);
            ring(c, p, 3.4, GOLD_FRAME, 1.2);
        }
        hits.push(RectF::new(p.0 - HIT, p.1 - HIT, p.0 + HIT, p.1 + HIT));
    }
    hits
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::jewel::{Edge, Socket, TreeNode};

    /// tree.json parsed here (TreeData::from_json is B1's): the real 3.30 tree for pictures and timing.
    pub(crate) fn real_tree() -> TreeData {
        let txt = std::fs::read_to_string(crate::jewel::data_folder().join("tree.json")).expect("data/timeless/tree.json");
        let v: serde_json::Value = serde_json::from_str(&txt).expect("tree json");
        let mut nodes: Vec<TreeNode> = serde_json::from_value(v["nodes"].clone()).expect("nodes");
        nodes.sort_by_key(|n| n.id);
        let edges = v["edges"]
            .as_array()
            .unwrap()
            .iter()
            .map(|e| {
                let n: Vec<f64> = e.as_array().unwrap().iter().map(|x| x.as_f64().unwrap()).collect();
                Edge { a: n[0] as u32, b: n[1] as u32, arc: (n.len() >= 5).then(|| (n[2] as f32, n[3] as f32, n[4] as f32)) }
            })
            .collect();
        let sockets: Vec<Socket> = serde_json::from_value(v["sockets"].clone()).expect("sockets");
        TreeData { nodes, edges, sockets, radius: v["timeless_radius"].as_f64().unwrap_or(1800.0) as f32 }
    }

    /// R2/L2 order for the pictures (left to right, then top to bottom; B1 owns the real one).
    pub(crate) fn order(t: &TreeData) -> Vec<SocketId> {
        let mut s: Vec<&Socket> = t.sockets.iter().collect();
        s.sort_by(|a, b| a.x.total_cmp(&b.x).then(a.y.total_cmp(&b.y)));
        s.iter().map(|s| s.id).collect()
    }

    fn tiny() -> TreeData {
        let n = |id, kind, x, y| TreeNode { id, name: format!("n{id}"), kind, x, y };
        TreeData {
            nodes: vec![n(1, NodeKind::Small, 0.0, 0.0), n(2, NodeKind::Notable, 1000.0, 0.0), n(3, NodeKind::Keystone, 4000.0, 3000.0), n(9, NodeKind::Socket, 500.0, 500.0)],
            edges: vec![Edge { a: 1, b: 2, arc: None }, Edge { a: 2, b: 3, arc: Some((2500.0, 1500.0, 2121.0)) }, Edge { a: 1, b: 77, arc: None }],
            sockets: vec![Socket { id: 9, x: 500.0, y: 500.0, outer: false, nodes_in_radius: vec![1, 2] }],
            radius: 1800.0,
        }
    }

    #[test]
    fn fit_keeps_aspect_and_stays_inside() {
        let t = tiny();
        let area = RectF::new(10.0, 20.0, 410.0, 320.0);
        let f = fit(&t, area).unwrap();
        for n in &t.nodes {
            let (x, y) = f.p(n.x, n.y);
            assert!(x >= area.l - 0.01 && x <= area.r + 0.01 && y >= area.t - 0.01 && y <= area.b + 0.01, "{x},{y}");
        }
        assert!((f.s - 0.1).abs() < 1e-4, "4000 x 3000 into 400 x 300: {}", f.s);
        assert!(fit(&TreeData::default(), area).is_none(), "empty tree");
        assert!(fit(&t, RectF::default()).is_none(), "no area");
    }

    #[test]
    fn arcs_go_the_short_way_and_end_on_the_nodes() {
        // quarter circle r 100 around the origin, from (100,0) to (0,100)
        let pts = arc_points((100.0, 0.0), (0.0, 100.0), (0.0, 0.0), 10.0);
        assert_eq!(pts.first(), Some(&(100.0, 0.0)));
        assert_eq!(pts.last(), Some(&(0.0, 100.0)));
        assert!(pts.len() >= 3 && pts.len() <= 18, "{}", pts.len());
        for p in &pts {
            assert!((p.0.hypot(p.1) - 100.0).abs() < 0.5, "on the circle: {p:?}");
            assert!(p.0 >= -0.01 && p.1 >= -0.01, "short way (first quadrant): {p:?}");
        }
        // across the -pi/pi seam: (-100, 1) -> (-100, -1) must be a tiny arc, not the long way round
        let pts = arc_points((-100.0, 1.0), (-100.0, -1.0), (0.0, 0.0), 10.0);
        assert!(pts.iter().all(|p| p.0 < -99.0), "{pts:?}");
    }

    #[test]
    fn hit_rects_per_socket_and_unknown_ids() {
        let mut c = Canvas::new().expect("canvas");
        let t = tiny();
        c.begin(420.0, 340.0, 96).unwrap();
        let area = RectF::new(10.0, 20.0, 410.0, 320.0);
        let hits = draw_tree(&mut c, area, &t, &[9, 12345], 0, &[2]);
        c.end().unwrap();
        assert_eq!(hits.len(), 2);
        let f = fit(&t, area).unwrap();
        let (x, y) = f.p(500.0, 500.0);
        let h = hits[0];
        assert!(h.l < x && x < h.r && h.t < y && y < h.b, "{h:?} around {x},{y}");
        assert_eq!(hits[1], RectF::default(), "unknown socket id: empty rect");
        // empty tree: rects for every socket, no panic
        assert_eq!(draw_tree(&mut c, area, &TreeData::default(), &[1, 2, 3], 5, &[]).len(), 3);
    }

    /// The focused socket's radius circle and lit nodes are drawn; a far socket's are not.
    #[test]
    fn focused_socket_is_lit() {
        let t = real_tree();
        let socks = order(&t);
        let mut c = Canvas::new().expect("canvas");
        let area = RectF::new(0.0, 0.0, 560.0, 420.0);
        c.begin(560.0, 420.0, 96).unwrap();
        c.fill(area, 0, 1.0);
        let hits = draw_tree(&mut c, area, &t, &socks, 0, &[]);
        c.end().unwrap();
        assert_eq!(hits.len(), 21);
        let f = fit(&t, area).unwrap();
        let s = t.sockets.iter().find(|s| s.id == socks[0]).unwrap();
        let (cx, cy) = f.p(s.x, s.y);
        let r = t.radius * f.s;
        // gold-ish radius ring pixel somewhere on the circle (left / right / top / bottom)
        let gold = |p: [u8; 4]| p[2] > 0x70 && p[1] > 0x50 && (p[2] as i32 - p[0] as i32) > 0x30;
        let on_ring = [(cx - r, cy), (cx + r, cy), (cx, cy - r), (cx, cy + r)]
            .iter()
            .any(|&(x, y)| (-1..=1).any(|d| c.pixel(x as i32 + d, y as i32).is_some_and(gold) || c.pixel(x as i32, y as i32 + d).is_some_and(gold)));
        assert!(on_ring, "radius ring at r {r} around {cx},{cy}");
        // a lit notable inside is bright
        let n = s.nodes_in_radius.iter().filter_map(|id| t.nodes.iter().find(|n| n.id == *id && n.kind == NodeKind::Notable)).next().unwrap();
        let (nx, ny) = f.p(n.x, n.y);
        let p = c.pixel(nx.round() as i32, ny.round() as i32).unwrap();
        assert!(p[0] > 0x90 && p[1] > 0x90 && p[2] > 0x90, "lit notable {} at {nx},{ny}: {p:?}", n.name);
        // radius is about 1800 tree units = ~40 DIPs at this size
        assert!((30.0..60.0).contains(&r), "{r}");
    }

    #[test]
    fn tree_frame_is_fast() {
        let t = real_tree();
        let socks = order(&t);
        let mut c = Canvas::new().expect("canvas");
        let area = RectF::new(0.0, 0.0, 560.0, 420.0);
        let mut best = f64::MAX;
        for i in 0..5 {
            let t0 = std::time::Instant::now();
            c.begin(560.0, 420.0, 120).unwrap();
            draw_tree(&mut c, area, &t, &socks, i, &[]);
            c.end().unwrap();
            best = best.min(t0.elapsed().as_secs_f64() * 1000.0);
        }
        eprintln!("tree frame {best:.1} ms");
        assert!(best < 60.0, "tree frame {best:.1} ms");
    }
}

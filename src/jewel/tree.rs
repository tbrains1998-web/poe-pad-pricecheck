//! Compact passive tree for the jewel finder (owner: B1). File: `data_folder()/tree.json`, same shape as
//! recon/jewel/tree/tree-compact.json: {"timeless_radius":1800, "nodes":[{id,name,kind,x,y}],
//! "edges":[[a,b] | [a,b,cx,cy,r] (arc)], "sockets":[{id,x,y,outer,nodes_in_radius}]} (21 main-tree sockets).
//! jewel_convert.rs writes the same shape again from PoB's tree.lua each league.

use super::{Edge, NodeKind, Socket, SocketId, TreeData, TreeNode};
use crate::types::{AppError, Result};
use serde::Deserialize;
use std::path::Path;

pub const TREE_FILE: &str = "tree.json";
/// Large jewel radius (PoB Data.lua jewelRadii "Large"), tree units from the socket centre.
pub const LARGE_RADIUS: f32 = 1800.0;

#[derive(Deserialize)]
struct RawTree {
    timeless_radius: Option<f32>,
    nodes: Vec<TreeNode>,
    #[serde(default)]
    edges: Vec<Vec<f64>>,
    #[serde(default)]
    sockets: Vec<Socket>,
}

impl TreeData {
    /// Parse tree.json text.
    pub fn from_json(json: &str) -> Result<TreeData> {
        let raw: RawTree = serde_json::from_str(json)?;
        let edges = raw
            .edges
            .iter()
            .map(|e| match e.as_slice() {
                [a, b] => Ok(Edge { a: *a as u32, b: *b as u32, arc: None }),
                [a, b, cx, cy, r] => Ok(Edge { a: *a as u32, b: *b as u32, arc: Some((*cx as f32, *cy as f32, *r as f32)) }),
                _ => Err(AppError::Parse(format!("tree.json: bad edge {e:?}"))),
            })
            .collect::<Result<Vec<Edge>>>()?;
        let mut nodes = raw.nodes;
        nodes.sort_by_key(|n| n.id);
        Ok(TreeData { nodes, edges, sockets: raw.sockets, radius: raw.timeless_radius.unwrap_or(LARGE_RADIUS) })
    }

    /// `dir/tree.json`.
    pub fn load(dir: &Path) -> Result<TreeData> {
        TreeData::from_json(&std::fs::read_to_string(dir.join(TREE_FILE))?)
    }

    pub fn node(&self, id: u32) -> Option<&TreeNode> {
        self.nodes.binary_search_by_key(&id, |n| n.id).ok().map(|i| &self.nodes[i])
    }

    /// Socket ids in a fixed order for R2/L2 jumping (left to right, then top to bottom).
    pub fn socket_order(&self) -> Vec<SocketId> {
        let mut s: Vec<&Socket> = self.sockets.iter().collect();
        s.sort_by(|a, b| a.x.total_cmp(&b.x).then(a.y.total_cmp(&b.y)).then(a.id.cmp(&b.id)));
        s.into_iter().map(|s| s.id).collect()
    }

    /// Nodes a timeless jewel in `socket` can change: small / notable / keystone within `radius`, sorted by id.
    /// Unknown socket -> empty.
    pub fn nodes_in_radius(&self, socket: SocketId) -> Vec<&TreeNode> {
        let Some(s) = self.sockets.iter().find(|s| s.id == socket) else { return Vec::new() };
        let mut v: Vec<&TreeNode> = s
            .nodes_in_radius
            .iter()
            .filter_map(|id| self.node(*id))
            .filter(|n| matches!(n.kind, NodeKind::Small | NodeKind::Notable | NodeKind::Keystone))
            .collect();
        v.sort_by_key(|n| n.id);
        v.dedup_by_key(|n| n.id);
        v
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SMALL: &str = r#"{"nodes":[{"id":5,"name":"B","kind":"notable","x":0,"y":0},{"id":2,"name":"A","kind":"small","x":10,"y":0},
        {"id":9,"name":"S","kind":"socket","x":0,"y":0},{"id":8,"name":"T","kind":"socket","x":-5,"y":3},{"id":7,"name":"M","kind":"mastery","x":1,"y":1}],
        "edges":[[2,5],[2,5,0,0,82]],
        "sockets":[{"id":9,"x":0,"y":0,"outer":false,"nodes_in_radius":[5,2,7,404]},{"id":8,"x":-5,"y":3,"outer":true,"nodes_in_radius":[]},
                   {"id":10,"x":-5,"y":-3,"outer":false,"nodes_in_radius":[]}]}"#;

    #[test]
    fn small_tree() {
        let t = TreeData::from_json(SMALL).unwrap();
        assert_eq!(t.radius, LARGE_RADIUS);
        assert_eq!(t.nodes.iter().map(|n| n.id).collect::<Vec<_>>(), [2, 5, 7, 8, 9]);
        assert_eq!(t.edges[1].arc, Some((0.0, 0.0, 82.0)));
        // mastery + unknown id dropped, sorted
        assert_eq!(t.nodes_in_radius(9).iter().map(|n| n.id).collect::<Vec<_>>(), [2, 5]);
        assert_eq!(t.socket_order(), [10, 8, 9]);
        assert!(TreeData::from_json(r#"{"nodes":[],"edges":[[1]]}"#).is_err());
    }
}

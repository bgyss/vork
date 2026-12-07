//! Closed collider topology and a rest-pose triangle hierarchy for sparse-grid solvers.
use super::BufferWords;
use anyhow::{ensure, Context, Result};
use std::collections::BTreeMap;
use vork_scene::v2::{Node, NodeKind, Scene, Topology};

pub(super) fn node<'a>(nodes: &'a [Node], name: &str) -> Option<&'a Node> {
    nodes.iter().find_map(|n| {
        if n.name == name {
            Some(n)
        } else {
            node(&n.children, name)
        }
    })
}

pub(super) fn mesh_words(
    scene: &Scene,
    words: BufferWords,
    name: &str,
) -> Result<(std::sync::Arc<Vec<u32>>, std::sync::Arc<Vec<u32>>)> {
    let mesh =
        node(&scene.nodes, name).with_context(|| format!("unknown collider {name}"))?;
    let NodeKind::Mesh {
        geometry,
        instances: None,
        ..
    } = &mesh.kind
    else {
        anyhow::bail!("collider {name} requires one closed triangle mesh")
    };
    let g = scene
        .geometry
        .get(geometry)
        .with_context(|| format!("collider {name} uses unknown geometry {geometry:?}"))?;
    ensure!(
        matches!(g.topology, Topology::Triangles),
        "collider {name} requires triangles"
    );
    let pos = words(
        g.attributes
            .get("POSITION")
            .context("collider requires POSITION")?,
    )?;
    let count = u32::try_from(pos.len() / 3)?;
    let indices = match &g.indices {
        Some(n) => words(n)?,
        None => std::sync::Arc::new((0..count).collect()),
    };
    ensure!(
        indices.len() % 3 == 0 && !indices.is_empty(),
        "collider {name} requires triangle triples"
    );
    Ok((pos, indices))
}

pub(super) fn triangles(
    scene: &Scene,
    words: BufferWords,
    name: &str,
) -> Result<(std::sync::Arc<Vec<u32>>, Vec<[u32; 3]>)> {
    let (pos, indices) = mesh_words(scene, words, name)?;
    let count = u32::try_from(pos.len() / 3)?;
    // Coincident vertices split by normals or UVs still share a geometric edge.
    let mut edges = BTreeMap::new();
    let mut tris = Vec::new();
    for t in indices.chunks_exact(3) {
        let tri = [t[0], t[1], t[2]];
        ensure!(
            tri.iter().all(|&v| v < count),
            "collider {name} index out of bounds"
        );
        let points = tri.map(|v| {
            std::array::from_fn::<_, 3, _>(|axis| {
                let x = pos[3 * v as usize + axis];
                if f32::from_bits(x) == 0. { 0 } else { x }
            })
        });
        for axis in 0..3 {
            let a = points[axis];
            let b = points[(axis + 1) % 3];
            ensure!(a != b, "collider {name} has a collapsed edge");
            let edge = edges.entry((a.min(b), a.max(b))).or_insert((0u32, 0i32));
            edge.0 += 1;
            edge.1 += if a < b { 1 } else { -1 };
        }
        tris.push(tri);
    }
    ensure!(
        edges.values().all(|&e| e == (2, 0)),
        "collider {name} requires a closed, consistently oriented triangle mesh"
    );
    Ok((pos, tris))
}

pub(super) fn hierarchy(triangles: &[[u32; 3]], position: impl Fn(u32) -> [f32; 3])
    -> Result<(Vec<u32>, Vec<[u32; 3]>)> {
    let centres: Vec<_> = triangles.iter().map(|tri| {
        let corners = tri.map(&position);
        std::array::from_fn(|axis| corners.iter().map(|p| p[axis] / 3.).sum())
    }).collect();
    let mut order: Vec<_> = (0..u32::try_from(centres.len())?).collect();
    let mut nodes = Vec::new();
    partition(&centres, &mut order, 0, &mut nodes);
    Ok((order, nodes))
}

// Preorder nodes store their triangle range and the first node after the subtree.
pub(super) const LEAF_CAPACITY: usize = 8;

fn partition(centres: &[[f32; 3]], order: &mut [u32], first: u32, nodes: &mut Vec<[u32; 3]>) {
    let index = nodes.len();
    nodes.push([first, order.len() as u32, 0]);
    if order.len() > LEAF_CAPACITY {
        let extent = |axis: usize| {
            let (lo, hi) = order
                .iter()
                .map(|&t| centres[t as usize][axis])
                .fold((f32::INFINITY, f32::NEG_INFINITY), |(lo, hi), v| {
                    (lo.min(v), hi.max(v))
                });
            hi - lo
        };
        let axis = (0..3)
            .max_by(|&a, &b| extent(a).total_cmp(&extent(b)))
            .unwrap();
        let mid = order.len() / 2;
        order.select_nth_unstable_by(mid, |a, b| {
            centres[*a as usize][axis]
                .total_cmp(&centres[*b as usize][axis])
                .then(a.cmp(b))
        });
        let (left, right) = order.split_at_mut(mid);
        partition(centres, left, first, nodes);
        partition(centres, right, first + mid as u32, nodes);
    }
    nodes[index][2] = nodes.len() as u32;
}

/// Internal nodes grouped from the leaves up. Within each dispatch every
/// child already has a bound from an earlier dispatch.
pub(super) fn refit_levels(nodes: &[[u32; 3]]) -> Result<Vec<Vec<u32>>> {
    ensure!(nodes.first().is_some_and(|n| n[2] as usize == nodes.len()), "invalid collider hierarchy root");
    let mut heights = vec![0; nodes.len()];
    let mut levels = Vec::new();
    for id in (0..nodes.len()).rev() {
        let end = nodes[id][2] as usize;
        let left = id + 1;
        if end == left { continue; }
        ensure!(left < end && end <= nodes.len(), "invalid collider subtree {id}");
        let right = nodes[left][2] as usize;
        ensure!(right < end && nodes[right][2] as usize == end, "invalid collider children at {id}");
        let height = 1 + heights[left].max(heights[right]);
        heights[id] = height;
        levels.resize_with(levels.len().max(height), Vec::new);
        levels[height - 1].push(id as u32);
    }
    Ok(levels)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Loading admits recorded solvers before validating the scene, so the
    /// builder sees a mesh node whose geometry is missing.
    #[test]
    fn a_collider_whose_geometry_is_missing_is_refused_by_name() {
        let request = serde_json::json!({
            "scene": {"version": 2, "nodes": [{"type": "mesh", "name": "wall", "geometry": "missing"}]},
            "options": {"name": "smoke", "collider": ["wall"],
                "domain": {"origin": [0, 0, 0], "size": [1, 1, 1], "resolution": [4, 4, 4]}},
        });
        let error = format!("{:#}", super::super::evaluate("smoke", &request.to_string()).unwrap_err());
        assert!(error.contains("collider wall uses unknown geometry \"missing\""), "{error}");
    }

    #[test]
    fn refit_visits_each_triangle_once_then_unions_ready_children() {
        let centres: Vec<_> = (0..3072).map(|i| [(i % 256) as f32, 0., 0.]).collect();
        let mut order: Vec<_> = (0..centres.len() as u32).collect();
        let mut nodes = Vec::new();
        partition(&centres, &mut order, 0, &mut nodes);
        let mut sizes = vec![0; nodes.len()];
        let mut seen = vec![false; centres.len()];
        for (id, &[first, count, escape]) in nodes.iter().enumerate() {
            if id + 1 != escape as usize { continue; }
            assert!(count <= 8);
            for &t in &order[first as usize..(first + count) as usize] {
                assert!(!std::mem::replace(&mut seen[t as usize], true));
            }
            sizes[id] = count;
        }
        assert!(seen.iter().all(|&visited| visited));
        for level in refit_levels(&nodes).unwrap() {
            for id in level {
                let left = id as usize + 1;
                let right = nodes[left][2] as usize;
                assert!(sizes[left] > 0 && sizes[right] > 0);
                sizes[id as usize] = sizes[left] + sizes[right];
            }
        }
        assert_eq!(sizes[0] as usize, centres.len());
    }
}

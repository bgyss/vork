//! Bake a point cloud into outward-facing triangles.
use anyhow::{Result, ensure};
use glam::DVec3;
use std::collections::{BTreeMap, BTreeSet};

fn outward(points: &[DVec3], mut face: [usize; 3], inside: DVec3) -> [usize; 3] {
    let [a, b, c] = face.map(|i| points[i]);
    if (b - a).cross(c - a).dot(inside - a) > 0.0 {
        face.swap(1, 2);
    }
    face
}

struct Facet {
    vertices: [usize; 3],
    normal: DVec3,
    outside: Vec<usize>,
}

impl Facet {
    fn distance(&self, points: &[DVec3], vertex: usize) -> f64 {
        self.normal.dot(points[vertex] - points[self.vertices[0]])
    }

    fn edges(&self) -> [(usize, usize); 3] {
        let [a, b, c] = self.vertices;
        [(a, b), (b, c), (c, a)]
    }
}

const COLLISION_VERTICES: usize = 48;

/// Cook the exact boundary first so interior scan points never consume the
/// collision budget. Canonical order and relative coordinates make the cook
/// independent of authored vertex order and the location of the render pivot.
pub(super) fn cook(mut points: Vec<DVec3>) -> Result<(Vec<DVec3>, Vec<[usize; 3]>, bool)> {
    ensure_finite(&points)?;
    points.sort_unstable_by(|a, b| {
        a.x.partial_cmp(&b.x).unwrap()
            .then_with(|| a.y.partial_cmp(&b.y).unwrap())
            .then_with(|| a.z.partial_cmp(&b.z).unwrap())
    });
    points.dedup();
    let origin = points[0];
    let relative: Vec<_> = points.iter().map(|p| *p - origin).collect();
    let mut triangles = triangulate(&relative)?;
    let mut boundary = vec![false; points.len()];
    for &i in triangles.iter().flatten() {
        boundary[i] = true;
    }
    let vertices: Vec<_> = (0..points.len()).filter(|&i| boundary[i]).collect();
    if vertices.len() <= COLLISION_VERTICES {
        let mut remap = vec![0; points.len()];
        for (i, &vertex) in vertices.iter().enumerate() {
            remap[vertex] = i;
        }
        for i in triangles.iter_mut().flatten() {
            *i = remap[*i];
        }
        return Ok((vertices.into_iter().map(|i| points[i]).collect(), triangles, false));
    }

    let boundary: Vec<_> = vertices.iter().map(|&i| relative[i]).collect();
    let selected = reduce_boundary(&boundary)?;
    let retained: Vec<_> = selected.iter().map(|&i| boundary[i]).collect();
    let triangles = triangulate(&retained)?;
    Ok((selected.into_iter().map(|i| points[vertices[i]]).collect(), triangles, true))
}

/// Keep a solid tetrahedron and both supports on each of its three frame
/// axes. Spread the remaining samples in that frame, scaling each axis by
/// its extent so, for instance, the thickness of a plate counts in spacing.
fn reduce_boundary(points: &[DVec3]) -> Result<Vec<usize>> {
    let [a, b, c, d] = seed_tetrahedron(points)?;
    let x = (points[b] - points[a]).normalize();
    let z = x.cross(points[c] - points[a]).normalize();
    let y = z.cross(x);
    let mut selected = BTreeSet::from([a, b, c, d]);
    let mut extents = [0.0; 3];
    for (i, axis) in [x, y, z].into_iter().enumerate() {
        let low = extremum(points, |p| -p.dot(axis));
        let high = extremum(points, |p| p.dot(axis));
        selected.extend([low, high]);
        extents[i] = (points[high] - points[low]).dot(axis);
    }
    let extents = DVec3::from_array(extents);
    let normalized: Vec<_> = points.iter()
        .map(|p| DVec3::new(p.dot(x), p.dot(y), p.dot(z)) / extents)
        .collect();
    let mut distances = vec![f64::INFINITY; points.len()];
    let update = |distances: &mut [f64], index: usize| {
        for (distance, p) in distances.iter_mut().zip(&normalized) {
            *distance = distance.min((*p - normalized[index]).length_squared());
        }
        distances[index] = -1.0;
    };
    for &i in &selected {
        update(&mut distances, i);
    }
    while selected.len() < COLLISION_VERTICES {
        let i = (0..points.len())
            .max_by(|&i, &j| distances[i].total_cmp(&distances[j]).then_with(|| j.cmp(&i)))
            .unwrap();
        selected.insert(i);
        update(&mut distances, i);
    }
    Ok(selected.into_iter().collect())
}

fn ensure_finite(points: &[DVec3]) -> Result<()> {
    ensure!(
        points.len() >= 4 && points.iter().all(|p| p.is_finite()),
        "give the hull at least four finite points"
    );
    Ok(())
}

fn extremum(points: &[DVec3], score: impl Fn(DVec3) -> f64) -> usize {
    points.iter().copied().enumerate()
        .map(|(i, p)| (i, score(p)))
        .max_by(|(i, a), (j, b)| a.total_cmp(b).then_with(|| j.cmp(i)))
        .unwrap().0
}

fn seed_tetrahedron(points: &[DVec3]) -> Result<[usize; 4]> {
    let a = 0;
    let b = extremum(points, |p| (p - points[a]).length_squared());
    let line = points[b] - points[a];
    let c = extremum(points, |p| line.cross(p - points[a]).length_squared());
    let normal = line.cross(points[c] - points[a]).normalize_or_zero();
    let d = extremum(points, |p| normal.dot(p - points[a]).abs());
    ensure!(
        normal.dot(points[d] - points[a]).abs() > 64.0 * f64::EPSILON * line.length(),
        "give the hull non-coplanar points"
    );
    Ok([a, b, c, d])
}

pub(super) fn triangulate(points: &[DVec3]) -> Result<Vec<[usize; 3]>> {
    ensure_finite(points)?;
    let [a, b, c, d] = seed_tetrahedron(points)?;
    let line = points[b] - points[a];
    let tolerance = 64.0 * f64::EPSILON * line.length();
    let inside = points[a] + (line + (points[c] - points[a]) + (points[d] - points[a])) / 4.0;
    let mut faces = BTreeMap::<usize, Facet>::new();
    let mut adjacent = BTreeMap::new();
    let mut pending = Vec::new();
    let mut next_id = 0;
    let mut vertices = [[a, b, c], [a, c, d], [a, d, b], [b, d, c]]
        .map(|face| outward(points, face, inside))
        .to_vec();
    let mut candidates: Vec<_> = (0..points.len())
        .filter(|i| ![a, b, c, d].contains(i))
        .collect();
    loop {
        // Partition the conflict set. Interior points leave the cook here.
        for triangle in vertices.drain(..) {
            let [p, q, r] = triangle.map(|i| points[i]);
            let mut face = Facet {
                vertices: triangle,
                normal: (q - p).cross(r - p).normalize(),
                outside: Vec::new(),
            };
            ensure!(face.normal.is_finite(), "degenerate hull triangle");
            candidates.retain(|&i| {
                if face.distance(points, i) > tolerance {
                    face.outside.push(i);
                    false
                } else {
                    true
                }
            });
            if !face.outside.is_empty() {
                pending.push(next_id);
            }
            for edge in face.edges() {
                ensure!(
                    adjacent.insert(edge, next_id).is_none(),
                    "duplicate hull half-edge"
                );
            }
            faces.insert(next_id, face);
            next_id += 1;
        }
        candidates.clear();
        let seed = loop {
            let Some(id) = pending.pop() else {
                return Ok(faces.into_values().map(|f| f.vertices).collect());
            };
            if faces.contains_key(&id) {
                break id;
            }
        };
        let face = &faces[&seed];
        let eye = *face
            .outside
            .iter()
            .max_by(|&&i, &&j| {
                face.distance(points, i)
                    .total_cmp(&face.distance(points, j))
            })
            .unwrap();
        let mut visible = BTreeSet::from([seed]);
        let mut stack = vec![seed];
        while let Some(id) = stack.pop() {
            for (i, j) in faces[&id].edges() {
                let neighbour = adjacent[&(j, i)];
                if !visible.contains(&neighbour)
                    && faces[&neighbour].distance(points, eye) > tolerance
                {
                    visible.insert(neighbour);
                    stack.push(neighbour);
                }
            }
        }
        for &id in &visible {
            for (i, j) in faces[&id].edges() {
                if !visible.contains(&adjacent[&(j, i)]) {
                    vertices.push([i, j, eye]);
                }
            }
        }
        for id in visible {
            let face = faces.remove(&id).unwrap();
            for edge in face.edges() {
                adjacent.remove(&edge);
            }
            candidates.extend(face.outside.into_iter().filter(|&i| i != eye));
        }
    }
}

/// Most edges of one collision hull. The convex-axis search counts a pair's
/// candidates, including every pair of edges, in 32 bits; with at most 2^15
/// edges per hull that count and its lane stride stay below 2^31.
pub(super) const EDGES: usize = 1 << 15;

fn coplanar(a: DVec3, b: DVec3) -> bool {
    (a - b).length() <= 1e-10
}

fn check_edge_count(count: usize) -> Result<()> {
    ensure!(
        count <= EDGES,
        "convex hull has {} edges; give at most {EDGES} (about {} points on a smooth hull) so collision search can count edge pairs",
        count,
        EDGES / 3 + 2
    );
    Ok(())
}

/// Outward polygon loops for clipping, and physical edges for SAT. Feature
/// numbers are positions in these arrays and survive every pose update.
pub(super) struct Features {
    pub faces: Vec<Vec<usize>>,
    pub edges: Vec<Edge>,
}

#[derive(Debug, PartialEq)]
pub(super) struct Edge {
    pub vertices: [usize; 2],
    pub faces: [usize; 2],
}

pub(super) fn features(points: &[DVec3], triangles: &[[usize; 3]]) -> Result<Features> {
    let mut adjacent = BTreeMap::<(usize, usize), usize>::new();
    let mut normals = Vec::with_capacity(triangles.len());
    for (face, &[a, b, c]) in triangles.iter().enumerate() {
        let n = (points[b] - points[a]).cross(points[c] - points[a]);
        ensure!(n.length_squared() > 0., "degenerate hull triangle");
        normals.push(n.normalize());
        for edge in [(a, b), (b, c), (c, a)] {
            ensure!(
                adjacent.insert(edge, face).is_none(),
                "duplicate hull half-edge"
            );
        }
    }
    let mut visited = vec![false; triangles.len()];
    let mut faces = Vec::new();
    for root in 0..triangles.len() {
        if visited[root] {
            continue;
        }
        let mut stack = vec![root];
        visited[root] = true;
        let mut boundary = BTreeMap::new();
        while let Some(face) = stack.pop() {
            let [a, b, c] = triangles[face];
            for (from, to) in [(a, b), (b, c), (c, a)] {
                let other = *adjacent
                    .get(&(to, from))
                    .ok_or_else(|| anyhow::anyhow!("open hull edge"))?;
                if coplanar(normals[face], normals[other]) {
                    if !visited[other] {
                        visited[other] = true;
                        stack.push(other);
                    }
                } else {
                    ensure!(boundary.insert(from, to).is_none(), "branched hull face");
                }
            }
        }
        let mut vertex = *boundary
            .keys()
            .next()
            .ok_or_else(|| anyhow::anyhow!("empty hull face"))?;
        let mut polygon = Vec::with_capacity(boundary.len());
        while let Some(next) = boundary.remove(&vertex) {
            polygon.push(vertex);
            vertex = next;
        }
        ensure!(
            boundary.is_empty() && vertex == polygon[0] && polygon.len() >= 3,
            "open hull face"
        );
        faces.push(polygon);
    }
    faces.sort();
    let mut incidence = BTreeMap::<[usize; 2], [Option<usize>; 2]>::new();
    for (id, face) in faces.iter().enumerate() {
        for (&a, &b) in face.iter().zip(face.iter().cycle().skip(1)) {
            let incident = incidence.entry([a.min(b), a.max(b)]).or_default();
            ensure!(
                incident[usize::from(a > b)].replace(id).is_none(),
                "duplicate hull face edge"
            );
        }
    }
    let edges: Vec<_> = incidence
        .into_iter()
        .map(|(vertices, adjacent)| {
            let [Some(a), Some(b)] = adjacent else {
                anyhow::bail!("open hull face edge")
            };
            Ok(Edge {
                vertices,
                faces: [a, b],
            })
        })
        .collect::<Result<_>>()?;
    check_edge_count(edges.len())?;
    Ok(Features { faces, edges })
}

#[cfg(test)]
mod feature_tests {
    use super::*;

    #[test]
    fn cook_bounds_dense_collision_hulls_and_preserves_simple_ones() {
        let mut points = vec![DVec3::ZERO; 1_024];
        points.extend([DVec3::X, DVec3::Y, DVec3::Z]);
        let (vertices, triangles, reduced) = cook(points).unwrap();
        assert!(!reduced);
        assert_eq!(vertices, [DVec3::ZERO, DVec3::Z, DVec3::Y, DVec3::X]);
        assert_eq!(features(&vertices, &triangles).unwrap().edges.len(), 6);

        let points: Vec<_> = (0..1_024).map(|i| {
            let z = (i as f64 + 0.5) / 512. - 1.;
            let phase = i as f64 * 2.399963229728653;
            let r = (1. - z * z).sqrt();
            DVec3::new(r * phase.cos(), r * phase.sin(), z)
        }).collect();
        let (vertices, triangles, reduced) = cook(points.clone()).unwrap();
        assert!(reduced);
        assert_eq!(vertices.len(), COLLISION_VERTICES);
        assert_eq!(features(&vertices, &triangles).unwrap().edges.len(), 3 * COLLISION_VERTICES - 6);
        for [a, b, c] in triangles {
            let normal = (vertices[b] - vertices[a]).cross(vertices[c] - vertices[a]).normalize();
            assert!(vertices.iter().all(|p| normal.dot(*p - vertices[a]) < 1e-10));
            assert!(points.iter().all(|p| normal.dot(*p - vertices[a]) < 0.15));
        }
    }

    #[test]
    fn dense_hull_reduction_is_pivot_and_order_independent() {
        let mut points: Vec<_> = (0..128).map(|i| {
            let x = f64::from(i - 64);
            DVec3::new(x, x * x, 0.0) / 4096.0
        }).collect();
        points.extend([DVec3::Z, DVec3::new(0.25, 0.25, -0.5)]);
        let (reference, triangles, reduced) = cook(points.clone()).unwrap();
        assert!(reduced);
        let pivot = DVec3::new(2.0, -4.0, 8.0);
        points.rotate_left(23);
        points.reverse();
        let (shifted, shifted_triangles, reduced) =
            cook(points.into_iter().map(|p| p - pivot).collect()).unwrap();
        assert!(reduced);
        assert_eq!(reference, shifted.iter().map(|p| *p + pivot).collect::<Vec<_>>());
        assert_eq!(triangles, shifted_triangles);
        let original = super::super::MassProperties::hull(1.0, &reference, &triangles).unwrap();
        let shifted = super::super::MassProperties::hull(1.0, &shifted, &shifted_triangles).unwrap();
        assert!(original.centre.abs_diff_eq(shifted.centre + pivot, 1e-14));
        assert!(original.inertia.abs_diff_eq(shifted.inertia, 1e-14));
    }

    #[test]
    fn dense_thin_hulls_preserve_volume_and_tip() {
        let mut plate: Vec<_> = (0..64).map(|i| {
            let angle = std::f64::consts::TAU * f64::from(i) / 64.0;
            DVec3::new(2.0 + angle.cos(), angle.sin(), 0.0)
        }).collect();
        let apex = DVec3::new(2.999, 0.0, 0.001);
        plate.push(apex);
        let needle: Vec<_> = plate.iter().map(|p| DVec3::new(p.x, p.y * 0.001, p.z)).collect();
        for (points, tip) in [(plate, apex), (needle, apex)] {
            let volume = |vertices: &[DVec3], faces: &[[usize; 3]]| {
                faces.iter().map(|&face| {
                    let [a, b, c] = face.map(|i| vertices[i] - vertices[0]);
                    a.dot(b.cross(c)) / 6.0
                }).sum::<f64>()
            };
            let full = volume(&points, &triangulate(&points).unwrap());
            let (vertices, triangles, reduced) = cook(points).unwrap();
            assert!(reduced);
            assert!(vertices.contains(&tip));
            assert!(volume(&vertices, &triangles) >= 0.95 * full);
            super::super::MassProperties::hull(1.0, &vertices, &triangles).unwrap();
            features(&vertices, &triangles).unwrap();
        }
    }

    #[test]
    fn cube_features_exclude_triangulation_diagonals() {
        let points: Vec<_> = (0..8)
            .map(|i| DVec3::new((i & 1) as f64, ((i >> 1) & 1) as f64, ((i >> 2) & 1) as f64))
            .collect();
        let mut triangles = triangulate(&points).unwrap();
        let cube = features(&points, &triangles).unwrap();
        assert_eq!(cube.faces.len(), 6);
        assert!(cube.faces.iter().all(|face| face.len() == 4));
        assert_eq!(cube.edges.len(), 12);
        for edge in &cube.edges {
            let [i, j] = edge.vertices;
            assert_ne!(edge.faces[0], edge.faces[1]);
            for face in edge.faces {
                assert!(cube.faces[face].contains(&i) && cube.faces[face].contains(&j));
            }
            assert_eq!((points[i] - points[j]).length_squared(), 1.);
        }
        triangles.reverse();
        let reversed = features(&points, &triangles).unwrap();
        assert_eq!(cube.faces, reversed.faces);
        assert_eq!(cube.edges, reversed.edges);
    }

    #[test]
    fn fifty_thousand_points_with_interior_vertices_keep_their_hull() {
        // Unequal radii exercise the conflict graph and horizon updates.
        let mut points = Vec::new();
        for i in 0..500 {
            let z = (i as f64 + 0.5) / 250. - 1.;
            let phase = i as f64 * 2.399963229728653;
            let r = (1. - z * z).sqrt();
            let surface = DVec3::new(2. * r * phase.cos(), r * phase.sin(), 3. * z);
            for k in 1..=100 {
                points.push(surface * (k as f64 / 100.));
            }
        }
        let faces = triangulate(&points).unwrap();
        assert_eq!(faces.len(), 2 * 500 - 4);
        for face in &faces {
            assert!(face.iter().all(|i| i % 100 == 99));
            let [a, b, c] = face.map(|i| points[i]);
            let normal = (b - a).cross(c - a).normalize();
            assert!(
                points
                    .iter()
                    .skip(99)
                    .step_by(100)
                    .all(|&p| normal.dot(p - a) < 1e-10)
            );
        }
        assert_eq!(features(&points, &faces).unwrap().edges.len(), 3 * 500 - 6);
    }

    /// A bipyramid over an n-gon has 3n edges. Past the bound, two such hulls
    /// would overflow the 32-bit edge-pair count of the convex-axis search.
    #[test]
    fn hulls_past_the_edge_bound_are_refused() {
        let bipyramid = |n: usize| {
            let mut points = vec![DVec3::Z, -DVec3::Z];
            points.extend((0..n).map(|i| {
                let angle = std::f64::consts::TAU * i as f64 / n as f64;
                DVec3::new(angle.cos(), angle.sin(), 0.)
            }));
            let triangles: Vec<_> = (0..n)
                .flat_map(|i| {
                    let [a, b] = [2 + i, 2 + (i + 1) % n];
                    [[0, a, b], [1, b, a]]
                })
                .collect();
            features(&points, &triangles)
        };
        assert_eq!(bipyramid(EDGES / 3).unwrap().edges.len(), EDGES / 3 * 3);
        let error = bipyramid(EDGES / 3 + 1)
            .err()
            .expect("hull past the edge bound")
            .to_string();
        assert!(error.contains("32769 edges; give at most 32768"), "{error}");
        // The search's count for two hulls at the bound, with every face.
        let total = 2 * (2 * EDGES / 3) as u64 + (EDGES * EDGES) as u64 + 64;
        assert!(total < 1 << 31);
    }
}

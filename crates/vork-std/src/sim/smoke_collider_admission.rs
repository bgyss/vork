//! Conservative admission for the stock smoke face kernels.
use super::{BufferWords, collider_mesh};
use anyhow::{Context, Result};
use glam::{Mat4, Vec3};
use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};
use vork_scene::v2::{
    Active, Blend, Interpolation, MaterialImplementation, Node, NodeKind, NodeProperty, Scene,
    Times, TrackTarget, Values,
    experimental::{DENSE_SMOKE_COLLIDERS, admit_member, visible},
};

pub const COLUMN_LIMIT: u32 = 512;
const EDGE_LIMIT: u32 = 64;
const EVENT_LIMIT: u32 = 128;
// Bound host work independently of the input mesh and grid extents.
const HOST_WORK_LIMIT: usize = 8 * 1024 * 1024;
const HOST_STATIONARY_WORK_LIMIT: usize = 32 * 1024 * 1024;
const HOST_COLUMNS_LIMIT: usize = 1024 * 1024;
const HOST_FACES_LIMIT: usize = 256 * 1024;

pub(super) struct Grid {
    pub origin: [f32; 3],
    pub cell: [f32; 3],
    pub shape: [u32; 3],
    pub open: bool,
    pub dt: f32,
}

struct Mesh {
    positions: Arc<Vec<u32>>,
    indices: Arc<Vec<u32>>,
    world: Mat4,
    translation: Vec<(f32, Vec3)>,
    exact_translation: bool,
}

impl Mesh {
    fn shift(&self, t: f32) -> Vec3 {
        let next = self.translation.partition_point(|&(time, _)| time <= t);
        match next {
            0 => self.translation.first().map_or(Vec3::ZERO, |key| key.1),
            n if n == self.translation.len() => self.translation[n - 1].1,
            n => {
                let (a, lo) = self.translation[n - 1];
                let (b, hi) = self.translation[n];
                lo.lerp(hi, (t - a) / (b - a))
            }
        }
    }

    fn motion_bounds(&self, start: f32, end: f32) -> (Vec3, Vec3) {
        let a = self.shift(start);
        let b = self.shift(end);
        self.translation
            .iter()
            .filter(|&&(t, _)| start < t && t < end)
            .fold((a.min(b), a.max(b)), |(lo, hi), &(_, p)| {
                (lo.min(p), hi.max(p))
            })
    }
}

fn node_path<'a>(nodes: &'a [Node], name: &str, path: &mut Vec<&'a Node>) -> bool {
    for node in nodes {
        path.push(node);
        if node.name == name || node_path(&node.children, name, path) {
            return true;
        }
        path.pop();
    }
    false
}

fn read_mesh(
    scene: &Scene,
    name: &str,
    positions: Arc<Vec<u32>>,
    indices: Arc<Vec<u32>>,
) -> Result<Mesh> {
    let unsupported = || format!("cannot certify the motion of smoke collider {name:?}");
    let mut path = Vec::new();
    anyhow::ensure!(
        node_path(&scene.nodes, name, &mut path),
        "unknown smoke collider {name:?}"
    );
    let (node, ancestors) = path.split_last().unwrap();
    let tracks = scene.resolved_tracks()?;
    let mut translation_track = None;
    for (track, target) in &tracks {
        let TrackTarget::Node {
            node: target,
            property,
        } = target
        else {
            continue;
        };
        if !path.iter().any(|node| node.name == *target) {
            continue;
        }
        match property {
            NodeProperty::Translation if target == name && translation_track.is_none() => {
                translation_track = Some(*track);
            }
            NodeProperty::Translation
            | NodeProperty::Rotation
            | NodeProperty::Scale
            | NodeProperty::Active
            | NodeProperty::Target
            | NodeProperty::Speed
            | NodeProperty::MorphWeight(_)
            | NodeProperty::RigWeight(_) => anyhow::bail!("{}", unsupported()),
            _ => {}
        }
    }
    anyhow::ensure!(
        path.iter().all(|node| node.target.is_none()
            && node.animation.is_empty()
            && node.time.is_none()
            && node.rig.is_empty()
            && matches!(node.active, Active::On(true))),
        "{}",
        unsupported()
    );
    fn affects_path(nodes: &[Node], path: &[&Node]) -> bool {
        nodes.iter().any(|node| {
            node.rig.iter().any(|rig| {
                rig.ik
                    .iter()
                    .any(|joint| path.iter().any(|node| node.name == *joint))
            }) || affects_path(&node.children, path)
        })
    }
    anyhow::ensure!(!affects_path(&scene.nodes, &path), "{}", unsupported());
    let NodeKind::Mesh {
        geometry,
        skin: None,
        morph_weights,
        materials,
        instances: None,
        ..
    } = &node.kind
    else {
        anyhow::bail!("{}", unsupported())
    };
    let shape = scene.geometry.get(geometry).with_context(unsupported)?;
    anyhow::ensure!(
        !scene.computed_geometry(shape)
            && shape.morphs.is_empty()
            && morph_weights.is_empty()
            && !shape
                .indices
                .as_ref()
                .is_some_and(|id| scene.writes_buffer(id))
            && materials.iter().all(|name| scene
                .materials
                .get(name)
                .is_some_and(|m| !matches!(m.implementation(), MaterialImplementation::Source(_)))),
        "{}",
        unsupported()
    );
    scene.admit_geometry_reference(node)?;

    let parent = ancestors.iter().fold(Mat4::IDENTITY, |matrix, node| {
        matrix * node.transform.matrix()
    });
    let mut transform = node.transform.clone();
    let mut translation = Vec::new();
    if let Some(track) = translation_track {
        let layer = scene
            .animation
            .iter()
            .find(|layer| {
                layer
                    .tracks
                    .iter()
                    .flatten()
                    .any(|candidate| std::ptr::eq(candidate, track))
            })
            .with_context(unsupported)?;
        anyhow::ensure!(
            layer.weight == 1.
                && layer.blend == Blend::Replace
                && layer.offset == 0.
                && layer.speed == 1.
                && !layer.looping
                && tracks.iter().all(
                    |(_, target)| !matches!(target, TrackTarget::LayerWeight { layer: name }
                if layer.name.as_ref() == Some(name))
                )
                && matches!(track.interpolation, Interpolation::Linear),
            "{}",
            unsupported()
        );
        let (Times::Inline(times), Values::Inline(values)) = (&track.times, &track.values) else {
            anyhow::bail!("{}", unsupported())
        };
        anyhow::ensure!(
            !times.is_empty()
                && times.len() == values.len()
                && times.iter().all(|time| time.is_finite())
                && times.windows(2).all(|pair| pair[0] < pair[1]),
            "{}",
            unsupported()
        );
        for (&time, value) in times.iter().zip(values) {
            let value: [f32; 3] =
                serde_json::from_value(value.clone()).with_context(unsupported)?;
            let shift = parent.transform_vector3(value.into());
            anyhow::ensure!(shift.is_finite(), "{}", unsupported());
            translation.push((time, shift));
        }
        transform.translation = [0.; 3];
    }
    let exact_translation =
        ancestors.is_empty() && transform.rotation.is_none() && transform.scale == [1.; 3];
    let world = parent * transform.matrix();
    anyhow::ensure!(world.is_finite(), "{}", unsupported());
    Ok(Mesh {
        positions,
        indices,
        world,
        translation,
        exact_translation,
    })
}

// A rectangle in face or column indices, inclusive at both ends.
fn bins(lo: f32, hi: f32, last: u32, offset: f32, width: f32) -> Option<(u32, u32)> {
    let first = (lo - offset - width).ceil();
    let end = (hi - offset).floor();
    (first <= last as f32 && end >= 0. && first <= end)
        .then(|| (first.max(0.) as u32, end.min(last as f32) as u32))
}

struct Columns {
    stride: usize,
    data: Vec<i32>,
}

impl Columns {
    fn new(size: [u32; 2]) -> Option<Self> {
        let stride = size[0] as usize + 1;
        let length = stride.checked_mul(size[1] as usize + 1)?;
        (length <= HOST_COLUMNS_LIMIT).then(|| Self {
            stride,
            data: vec![0; length],
        })
    }

    fn add(&mut self, (lo, hi): (u32, u32), (bottom, top): (u32, u32)) {
        let lo = lo as usize;
        let hi = hi as usize + 1;
        let bottom = bottom as usize * self.stride;
        let top = (top as usize + 1) * self.stride;
        self.data[bottom + lo] += 1;
        self.data[bottom + hi] -= 1;
        self.data[top + lo] -= 1;
        self.data[top + hi] += 1;
    }

    fn maximum(&self) -> i32 {
        let mut above = vec![0; self.stride];
        let mut maximum = 0;
        for row in self.data.chunks_exact(self.stride) {
            let mut prefix = 0;
            for (column, delta) in above.iter_mut().zip(row) {
                prefix += delta;
                *column += prefix;
                maximum = maximum.max(*column);
            }
        }
        maximum
    }
}

fn charge(work: &mut usize, count: usize) -> Result<()> {
    *work = work
        .checked_sub(count)
        .context("smoke collision mesh exceeds the host admission work budget")?;
    Ok(())
}

fn certify_columns(
    grid: &Grid,
    meshes: &[Mesh],
    interval: (f32, f32),
    work: &mut usize,
) -> Result<u32> {
    let origin = Vec3::from_array(grid.origin);
    let cell = Vec3::from_array(grid.cell);
    let mut maximum = 0;
    for axis in 0..3 {
        let u = (axis + 1) % 3;
        let v = (axis + 2) % 3;
        let mut columns = None;
        let mut since_scan = 0;
        for mesh in meshes {
            let (shift_lo, shift_hi) = mesh.motion_bounds(interval.0, interval.1);
            if shift_lo == shift_hi {
                continue;
            }
            for triangle in mesh.indices.chunks_exact(3) {
                charge(work, 1)?;
                let mut lo = Vec3::splat(f32::INFINITY);
                let mut hi = Vec3::splat(f32::NEG_INFINITY);
                for &vertex in triangle {
                    let start = vertex as usize * 3;
                    let point = mesh
                        .positions
                        .get(start..start + 3)
                        .context("smoke collider index out of bounds")?;
                    let point = mesh.world.transform_point3(Vec3::new(
                        f32::from_bits(point[0]),
                        f32::from_bits(point[1]),
                        f32::from_bits(point[2]),
                    ));
                    lo = lo.min(point);
                    hi = hi.max(point);
                }
                let scale =
                    lo.abs().max(hi.abs()).max(origin.abs()) + shift_lo.abs().max(shift_hi.abs());
                let error = (32. * f32::EPSILON) * (scale / cell + Vec3::ONE);
                let lo = (lo + shift_lo - origin) / cell - error;
                let hi = (hi + shift_hi - origin) / cell + error;
                anyhow::ensure!(
                    lo.is_finite() && hi.is_finite(),
                    "cannot certify smoke collider bounds"
                );
                let Some(u_range) = bins(lo[u], hi[u], grid.shape[u] - 1, 0., 1.) else {
                    continue;
                };
                // Coverage projects triangles behind the face. Its closest
                // velocity sample may also visit candidates in front of it.
                let Some(v_range) = bins(lo[v], hi[v], grid.shape[v] - 1, 0., 1.) else {
                    continue;
                };
                if columns.is_none() {
                    columns = Some(Columns::new([grid.shape[u], grid.shape[v]]).context(
                        "smoke collision mesh projected grid exceeds the host admission budget",
                    )?);
                }
                let columns = columns.as_mut().unwrap();
                columns.add(u_range, v_range);
                since_scan += 1;
                if since_scan >= columns.data.len().max(512) {
                    charge(work, columns.data.len())?;
                    let count = columns.maximum();
                    anyhow::ensure!(
                        count <= COLUMN_LIMIT as i32,
                        "cannot certify the {COLUMN_LIMIT} candidate triangles per projected smoke column limit (conservative count {count})"
                    );
                    since_scan = 0;
                }
            }
        }
        if let Some(columns) = columns {
            charge(work, columns.data.len())?;
            let count = columns.maximum();
            anyhow::ensure!(
                count <= COLUMN_LIMIT as i32,
                "cannot certify the {COLUMN_LIMIT} candidate triangles per projected smoke column limit (conservative count {count})"
            );
            maximum = maximum.max(count as u32);
        }
    }
    Ok(maximum)
}

struct EdgeBound {
    owner: usize,
    lo: [f32; 2],
    hi: [f32; 2],
    points: [Vec3; 3],
    error: f32,
    normal: [f32; 2],
}

#[derive(Default)]
struct Section {
    edges: Vec<EdgeBound>,
    endpoints: HashSet<(usize, [[u32; 3]; 2])>,
    event_bound: u32,
}

impl Section {
    fn edge_bound(&self) -> usize {
        if self.edges.len() <= EDGE_LIMIT as usize {
            return self.edges.len();
        }
        let mut cuts = self
            .edges
            .iter()
            .flat_map(|edge| {
                [
                    (edge.owner, edge.normal[0], 1),
                    (edge.owner, edge.normal[1], -1),
                ]
            })
            .collect::<Vec<_>>();
        cuts.sort_unstable_by(|a, b| a.0.cmp(&b.0).then(a.1.total_cmp(&b.1)).then(a.2.cmp(&b.2)));
        let mut total = 0;
        for cuts in cuts.chunk_by(|a, b| a.0 == b.0) {
            let mut active = 0;
            let mut peak = 0;
            for &(_, _, change) in cuts {
                active += change;
                peak = peak.max(active);
            }
            total += peak as usize;
        }
        total
    }
}

// A strict crossing of two slice segments requires the two triangles to
// meet away from their shared corners and edges. This separation test
// stays valid under a common translation of the two triangles.
fn separated(plane: [Vec3; 3], other: [Vec3; 3], error: f32) -> bool {
    let [a, b, c] = plane.map(|point| point.as_dvec3());
    let normal = (b - a).cross(c - a);
    let tolerance = f64::from(error) * normal.abs().element_sum();
    let mut side = 0;
    for point in other {
        if plane.contains(&point) {
            continue;
        }
        let distance = normal.dot(point.as_dvec3() - a);
        let sign = if distance > tolerance {
            1
        } else if distance < -tolerance {
            -1
        } else {
            return false;
        };
        if side != 0 && side != sign {
            return false;
        }
        side = sign;
    }
    side != 0
}

fn grid_triangle(mesh: &Mesh, triangle: &[u32], grid: &Grid) -> Result<[Vec3; 3]> {
    let origin = Vec3::from_array(grid.origin);
    let cell = Vec3::from_array(grid.cell);
    let mut points = [Vec3::ZERO; 3];
    for (&vertex, out) in triangle.iter().zip(&mut points) {
        let start = vertex as usize * 3;
        let point = mesh
            .positions
            .get(start..start + 3)
            .context("smoke collider index out of bounds")?;
        let world = mesh.world.transform_point3(Vec3::new(
            f32::from_bits(point[0]),
            f32::from_bits(point[1]),
            f32::from_bits(point[2]),
        ));
        *out = (world - origin) / cell;
        anyhow::ensure!(out.is_finite(), "cannot certify smoke collider bounds");
    }
    Ok(points)
}

fn stationary_subdivision(
    grid: &Grid,
    meshes: &[Mesh],
    interval: (f32, f32),
    work: &mut usize,
) -> Result<Option<String>> {
    let cell = Vec3::from_array(grid.cell);
    let origin = Vec3::from_array(grid.origin);
    for axis in 0..3 {
        let u = (axis + 1) % 3;
        let v = (axis + 2) % 3;
        let mut sections = HashMap::<[u32; 3], Section>::new();
        for (owner, mesh) in meshes.iter().enumerate() {
            let (move_lo, move_hi) = mesh.motion_bounds(interval.0, interval.1);
            let shift_lo = move_lo / cell;
            let shift_hi = move_hi / cell;
            for triangle in mesh.indices.chunks_exact(3) {
                charge(work, 1)?;
                let points = grid_triangle(mesh, triangle, grid)?;
                let lo = points[0].min(points[1]).min(points[2]);
                let hi = points[0].max(points[1]).max(points[2]);
                if lo[axis] == hi[axis] || lo[u] == hi[u] {
                    continue;
                }
                let margin = (32. * f32::EPSILON)
                    * (lo.abs().max(hi.abs())
                        + origin.abs() / cell
                        + shift_lo.abs().max(shift_hi.abs())
                        + Vec3::ONE);
                let Some((first, last)) = bins(
                    lo[axis] + shift_lo[axis] - margin[axis],
                    hi[axis] + shift_hi[axis] + margin[axis],
                    grid.shape[axis] - u32::from(!grid.open),
                    0.,
                    0.,
                ) else {
                    continue;
                };
                for face in first..=last {
                    charge(work, 1)?;
                    let near = face as f32 - shift_hi[axis] - margin[axis];
                    let far = face as f32 - shift_lo[axis] + margin[axis];
                    // Clip the rest triangle to the slab swept by this face.
                    // The extreme slice coordinates occur at vertices of the clipped polygon.
                    let mut lower = Vec3::splat(f32::INFINITY);
                    let mut upper = Vec3::splat(f32::NEG_INFINITY);
                    let mut endpoints = [None; 3];
                    for edge in 0..3 {
                        let a = points[edge];
                        let b = points[(edge + 1) % 3];
                        let mut edge_lo = f32::INFINITY;
                        let mut edge_hi = f32::NEG_INFINITY;
                        let mut include = |point: Vec3| {
                            lower = lower.min(point);
                            upper = upper.max(point);
                            edge_lo = edge_lo.min(point[u]);
                            edge_hi = edge_hi.max(point[u]);
                        };
                        for point in [a, b] {
                            if near <= point[axis] && point[axis] <= far {
                                include(point);
                            }
                        }
                        for plane in [near, far] {
                            if a[axis].min(b[axis]) < plane && plane < a[axis].max(b[axis]) {
                                include(a.lerp(b, (plane - a[axis]) / (b[axis] - a[axis])));
                            }
                        }
                        if a[axis] != b[axis] && edge_lo <= edge_hi {
                            let index = |k: usize| triangle[k] as usize * 3;
                            let point = |k| std::array::from_fn(|i| mesh.positions[index(k) + i]);
                            let ends = [point(edge), point((edge + 1) % 3)];
                            let key = [ends[0].min(ends[1]), ends[0].max(ends[1])];
                            endpoints[edge] = Some((
                                key,
                                edge_lo + shift_lo[u] - margin[u],
                                edge_hi + shift_hi[u] + margin[u],
                            ));
                        }
                    }
                    let lower = lower + shift_lo - margin;
                    let upper = upper + shift_hi + margin;
                    let Some((left, right)) = bins(lower[u], upper[u], grid.shape[u] - 1, 0., 1.)
                    else {
                        continue;
                    };
                    let Some((bottom, _)) =
                        bins(lower[v], grid.shape[v] as f32, grid.shape[v] - 1, 0., 1.)
                    else {
                        continue;
                    };
                    for across in left..=right {
                        for above in bottom..grid.shape[v] {
                            let section = sections.entry([face, across, above]).or_default();
                            charge(work, section.edges.len() + 1)?;
                            for (key, lo, hi) in endpoints.into_iter().flatten() {
                                if lo < across as f32 + 1.
                                    && hi > across as f32
                                    && section.endpoints.insert((owner, key))
                                {
                                    section.event_bound += 1;
                                }
                            }
                            // Count crossings only for pairs whose clipped
                            // projections can meet inside this face's winding ray.
                            let crosses = |edge: f32| lower[v] <= edge && edge <= upper[v];
                            let error = margin.max_element();
                            let normal = if mesh.exact_translation {
                                // Intersections share the same plane offset for
                                // an owner. The positive-side slice uses a
                                // half-open interval at an exact vertex plane.
                                // Use the original coordinates to preserve their
                                // order before dividing by the cell dimensions.
                                let coordinate = |vertex: u32| {
                                    // Normalize signed zero for the ordered half-open sweep.
                                    f32::from_bits(mesh.positions[vertex as usize * 3 + axis]) + 0.
                                };
                                let a = coordinate(triangle[0]);
                                let b = coordinate(triangle[1]);
                                let c = coordinate(triangle[2]);
                                [a.min(b).min(c), a.max(b).max(c)]
                            } else {
                                [f32::NEG_INFINITY, f32::INFINITY]
                            };
                            let overlaps = |other: &&EdgeBound| {
                                if other.lo[0] > upper[u]
                                    || lower[u] > other.hi[0]
                                    || other.lo[1] > upper[v]
                                    || lower[v] > other.hi[1]
                                {
                                    return false;
                                }
                                if other.owner != owner {
                                    return true;
                                }
                                if normal[1] <= other.normal[0] || other.normal[1] <= normal[0] {
                                    return false;
                                }
                                let tolerance = error + other.error;
                                !separated(points, other.points, tolerance)
                                    && !separated(other.points, points, tolerance)
                            };
                            section.event_bound += u32::from(crosses(above as f32))
                                + u32::from(crosses(above as f32 + 1.))
                                + section.edges.iter().filter(overlaps).count() as u32;
                            if section.event_bound > EVENT_LIMIT {
                                return Ok(Some(format!(
                                    "cannot certify the {EVENT_LIMIT} sweep events per stationary smoke face limit"
                                )));
                            }
                            section.edges.push(EdgeBound {
                                owner,
                                lo: [lower[u], lower[v]],
                                hi: [upper[u], upper[v]],
                                points,
                                error,
                                normal,
                            });
                            anyhow::ensure!(
                                sections.len() <= HOST_FACES_LIMIT,
                                "stationary smoke faces exceed the host admission memory budget"
                            );
                        }
                    }
                }
            }
        }
        for section in sections
            .values()
            .filter(|section| section.edges.len() > EDGE_LIMIT as usize)
        {
            charge(work, section.edges.len())?;
            if section.edge_bound() > EDGE_LIMIT as usize {
                return Ok(Some(format!(
                    "cannot certify the {EDGE_LIMIT} slice edges per stationary smoke face limit"
                )));
            }
        }
    }
    Ok(None)
}

fn certify_stationary(
    grid: &Grid,
    meshes: &[Mesh],
    interval: (f32, f32),
    work: &mut usize,
) -> Result<()> {
    let mut pending = vec![(interval, 0)];
    while let Some(((start, end), depth)) = pending.pop() {
        let Some(error) = stationary_subdivision(grid, meshes, (start, end), work)? else {
            continue;
        };
        let middle = start.midpoint(end);
        anyhow::ensure!(
            depth < 8
                && start < middle
                && middle < end
                && meshes
                    .iter()
                    .any(|mesh| mesh.shift(start) != mesh.shift(end)),
            "{error}"
        );
        // An upper bound can include edges from different poses. Try smaller
        // intervals while charging each proof attempt to the same host budget.
        pending.push(((middle, end), depth + 1));
        pending.push(((start, middle), depth + 1));
    }
    Ok(())
}

pub(super) fn admit(
    scene: &Scene,
    words: BufferWords,
    names: &[String],
    grid: &Grid,
) -> Result<Option<u32>> {
    if visible(DENSE_SMOKE_COLLIDERS) {
        return Ok(None);
    }
    let proof = || -> Result<u32> {
        let mut geometry = Vec::new();
        let mut triangle_count = 0usize;
        for name in names {
            let (positions, indices) = collider_mesh::mesh_words(scene, words, name)?;
            triangle_count = triangle_count.saturating_add(indices.len() / 3);
            geometry.push((name, positions, indices));
        }
        // A small union fits even if its vertices follow data-dependent motion.
        let edges = triangle_count.min(usize::try_from(EDGE_LIMIT).unwrap() + 1);
        if names.len() > 1 && edges <= EDGE_LIMIT as usize
            && 4 * edges + edges * edges.saturating_sub(1) / 2 <= EVENT_LIMIT as usize
        {
            return Ok(triangle_count as u32);
        }
        let meshes = geometry
            .into_iter()
            .map(|(name, positions, indices)| read_mesh(scene, name, positions, indices))
            .collect::<Result<Vec<_>>>()?;
        if let [mesh] = meshes.as_slice() {
            // A lone stationary mesh uses the per-tick collider path, even at rest.
            anyhow::ensure!(
                mesh.translation.windows(2).any(|keys| keys[0].1 != keys[1].1),
                "stationary smoke mesh collider {:?} is experimental in 0.9.0", names[0]
            );
            if triangle_count <= COLUMN_LIMIT as usize {
                return Ok(triangle_count as u32);
            }
        }
        let mut keys: Vec<_> = meshes
            .iter()
            .flat_map(|mesh| mesh.translation.iter().map(|key| key.0))
            .collect();
        keys.sort_by(f32::total_cmp);
        keys.dedup();
        let mut work = HOST_WORK_LIMIT;
        let mut stationary_work = HOST_STATIONARY_WORK_LIMIT;
        let mut maximum = 0;
        if keys.len() > 1 {
            let mut intervals = Vec::new();
            for pair in keys.windows(2) {
                let size = meshes
                    .iter()
                    .map(|mesh| {
                        ((mesh.shift(pair[1]) - mesh.shift(pair[0])) / Vec3::from_array(grid.cell))
                            .abs()
                            .max_element()
                    })
                    .fold(0., f32::max);
                let pieces = size.ceil().max(1.) as usize;
                charge(&mut work, pieces)?;
                anyhow::ensure!(
                    intervals.len().saturating_add(pieces) <= HOST_FACES_LIMIT,
                    "smoke collider motion exceeds the host admission interval budget"
                );
                let span = pair[1] - pair[0];
                for i in 0..pieces {
                    let start = pair[0] + span * (i as f32 / pieces as f32);
                    let end = if i + 1 == pieces {
                        pair[1]
                    } else {
                        pair[0] + span * ((i + 1) as f32 / pieces as f32)
                    };
                    intervals.push((start, end));
                }
            }
            // Inspect the middle of the bounded motion first, so an
            // off-grid starting pose does not delay admission of a dense mesh.
            let (before, after) = intervals.split_at(intervals.len() / 2);
            for &(start, end) in after.iter().chain(before) {
                let time_error = 8. * f32::EPSILON * start.abs().max(end.abs());
                let reach = grid.dt + time_error;
                maximum = maximum.max(certify_columns(
                    grid,
                    &meshes,
                    (start - reach, end + reach),
                    &mut work,
                )?);
            }
            if names.len() > 1 {
                for interval in intervals {
                    certify_stationary(grid, &meshes, interval, &mut stationary_work)?;
                }
            }
        } else if names.len() > 1 {
            let t = keys.first().copied().unwrap_or_default();
            certify_stationary(grid, &meshes, (t, t), &mut stationary_work)?;
        }
        Ok(maximum)
    };
    match proof() {
        Ok(maximum) => Ok(Some(maximum)),
        Err(error) => {
            admit_member(
                DENSE_SMOKE_COLLIDERS,
                &format!("sim/smoke collider admission ({error:#})"),
            )?;
            Ok(None)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn coarse_translating_sphere_and_floor_fit_smoke_admission() {
        let mut scene = json!({
            "version": 2,
            "nodes": [
                {"type":"mesh","name":"floor","translation":[0,-0.1,0],
                    "geometry":{"std":"box","size":[1.6,0.2,1.6]}},
                {"type":"mesh","name":"ball","translation":[0,0.5,0],
                    "geometry":{"std":"sphere","radius":0.2,"segments":16,"rings":8}}
            ],
            "animation":[{"tracks":[{
                "path":["nodes","ball","translation"],
                "keys":[[0,[-0.12,0.5,0]],[1,[0.12,0.5,0]]]
            }]}]
        });
        let options = json!({"collider":["floor","ball"]});
        super::super::build("smoke", scene.clone(), &options, "gas").unwrap();
        scene["nodes"][1]["geometry"]["segments"] = json!(32);
        scene["nodes"][1]["geometry"]["rings"] = json!(16);
        super::super::build("smoke", scene.clone(), &options, "gas").unwrap();
        scene["nodes"][1]["geometry"]["segments"] = json!(128);
        scene["nodes"][1]["geometry"]["rings"] = json!(64);
        if !visible(DENSE_SMOKE_COLLIDERS) {
            let error = match super::super::build("smoke", scene, &options, "gas") {
                Ok(_) => panic!("dense collider admitted"),
                Err(error) => error,
            };
            assert!(format!("{error:#}").contains("512 candidate triangles"));
        }
    }

    #[test]
    fn lone_stationary_smoke_mesh_requires_opt_in_on_both_sides_of_column_limit() {
        for rings in [9, 10] {
            // 32 segments give 512 and 576 triangles respectively.
            let scene = json!({"version":2,"nodes":[{"type":"mesh","name":"wall",
                "geometry":{"std":"sphere","segments":32,"rings":rings,"radius":0.2}}]});
            let result = super::super::build("smoke", scene, &json!({"collider":["wall"]}), "gas");
            if visible(DENSE_SMOKE_COLLIDERS) {
                result.unwrap();
            } else {
                let error = result.err().expect("stationary collider admitted");
                let message = format!("{error:#}");
                assert!(message.contains("stationary smoke mesh collider")
                    && message.contains("VORK_EXPERIMENTAL=1"), "{message}");
            }
        }
    }

    #[test]
    fn projected_counts_sum_mesh_owners_and_include_touching_columns() {
        let mut columns = Columns::new([4, 4]).unwrap();
        assert_eq!(bins(1., 1., 3, 0., 1.), Some((0, 1)));
        columns.add((0, 1), (1, 2));
        columns.add((1, 3), (2, 3));
        assert_eq!(columns.maximum(), 2);
        columns.add((2, 3), (0, 1));
        assert_eq!(columns.maximum(), 2);
    }
}

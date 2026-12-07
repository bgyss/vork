//! Builder-only diagnostics over the collision shapes the rigid solver will use.
use anyhow::{Context, Result};
use glam::{DMat3, DQuat, DVec3, Mat4};
use serde_json::Value;
use std::io::Write as _;
use std::{
    collections::{BTreeMap, BTreeSet},
    ops::Range,
    path::Path,
    sync::Arc,
};
use vork_scene::v2::{Node, NodeProperty, Scene, TrackTarget};

const REPORTED_PAIRS: usize = 5;

pub(crate) fn warn(scene: &Scene, pieces: &[Value], base: &Path) -> Result<()> {
    let first = pieces
        .first()
        .and_then(|group| group["node"].as_str())
        .context("missing rigid pieces")?;
    let name = first
        .strip_suffix("_pieces_0")
        .context("missing rigid solver name")?;
    let sim = scene
        .simulation
        .as_ref()
        .context("missing rigid simulation")?;
    let record = sim
        .solvers
        .iter()
        .find(|record| record.options.get("name").and_then(Value::as_str) == Some(name))
        .context("missing rigid solver record")?;
    let body_options = record
        .options
        .get("body")
        .and_then(Value::as_array)
        .context("missing rigid bodies")?;
    let active = body_options.len();
    let mut names = vec![""; active];
    for group in pieces {
        let node = group["node"]
            .as_str()
            .context("missing rigid pieces node")?;
        for id in group["id"].as_array().context("missing rigid pieces IDs")? {
            names[id.as_u64().context("missing rigid piece ID")? as usize] = node;
        }
    }
    let colliders: Vec<_> = record
        .options
        .get("collider")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .map(|entry| {
            Ok((
                entry["node"].as_str().context("missing collider name")?,
                &entry["shape"],
            ))
        })
        .collect::<Result<_>>()?;
    let mut poses = static_poses(scene, &colliders);
    if poses.values().any(Option::is_none) {
        let result = (|| -> Result<_> {
            let cpu = crate::ask::evaluation::CpuScene::new(
                Arc::new(scene.clone()),
                base,
                Default::default(),
                None,
            )?;
            let pose = cpu.sample(&vork_time::Request::from(&sim.t0))?;
            Ok(poses
                .iter()
                .filter(|(_, world)| world.is_none())
                .map(|(&name, _)| Ok((name, pose.worlds[cpu.node(name)?])))
                .collect::<Result<Vec<_>>>()?)
        })();
        match result {
            Ok(sampled) => {
                poses.extend(sampled.into_iter().map(|(name, world)| (name, Some(world))))
            }
            Err(error) => {
                let nodes: Vec<_> = poses
                    .iter()
                    .filter_map(|(&name, world)| world.is_none().then_some(name))
                    .collect();
                let _ = writeln!(
                    std::io::stderr(),
                    "WARNING: rigid setup {name:?}: could not sample initial collider nodes {nodes:?}: {error:#}"
                );
            }
        }
    }

    let rows = Rows::new(scene, name);
    let mut bodies: Vec<_> = body_options
        .iter()
        .enumerate()
        .map(|(id, body)| rows.body(id, box_half(&body["shape"]), None))
        .collect();
    let mut meshes = Vec::new();
    for (node, shape) in colliders
        .iter()
        .filter(|(_, shape)| shape["type"] != "triangle_mesh")
    {
        let id = bodies.len();
        names.push(node);
        let pose = poses
            .get(node)
            .copied()
            .flatten()
            .and_then(ColliderPose::new);
        bodies.push(rows.body(id, box_half(shape), pose));
        if pose.is_none() {
            // Keep solver IDs aligned without adding this unsampled collider to the tree.
            bodies[id].bounds = Bounds::EMPTY;
        }
    }
    for (index, (node, _)) in colliders
        .iter()
        .filter(|(_, shape)| shape["type"] == "triangle_mesh")
        .enumerate()
    {
        if let Some(pose) = poses
            .get(node)
            .copied()
            .flatten()
            .and_then(ColliderPose::new)
        {
            meshes.push((
                *node,
                pose,
                rows.mesh_start.at(index)..rows.mesh_end.at(index),
            ));
        }
    }

    let mut leaves: Vec<_> = bodies
        .iter()
        .enumerate()
        .filter_map(|(id, body)| body.bounds.is_valid().then_some((id, body.bounds)))
        .collect();
    let mut tree = Vec::with_capacity(leaves.len() * 2);
    if !leaves.is_empty() {
        TreeNode::append(&mut leaves, &mut tree);
    }
    let mut overlaps = Overlaps::default();
    for (id, body) in bodies[..active].iter().enumerate() {
        let mut index = 0;
        while let Some(node) = tree.get(index) {
            if node.last <= id || !node.bounds.intersects(body.bounds) {
                index = node.escape;
                continue;
            }
            if let Some(other) = node.body {
                overlaps.record(
                    id,
                    names[other],
                    (other < active).then_some(other),
                    depth(body, &bodies[other]),
                );
            }
            index += 1;
        }
        for &(node, pose, ref range) in &meshes {
            let bounds = body
                .bounds
                .in_frame(pose.rotation.conjugate(), pose.translation);
            let mut deepest = 0.0_f64;
            let mut index = range.start;
            while index < range.end {
                let triangle_bounds = Bounds {
                    min: rows.mesh_lower.vector(index),
                    max: rows.mesh_upper.vector(index),
                };
                if !triangle_bounds.intersects(bounds) {
                    index = rows.mesh_escape.at(index);
                    continue;
                }
                let leaf = rows.mesh_leaf.at(index);
                if leaf != u32::MAX as usize {
                    let triangle = rows.body(leaf, None, Some(pose));
                    deepest = deepest.max(depth(body, &triangle));
                }
                index += 1;
            }
            overlaps.record(id, node, None, deepest);
        }
    }
    if let Some(report) = overlaps.report(name, &names) {
        let _ = writeln!(std::io::stderr(), "{report}");
    }
    Ok(())
}

fn box_half(shape: &Value) -> Option<DVec3> {
    (shape["type"] == "box").then(|| vector(shape["size"].as_array().unwrap()) * 0.5)
}

/// Most colliders have a static node path. Animated paths, including targets
/// and rigs, use the same CPU pose evaluator as the renderer.
fn static_poses<'a>(
    scene: &Scene,
    colliders: &[(&'a str, &Value)],
) -> BTreeMap<&'a str, Option<Mat4>> {
    let names: BTreeSet<_> = colliders.iter().map(|&(name, _)| name).collect();
    if names.is_empty() {
        return BTreeMap::new();
    }
    let tracked: BTreeSet<_> = match scene.resolved_tracks() {
        Ok(tracks) => tracks
            .into_iter()
            .filter_map(|(_, target)| match target {
                TrackTarget::Node {
                    node,
                    property:
                        NodeProperty::Translation
                        | NodeProperty::Rotation
                        | NodeProperty::Scale
                        | NodeProperty::Target,
                    ..
                } => Some(node),
                _ => None,
            })
            .collect(),
        Err(_) => return names.into_iter().map(|name| (name, None)).collect(),
    };
    fn visit<'a>(
        nodes: &[Node],
        names: &BTreeSet<&'a str>,
        tracked: &BTreeSet<String>,
        parent: Option<Mat4>,
        out: &mut BTreeMap<&'a str, Option<Mat4>>,
    ) {
        for node in nodes {
            let world = parent
                .filter(|_| {
                    node.target.is_none() && node.rig.is_empty() && !tracked.contains(&node.name)
                })
                .map(|world| world * node.transform.matrix());
            if let Some(&name) = names.get(node.name.as_str()) {
                out.insert(name, world);
            }
            visit(&node.children, names, tracked, world, out);
        }
    }
    let mut poses = BTreeMap::new();
    visit(
        &scene.nodes,
        &names,
        &tracked,
        Some(Mat4::IDENTITY),
        &mut poses,
    );
    poses
}

#[derive(Clone, Copy)]
struct ColliderPose {
    world: glam::DMat4,
    rotation: DQuat,
    translation: DVec3,
}

impl ColliderPose {
    fn new(world: Mat4) -> Option<Self> {
        let world = world.as_dmat4();
        // The solver removes scale and shear from the orientation. It uses
        // the full affine transform for the centre; fixed triangle vertices
        // already carry the residual linear map.
        let x = world.x_axis.truncate().try_normalize()?;
        let z = x
            .cross(world.y_axis.truncate().try_normalize()?)
            .try_normalize()?;
        let rotation = DQuat::from_mat3(&DMat3::from_cols(x, z.cross(x), z)).normalize();
        Some(Self {
            world,
            rotation,
            translation: world.w_axis.truncate(),
        })
    }
}

#[derive(Clone, Copy)]
struct Column<'a>(&'a [Value]);

// Read the same single-precision words the solver receives, then do the
// overlap math in double precision. This also keeps a shared decimal size and
// its matching placement tangent after both are rounded for upload.
fn scalar(value: &Value) -> f64 {
    f64::from(value.as_f64().unwrap() as f32)
}

fn vector(row: &[Value]) -> DVec3 {
    DVec3::from_array(std::array::from_fn(|axis| scalar(&row[axis])))
}

impl Column<'_> {
    fn at(self, index: usize) -> usize {
        self.0[index].as_u64().unwrap() as usize
    }

    fn vector(self, index: usize) -> DVec3 {
        vector(self.0[index].as_array().unwrap())
    }
}

macro_rules! collision_rows {
    ($($field:ident),+ $(,)?) => {
        struct Rows<'a> { $($field: Column<'a>,)+ }
        impl<'a> Rows<'a> {
            fn new(scene: &'a Scene, solver: &str) -> Self {
                Self { $($field: Column(scene.buffers.get(&format!("{solver}_{}", stringify!($field)))
                    .and_then(|buffer| buffer.data.as_deref()).unwrap_or_default()),)+ }
            }
        }
    };
}

collision_rows!(
    position,
    rotation,
    local_centre,
    sphere_radius,
    local_min,
    local_max,
    local_vertex,
    vertex_start,
    vertex_count,
    local_normal,
    face_vertex,
    face_start,
    face_count,
    edge_start,
    edge_count,
    edge_begin,
    edge_end,
    mesh_start,
    mesh_end,
    mesh_lower,
    mesh_upper,
    mesh_escape,
    mesh_leaf,
);

impl<'a> Rows<'a> {
    fn body(&'a self, id: usize, half: Option<DVec3>, pose: Option<ColliderPose>) -> Body<'a> {
        let (centre, rotation) = match pose {
            Some(pose) => (
                pose.world.transform_point3(self.local_centre.vector(id)),
                pose.rotation,
            ),
            None => {
                let row = self.rotation.0[id].as_array().unwrap();
                (
                    self.position.vector(id),
                    DQuat::from_array(std::array::from_fn(|i| row[i].as_f64().unwrap()))
                        .normalize(),
                )
            }
        };
        let radius = scalar(&self.sphere_radius.0[id]);
        let local = Bounds {
            min: self.local_min.vector(id),
            max: self.local_max.vector(id),
        };
        let (shape, bounds) = if radius > 0. {
            (
                Shape::Sphere(radius),
                Bounds {
                    min: centre - radius,
                    max: centre + radius,
                },
            )
        } else {
            let shape = if let Some(half) = half {
                Shape::Box(half)
            } else {
                Shape::Hull(self, id)
            };
            (
                shape,
                local.in_frame(rotation, -(rotation.conjugate() * centre)),
            )
        };
        Body {
            centre,
            rotation,
            shape,
            bounds,
        }
    }

    fn range(start: Column, count: Column, id: usize) -> Range<usize> {
        let start = start.at(id);
        start..start + count.at(id)
    }

    fn vertices(&self, id: usize) -> impl Iterator<Item = DVec3> + '_ {
        Self::range(self.vertex_start, self.vertex_count, id).map(|v| self.local_vertex.vector(v))
    }

    fn faces(&self, id: usize) -> impl Iterator<Item = (DVec3, DVec3)> + '_ {
        Self::range(self.face_start, self.face_count, id).map(|f| {
            (
                self.local_normal.vector(f),
                self.local_vertex.vector(self.face_vertex.at(f)),
            )
        })
    }

    fn edges(&self, id: usize) -> impl Iterator<Item = (DVec3, DVec3)> + '_ {
        Self::range(self.edge_start, self.edge_count, id).map(|e| {
            let start = self.local_vertex.vector(self.edge_begin.at(e));
            (start, self.local_vertex.vector(self.edge_end.at(e)) - start)
        })
    }
}

#[derive(Clone, Copy)]
struct Bounds {
    min: DVec3,
    max: DVec3,
}

impl Bounds {
    const EMPTY: Self = Self {
        min: DVec3::INFINITY,
        max: DVec3::NEG_INFINITY,
    };

    fn is_valid(self) -> bool {
        self.min.cmple(self.max).all()
    }

    fn union(self, other: Self) -> Self {
        Self {
            min: self.min.min(other.min),
            max: self.max.max(other.max),
        }
    }

    fn intersects(self, other: Self) -> bool {
        self.min.cmple(other.max).all() && other.min.cmple(self.max).all()
    }

    fn centre(self) -> DVec3 {
        (self.min + self.max) * 0.5
    }

    /// Bound the box after rotation about the supplied origin.
    fn in_frame(self, rotation: DQuat, origin: DVec3) -> Self {
        let basis = DMat3::from_quat(rotation);
        let half = (self.max - self.min) * 0.5;
        let half =
            basis.x_axis.abs() * half.x + basis.y_axis.abs() * half.y + basis.z_axis.abs() * half.z;
        let centre = rotation * (self.centre() - origin);
        Self {
            min: centre - half,
            max: centre + half,
        }
    }
}

struct TreeNode {
    bounds: Bounds,
    last: usize,
    escape: usize,
    body: Option<usize>,
}

impl TreeNode {
    fn append(leaves: &mut [(usize, Bounds)], tree: &mut Vec<Self>) {
        let bounds = leaves
            .iter()
            .fold(Bounds::EMPTY, |bounds, (_, other)| bounds.union(*other));
        let index = tree.len();
        tree.push(Self {
            bounds,
            last: leaves.iter().map(|&(id, _)| id).max().unwrap(),
            escape: 0,
            body: (leaves.len() == 1).then_some(leaves[0].0),
        });
        if leaves.len() > 1 {
            let centres = leaves.iter().fold(Bounds::EMPTY, |bounds, (_, other)| {
                let centre = other.centre();
                bounds.union(Bounds {
                    min: centre,
                    max: centre,
                })
            });
            let axis = (centres.max - centres.min).max_position();
            let mid = leaves.len() / 2;
            leaves.select_nth_unstable_by(mid, |a, b| {
                a.1.centre()[axis]
                    .total_cmp(&b.1.centre()[axis])
                    .then(a.0.cmp(&b.0))
            });
            let (left, right) = leaves.split_at_mut(mid);
            Self::append(left, tree);
            Self::append(right, tree);
        }
        tree[index].escape = tree.len();
    }
}

enum Shape<'a> {
    Sphere(f64),
    Box(DVec3),
    Hull(&'a Rows<'a>, usize),
}

struct Body<'a> {
    centre: DVec3,
    rotation: DQuat,
    shape: Shape<'a>,
    bounds: Bounds,
}

enum Axes<I> {
    Box(std::array::IntoIter<DVec3, 3>),
    Hull(I),
}

impl<I: Iterator<Item = DVec3>> Iterator for Axes<I> {
    type Item = DVec3;

    fn next(&mut self) -> Option<DVec3> {
        match self {
            Self::Box(axes) => axes.next(),
            Self::Hull(axes) => axes.next(),
        }
    }
}

impl Body<'_> {
    fn normals(&self) -> impl Iterator<Item = DVec3> + '_ {
        match self.shape {
            Shape::Hull(rows, id) => Axes::Hull(rows.faces(id).map(|(normal, _)| normal)),
            _ => Axes::Box(DVec3::AXES.into_iter()),
        }
    }

    fn edges(&self) -> impl Iterator<Item = DVec3> + '_ {
        match self.shape {
            Shape::Hull(rows, id) => Axes::Hull(rows.edges(id).map(|(_, edge)| edge.normalize())),
            _ => Axes::Box(DVec3::AXES.into_iter()),
        }
    }

    fn project(&self, local_axis: DVec3) -> (f64, f64) {
        match self.shape {
            Shape::Box(half) => {
                let radius = half.dot(local_axis.abs());
                (-radius, radius)
            }
            Shape::Hull(rows, id) => rows
                .vertices(id)
                .map(|vertex| local_axis.dot(vertex))
                .fold((f64::INFINITY, f64::NEG_INFINITY), |(min, max), p| {
                    (min.min(p), max.max(p))
                }),
            Shape::Sphere(_) => unreachable!("spheres use the closest boundary point"),
        }
    }

    /// Signed distance to the solid boundary, or unsigned distance to a
    /// two-sided triangle. A closest point lies on a face or an edge.
    fn distance(&self, point: DVec3) -> f64 {
        let p = self.rotation.conjugate() * (point - self.centre);
        match self.shape {
            Shape::Box(half) => {
                let outside = p.abs() - half;
                outside.max(DVec3::ZERO).length() + outside.max_element().min(0.)
            }
            Shape::Hull(rows, id) => {
                let edge_distance = || {
                    rows.edges(id)
                        .map(|(v, edge)| {
                            let offset = p - v;
                            let t = (offset.dot(edge) / edge.length_squared()).clamp(0., 1.);
                            (offset - t * edge).length()
                        })
                        .fold(f64::INFINITY, f64::min)
                };
                if rows.face_count.at(id) == 2 {
                    let [a, b, c] = std::array::from_fn(|i| {
                        rows.local_vertex.vector(rows.vertex_start.at(id) + i)
                    });
                    let normal = (b - a).cross(c - a);
                    let inside = [(a, b), (b, c), (c, a)]
                        .into_iter()
                        .all(|(u, v)| normal.dot((v - u).cross(p - u)) >= 0.);
                    return if inside {
                        normal.normalize().dot(p - a).abs()
                    } else {
                        edge_distance()
                    };
                }
                let max_plane = rows
                    .faces(id)
                    .map(|(n, anchor)| n.dot(p - anchor))
                    .fold(f64::NEG_INFINITY, f64::max);
                if max_plane <= 0. {
                    return max_plane;
                }
                let face = rows
                    .faces(id)
                    .filter_map(|(n, anchor)| {
                        let plane = n.dot(p - anchor);
                        let projected = p - plane * n;
                        (plane >= 0.
                            && rows
                                .faces(id)
                                .all(|(other, v)| other.dot(projected - v) <= 1e-12))
                        .then_some(plane)
                    })
                    .fold(f64::INFINITY, f64::min);
                face.min(edge_distance())
            }
            Shape::Sphere(radius) => p.length() - radius,
        }
    }
}

fn depth(a: &Body, b: &Body) -> f64 {
    if let Shape::Sphere(radius) = a.shape {
        return radius - b.distance(a.centre);
    }
    if let Shape::Sphere(radius) = b.shape {
        return radius - a.distance(b.centre);
    }
    // Work in A's local frame. The only mixed axes are edge cross products.
    let rotation = a.rotation.conjugate() * b.rotation;
    let offset = a.rotation.conjugate() * (b.centre - a.centre);
    let mut depth = f64::INFINITY;
    let mut test = |axis: DVec3| {
        let (a_min, a_max) = a.project(axis);
        let (b_min, b_max) = b.project(rotation.conjugate() * axis);
        let shift = offset.dot(axis);
        depth = depth.min((a_max - b_min - shift).min(b_max + shift - a_min));
        depth > 0.
    };
    for axis in a.normals().chain(b.normals().map(|axis| rotation * axis)) {
        if !test(axis) {
            return 0.;
        }
    }
    for edge in a.edges() {
        for other in b.edges() {
            let cross = edge.cross(rotation * other);
            let length = cross.length();
            if length > 1e-12 && !test(cross / length) {
                return 0.;
            }
        }
    }
    depth
}

#[derive(Default)]
struct Overlaps<'a> {
    count: usize,
    worst: Vec<(f64, usize, &'a str, Option<usize>)>,
}

impl<'a> Overlaps<'a> {
    fn record(&mut self, a: usize, node: &'a str, b: Option<usize>, depth: f64) {
        if !depth.is_finite() || depth <= 0. {
            return;
        }
        self.count += 1;
        let entry = (depth, a, node, b);
        let at = self.worst.partition_point(|prior| {
            prior
                .0
                .total_cmp(&depth)
                .reverse()
                .then((prior.1, prior.2, prior.3).cmp(&(a, node, b)))
                .is_le()
        });
        if at < REPORTED_PAIRS {
            self.worst.insert(at, entry);
            self.worst.truncate(REPORTED_PAIRS);
        }
    }

    fn report(&self, solver: &str, names: &[&str]) -> Option<String> {
        use std::fmt::Write;
        if self.count == 0 {
            return None;
        }
        let mut message = format!(
            "WARNING: rigid setup {solver:?}: {} initially penetrating pair(s)",
            self.count
        );
        for &(depth, a, node, b) in &self.worst {
            write!(message, "; {:?} (instance ID {a}) and {node:?}", names[a]).unwrap();
            if let Some(b) = b {
                write!(message, " (instance ID {b})").unwrap();
            }
            if depth < 0.000_001 {
                write!(message, " by {:.3e} mm", depth * 1000.).unwrap();
            } else {
                write!(message, " by {:.3} mm", depth * 1000.).unwrap();
            }
        }
        if self.count > self.worst.len() {
            write!(message, "; {} more", self.count - self.worst.len()).unwrap();
        }
        Some(message)
    }
}

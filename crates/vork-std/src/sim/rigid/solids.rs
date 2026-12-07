//! Flatten immutable collision features and body-space tensors into GPU rows.
use super::{MassProperties, check_keys, hull};
use crate::sim::{Rows, Values};
use anyhow::{Context, Result, ensure};
use glam::{DMat3, DQuat, DVec3};
use serde_json::Value;
use std::collections::HashMap;
use std::rc::Rc;

pub(super) enum CollisionShape<'a> {
    Box(&'a Value),
    Sphere(&'a Value),
    ConvexHull(&'a Value),
    TriangleMesh,
}

impl<'a> CollisionShape<'a> {
    pub(super) fn read_collider(collider: &'a Value, path: &str, check_options: bool) -> Result<Self> {
        let object = collider.as_object().with_context(|| format!("give {path} as an object"))?;
        let shape = Self::read(&collider["shape"], &format!("{path}.shape"), true, check_options)?;
        if check_options {
            let keys = [
                "node", "shape", "mass", "translation", "rotation", "velocity",
                "angular_velocity", "friction", "bounciness",
            ];
            if matches!(shape, Self::TriangleMesh) {
                let allowed: Vec<_> = keys.into_iter().filter(|key| *key != "mass").collect();
                check_keys(object, path, &allowed)?;
            } else {
                check_keys(object, path, &keys)?;
            }
        }
        Ok(shape)
    }

    pub(super) fn read(shape: &'a Value, path: &str, collider: bool, check_options: bool) -> Result<Self> {
        let object = shape.as_object().with_context(|| format!("give {path} as an object"))?;
        let expected = if collider {
            "box, sphere, convex_hull, triangle_mesh"
        } else {
            "box, sphere, convex_hull"
        };
        let kind = shape["type"].as_str()
            .with_context(|| format!("{path}.type: give a collision shape type; expected {expected}"))?;
        let field = |name| -> Result<&Value> {
            if check_options {
                check_keys(object, path, &["type", name])?;
            }
            Ok(&shape[name])
        };
        match kind {
            "box" => Ok(Self::Box(field("size")?)),
            "sphere" => Ok(Self::Sphere(field("radius")?)),
            "convex_hull" => Ok(Self::ConvexHull(field("vertices")?)),
            "triangle_mesh" if collider => {
                if check_options {
                    check_keys(object, path, &["type"])?;
                }
                Ok(Self::TriangleMesh)
            }
            _ => anyhow::bail!("{path}.type: unknown collision shape type {kind:?}; expected {expected}"),
        }
    }
}

/// Every column the solver's rows fill, by buffer name.
const COLUMNS: &[&str] = &[
    "position",
    "rotation",
    "velocity",
    "angular_velocity",
    "local_centre",
    "inverse_mass",
    "sphere_radius",
    "friction",
    "bounciness",
    "inertia_x",
    "inertia_y",
    "inertia_z",
    "local_inverse_x",
    "local_inverse_y",
    "local_inverse_z",
    "vertex_start",
    "vertex_count",
    "face_start",
    "edge_start",
    "local_vertex",
    "neighbor_start",
    "neighbor_vertex",
    "local_min",
    "local_max",
    "bound_radius",
    "local_normal",
    "face_vertex",
    "corner_start",
    "corner_count",
    "corner_vertex",
    "edge_begin",
    "edge_end",
    "edge_face_a",
    "edge_face_b",
    "inradius",
    "face_count",
    "edge_count",
    "mesh_start",
    "mesh_base",
    "mesh_end",
    "mesh_lower",
    "mesh_upper",
    "mesh_escape",
    "mesh_leaf",
    "corner_ring",
];

/// A column's index, resolved at compile time where it is named.
pub(super) const fn index(name: &str) -> usize {
    let mut i = 0;
    while i < COLUMNS.len() {
        let (a, b) = (COLUMNS[i].as_bytes(), name.as_bytes());
        if a.len() == b.len() {
            let mut j = 0;
            while j < a.len() && a[j] == b[j] {
                j += 1;
            }
            if j == a.len() {
                return i;
            }
        }
        i += 1;
    }
    panic!("unknown rigid solver column")
}

/// The index of a named solver column.
macro_rules! column {
    ($name:literal) => {
        const { $crate::sim::rigid::solids::index($name) }
    };
}
pub(super) use column;

/// The solver's rows by column, as typed numbers.
pub(super) struct Columns {
    pub rows: Vec<Option<Rows>>,
    /// Equal shapes of equal mass share one hull, its features and its mass
    /// properties: building them is a pure function of those inputs.
    shapes: HashMap<Vec<u64>, Rc<Shape>>,
    /// A two-sided triangle's features do not depend on its vertices.
    triangle: Option<Rc<hull::Features>>,
}

/// A collision shape in render-pivot coordinates.
struct Shape {
    mass: f64,
    properties: MassProperties,
    points: Vec<DVec3>,
    features: Option<Rc<hull::Features>>,
    sphere_radius: f64,
}

/// What a solid takes from its body or collider entry besides its shape.
pub(super) struct Placement {
    rotation: DQuat,
    translation: DVec3,
    velocity: DVec3,
    angular_velocity: DVec3,
    friction: f64,
    bounciness: f64,
}

/// `N` numbers from a JSON list, read in place.
pub(super) fn numbers<const N: usize>(value: &Value) -> Result<[f64; N]> {
    let expected = || format!("give {N} numbers");
    let list = value.as_array().filter(|list| list.len() == N).with_context(expected)?;
    let mut numbers = [0.; N];
    for (number, value) in numbers.iter_mut().zip(list) {
        *number = value.as_f64().with_context(expected)?;
    }
    Ok(numbers)
}

impl Placement {
    pub(super) fn read(body: &Value) -> Result<Self> {
        let rotation = body
            .get("rotation")
            .map(|v| numbers::<4>(v).map(DQuat::from_array))
            .transpose()
            .context("give an xyzw rotation")?
            .unwrap_or(DQuat::IDENTITY);
        ensure!(
            rotation.is_finite() && rotation.length_squared() > 0.,
            "give a finite nonzero xyzw rotation"
        );
        let vector = |key| -> Result<DVec3> {
            let v = body
                .get(key)
                .map(|v| numbers::<3>(v).map(DVec3::from_array))
                .transpose()
                .with_context(|| format!("give three {key} components"))?
                .unwrap_or(DVec3::ZERO);
            ensure!(v.as_vec3().is_finite(), "give finite {key} components");
            Ok(v)
        };
        let translation = vector("translation")?;
        let velocity = vector("velocity")?;
        let angular_velocity = vector("angular_velocity")?;
        let mut material = [0.; 2];
        for (slot, (key, default)) in material.iter_mut().zip([("friction", 0.5), ("bounciness", 0.)]) {
            let v = body
                .get(key)
                .map(|v| v.as_f64().context(key))
                .transpose()?
                .unwrap_or(default);
            ensure!(
                v >= 0. && (key != "bounciness" || v <= 1.),
                "give nonnegative friction and bounciness between zero and one"
            );
            *slot = v;
        }
        Ok(Self {
            rotation: rotation.normalize(),
            translation,
            velocity,
            angular_velocity,
            friction: material[0],
            bounciness: material[1],
        })
    }
}

fn key(tag: u64, mass: f64, values: impl IntoIterator<Item = f64>) -> Vec<u64> {
    [tag, mass.to_bits()].into_iter().chain(values.into_iter().map(f64::to_bits)).collect()
}

impl Default for Columns {
    fn default() -> Self {
        Self { rows: vec![None; COLUMNS.len()], shapes: HashMap::new(), triangle: None }
    }
}

impl Columns {
    pub(super) fn len(&self, column: usize) -> usize {
        self.rows[column].as_ref().map_or(0, Rows::len)
    }

    pub(super) fn floats(&self, column: usize) -> &[f64] {
        match self.rows[column].as_ref().map(|rows| &rows.values) {
            Some(Values::Float(values)) => values,
            _ => &[],
        }
    }

    pub(super) fn wholes(&self, column: usize) -> &[u64] {
        match self.rows[column].as_ref().map(|rows| &rows.values) {
            Some(Values::Whole(values)) => values,
            _ => &[],
        }
    }

    /// The rows of a column by buffer name, if any solid filled it.
    pub(super) fn take(&mut self, name: &str) -> Option<Rows> {
        self.rows[COLUMNS.iter().position(|column| *column == name)?].take()
    }

    pub(super) fn float(&mut self, column: usize, row: &[f64]) {
        let rows = self.rows[column].get_or_insert_with(|| Rows::floats(row.len(), Vec::new()));
        debug_assert_eq!(rows.width, row.len(), "{}", COLUMNS[column]);
        match &mut rows.values {
            Values::Float(values) => values.extend_from_slice(row),
            Values::Whole(_) => unreachable!("column {} holds whole numbers", COLUMNS[column]),
        }
    }

    pub(super) fn vector(&mut self, column: usize, v: DVec3) {
        self.float(column, &v.to_array());
    }

    pub(super) fn whole(&mut self, column: usize, value: usize) {
        let rows = self.rows[column].get_or_insert_with(|| Rows::wholes(Vec::new()));
        match &mut rows.values {
            Values::Whole(values) => values.push(value as u64),
            Values::Float(_) => unreachable!("column {} holds fractions", COLUMNS[column]),
        }
    }

    pub(super) fn solid(&mut self, body: &Value, shape: CollisionShape<'_>, dynamic: bool) -> Result<Option<(usize, usize)>> {
        let mass = body
            .get("mass")
            .map(|v| v.as_f64().context("give mass in kg"))
            .transpose()?
            .unwrap_or(1.);
        let (shape, simplification) = self.shape(shape, mass)?;
        let placement = Placement::read(body)?;
        self.push(&shape, &placement, dynamic)?;
        Ok(simplification)
    }

    /// One face of a fixed triangle mesh: a two-sided static triangle.
    pub(super) fn triangle(&mut self, points: [DVec3; 3], placement: &Placement) -> Result<()> {
        let features = match &self.triangle {
            Some(features) => {
                let [a, b, c] = points;
                ensure!((b - a).cross(c - a).length_squared() > 0., "degenerate hull triangle");
                features.clone()
            }
            None => {
                let features = Rc::new(hull::features(&points, &[[0, 1, 2], [0, 2, 1]])?);
                self.triangle = Some(features.clone());
                features
            }
        };
        let shape = Shape {
            mass: 1.,
            properties: MassProperties { centre: DVec3::ZERO, inertia: DMat3::ZERO },
            points: points.to_vec(),
            features: Some(features),
            sphere_radius: 0.,
        };
        self.push(&shape, placement, false)
    }

    fn shape(&mut self, shape: CollisionShape<'_>, mass: f64) -> Result<(Rc<Shape>, Option<(usize, usize)>)> {
        enum Solid {
            Box(DVec3),
            Hull(Vec<DVec3>),
        }
        let (key, solid) = match shape {
            CollisionShape::Sphere(radius) => {
                let radius = radius.as_f64().context("give sphere radius in metres")?;
                return Ok((Rc::new(Shape {
                    mass,
                    properties: MassProperties::sphere(mass, radius)?,
                    points: Vec::new(),
                    features: None,
                    sphere_radius: radius,
                }), None));
            }
            CollisionShape::Box(size) => {
                let size = DVec3::from_array(numbers::<3>(size)
                    .context("give three box dimensions in metres")?);
                (key(0, mass, size.to_array()), Solid::Box(size))
            }
            CollisionShape::ConvexHull(vertices) => {
                let hint = "give convex hull vertices in render-pivot coordinates";
                let points = vertices.as_array().context(hint)?.iter()
                    .map(|point| numbers::<3>(point).map(DVec3::from_array))
                    .collect::<Result<Vec<_>>>()
                    .context(hint)?;
                (key(1, mass, points.iter().flat_map(|p| p.to_array())), Solid::Hull(points))
            }
            CollisionShape::TriangleMesh => unreachable!("fixed mesh triangles are baked separately"),
        };
        if let Some(shape) = self.shapes.get(&key) {
            return Ok((shape.clone(), None));
        }
        let mut simplification = None;
        let (properties, points, triangles) = match solid {
            Solid::Box(size) => {
                let points: Vec<_> = (0..8)
                    .map(|i| {
                        DVec3::new(
                            (i & 1) as f64 - 0.5,
                            ((i >> 1) & 1) as f64 - 0.5,
                            ((i >> 2) & 1) as f64 - 0.5,
                        ) * size
                    })
                    .collect();
                let properties = MassProperties::solid_box(mass, size)?;
                let triangles = hull::triangulate(&points)?;
                (properties, points, triangles)
            }
            Solid::Hull(points) => {
                let original = points.len();
                let (points, triangles, simplified) = hull::cook(points)?;
                if simplified {
                    simplification = Some((original, points.len()));
                }
                (MassProperties::hull(mass, &points, &triangles)?, points, triangles)
            }
        };
        let features = Some(Rc::new(hull::features(&points, &triangles)?));
        let shape = Rc::new(Shape { mass, properties, points, features, sphere_radius: 0. });
        self.shapes.insert(key, shape.clone());
        Ok((shape, simplification))
    }

    fn push(&mut self, shape: &Shape, placement: &Placement, dynamic: bool) -> Result<()> {
        let Shape { mass, properties, points, features, sphere_radius } = shape;
        let sphere_radius = *sphere_radius;
        let rotation = placement.rotation;
        let centre = placement.translation + rotation * properties.centre;
        self.vector(column!("position"), centre);
        self.float(column!("rotation"), &rotation.to_array());
        self.vector(column!("velocity"), placement.velocity);
        self.vector(column!("angular_velocity"), placement.angular_velocity);
        self.vector(column!("local_centre"), properties.centre);
        self.float(column!("inverse_mass"), &[if dynamic { 1. / mass } else { 0. }]);
        self.float(column!("sphere_radius"), &[sphere_radius]);
        self.float(column!("friction"), &[placement.friction]);
        self.float(column!("bounciness"), &[placement.bounciness]);
        let inverse = if dynamic {
            properties.inertia.inverse()
        } else {
            DMat3::ZERO
        };
        for (key, v) in [
            (column!("inertia_x"), properties.inertia.x_axis),
            (column!("inertia_y"), properties.inertia.y_axis),
            (column!("inertia_z"), properties.inertia.z_axis),
            (column!("local_inverse_x"), inverse.x_axis),
            (column!("local_inverse_y"), inverse.y_axis),
            (column!("local_inverse_z"), inverse.z_axis),
        ] {
            ensure!(
                v.as_vec3().is_finite(),
                "mass or shape dimensions exceed single-precision inertia"
            );
            self.vector(key, v);
        }
        let vs = self.len(column!("local_vertex"));
        let fs = self.len(column!("local_normal"));
        let es = self.len(column!("edge_begin"));
        self.whole(column!("vertex_start"), vs);
        self.whole(column!("vertex_count"), points.len());
        self.whole(column!("face_start"), fs);
        self.whole(column!("edge_start"), es);
        let mut lower = DVec3::splat(if points.is_empty() {
            -sphere_radius
        } else {
            f64::INFINITY
        });
        let mut upper = -lower;
        // A rotating sphere has a stationary support plane. Only polyhedral
        // vertices contribute to the angular closing-speed bound used by CCD.
        let mut radius = 0.0_f64;
        for p in points {
            let local = *p - properties.centre;
            lower = lower.min(local);
            upper = upper.max(local);
            radius = radius.max(local.length());
            self.vector(column!("local_vertex"), local);
        }
        self.vector(column!("local_min"), lower);
        self.vector(column!("local_max"), upper);
        self.float(column!("bound_radius"), &[radius]);
        let mut inradius = if sphere_radius > 0. {
            sphere_radius
        } else {
            f64::INFINITY
        };
        if let Some(features) = features {
            // Only larger hulls walk their adjacency. Keep the offset rows
            // aligned with local vertices, including boxes and mesh triangles.
            let mut neighbors = vec![Vec::new(); if points.len() > 8 { points.len() } else { 0 }];
            if !neighbors.is_empty() {
                for edge in &features.edges {
                    let [a, b] = edge.vertices;
                    neighbors[a].push(b);
                    neighbors[b].push(a);
                }
            }
            for i in 0..points.len() {
                self.whole(column!("neighbor_start"), self.len(column!("neighbor_vertex")));
                if let Some(neighbors) = neighbors.get(i) {
                    for &j in neighbors {
                        self.whole(column!("neighbor_vertex"), vs + j);
                    }
                }
            }
            for face in &features.faces {
                let a = points[face[0]];
                let normal = (points[face[1]] - a).cross(points[face[2]] - a).normalize();
                inradius = inradius.min(normal.dot(a - properties.centre));
                self.vector(column!("local_normal"), normal);
                self.whole(column!("face_vertex"), vs + face[0]);
                let corners = self.len(column!("corner_vertex"));
                self.whole(column!("corner_start"), corners);
                self.whole(column!("corner_count"), face.len());
                for v in face {
                    self.whole(column!("corner_vertex"), vs + v);
                }
            }
            for edge in &features.edges {
                self.whole(column!("edge_begin"), vs + edge.vertices[0]);
                self.whole(column!("edge_end"), vs + edge.vertices[1]);
                self.whole(column!("edge_face_a"), fs + edge.faces[0]);
                self.whole(column!("edge_face_b"), fs + edge.faces[1]);
            }
        }
        self.float(column!("inradius"), &[if dynamic { inradius } else { 0. }]);
        let faces = self.len(column!("local_normal")) - fs;
        self.whole(column!("face_count"), faces);
        let edges = self.len(column!("edge_begin")) - es;
        self.whole(column!("edge_count"), edges);
        Ok(())
    }
}

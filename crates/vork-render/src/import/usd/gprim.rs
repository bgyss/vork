use super::*;
use std::{
    f64::consts::{FRAC_PI_2, TAU},
    ffi::CStr,
};

pub(super) fn supported(kind: &str) -> bool {
    matches!(
        kind,
        "Cube" | "Sphere" | "Cylinder" | "Cone" | "Capsule" | "Plane"
    )
}

/// Local polygonal geometry with a normal for each face corner. The mesh
/// importer applies stage units, winding, triangulation and material slots.
#[derive(Default)]
pub(super) struct Shape {
    pub points: Vec<f32>,
    pub counts: Vec<i32>,
    pub indices: Vec<i32>,
    pub normals: Vec<[f32; 3]>,
}

impl Shape {
    fn point(&mut self, p: [f64; 3]) -> i32 {
        let index = (self.points.len() / 3) as i32;
        self.points.extend(p.map(|v| v as f32));
        index
    }

    fn face(&mut self, indices: impl IntoIterator<Item = i32>, normal: impl Fn(i32) -> [f64; 3]) {
        let start = self.indices.len();
        for i in indices {
            self.indices.push(i);
            self.normals.push(normal(i).map(|v| v as f32));
        }
        self.counts.push((self.indices.len() - start) as i32);
    }

    fn box_faces(&mut self, width: f64, length: f64, half_height: Option<f64>) {
        for z in half_height.map_or(vec![0.], |h| vec![-h, h]) {
            for (x, y) in [
                (-width, -length),
                (width, -length),
                (width, length),
                (-width, length),
            ] {
                self.point([x, y, z]);
            }
        }
        if half_height.is_some() {
            self.face([3, 2, 1, 0], |_| [0., 0., -1.]);
            self.face([0, 1, 5, 4], |_| [0., -1., 0.]);
            self.face([1, 2, 6, 5], |_| [1., 0., 0.]);
            self.face([2, 3, 7, 6], |_| [0., 1., 0.]);
            self.face([3, 0, 4, 7], |_| [-1., 0., 0.]);
            self.face([4, 5, 6, 7], |_| [0., 0., 1.]);
        } else {
            self.face([0, 1, 2, 3], |_| [0., 0., 1.]);
        }
    }

    /// Revolve bottom-to-top cross sections (radius, z, radial normal, z normal).
    fn revolve(&mut self, profile: &[[f64; 4]], caps: bool) {
        const SIDES: usize = 32;
        let mut normals = Vec::new();
        let mut rings = Vec::new();
        for &[r, z, nr, nz] in profile {
            let mut ring = Vec::new();
            for j in 0..if r == 0. { 1 } else { SIDES } {
                let (sin, cos) = (TAU * j as f64 / SIDES as f64).sin_cos();
                ring.push(self.point([r * cos, r * sin, z]));
                normals.push([nr * cos, nr * sin, nz]);
            }
            rings.push(ring);
        }
        for pair in rings.windows(2) {
            let (bottom, top) = (&pair[0], &pair[1]);
            for j in 0..SIDES {
                let k = (j + 1) % SIDES;
                let a = bottom[j % bottom.len()];
                let b = bottom[k % bottom.len()];
                let c = top[k % top.len()];
                let d = top[j % top.len()];
                let normal = |i| normals[i as usize];
                if a == b {
                    self.face([a, c, d], normal);
                } else if c == d {
                    if caps {
                        // A cone apex has a separate side normal for each wedge.
                        let mut n =
                            glam::DVec3::from_array(normal(a)) + glam::DVec3::from_array(normal(b));
                        n = n.normalize();
                        self.face([a, b, c], |i| if i == c { n.to_array() } else { normal(i) });
                    } else {
                        self.face([a, b, c], normal);
                    }
                } else {
                    self.face([a, b, c, d], normal);
                }
            }
        }
        if caps {
            self.face(rings[0].iter().rev().copied(), |_| [0., 0., -1.]);
            let top = rings.last().unwrap();
            if top.len() > 1 {
                self.face(top.iter().copied(), |_| [0., 0., 1.]);
            }
        }
    }
}

pub(super) fn read(input: &mesh::MeshInput<'_>, prim: usize, kind: &str) -> Result<Option<Shape>> {
    let stage = &input.scene.stage;
    let path = &input.scene.paths[prim];
    let dimension = |field: &CStr, default| -> Result<f64> {
        if stage.time_samples(prim, Some(field))?.len() > 1 {
            visible_loss(
                input.file,
                path,
                field,
                "Showing the stage-start dimension. Bake animated dimensions to a Mesh.",
            );
        }
        Ok(stage.number(prim, field).unwrap_or(default))
    };
    let axis = if matches!(kind, "Cube" | "Sphere") {
        None
    } else {
        stage.token(prim, c"axis")
    };
    let orient: fn([f32; 3]) -> [f32; 3] = match axis.as_deref().unwrap_or("Z") {
        "X" => |[x, y, z]| [z, y, -x],
        "Y" => |[x, y, z]| [x, z, -y],
        "Z" => |p| p,
        axis => {
            visible_loss(
                input.file,
                path,
                c"axis",
                &format!("Skipping {kind} with invalid axis {axis:?}. Use X, Y or Z."),
            );
            return Ok(None);
        }
    };
    let mut shape = Shape::default();
    let positive = |v: f64| v.is_finite() && v > 0.;
    match kind {
        "Cube" => {
            let h = dimension(c"size", 2.)? / 2.;
            if positive(h) {
                shape.box_faces(h, h, Some(h));
            }
        }
        "Plane" => {
            let w = dimension(c"width", 2.)? / 2.;
            let l = dimension(c"length", 2.)? / 2.;
            if positive(w) && positive(l) {
                shape.box_faces(w, l, None);
            }
        }
        _ => {
            let capsule = kind == "Capsule";
            let r = dimension(c"radius", if capsule { 0.5 } else { 1. })?;
            let h = if kind == "Sphere" {
                0.
            } else {
                dimension(c"height", if capsule { 1. } else { 2. })? / 2.
            };
            if positive(r) && (positive(h) || h == 0. && matches!(kind, "Sphere" | "Capsule")) {
                match kind {
                    "Cylinder" => shape.revolve(&[[r, -h, 1., 0.], [r, h, 1., 0.]], true),
                    "Cone" => {
                        let n = (2. * h).hypot(r);
                        shape.revolve(&[[r, -h, 2. * h / n, r / n], [0., h, 0., 0.]], true);
                    }
                    _ => {
                        const STEPS: i32 = 8;
                        let mut profile = vec![[0., -h - r, 0., -1.]];
                        for i in 1 - STEPS..STEPS {
                            let angle = FRAC_PI_2 * f64::from(i) / f64::from(STEPS);
                            let (sin, cos) = angle.sin_cos();
                            if i == 0 && h > 0. {
                                profile.push([r, -h, 1., 0.]);
                            }
                            profile.push([r * cos, r * sin + if i < 0 { -h } else { h }, cos, sin]);
                        }
                        profile.push([0., h + r, 0., 1.]);
                        shape.revolve(&profile, false);
                    }
                }
            }
        }
    }
    if shape.points.is_empty() {
        visible_loss(
            input.file,
            path,
            c"dimensions",
            "Skipping a shape with invalid or collapsed dimensions. Author finite, positive dimensions.",
        );
        return Ok(None);
    }
    for p in shape.points.as_chunks_mut::<3>().0 {
        *p = orient(*p);
    }
    let sign = if stage.token(prim, c"orientation").as_deref() == Some("leftHanded") {
        -1.
    } else {
        1.
    };
    for n in &mut shape.normals {
        *n = orient(*n).map(|v| v * sign);
    }
    Ok(Some(shape))
}

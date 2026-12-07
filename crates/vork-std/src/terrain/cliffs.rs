//! Bed-controlled release faces fitted to the eroded source grid.
use super::{Grid, PackedMesh};
use anyhow::{Result, ensure};
use glam::{DVec2, DVec4, Vec3};
use std::collections::HashMap;
use vork_scene::{
    libraries::terrain::{CliffSettings, Cliffs},
    v2::BufferType,
};

pub(super) fn enabled(option: Option<&Cliffs>) -> bool {
    matches!(option, Some(Cliffs::Enabled(true) | Cliffs::Settings(_)))
}

pub(super) fn settings(option: Option<Cliffs>) -> Option<CliffSettings> {
    match option? {
        Cliffs::Enabled(true) => Some(Default::default()),
        Cliffs::Settings(settings) => Some(settings),
        Cliffs::Enabled(false) => None,
    }
}

pub(super) fn validate(option: Option<&Cliffs>) -> Result<()> {
    if let Some(Cliffs::Settings(s)) = option {
        ensure!(
            s.retreat.is_none_or(|v| (0.0..=1.0).contains(&v)),
            "cliffs.retreat requires a fraction in [0,1]"
        );
        if let Some([a, b]) = &s.joints {
            ensure!(
                a.spacing > 0. && b.spacing > 0.,
                "cliff joint spacing must be positive"
            );
            ensure!(
                (a.strike - b.strike).sin().abs() > 1e-6,
                "cliff joint families must intersect"
            );
        }
    }
    Ok(())
}

// Match the bundled procedural library's three-integer lookup3 finalizer.
fn random(x: i64, y: i64, z: i64, seed: u32) -> f64 {
    let init = 0xdeadbefcu32.wrapping_add(seed);
    let [mut a, mut b, mut c] = [x, y, z].map(|v| init.wrapping_add(v as u32));
    c = (c ^ b).wrapping_sub(b.rotate_left(14));
    a = (a ^ c).wrapping_sub(c.rotate_left(11));
    b = (b ^ a).wrapping_sub(a.rotate_left(25));
    c = (c ^ b).wrapping_sub(b.rotate_left(16));
    a = (a ^ c).wrapping_sub(c.rotate_left(4));
    b = (b ^ a).wrapping_sub(a.rotate_left(14));
    c = (c ^ b).wrapping_sub(b.rotate_left(24));
    f64::from(c) / f64::from(u32::MAX)
}
fn smooth(a: f64, b: f64, x: f64) -> f64 {
    let t = ((x - a) / (b - a)).clamp(0., 1.);
    t * t * (3. - 2. * t)
}

struct Vertex {
    xz: DVec2,
    bed: f64,
    soil: f64,
    wall: DVec4,
}
impl Vertex {
    fn midpoint(&self, other: &Self) -> Self {
        Self {
            xz: (self.xz + other.xz) * 0.5,
            bed: (self.bed + other.bed) * 0.5,
            soil: (self.soil + other.soil) * 0.5,
            wall: (self.wall + other.wall) * 0.5,
        }
    }
    fn inward(&self) -> DVec2 {
        -DVec2::new(self.wall.x, self.wall.z).normalize_or_zero()
    }
}

fn vertices(
    grid: &Grid,
    positions: &[u32],
    soil: &[u32],
    strata: Option<&super::Strata>,
) -> Vec<Vertex> {
    let (w, h) = (grid.cols, grid.rows);
    let p = |i: usize, k: usize| f64::from(f32::from_bits(positions[3 * i + k]));
    let soil = |i: usize| f64::from(f32::from_bits(soil[i]));
    let datum = |i: usize| strata.map_or(0., |s| super::bed_datum(s, p(i, 0), p(i, 2)));
    let bed = |i: usize| p(i, 1) - soil(i) - datum(i);
    let radius = ((3. / grid.spacing).round_ties_even() as usize).clamp(1, w.max(h));
    let bounds = |x: usize, n: usize, r: usize| (x.saturating_sub(r), (x + r).min(n - 1));
    let gradient = |i: usize, f: &dyn Fn(usize) -> f64, step| {
        let (x, z) = (i % w, i / w);
        let (l, r) = bounds(x, w, step);
        let (t, b) = bounds(z, h, step);
        DVec2::new(
            (f(z * w + r) - f(z * w + l)) / ((r - l) as f64 * grid.spacing),
            (f(b * w + x) - f(t * w + x)) / ((b - t) as f64 * grid.spacing),
        )
    };
    // Differentiate on the source grid before averaging. Clipped windows then
    // reproduce a plane even when they span the full width of a strip.
    let stride = w + 1;
    let mut sum = vec![DVec2::ZERO; stride * (h + 1)];
    for z in 0..h {
        let mut row = DVec2::ZERO;
        for x in 0..w {
            row += gradient(z * w + x, &|j| p(j, 1), radius);
            sum[(z + 1) * stride + x + 1] = row + sum[z * stride + x + 1];
        }
    }
    (0..w * h)
        .map(|i| {
            let (l, r) = bounds(i % w, w, radius);
            let (t, b) = bounds(i / w, h, radius);
            let slope = (sum[(b + 1) * stride + r + 1]
                - sum[(b + 1) * stride + l]
                - sum[t * stride + r + 1]
                + sum[t * stride + l])
                / ((r + 1 - l) * (b + 1 - t)) as f64;
            let dip = gradient(i, &datum, 1).dot(slope.normalize_or_zero());
            let length = (1. + slope.length_squared()).sqrt();
            Vertex {
                xz: DVec2::new(p(i, 0), p(i, 2)),
                bed: bed(i),
                soil: soil(i),
                wall: DVec4::new(-slope.x / length, 1. / length, -slope.y / length, dip),
            }
        })
        .collect()
}

fn refine(
    mesh: &mut PackedMesh,
    indices: &mut Vec<u32>,
    vertices: &mut Vec<Vertex>,
    limit: f64,
) -> Result<()> {
    let key = |a: u32, b: u32| (u64::from(a.min(b)) << 32) | u64::from(a.max(b));
    let mut edges = HashMap::new();
    let mut endpoints = Vec::new();
    for face in indices.chunks_exact(3) {
        if face.iter().any(|&id| {
            let v = &vertices[id as usize];
            v.wall.y < 0.9 && v.soil * v.wall.y < limit
        }) {
            for i in 0..3 {
                let (a, b) = (face[i], face[(i + 1) % 3]);
                if let std::collections::hash_map::Entry::Vacant(entry) = edges.entry(key(a, b)) {
                    entry.insert(u32::try_from(vertices.len() + endpoints.len())?);
                    endpoints.push((a as usize, b as usize));
                }
            }
        }
    }
    if endpoints.is_empty() {
        return Ok(());
    }
    for &(a, b) in &endpoints {
        vertices.push(vertices[a].midpoint(&vertices[b]));
    }
    for (_, kind, words) in &mut mesh.columns {
        let width = kind.width();
        words.reserve(endpoints.len() * width);
        for &(a, b) in &endpoints {
            for k in 0..width {
                words.push(
                    (0.5 * f32::from_bits(words[a * width + k])
                        + 0.5 * f32::from_bits(words[b * width + k]))
                    .to_bits(),
                );
            }
        }
    }
    let mut out = Vec::with_capacity(indices.len() + 6 * edges.len());
    for f in indices.chunks_exact(3) {
        let m = [0, 1, 2].map(|i| edges.get(&key(f[i], f[(i + 1) % 3])).copied());
        if m.iter().all(Option::is_none) {
            out.extend_from_slice(f);
            continue;
        }
        let i = (0..3)
            .find(|&i| m[i].is_some() && m[(i + 2) % 3].is_none())
            .unwrap_or(0);
        let [a, b, c] = [f[i], f[(i + 1) % 3], f[(i + 2) % 3]];
        let ab = m[i].unwrap();
        match (m[(i + 1) % 3], m[(i + 2) % 3]) {
            (Some(bc), Some(ca)) => out.extend([a, ab, ca, ab, b, bc, ca, bc, c, ab, bc, ca]),
            (Some(bc), None) => out.extend([a, ab, c, ab, b, bc, ab, bc, c]),
            (None, None) => out.extend([a, ab, c, ab, b, c]),
            _ => unreachable!(),
        }
    }
    *indices = out;
    Ok(())
}

struct Layer {
    bottom: f64,
    thick: f64,
    weakness: f64,
    axis: [DVec2; 2],
    spacing: DVec2,
    persistence: f64,
    // Accumulate weighted centre and uphill direction, then store fitted plane.
    cells: HashMap<(i64, i64), (DVec2, DVec2, f64)>,
}
impl Layer {
    fn uv(&self, v: &Vertex) -> DVec2 {
        DVec2::new(v.xz.dot(self.axis[0]), v.xz.dot(self.axis[1])) / self.spacing
            + (v.bed - self.bottom) * DVec2::new(0.13, -0.07) / self.thick
    }
    fn depth(&self, v: &Vertex, layer: i64, seed: u32) -> f64 {
        let uv = self.uv(v) - 0.5;
        let base = uv.floor();
        let t = uv - base;
        let bevel = DVec2::new(smooth(0.4, 0.6, t.x), smooth(0.4, 0.6, t.y));
        let mut depth = 0.;
        for (dx, wx) in [(0, 1. - bevel.x), (1, bevel.x)] {
            for (dz, wz) in [(0, 1. - bevel.y), (1, bevel.y)] {
                let cell = (
                    (base.x as i64).saturating_add(dx),
                    (base.y as i64).saturating_add(dz),
                );
                let released = random(cell.0, cell.1, layer, seed) < self.persistence;
                let setback =
                    self.thick * (0.05 + 0.15 * self.weakness + if released { 0.34 } else { 0. });
                let fitted = self
                    .cells
                    .get(&cell)
                    .map_or(setback, |&(_, normal, plane)| {
                        (plane - v.xz.dot(normal) + setback) / v.inward().dot(normal).max(0.3)
                    });
                depth += wx * wz * fitted.clamp(0., 0.85 * self.thick);
            }
        }
        depth
    }
}

#[derive(Debug)]
pub(super) struct Edits {
    pub(super) irregular: Vec<bool>,
    pub(super) fallback: Vec<Vec3>,
    pub(super) exposure: Vec<f32>,
}

pub(super) fn apply(
    mesh: &mut PackedMesh,
    grid: &Grid,
    strata: Option<&super::Strata>,
    settings: CliffSettings,
) -> Result<Edits> {
    let slot = mesh
        .columns
        .iter()
        .position(|c| c.0 == "indices")
        .ok_or_else(|| anyhow::anyhow!("cliff mesh requires triangle indices"))?;
    let (_, kind, mut indices) = mesh.columns.remove(slot);
    ensure!(
        kind == BufferType::U32
            && indices.len() == mesh.index_count
            && indices.len() % 3 == 0
            && indices
                .iter()
                .all(|&i| (i as usize) < grid.cols * grid.rows),
        "invalid cliff triangle indices"
    );
    let idx = |name| mesh.columns.iter().position(|c| c.0 == name).unwrap();
    let pi = idx("POSITION");
    let mut vs = vertices(
        grid,
        &mesh.columns[pi].2,
        &mesh.columns[idx("_SOIL")].2,
        strata,
    );
    let source = vs.len();

    let beds = strata.map_or_else(
        || vec![(3., 1.)],
        |s| {
            s.beds
                .iter()
                .map(|b| (b.thickness, b.erodibility))
                .collect()
        },
    );
    let mut tops = Vec::new();
    let mut cycle = 0.;
    for &(thick, _) in &beds {
        cycle += thick;
        tops.push(cycle);
    }
    let locate = |height: f64| {
        let phase = height.rem_euclid(cycle);
        let index = tops.partition_point(|&t| t <= phase).min(beds.len() - 1);
        let layer = (height / cycle).floor() as i64;
        (
            layer
                .saturating_mul(beds.len() as i64)
                .saturating_add(index as i64),
            phase - (tops[index] - beds[index].0),
        )
    };
    let make_layer = |id: i64| {
        let i = id.rem_euclid(beds.len() as i64) as usize;
        let (thick, weakness) = beds[i];
        let angle = 2.8 * random(id, 2, 5, settings.seed);
        let u = DVec2::from_angle(angle);
        let (axis, spacing) = settings.joints.as_ref().map_or_else(
            || {
                (
                    [
                        u,
                        u.perp() + (0.4 * random(id, 7, 1, settings.seed) - 0.2) * u,
                    ],
                    thick * DVec2::new(1.35, 2.1),
                )
            },
            |[a, b]| {
                (
                    [
                        DVec2::from_angle(a.strike).perp(),
                        DVec2::from_angle(b.strike).perp(),
                    ],
                    DVec2::new(a.spacing, b.spacing),
                )
            },
        );
        Layer {
            bottom: id.div_euclid(beds.len() as i64) as f64 * cycle + tops[i] - thick,
            thick,
            weakness: (0.55 * weakness).min(1.),
            axis,
            spacing,
            persistence: 0.30 + 0.45 * random(id, 5, 8, settings.seed),
            cells: HashMap::new(),
        }
    };
    let mut layers = HashMap::new();
    for v in &vs[..source] {
        let id = locate(v.bed).0;
        let layer = layers.entry(id).or_insert_with(|| make_layer(id));
        let uv = layer.uv(v).floor();
        let weight = (smooth(0.03, 0.5, 1. - v.wall.y) * (1. - smooth(0.1, 1., v.soil * v.wall.y)))
            .max(0.002);
        let sum = layer.cells.entry((uv.x as i64, uv.y as i64)).or_default();
        sum.0 += weight * v.xz;
        sum.1 += weight * v.inward();
        sum.2 += weight;
    }
    for layer in layers.values_mut() {
        let [u, v] = layer.axis;
        for (center, dir, plane) in layer.cells.values_mut() {
            let axis = if dir.dot(u).abs() > dir.dot(v).abs() {
                u
            } else {
                v
            };
            *dir = if axis.dot(*dir) >= 0. { axis } else { -axis };
            *plane = center.dot(*dir) / *plane;
        }
    }
    let limit = 0.65 * beds.iter().map(|b| b.0).fold(0., f64::max);
    for _ in 0..2 {
        refine(mesh, &mut indices, &mut vs, limit)?;
    }
    let positions = &mut mesh.columns[pi].2;
    let mut irregular = vec![false; vs.len()];
    let mut fallback = Vec::with_capacity(vs.len());
    let mut exposure = Vec::with_capacity(vs.len());
    for (i, v) in vs.into_iter().enumerate() {
        let (id, within) = locate(v.bed);
        let thick = beds[id.rem_euclid(beds.len() as i64) as usize].0;
        let mask = (1. - smooth(0.15 * thick, 0.65 * thick, v.soil * v.wall.y))
            * smooth(0.1, 0.45, 1. - v.wall.y);
        let mut shift = Vec3::ZERO;
        if mask > 0. {
            let next = if within < 0.5 * thick {
                id.saturating_sub(1)
            } else {
                id.saturating_add(1)
            };
            let width = 0.18 * thick.min(beds[next.rem_euclid(beds.len() as i64) as usize].0);
            let blend = 0.5 + 0.5 * smooth(0., width, within.min(thick - within));
            let mut depth = 0.;
            for (layer, weight) in [(id, blend), (next, 1. - blend)] {
                if weight > 0. {
                    depth += weight
                        * layers
                            .entry(layer)
                            .or_insert_with(|| make_layer(layer))
                            .depth(&v, layer, settings.seed);
                }
            }
            let uphill = v.inward();
            let dir = glam::DVec3::new(uphill.x, v.wall.w, uphill.y);
            shift = (dir
                * (mask
                    * depth.min(0.86 * thick / dir.length().max(1e-8))
                    * settings.retreat.unwrap_or(CliffSettings::DEFAULT_RETREAT)))
            .as_vec3();
        }
        let words = &mut positions[3 * i..3 * i + 3];
        let before = Vec3::from_array([words[0], words[1], words[2]].map(f32::from_bits));
        let after = before + shift;
        ensure!(
            after.is_finite(),
            "cliff geometry exceeds the mesh coordinate range"
        );
        words.copy_from_slice(&after.to_array().map(f32::to_bits));
        let moved = after != before;
        irregular[i] = moved || i >= source;
        exposure.push(if moved { mask as f32 } else { 0. });
        fallback.push(v.wall.truncate().normalize().as_vec3());
    }
    // A split or a displacement changes the operator at every corner of the face.
    let changed = irregular.clone();
    for face in indices.chunks_exact(3) {
        if face.iter().any(|&i| changed[i as usize]) {
            for &i in face {
                irregular[i as usize] = true;
            }
        }
    }
    mesh.index_count = indices.len();
    mesh.columns.push(("indices", BufferType::U32, indices));
    Ok(Edits {
        irregular,
        fallback,
        exposure,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::terrain::{Terrain, packed};

    #[test]
    fn topology_is_named_and_validated_before_refinement() -> Result<()> {
        let options = r#"{"name":"strip","height":[[0,10],[0,10]],"spacing":1}"#;
        for invalid in [false, true] {
            let mut mesh = packed(Terrain::parse(options)?, |_, _, _, _| Ok(()))?;
            let slot = mesh.columns.iter().position(|c| c.0 == "indices").unwrap();
            if invalid {
                mesh.columns[slot].2[0] = 4;
            }
            mesh.columns.swap(0, slot);
            let result = apply(
                &mut mesh,
                &Grid {
                    cols: 2,
                    rows: 2,
                    spacing: 1.,
                },
                None,
                Default::default(),
            );
            if invalid {
                assert!(result.unwrap_err().to_string().contains("indices"));
            } else {
                result?;
            }
        }
        Ok(())
    }

    #[test]
    fn distant_cliffs_preserve_the_fields_of_a_gentle_ridge() -> Result<()> {
        let mut row = vec![0.; 32];
        row[2] = 0.4;
        for (x, height) in row[20..].iter_mut().enumerate() {
            *height = 6. * x as f64;
        }
        let mut options = serde_json::json!({"name":"ridge","spacing":1,
            "height":vec![row; 5],"height_mask":[0,1],"slope_mask":[0,1],
            "strata":{"beds":[{"thickness":3,"erodibility":1}]}});
        let build = |opts: &serde_json::Value| {
            packed(Terrain::parse(&opts.to_string())?, |_, _, _, _| Ok(()))
        };
        let plain = build(&options)?;
        options["cliffs"] = true.into();
        let cliffs = build(&options)?;
        let exposure = &cliffs.columns.iter().find(|c| c.0 == "_CLIFF").unwrap().2;
        assert!(exposure.iter().any(|v| f32::from_bits(*v) > 0.5));
        for (name, kind, original) in &plain.columns {
            if *name == "indices" {
                continue;
            }
            let result = &cliffs.columns.iter().find(|c| c.0 == *name).unwrap().2;
            for z in 0..5 {
                for x in 0..8 {
                    let start = (32 * z + x) * kind.width();
                    for k in start..start + kind.width() {
                        assert_eq!(
                            f32::from_bits(result[k]),
                            f32::from_bits(original[k]),
                            "{name} at ({x},{z})"
                        );
                    }
                }
            }
        }
        Ok(())
    }

    #[test]
    fn grid_curvature_reads_completed_wall_normals_across_the_patch_boundary() -> Result<()> {
        let height: Vec<Vec<_>> = (0..7)
            .map(|z| {
                (0..32)
                    .map(|x| {
                        let ripple = 0.4 * (0.8 * x as f64 + 0.5 * z as f64).cos();
                        ripple + 8. * (x as f64 - 16.).max(0.)
                    })
                    .collect()
            })
            .collect();
        let options = serde_json::json!({"name":"transition","spacing":1,"height":height,
            "cliffs":true, "strata":{"beds":[{"thickness":3,"erodibility":1}]}});
        let mesh = packed(Terrain::parse(&options.to_string())?, |_, _, _, _| Ok(()))?;
        let words = |name| &mesh.columns.iter().find(|c| c.0 == name).unwrap().2;
        let vector = |name, i: usize| {
            glam::DVec3::from_array(
                [0, 1, 2].map(|k| f32::from_bits(words(name)[3 * i + k]) as f64),
            )
        };
        // The centre still has six grid triangles. Its eastern neighbor also
        // touches a refined face, so its final normal comes from the wall fan.
        let centre = 3 * 32 + 11;
        let incident = |i: usize| {
            words("indices")
                .chunks_exact(3)
                .filter(move |face| face.contains(&(i as u32)))
        };
        assert_eq!(incident(centre).count(), 6);
        assert!(incident(centre).flatten().all(|&j| j < 32 * 7));
        assert!(incident(centre + 1).flatten().any(|&j| j >= 32 * 7));
        let east = incident(centre + 1)
            .map(|face| {
                let [p, q, r] = [face[0], face[1], face[2]].map(|j| vector("POSITION", j as usize));
                (q - p).cross(r - p)
            })
            .sum::<glam::DVec3>()
            .normalize();
        let expected = 0.5
            * (east.x - vector("NORMAL", centre - 1).x + vector("NORMAL", centre + 32).z
                - vector("NORMAL", centre - 32).z);
        let curvature = f32::from_bits(words("_CURVATURE")[centre]) as f64;
        assert!(
            (curvature - expected).abs() < 1e-5,
            "{curvature} vs {expected}"
        );
        Ok(())
    }

    #[test]
    fn narrow_wall_keeps_exposed_rock() -> Result<()> {
        for rows in [2, 17] {
            let opts = serde_json::json!({"name":"strip","spacing":1,"height":vec![[0,10];rows],"cliffs":true});
            let mesh = packed(Terrain::parse(&opts.to_string())?, |_, _, _, _| Ok(()))?;
            let exposure = &mesh.columns.iter().find(|c| c.0 == "_CLIFF").unwrap().2;
            assert!(exposure.len() > 2 * rows);
            assert!(exposure.iter().any(|v| f32::from_bits(*v) > 0.5));
        }
        Ok(())
    }

    #[test]
    fn flat_ground_has_zero_cliff_exposure_and_needs_no_refinement() -> Result<()> {
        let mut opts = serde_json::json!({"name":"plain","spacing":1,"height":[[2,2,2],[2,2,2]]});
        for option in [None, Some(false), Some(true)] {
            if let Some(enabled) = option {
                opts["cliffs"] = enabled.into();
            }
            let mesh = packed(
                Terrain::parse(&serde_json::to_string(&opts)?)?,
                |_, _, _, _| Ok(()),
            )?;
            let exposure = mesh.columns.iter().find(|c| c.0 == "_CLIFF");
            if option == Some(true) {
                let values = &exposure.unwrap().2;
                assert_eq!(values.len(), 6);
                assert!(values.iter().all(|&word| f32::from_bits(word).abs() < 1e-6));
            } else {
                assert!(exposure.is_none());
            }
            let indices = &mesh.columns.iter().find(|c| c.0 == "indices").unwrap().2;
            assert_eq!(indices.len(), 12);
        }
        Ok(())
    }

    #[test]
    fn custom_joint_traces_keep_their_phase_when_resampled() -> Result<()> {
        fn surface(count: usize, seed: u32) -> Result<Vec<f32>> {
            let spacing = 8. / count as f64;
            let row: Vec<_> = (0..=count).map(|i| i as f64 * spacing * 4.).collect();
            let options = serde_json::json!({"name":"rock", "spacing":spacing,
                "height":vec![row; count+1], "strata":{"beds":[{"thickness":5,"erodibility":1}]},
                "cliffs":{"joints":[{"strike":0.3,"spacing":3},{"strike":1.9,"spacing":4}],
                "seed":seed,"retreat":0.8}});
            // The eager CLI parses text. The packed scene entry reads parsed options.
            let mesh = packed(
                Terrain::parse(&serde_json::to_string(&options)?)?,
                |_, _, _, _| Ok(()),
            )?;
            let (_, _, words) = mesh.columns.iter().find(|c| c.0 == "POSITION").unwrap();
            Ok(words
                .chunks_exact(3)
                .take((count + 1).pow(2))
                .map(|p| f32::from_bits(p[0]))
                .collect())
        }
        let coarse = surface(32, 9)?;
        let fine = surface(64, 9)?;
        let reseeded = surface(32, 10)?;
        let difference = |other: &[f32], step: usize| {
            coarse
                .iter()
                .enumerate()
                .map(|(i, x)| {
                    let j = (i / 33) * step * (32 * step + 1) + (i % 33) * step;
                    (x - other[j]).abs()
                })
                .sum::<f32>()
                / coarse.len() as f32
        };
        assert!(
            difference(&fine, 2) < 0.2,
            "mean shift at shared samples exceeds 20 cm"
        );
        assert!(
            difference(&reseeded, 1) > 0.05,
            "seed must vary block release"
        );
        Ok(())
    }

    #[test]
    fn cliff_patch_retires_blocks_along_dip_and_preserves_attribute_domains() -> Result<()> {
        let row: Vec<_> = (0..13).map(|x| x as f64 * 5.).collect();
        let mut opts = serde_json::json!({"name":"wall","spacing":1.,"height":vec![row;7],
            "strata":{"beds":[{"thickness":3.,"erodibility":1.}],"dip":[0.2,0.]},
            "height_mask":[0,60],"slope_mask":[0,1.57], "erode":{"steps":1,"rain":0}});
        let build = |opts| {
            packed(
                Terrain::new(serde_json::from_value(opts)?)?,
                |b, _, _, _| {
                    b.soil.fill(0.);
                    for (i, flow) in b.flow.iter_mut().enumerate() {
                        *flow = (i % 13) as f64;
                    }
                    Ok(())
                },
            )
        };
        let ordinary = build(opts.clone())?;
        opts["cliffs"] = true.into();
        let cliff = build(opts.clone())?;
        let column =
            |mesh: &PackedMesh, name: &str| mesh.columns.iter().position(|c| c.0 == name).unwrap();
        let positions = |mesh: &PackedMesh| {
            mesh.columns[column(mesh, "POSITION")]
                .2
                .chunks_exact(3)
                .map(|v| Vec3::from_array([v[0], v[1], v[2]].map(f32::from_bits)))
                .collect::<Vec<_>>()
        };
        let original = positions(&ordinary);
        let refined = positions(&cliff);
        assert!(refined.len() > original.len());
        let indices = &cliff.columns[column(&cliff, "indices")].2;
        let mut areas = vec![glam::DVec3::ZERO; refined.len()];
        for face in indices.chunks_exact(3) {
            let [a, b, c] = [face[0], face[1], face[2]].map(|v| v as usize);
            let [p, q, r] = [a, b, c].map(|j| refined[j].as_dvec3());
            let area = (q - p).cross(r - p);
            for j in [a, b, c] {
                areas[j] += area;
            }
        }
        let normals = &cliff.columns[column(&cliff, "NORMAL")].2;
        for i in original.len()..refined.len() {
            let n = Vec3::from_array([0, 1, 2].map(|k| f32::from_bits(normals[3 * i + k])));
            if let Some(expected) = areas[i].try_normalize() {
                assert!(n.distance(expected.as_vec3()) < 1e-5);
            }
        }
        let mut moved = 0;
        for (old, new) in original.iter().zip(&refined) {
            let shift = *new - *old;
            assert!((shift.y - 0.2 * shift.x).abs() < 1e-5);
            if shift.x > 0.01 {
                moved += 1;
            }
        }
        assert!(moved > original.len() / 2);
        let field = |name, i: usize| f32::from_bits(cliff.columns[column(&cliff, name)].2[i]);
        for (i, p) in refined.iter().enumerate() {
            // Material points retreat parallel to dip. Recover their source x
            // from the plane equation, including at both levels of edge splits.
            let source_x = (p.y + 4. - 0.2 * p.x) / 4.8;
            assert!((field("_FLOW", i) - source_x).abs() < 1e-5);
            let slope = field("NORMAL", 3 * i + 1).clamp(-1., 1.).acos();
            assert!((field("_SLOPE", i) - slope).abs() < 1e-5);
            assert!((field("_HEIGHT_MASK", i) - smooth(0., 60., p.y.into()) as f32).abs() < 1e-5);
            assert!((field("_SLOPE_MASK", i) - smooth(0., 1.57, slope.into()) as f32).abs() < 1e-5);
        }
        assert!(
            refined
                .iter()
                .enumerate()
                .any(|(i, _)| field("_CURVATURE", i).abs() > 0.01)
        );
        for (name, kind, values) in &cliff.columns {
            if *name == "indices" {
                assert!(values.iter().all(|&i| (i as usize) < refined.len()));
            } else {
                assert_eq!(values.len(), refined.len() * kind.width());
            }
        }
        opts["strata"]["warp"] = serde_json::json!({"amplitude":1.5,"wavelength":4,"seed":9});
        let warped = build(opts.clone())?;
        let strata = serde_json::from_value(opts["strata"].clone())?;
        for (i, p) in positions(&warped).iter().enumerate() {
            let soil = f32::from_bits(warped.columns[column(&warped, "_SOIL")].2[i]);
            let bed = f32::from_bits(warped.columns[column(&warped, "_BED")].2[i]);
            let datum = super::super::bed_datum(&strata, p.x.into(), p.z.into());
            assert!((f64::from(p.y) - f64::from(soil) - datum - f64::from(bed)).abs() < 1e-5);
        }
        Ok(())
    }
}

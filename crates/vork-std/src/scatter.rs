//! Area-weighted point sampling in the geometry's authored coordinates.
use anyhow::{Context, Result, ensure};
use glam::DVec3;
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::HashMap;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Options {
    scene: Value,
    name: String,
    geometry: String,
    instance: String,
    density: f64,
    #[serde(default)]
    distance_min: f64,
    #[serde(default)]
    seed: u64,
    density_mask: Option<Vec<f64>>,
}

// SplitMix64 with an open interval for exponential arrival times.
struct Random(u64);
impl Random {
    fn draw(&mut self) -> f64 {
        self.0 = self.0.wrapping_add(0x9e3779b97f4a7c15);
        let mut x = self.0;
        x = (x ^ (x >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
        x = (x ^ (x >> 27)).wrapping_mul(0x94d049bb133111eb);
        (((x ^ (x >> 31)) >> 12) as f64 + 0.5) / (1u64 << 52) as f64
    }
}

fn read_column<T: serde::de::DeserializeOwned>(
    scene: &Value,
    reference: &Value,
    kind: &str,
    stride: usize,
    decode: impl Fn(&[u8]) -> T,
) -> Result<Vec<T>> {
    let buffer = match reference.as_str() {
        Some(key) => scene["buffers"]
            .get(key)
            .context("missing geometry buffer")?,
        None => reference,
    };
    ensure!(
        buffer["type"].as_str() == Some(kind),
        "expected a {kind} buffer"
    );
    if let Some(data) = buffer.get("data").filter(|v| !v.is_null()) {
        return Ok(serde_json::from_value(data.clone())?);
    }
    let path = buffer["file"]
        .as_str()
        .context("buffer needs data or file")?;
    let file = vork_inputs::bytes(path).with_context(|| format!("read geometry buffer {path}"))?;
    let offset = buffer
        .get("offset")
        .map(|v| serde_json::from_value(v.clone()))
        .transpose()?
        .unwrap_or(0usize);
    let bytes = file.get(offset..).context("buffer offset exceeds file")?;
    let bytes = match buffer.get("count").filter(|v| !v.is_null()) {
        Some(count) => {
            let count: usize = serde_json::from_value(count.clone())?;
            bytes
                .get(..count.checked_mul(stride).context("buffer size overflow")?)
                .context("buffer count exceeds file")?
        }
        None => bytes,
    };
    ensure!(
        offset % 4 == 0 && bytes.len() % stride == 0,
        "misaligned geometry buffer"
    );
    Ok(bytes.chunks_exact(stride).map(decode).collect())
}

pub fn evaluate(argument: &str) -> Result<String> {
    let o: Options = serde_json::from_str(argument)?;
    ensure!(
        !o.name.trim().is_empty() && !o.name.contains(['.', '/']),
        "supply a name without . or /"
    );
    ensure!(
        o.density >= 0. && o.distance_min >= 0.,
        "density and distance_min must be nonnegative"
    );
    let meshes = &o.scene["geometry"];
    let mesh = meshes
        .get(&o.geometry)
        .context("geometry must name the sampled mesh")?;
    let mut expanded;
    let mesh = if mesh.get("geo").is_some() || mesh.get("std").is_some() {
        expanded = json!({"geometry":{"surface":mesh}});
        crate::expand_scene(&mut expanded, &vork_inputs::current_dir()?)?;
        &expanded["geometry"]["surface"]
    } else {
        mesh
    };
    ensure!(
        meshes.get(&o.instance).is_some(),
        "instance must name the prototype geometry"
    );
    ensure!(
        mesh.get("topology")
            .and_then(Value::as_str)
            .unwrap_or("triangles")
            == "triangles",
        "scatter requires triangulated geometry"
    );
    let positions: Vec<DVec3> = read_column(
        &o.scene,
        &mesh["attributes"]["POSITION"],
        "vec3",
        12,
        |bytes| {
            DVec3::from_array(std::array::from_fn(|i| {
                f32::from_le_bytes(bytes[i * 4..i * 4 + 4].try_into().unwrap()) as f64
            }))
        },
    )?;
    ensure!(
        positions.iter().all(|p| p.is_finite()),
        "POSITION must be finite"
    );
    let indices: Vec<usize> = match mesh.get("indices").filter(|v| !v.is_null()) {
        Some(indices) => read_column(&o.scene, indices, "u32", 4, |bytes| {
            u32::from_le_bytes(bytes.try_into().unwrap()) as usize
        })?,
        None => (0..positions.len()).collect(),
    };
    if let Some(counts) = mesh.get("face_vertex_counts").filter(|v| !v.is_null()) {
        let counts = counts.as_array().context("face_vertex_counts must be an array")?;
        for (face, count) in counts.iter().enumerate() {
            ensure!(
                count.as_u64() == Some(3),
                "scatter requires triangulated geometry: geometry {:?} face {face} has {count} corners, expected 3",
                o.geometry
            );
        }
        let corners = counts.len() * 3;
        ensure!(
            counts.is_empty() || corners == indices.len(),
            "geometry {:?}: face_vertex_counts cover {corners} of {} corners",
            o.geometry,
            indices.len()
        );
    }
    ensure!(
        indices.len() % 3 == 0 && indices.iter().all(|i| *i < positions.len()),
        "supply valid triangle indices"
    );
    if let Some(m) = &o.density_mask {
        ensure!(
            m.len() == positions.len() && m.iter().all(|v| (0. ..=1.).contains(v)),
            "density_mask needs one weight in [0, 1] per vertex"
        );
    }
    let mut rng = Random(o.seed);
    let mut points = Vec::new();
    for face in indices.chunks_exact(3) {
        let a = positions[face[0]];
        let ab = positions[face[1]] - a;
        let ac = positions[face[2]] - a;
        let weights = [0, 1, 2].map(|i| o.density_mask.as_ref().map_or(1., |m| m[face[i]]));
        let upper = weights.into_iter().fold(0., f64::max);
        let mut remaining = 0.5 * ab.cross(ac).length() * o.density * upper;
        ensure!(
            remaining.is_finite() && remaining < usize::MAX as f64,
            "sample count exceeds addressable memory"
        );
        loop {
            remaining += rng.draw().ln();
            if remaining < 0. {
                break;
            }
            let (mut u, mut v) = (rng.draw(), rng.draw());
            if u + v > 1. {
                u = 1. - u;
                v = 1. - v;
            }
            if rng.draw() * upper < (1. - u - v) * weights[0] + u * weights[1] + v * weights[2] {
                points.push(a + u * ab + v * ac);
            }
        }
    }
    if o.distance_min > 0. {
        for i in (1..points.len()).rev() {
            points.swap(i, (rng.draw() * (i + 1) as f64) as usize);
        }
        let mut buckets: HashMap<[i64; 3], Vec<DVec3>> = HashMap::new();
        points.retain(|p| {
            let cell = (*p / o.distance_min).floor().as_i64vec3();
            for dz in -1..=1 {
                for dy in -1..=1 {
                    for dx in -1..=1 {
                        let key = [
                            cell.x.saturating_add(dx),
                            cell.y.saturating_add(dy),
                            cell.z.saturating_add(dz),
                        ];
                        if buckets.get(&key).is_some_and(|group| {
                            group.iter().any(|q| p.distance(*q) < o.distance_min)
                        }) {
                            return false;
                        }
                    }
                }
            }
            buckets.entry(cell.to_array()).or_default().push(*p);
            true
        });
    }
    if points.is_empty() {
        return Ok("{}".into());
    }
    let node = format!("{}_instances", o.name);
    let buffer = format!("{node}_TRANSLATION");
    Ok(json!({"nodes":[{"name":node,"type":"mesh","geometry":o.instance,"instances":{"attributes":{"TRANSLATION":buffer}}}],
        "buffers":{(buffer):{"type":"vec3","data":points}}}).to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn options() -> Value {
        json!({
            "scene": {
                "geometry": {
                    "surface": {
                        "attributes": {"POSITION": "positions"},
                        "indices": "indices"
                    },
                    "prototype": {"std": "box"}
                },
                "buffers": {
                    "positions": {"type": "vec3", "data": [[0,0,0],[1,0,0],[0,0,1],[1,0,1]]},
                    "indices": {"type": "u32", "data": [0,1,2,1,3,2]}
                }
            },
            "name": "plants",
            "geometry": "surface",
            "instance": "prototype",
            "density": 32,
            "seed": 7
        })
    }

    #[test]
    fn explicit_triangle_counts_scatter_the_same_points() {
        let mut options = options();
        let points = |options: &Value| {
            let result: Value =
                serde_json::from_str(&evaluate(&options.to_string()).unwrap()).unwrap();
            serde_json::from_value::<Vec<DVec3>>(
                result["buffers"]["plants_instances_TRANSLATION"]["data"].clone(),
            )
            .unwrap()
        };
        let implicit = points(&options);
        options["scene"]["geometry"]["surface"]["face_vertex_counts"] = json!([3, 3]);
        let explicit = points(&options);
        assert!(!implicit.is_empty());
        assert_eq!(explicit.len(), implicit.len());
        for (actual, expected) in explicit.iter().zip(implicit) {
            assert!(actual.distance(expected) < 1e-9);
        }
    }

    #[test]
    fn scatter_rejects_nontriangular_faces_and_incomplete_counts() {
        let mut options = options();
        options["scene"]["geometry"]["surface"]["face_vertex_counts"] = json!([3, 4]);
        let error = evaluate(&options.to_string()).unwrap_err().to_string();
        assert!(error.contains("face 1 has 4 corners"), "{error}");

        options["scene"]["geometry"]["surface"]["face_vertex_counts"] = json!([3]);
        let error = evaluate(&options.to_string()).unwrap_err().to_string();
        assert!(error.contains("cover 3 of 6 corners"), "{error}");
    }
}

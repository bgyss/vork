//! Diagnostics on authored mesh fragments, using the installation readers.
use crate::{
    buffers::AttributeData,
    geometry::{edge_uses, weld_key},
    polygon,
};
use anyhow::{Context, Result, ensure};
use glam::DVec3;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashSet},
    path::Path,
};
use vork_scene::v2::{BufferType, Geometry, Scene};

#[doc(hidden)]
pub fn check_fragment(path: &Path, selected: Option<&str>) -> Result<BTreeMap<String, Value>> {
    let bytes = std::fs::read(path)?;
    let mut doc: Value = serde_json::from_slice(&bytes)?;
    if doc.get("geometry").is_none() && doc.get("scene").is_some() {
        doc = doc["scene"].take();
    }

    ensure!(doc.is_object(), "mesh fragment must be a JSON object");
    let mut report = BTreeMap::new();
    let mut geometry = serde_json::Map::new();
    if let Some(meshes) = doc["geometry"].as_object_mut() {
        for (name, mesh) in std::mem::take(meshes) {
            if selected.is_some_and(|selected| selected != name) {
                continue;
            }
            let topology = mesh
                .get("topology")
                .and_then(Value::as_str)
                .unwrap_or("triangles");
            if topology != "triangles" || mesh.get("attributes").is_none() {
                report.insert(name, json!({"skipped": if topology == "triangles" { "std/other" } else { topology }}));
            } else {
                geometry.insert(name, mesh);
            }
        }
    }
    let document = json!({"version": 2, "nodes": [], "geometry": geometry,
        "buffers": doc.get_mut("buffers").map(Value::take).unwrap_or_else(|| json!({}))});
    let scene = Scene::parse_value_with_source(document, &bytes, Some(path), || {
        serde_json::from_slice(&bytes).map_err(Into::into)
    })?;
    for (name, mesh) in &scene.geometry {
        let base = path.parent().unwrap_or_else(|| Path::new("."));
        let result = inspect(&scene, mesh, base)
            .unwrap_or_else(|error| json!({"closed": false, "error": format!("{error:#}")}));
        report.insert(name.clone(), result);
    }
    Ok(report)
}

fn inspect(scene: &Scene, mesh: &Geometry, base: &Path) -> Result<Value> {
    let column = |name: &str, ty| {
        scene.validate_buffer_descriptor(name)?;
        let data = AttributeData::decode_for_scene(scene, name, base)
            .with_context(|| format!("buffer {name:?}"))?;
        ensure!(data.element_type == ty, "buffer {name:?} requires {ty:?}");
        Ok(data)
    };
    let positions = column(
        mesh.attributes
            .get("POSITION")
            .context("missing POSITION")?,
        BufferType::Vec3,
    )?
    .floats::<3>()?;
    let normals = mesh
        .attributes
        .get("NORMAL")
        .map(|name| column(name, BufferType::Vec3)?.floats::<3>())
        .transpose()?;
    ensure!(
        normals.as_ref().is_none_or(|n| n.len() == positions.len()),
        "NORMAL count must match POSITION"
    );
    let end = u32::try_from(positions.len())?;
    let indices = if let Some(name) = &mesh.indices {
        column(name, BufferType::U32)?.words.to_vec()
    } else {
        (0..end).collect()
    };
    let indices = if let Some(sizes) = &mesh.face_vertex_counts {
        polygon::triangulate(&positions, &indices, sizes)?
    } else {
        ensure!(
            indices.len() % 3 == 0,
            "triangle index count {} must be a multiple of 3",
            indices.len()
        );
        polygon::validate_index_range(&indices, positions.len(), "triangle")?;
        indices
    };

    let to_vec = |p: [f32; 3]| DVec3::from_array(p.map(f64::from));
    let first = to_vec(
        *positions
            .first()
            .context("no finite POSITION rows for bounds")?,
    );
    let (lo, hi) = positions
        .iter()
        .copied()
        .map(to_vec)
        .fold((first, first), |(lo, hi), p| (lo.min(p), hi.max(p)));
    let mut area = 0.;
    let mut volume = 0.;
    let mut degenerate = 0;
    let mut against_face = 0;
    let mut beyond_sixty = 0;
    for tri in indices.chunks_exact(3) {
        let [a, b, c] = [tri[0], tri[1], tri[2]].map(|i| to_vec(positions[i as usize]));
        let face = (b - a).cross(c - a);
        let twice_area = face.length();
        area += twice_area / 2.;
        volume += a.dot(b.cross(c)) / 6.;
        if twice_area == 0. {
            degenerate += 1;
        } else if let Some(normals) = &normals {
            let unit = face / twice_area;
            for &i in tri {
                if let Some(normal) = to_vec(normals[i as usize]).try_normalize() {
                    let cosine = unit.dot(normal);
                    against_face += usize::from(cosine < 0.);
                    beyond_sixty += usize::from(cosine < 0.5);
                }
            }
        }
    }

    let key = |i: u32| weld_key(positions[i as usize]);
    let (edges, _) = edge_uses(&indices, key);
    // Incidence omits faces with repeated welded corners. Each retained face
    // contributes three uses, and every retained vertex occurs on an edge.
    let welded = edges
        .keys()
        .flatten()
        .copied()
        .collect::<HashSet<_>>()
        .len();
    let faces = edges
        .values()
        .map(|&(uses, _)| i64::from(uses))
        .sum::<i64>()
        / 3;
    let (mut boundary, mut nonmanifold, mut same_direction) = (0, 0, 0);
    for &(uses, winding) in edges.values() {
        boundary += usize::from(uses == 1);
        nonmanifold += usize::from(uses > 2);
        let (uses, winding) = (i64::from(uses), i64::from(winding));
        same_direction += usize::from(uses + winding > 2) + usize::from(uses - winding > 2);
    }
    let tris = indices.len() / 3;
    let rounded = |p: DVec3| p.to_array().map(|x| (x * 1e5).round() / 1e5);
    let mut result = json!({
        "verts": positions.len(), "tris": tris, "nan_positions": 0, "bbox": [rounded(lo), rounded(hi)],
        "area": area, "signed_volume": volume, "degenerate_tris": degenerate,
        "boundary_edges": boundary, "nonmanifold_edges": nonmanifold,
        "same_direction_edges": same_direction, "euler": welded as i64 - edges.len() as i64 + faces,
        "closed": tris > 0 && degenerate == 0 && boundary == 0 && nonmanifold == 0 && same_direction == 0,
    });
    if let Some(normals) = normals {
        result["nan_normals"] = json!(0);
        result["bad_length_normals"] = json!(
            normals
                .iter()
                .filter(|&&n| (to_vec(n).length() - 1.).abs() > 1e-2)
                .count()
        );
        result["normals_against_face"] = json!(against_face);
        result["normals_gt60deg_from_face"] = json!(beyond_sixty);
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check(dir: &Path, fragment: Value) -> Result<BTreeMap<String, Value>> {
        let path = dir.join("fragment.json");
        std::fs::write(&path, serde_json::to_vec(&fragment)?)?;
        check_fragment(&path, None)
    }

    #[test]
    fn polygon_cages_use_the_authored_faces() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut cube: Value =
            serde_json::from_str(&vork_std::evaluate("box", r#"{"name":"cube"}"#)?)?;
        let mesh = &mut cube["geometry"]["cube"];
        // Each std box face stores four rows in UV grid order.
        let corners: Vec<_> = (0..24)
            .step_by(4)
            .flat_map(|i| [i, i + 1, i + 3, i + 2])
            .collect();
        mesh["indices"] = json!({"type":"u32", "data":corners});
        mesh["face_vertex_counts"] = json!([4, 4, 4, 4, 4, 4]);
        cube["geometry"]["pentagon"] = json!({
            "attributes": {"POSITION": {"type":"vec3", "data":[[0,0,0],[2,0,0],[2,2,0],[1,1,0],[0,2,0]]}},
            "face_vertex_counts":[5]
        });
        let report = check(dir.path(), cube)?;
        assert_eq!(report["cube"]["closed"], true, "{report:?}");
        assert_eq!(report["cube"]["tris"], 12);
        assert_eq!(report["cube"]["euler"], 2);
        assert_eq!(report["pentagon"]["tris"], 3);
        assert_eq!(report["pentagon"]["boundary_edges"], 5);
        assert_eq!(report["pentagon"]["area"], 3.);
        Ok(())
    }

    #[test]
    fn file_views_follow_scene_count_alignment_and_length_rules() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let bytes: Vec<_> = [0_f32, 0., 0., 0., 1., 0., 0., 0., 1., 0.]
            .into_iter()
            .flat_map(f32::to_le_bytes)
            .collect();
        std::fs::write(dir.path().join("rows.bin"), &bytes)?;
        std::fs::write(dir.path().join("short.bin"), &bytes[..bytes.len() - 1])?;
        std::fs::write(
            dir.path().join("with-tail.bin"),
            [&bytes[..], &[0xff]].concat(),
        )?;
        let indices: Vec<_> = [2_u32, 0, 1, 2]
            .into_iter()
            .flat_map(u32::to_le_bytes)
            .collect();
        std::fs::write(dir.path().join("indices.bin"), &indices)?;
        let report = check(
            dir.path(),
            json!({"scene":{"geometry":{
            "inferred": {"attributes":{"POSITION":"rows"},"indices":{"type":"u32","file":"indices.bin","offset":4}},
            "explicit": {"attributes":{"POSITION":{"type":"vec3","file":"with-tail.bin","offset":4,"count":3}}},
            "prefix": {"attributes":{"POSITION":{"type":"vec3","file":"rows.bin","offset":4,"count":2}}},
            "short": {"attributes":{"POSITION":{"type":"vec3","file":"rows.bin","offset":4,"count":4}}},
            "partial": {"attributes":{"POSITION":{"type":"vec3","file":"short.bin","offset":4}}},
            "misaligned": {"attributes":{"POSITION":{"type":"vec3","file":"rows.bin","offset":1,"count":3}}}
        }, "buffers":{"rows":{"type":"vec3","file":"rows.bin","offset":4}}}}),
        )?;
        assert_eq!(report["inferred"]["area"], 0.5);
        assert_eq!(report["inferred"], report["explicit"]);
        for (name, message) in [
            ("prefix", "triangle index count 2"),
            ("short", "buffer file is too short"),
            ("partial", "whole number of 12-byte elements"),
            ("misaligned", "byte offset divisible by 4"),
        ] {
            assert_eq!(report[name]["closed"], false);
            assert!(
                report[name]["error"].as_str().unwrap().contains(message),
                "{report:?}"
            );
        }
        Ok(())
    }

    #[test]
    fn inspected_columns_follow_scene_descriptor_rules() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let position = json!({"type":"vec3","data":[[0,0,0],[1,0,0],[0,1,0],[0,0,1]]});
        let indices = json!({"type":"u32","data":[0,2,1,0,1,3,0,3,2,1,2,3]});
        let mut bad_position = position.clone();
        bad_position["count"] = json!(1);
        let mut bad_indices = indices.clone();
        bad_indices["offset"] = json!(4);
        let report = check(
            dir.path(),
            json!({"geometry":{
            "valid": {"attributes":{"POSITION":position},"indices":indices},
            "inline_count": {"attributes":{"POSITION":bad_position},"indices":indices},
            "inline_offset": {"attributes":{"POSITION":position},"indices":"bad_indices"}
        }, "buffers":{"bad_indices":bad_indices}}),
        )?;
        assert_eq!(report["valid"]["closed"], true);
        for name in ["inline_count", "inline_offset"] {
            assert_eq!(report[name]["closed"], false);
            assert!(
                report[name]["error"]
                    .as_str()
                    .unwrap()
                    .contains("offset/count require a file")
            );
        }
        Ok(())
    }

    #[test]
    fn normal_angles_are_independent_of_length() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let triangle = |normals: [[f32; 3]; 3]| {
            json!({"attributes":{
                "POSITION":{"type":"vec3","data":[[0,0,0],[1,0,0],[0,1,0]]},
                "NORMAL":{"type":"vec3","data":normals}
            }})
        };
        let report = check(
            dir.path(),
            json!({"geometry":{
                "parallel": triangle([[0.,0.,0.25], [0.,0.,0.], [0.,0.,1.]]),
                "oblique": triangle([[4.,0.,1.], [1.,0.,-0.25], [0.,0.,1.]])
            }}),
        )?;
        assert_eq!(report["parallel"]["bad_length_normals"], 2);
        assert_eq!(report["parallel"]["normals_gt60deg_from_face"], 0);
        assert_eq!(report["parallel"]["normals_against_face"], 0);
        assert_eq!(report["oblique"]["bad_length_normals"], 2);
        assert_eq!(report["oblique"]["normals_gt60deg_from_face"], 2);
        assert_eq!(report["oblique"]["normals_against_face"], 1);
        Ok(())
    }

    #[test]
    fn welds_exact_seams_and_counts_edge_incidence() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let points = [
            [0., 0., 0.],
            [0.000_000_4, 0., 0.],
            [0., 1., 0.],
            [0., 0., 1.],
        ];
        let faces = [[0, 2, 1], [0, 1, 3], [0, 3, 2], [1, 2, 3]];
        let surface = |faces: &[[usize; 3]]| {
            let rows: Vec<_> = faces.iter().flatten().map(|&i| points[i]).collect();
            json!({"attributes":{"POSITION":{"type":"vec3","data":rows}}})
        };
        let mut inverted = faces;
        inverted[0].swap(0, 1);
        let mut extra = faces.to_vec();
        extra.push([0, 1, 2]);
        let mut collapsed = faces.to_vec();
        collapsed.push([0, 0, 1]);
        let mut isolated = surface(&faces);
        isolated["attributes"]["POSITION"]["data"]
            .as_array_mut()
            .unwrap()
            .extend([json!([2, 2, 2]), json!([3, 3, 3]), json!([2, 2, 2])]);
        let report = check(
            dir.path(),
            json!({"geometry":{
                "collapsed": surface(&collapsed),
                "isolated": isolated,
                "tetrahedron": surface(&faces),
                "inverted": surface(&inverted),
                "extra_face": surface(&extra)
            }}),
        )?;
        assert_eq!(report["tetrahedron"]["closed"], true);
        assert_eq!(report["tetrahedron"]["verts"], 12);
        assert_eq!(report["tetrahedron"]["euler"], 2);
        assert_eq!(report["inverted"]["closed"], false);
        assert_eq!(report["inverted"]["same_direction_edges"], 3);
        assert_eq!(report["extra_face"]["closed"], false);
        assert_eq!(report["extra_face"]["nonmanifold_edges"], 3);
        for name in ["collapsed", "isolated"] {
            assert_eq!(report[name]["tris"], 5);
            assert_eq!(report[name]["degenerate_tris"], 1);
            assert_eq!(report[name]["closed"], false);
            assert_eq!(report[name]["euler"], 2);
        }
        Ok(())
    }

    #[test]
    fn positions_without_finite_bounds_get_a_diagnostic() -> Result<()> {
        let dir = tempfile::tempdir()?;
        for (name, value) in [("nan", f32::NAN), ("infinity", f32::INFINITY)] {
            let bytes: Vec<_> = [value; 9].into_iter().flat_map(f32::to_le_bytes).collect();
            std::fs::write(dir.path().join(name), bytes)?;
        }
        let report = check(
            dir.path(),
            json!({"geometry":{
                "nan": {"attributes":{"POSITION":{"type":"vec3","file":"nan"}}},
                "infinity": {"attributes":{"POSITION":{"type":"vec3","file":"infinity"}}}
            }}),
        )?;
        for name in ["nan", "infinity"] {
            assert_eq!(report[name]["closed"], false);
            assert!(
                report[name]["error"]
                    .as_str()
                    .unwrap()
                    .contains("nonfinite value"),
                "{report:?}"
            );
        }
        Ok(())
    }
}

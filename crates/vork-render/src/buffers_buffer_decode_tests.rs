    use super::*;
    #[test]
    fn shared_sidecar_decodes_only_each_authored_range() -> Result<()> {
        let file =
            std::env::temp_dir().join(format!("vork-attribute-shared-{}.bin", std::process::id()));
        let mut bytes = vec![0xcc; 16];
        for value in [1.25_f32, -2., 3.5] {
            bytes.extend(value.to_le_bytes());
        }
        bytes.extend(0xffff_ffff_u32.to_le_bytes());
        bytes.extend(17_u32.to_le_bytes());
        bytes.push(0xcc); // Explicit counts must ignore unrelated trailing bytes.
        std::fs::write(&file, bytes)?;
        let decode = |element_type: &str, offset, count| -> Result<AttributeData> {
            AttributeData::decode(
                &vork_scene::v2::from_test_value(json!({"type":element_type,
                "file":&file,"offset":offset,"count":count}))?,
                Path::new("."),
            )
        };
        assert_eq!(
            decode("vec3", 16, 1)?.floats::<3>()?,
            vec![[1.25, -2., 3.5]]
        );
        assert_eq!(*decode("u32", 28, 2)?.words, vec![u32::MAX, 17]);
        std::fs::remove_file(file)?;
        Ok(())
    }

    #[test]
    fn integer_bits_and_nested_inline_values_match_scene_validation() -> Result<()> {
        let buffer = vork_scene::v2::from_test_value(json!({"type":"i32","data":[[-1]]}))?;
        assert_eq!(
            *AttributeData::decode(&buffer, Path::new("."))?.words,
            vec![u32::MAX]
        );
        let buffer = vork_scene::v2::from_test_value(
            json!({"type":"mat4","data":[[[1,0,0,0],[0,1,0,0],[0,0,1,0],[0,0,0,1]]]}),
        )?;
        assert_eq!(AttributeData::decode(&buffer, Path::new("."))?.count(), 1);
        Ok(())
    }
    #[test]
    fn inline_scratch_is_cleared_between_differently_nested_rows() -> Result<()> {
        let buffer = vork_scene::v2::from_test_value(json!({"type":"vec3","data":[
            [1,2,3], [[4],[5,6]], [[],7,[8,9]], [10,[11,[12]]]
        ]}))?;
        let actual = AttributeData::decode(&buffer, Path::new("."))?;
        assert_eq!(*actual.words, (1..=12).map(|n| (n as f32).to_bits()).collect::<Vec<_>>());
        for row in [json!([1,2]), json!([1,2,3,4]), json!([1,"bad",3])] {
            let buffer = vork_scene::v2::from_test_value(json!({"type":"vec3","data":[[1,2,3],row]}))?;
            assert!(AttributeData::decode(&buffer, Path::new(".")).is_err());
        }
        Ok(())
    }

    #[test]
    fn bb107_sdk_written_implicit_field_loads() -> Result<()> {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/bb107/written.json");
        let scene = vork_scene::v2::Scene::load(&path)?;
        let buffers = SceneBuffers::decode(&scene, path.parent().unwrap())?;
        assert_eq!(*buffers.data["field"].words, (0..1024).map(|i| ((i % 16) as f32 - 7.5).to_bits()).collect::<Vec<_>>());
        Ok(())
    }

    #[test]
    fn dense_binary_cells_use_dimensions_and_file_range() -> Result<()> {
        let path = std::env::temp_dir().join(format!("vork-dense-bb107-{}.bin", std::process::id()));
        let cells: Vec<f32> = (0..1024).map(|i| (i % 16) as f32 - 7.5).collect();
        let mut bytes = vec![0u8; 16];
        bytes.extend(cells.iter().flat_map(|v| v.to_le_bytes()));
        bytes.extend([0u8; 4]);
        std::fs::write(&path, &bytes)?;
        for count in [None, Some(1024)] {
            let buffer = vork_scene::v2::from_test_value(json!({"type":"f32", "dims":[16,8,8], "file":path, "offset":16, "count":count}))?;
            assert_eq!(*AttributeData::decode(&buffer, Path::new("."))?.words,
                cells.iter().map(|v| v.to_bits()).collect::<Vec<_>>());
        }
        std::fs::write(&path, &bytes[..bytes.len()-8])?;
        let buffer = vork_scene::v2::from_test_value(json!({"type":"f32", "dims":[16,8,8], "file":path, "offset":16}))?;
        assert!(AttributeData::decode(&buffer, Path::new(".")).err().unwrap().to_string().contains("too short"));
        std::fs::remove_file(path)?;
        Ok(())
    }

    #[test]
    fn binary_ranges_partial_elements_and_nonfinite_values_are_rejected() -> Result<()> {
        let path =
            std::env::temp_dir().join(format!("vork-attribute-decode-{}.bin", std::process::id()));
        std::fs::write(&path, [0u8; 4])?;
        let decode = |ty: &str, offset: u64, count: Option<u32>| -> Result<AttributeData> {
            AttributeData::decode(
                &vork_scene::v2::from_test_value(
                    json!({"type":ty,"file":path,"offset":offset,"count":count}),
                )?,
                Path::new("."),
            )
        };
        assert!(decode("u32", 8, None).is_err());
        assert!(decode("u32", 0, Some(2)).is_err());
        assert!(decode("vec2", 0, None).is_err());
        std::fs::write(&path, f32::NAN.to_le_bytes())?;
        assert!(decode("f32", 0, None).is_err());
        assert_eq!(*decode("u32", 0, None)?.words, vec![f32::NAN.to_bits()]);
        std::fs::remove_file(path)?;
        Ok(())
    }

fn geometry_scene(index: serde_json::Value) -> Result<Scene> {
    Ok(vork_scene::v2::from_test_value(json!({
        "version": 2,
        "nodes": [{"type": "camera"}, {"type": "mesh", "name": "Lantern", "geometry": "lamp mesh"}],
        "buffers": {
            "positions": {"type": "vec3", "data": [[0,0,0], [1,0,0], [0,1,0]]},
            "triangles": index
        },
        "geometry": {"lamp mesh": {"attributes": {"POSITION": "positions"}, "indices": "triangles"}}
    }))?)
}

fn binary_indices(count: Option<u32>, offset: u64) -> serde_json::Value {
    json!({"type": "u32", "file": "./parts.bin", "offset": offset, "count": count})
}

fn admit_error(root: &Path, scene: &Scene) -> Result<String> {
    scene.validate()?;
    Ok(format!("{:#}", crate::validate_files(scene, root).unwrap_err()))
}

fn mesh_error(root: &Path, scene: &Scene) -> Result<String> {
    scene.validate()?;
    let error = SceneBuffers::decode(scene, root)
        .and_then(|attributes| geometry_v2(scene, "lamp mesh", &attributes, &[], 8, None))
        .err().expect("geometry must fail to load");
    Ok(format!("{error:#}"))
}

fn check_error(error: &str, expected: &str) {
    assert!(error.contains(expected), "expected {expected:?} in {error}");
}

#[test]
fn missing_geometry_buffer_file_names_mesh_and_authored_path() -> Result<()> {
    let root = tempfile::tempdir()?;
    let scene = geometry_scene(binary_indices(Some(3), 4))?;
    check_error(&admit_error(root.path(), &scene)?,
        r#"buffer file "./parts.bin" (resolved to "#);
    check_error(&admit_error(root.path(), &scene)?,
        r#") read by geometry "lamp mesh" (indices): restore the buffer file or correct its path: "#);
    let error = SceneBuffers::decode(&scene, root.path()).err().expect("decode must fail");
    check_error(&format!("{error:#}"),
        r#"geometry "lamp mesh", buffer "triangles", file "./parts.bin", byte offset 4, count 3: expected a readable buffer file, found no file"#);
    Ok(())
}

#[test]
fn missing_shared_buffer_file_is_one_problem_naming_its_readers() -> Result<()> {
    let root = tempfile::tempdir()?;
    let file = |offset: u64| json!({"type": "vec3", "file": "shared.bin", "offset": offset, "count": 3});
    let scene: Scene = vork_scene::v2::from_test_value(json!({
        "version": 2,
        "nodes": [{"type": "camera"}, {"type": "mesh", "geometry": "a"}, {"type": "mesh", "geometry": "b"}],
        "buffers": {"a_p": file(0), "a_n": file(36), "b_p": file(72), "spare": file(108),
            "other": {"type": "vec3", "file": "other.bin", "count": 3}},
        "geometry": {"a": {"attributes": {"POSITION": "a_p", "NORMAL": "a_n"}}, "b": {"attributes": {"POSITION": "b_p"}}}
    }))?;
    let error = admit_error(root.path(), &scene)?;
    let lines: Vec<_> = error.lines().collect();
    assert_eq!(lines.len(), 2, "{error}");
    assert_eq!(error.matches("shared.bin").count(), 2, "authored and resolved path once each: {error}");
    check_error(lines[0], r#"buffers.other.file: file "other.bin" (resolved to "#);
    check_error(lines[0], r#"other.bin"): restore the buffer file or correct its path"#);
    check_error(lines[1], r#"buffers.spare.file: file "shared.bin" (resolved to "#);
    check_error(lines[1], r#"shared.bin") read by geometry "a" (NORMAL, POSITION), geometry "b" (POSITION): restore the buffer file or correct its path"#);
    Ok(())
}

#[test]
fn equivalent_buffer_file_paths_report_one_problem() -> Result<()> {
    let root = tempfile::tempdir()?;
    let scene = vork_scene::v2::from_test_value(json!({
        "version": 2,
        "nodes": [{"type":"camera"}, {"type":"mesh","geometry":"a"}, {"type":"mesh","geometry":"b"}],
        "buffers": {
            "a_p":{"type":"vec3","file":"parts.bin","count":3},
            "b_p":{"type":"vec3","file":"./parts.bin","count":3}
        },
        "geometry":{"a":{"attributes":{"POSITION":"a_p"}}, "b":{"attributes":{"POSITION":"b_p"}}}
    }))?;
    let error = admit_error(root.path(), &scene)?;
    assert_eq!(error.lines().count(), 1, "{error}");
    for expected in [r#""parts.bin""#, r#""./parts.bin""#, r#"geometry "a" (POSITION), geometry "b" (POSITION)"#] {
        check_error(&error, expected);
    }
    Ok(())
}

#[test]
fn missing_geometry_buffer_definition_names_mesh_and_reference() -> Result<()> {
    let mut scene = geometry_scene(binary_indices(Some(3), 0))?;
    scene.buffers.remove("triangles");
    let error = format!("{:#}", scene.validate().unwrap_err());
    check_error(&error, r#"geometry "lamp mesh", buffer "triangles": expected a buffer definition with its data or file, found no definition"#);
    Ok(())
}

#[test]
fn missing_geometry_buffer_data_and_file_names_mesh_and_buffer() -> Result<()> {
    let root = tempfile::tempdir()?;
    let scene = geometry_scene(json!({"type": "u32"}))?;
    let error = SceneBuffers::decode(&scene, root.path()).err().expect("decode must fail");
    check_error(&format!("{error:#}"), r#"geometry "lamp mesh", buffer "triangles": expected inline data or a file, found neither"#);
    Ok(())
}

#[test]
fn short_geometry_buffer_reports_expected_and_available_bytes() -> Result<()> {
    let root = tempfile::tempdir()?;
    std::fs::write(root.path().join("parts.bin"), [0; 12])?;
    let scene = geometry_scene(binary_indices(Some(3), 4))?;
    check_error(&admit_error(root.path(), &scene)?,
        r#"geometry "lamp mesh", buffer "triangles", file "./parts.bin", byte offset 4, count 3: buffer file is too short: expected at least 12 bytes after the offset, found 8 bytes"#);
    Ok(())
}

#[test]
fn geometry_buffer_offset_past_end_reports_file_size() -> Result<()> {
    let root = tempfile::tempdir()?;
    std::fs::write(root.path().join("parts.bin"), [0; 4])?;
    let scene = geometry_scene(binary_indices(Some(3), 8))?;
    check_error(&admit_error(root.path(), &scene)?,
        r#"geometry "lamp mesh", buffer "triangles", file "./parts.bin", byte offset 8, count 3: expected a byte offset at most 4, found 8"#);
    Ok(())
}

#[test]
fn unaligned_geometry_buffer_offset_reports_required_alignment() -> Result<()> {
    let scene = geometry_scene(binary_indices(Some(3), 5))?;
    let error = format!("{:#}", scene.validate().unwrap_err());
    check_error(&error,
        r#"geometry "lamp mesh", buffer "triangles", file "./parts.bin", byte offset 5, count 3: expected a byte offset divisible by 4, found 5"#);
    Ok(())
}

#[test]
fn partial_geometry_buffer_element_reports_stride_and_bytes() -> Result<()> {
    let root = tempfile::tempdir()?;
    std::fs::write(root.path().join("parts.bin"), [0; 9])?;
    let scene = geometry_scene(binary_indices(None, 4))?;
    check_error(&admit_error(root.path(), &scene)?,
        r#"geometry "lamp mesh", buffer "triangles", file "./parts.bin", byte offset 4, count to end of file: expected a whole number of 4-byte elements, found 5 bytes after the offset"#);
    Ok(())
}

#[test]
fn empty_geometry_buffer_reports_expected_element() -> Result<()> {
    let root = tempfile::tempdir()?;
    std::fs::write(root.path().join("parts.bin"), [0; 4])?;
    let scene = geometry_scene(binary_indices(None, 4))?;
    check_error(&admit_error(root.path(), &scene)?,
        r#"geometry "lamp mesh", buffer "triangles", file "./parts.bin", byte offset 4, count to end of file: expected at least one 4-byte element, found zero elements"#);
    Ok(())
}

#[test]
fn nonfinite_position_file_names_geometry_and_file() -> Result<()> {
    let root = tempfile::tempdir()?;
    std::fs::write(root.path().join("parts.bin"), f32::NAN.to_le_bytes().repeat(3))?;
    let mut scene = geometry_scene(json!({"type": "u32", "data": [0,1,2]}))?;
    scene.buffers.insert("positions".into(), serde_json::from_value(
        json!({"type": "vec3", "file": "./parts.bin", "count": 1})
    )?);
    let error = SceneBuffers::decode(&scene, root.path()).err().expect("decode must fail");
    check_error(&format!("{error:#}"),
        r#"geometry "lamp mesh", buffer "positions", file "./parts.bin", byte offset 0, count 1: expected finite f32 values, found a nonfinite value"#);
    Ok(())
}

#[test]
fn repacked_geometry_indices_report_first_out_of_range_index() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut scene = geometry_scene(binary_indices(Some(3), 4))?;
    let file = root.path().join("parts.bin");
    let write = |words: [u32; 4]| {
        std::fs::write(&file, words.into_iter().flat_map(u32::to_le_bytes).collect::<Vec<_>>())
    };
    write([99, 0, 1, 2])?;
    scene.validate()?;
    let buffers = SceneBuffers::decode(&scene, root.path())?;
    geometry_v2(&scene, "lamp mesh", &buffers, &[], 8, None)?;

    // Simulate a repacked sidecar whose new index data begins one word earlier.
    write([0, 1, 2, 99])?;
    let second_mesh = scene.geometry["lamp mesh"].clone();
    scene.geometry.insert("second mesh".into(), second_mesh);
    let error = SceneBuffers::decode(&scene, root.path()).err().expect("decode must fail");
    check_error(&format!("{error:#}"),
        r#"geometry "lamp mesh", buffer "triangles", file "./parts.bin", byte offset 4, count 3 (POSITION buffer "positions"): expected triangle indices in 0..3, found index 99 at element 2"#);
    check_error(&format!("{error:#}"),
        r#"geometry "second mesh", buffer "triangles", file "./parts.bin", byte offset 4, count 3 (POSITION buffer "positions"): expected triangle indices in 0..3, found index 99 at element 2"#);
    Ok(())
}

#[test]
fn incomplete_geometry_triangle_reports_expected_and_found_index_count() -> Result<()> {
    let root = tempfile::tempdir()?;
    std::fs::write(root.path().join("parts.bin"), [0; 8])?;
    let scene = geometry_scene(binary_indices(Some(2), 0))?;
    check_error(&mesh_error(root.path(), &scene)?,
        r#"geometry "lamp mesh", buffer "triangles", file "./parts.bin", byte offset 0, count 2: expected an index count divisible by 3, found 2"#);
    Ok(())
}

#[test]
fn geometry_attribute_count_reports_expected_and_found_elements() -> Result<()> {
    let root = tempfile::tempdir()?;
    std::fs::write(root.path().join("parts.bin"), [0; 24])?;
    let mut scene = geometry_scene(json!({"type": "u32", "data": [0,1,2]}))?;
    scene.buffers.insert("normals".into(), serde_json::from_value(
        json!({"type": "vec3", "file": "./parts.bin", "count": 2})
    )?);
    scene.geometry.get_mut("lamp mesh").unwrap().attributes.insert("NORMAL".into(), "normals".into());
    check_error(&mesh_error(root.path(), &scene)?,
        r#"geometry "lamp mesh", buffer "normals", file "./parts.bin", byte offset 0, count 2: expected 3 NORMAL elements to match POSITION buffer "positions", found 2"#);
    Ok(())
}

#[test]
fn geometry_polygon_indices_report_authored_range_and_expected_count() -> Result<()> {
    let root = tempfile::tempdir()?;
    std::fs::write(root.path().join("parts.bin"), [0; 16])?;
    let mut scene = geometry_scene(binary_indices(None, 0))?;
    scene.geometry.get_mut("lamp mesh").unwrap().face_vertex_counts = Some(vec![3]);
    check_error(&mesh_error(root.path(), &scene)?,
        r#"geometry "lamp mesh", buffer "triangles", file "./parts.bin", byte offset 0, count to end of file (POSITION buffer "positions"): expected 3 polygon indices from face_vertex_counts, found 4"#);
    Ok(())
}

#[test]
fn geometry_polygon_indices_report_authored_range_and_out_of_range_index() -> Result<()> {
    let root = tempfile::tempdir()?;
    let words = [0u32, 1, 9].into_iter().flat_map(u32::to_le_bytes).collect::<Vec<_>>();
    std::fs::write(root.path().join("parts.bin"), words)?;
    let mut scene = geometry_scene(binary_indices(Some(3), 0))?;
    scene.geometry.get_mut("lamp mesh").unwrap().face_vertex_counts = Some(vec![3]);
    check_error(&mesh_error(root.path(), &scene)?,
        r#"geometry "lamp mesh", buffer "triangles", file "./parts.bin", byte offset 0, count 3 (POSITION buffer "positions"): expected polygon indices in 0..3, found index 9 at element 2"#);
    Ok(())
}

fn point_scene(topology: &str, widths: u32) -> Result<Scene> {
    Ok(vork_scene::v2::from_test_value(json!({
        "version": 2,
        "nodes": [{"type": "camera"}, {"type": "mesh", "geometry": "lamp mesh"}],
        "buffers": {
            "positions": {"type": "vec3", "data": [[0,0,0], [1,0,0], [0,1,0]]},
            "widths": {"type": "f32", "file": "./parts.bin", "count": widths},
            "curve lengths": {"type": "u32", "data": [2]}
        },
        "geometry": {"lamp mesh": {
            "topology": topology, "attributes": {"POSITION": "positions"}, "widths": "widths",
            "curve_vertex_counts": (topology == "curves").then_some("curve lengths")
        }}
    }))?)
}

#[test]
fn geometry_point_width_count_reports_expected_and_found_bytes() -> Result<()> {
    let root = tempfile::tempdir()?;
    std::fs::write(root.path().join("parts.bin"), [0; 8])?;
    let scene = point_scene("points", 2)?;
    check_error(&mesh_error(root.path(), &scene)?,
        r#"geometry "lamp mesh", widths buffer "widths", file "./parts.bin", byte offset 0, count 2 (POSITION buffer "positions"): expected 12 bytes for 3 widths to match POSITION, found 8 bytes"#);
    Ok(())
}

#[test]
fn geometry_curve_counts_report_expected_and_found_elements() -> Result<()> {
    let root = tempfile::tempdir()?;
    std::fs::write(root.path().join("parts.bin"), [0; 12])?;
    let scene = point_scene("curves", 3)?;
    check_error(&mesh_error(root.path(), &scene)?,
        r#"geometry "lamp mesh", curve_vertex_counts buffer "curve lengths", widths buffer "widths", file "./parts.bin", byte offset 0, count 3 (POSITION buffer "positions"): expected curve vertex counts and width count to match 3 positions, found 2 curve vertices and 3 widths"#);
    Ok(())
}

#[test]
fn geometry_point_attribute_count_reports_expected_and_found_elements() -> Result<()> {
    let root = tempfile::tempdir()?;
    std::fs::write(root.path().join("parts.bin"), 1f32.to_le_bytes().repeat(3))?;
    let mut scene = point_scene("points", 3)?;
    scene.buffers.insert("weights".into(), serde_json::from_value(
        json!({"type": "f32", "file": "./parts.bin", "count": 2})
    )?);
    scene.geometry.get_mut("lamp mesh").unwrap().attributes.insert("weight".into(), "weights".into());
    check_error(&mesh_error(root.path(), &scene)?,
        r#"geometry "lamp mesh", buffer "weights", file "./parts.bin", byte offset 0, count 2: expected 3 weight elements, found 2"#);
    Ok(())
}

#[test]
fn repacked_point_and_curve_widths_are_rejected_during_decode() -> Result<()> {
    let root = tempfile::tempdir()?;
    // The byte range fits, but it points at XYZ data rather than diameters.
    let words: Vec<_> = [188.0_f32, -449.0, 1.0].into_iter().flat_map(f32::to_le_bytes).collect();
    std::fs::write(root.path().join("parts.bin"), words)?;
    for topology in ["points", "curves"] {
        let scene = point_scene(topology, 3)?;
        scene.validate()?;
        let error = SceneBuffers::decode(&scene, root.path()).err().expect("decode must fail");
        let error = format!("{error:#}");
        check_error(&error,
            r#"geometry "lamp mesh", widths buffer "widths", file "./parts.bin", byte offset 0, count 3 (POSITION buffer "positions"): expected finite, nonnegative widths, found -449 at element 1"#);
        assert!(!error.contains("triangle instances"), "{error}");
    }
    Ok(())
}

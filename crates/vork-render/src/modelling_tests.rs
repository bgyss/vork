use super::*;
use crate::test_heap;
use serde_json::json;

fn box_geometry(size: [f32; 3]) -> (Value, Value) {
    let (positions, indices) = box_columns(size);
    (json!({"type":"vec3","data":positions}), json!({"type":"u32","data":indices}))
}

/// A wall with a window cut through it, each node using `materials`.
fn window(materials: Value, material: &str) -> Value {
    let (wall, indices) = box_geometry([4., 3., 0.3]);
    let (opening, _) = box_geometry([1., 1., 1.]);
    json!({"version":2,
        "buffers":{"wall":wall,"opening":opening,"box_indices":indices},
        "geometry":{
            "wall":{"attributes":{"POSITION":"wall"},"indices":"box_indices"},
            "opening":{"attributes":{"POSITION":"opening"},"indices":"box_indices"},
            "cut":{"geo":"boolean","operation":"difference","inputs":["wall","opening"]}},
        "materials":materials,
        "nodes":[{"type":"camera"},{"type":"mesh","name":"part","geometry":"cut","materials":[material]}]})
}

#[test]
fn packed_operand_reads_overlapping_columns_in_one_receipt() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let values = (0..3000).map(|i| i as f32).collect::<Vec<_>>();
    let bytes = values.iter().flat_map(|v| v.to_le_bytes()).collect::<Vec<_>>();
    std::fs::write(dir.path().join("packed.bin"), &bytes)?;
    let scene: Scene = serde_json::from_value(json!({"version":2,"nodes":[],
        "buffers":{"p":{"type":"vec3","file":"packed.bin","count":996},
                   "n":{"type":"vec3","file":"packed.bin","count":996,"offset":24}},
        "geometry":{"part":{"attributes":{"POSITION":"p","NORMAL":"n"}}}
    }))?;
    SIDECAR_BYTES.with(|n| n.set(0));
    let room = Budget::new(1 << 20);
    let part = load(&scene, "part", dir.path(), &room)?;
    assert_eq!(SIDECAR_BYTES.with(std::cell::Cell::get), bytes.len() as u64);
    for (id, offset) in [("p", 0), ("n", 6)] {
        assert!(part.buffers.data[id].words.iter().copied()
            .eq(values[offset..offset+2988].iter().map(|v| v.to_bits())));
    }
    Ok(())
}

#[test]
fn oversized_bevel_names_the_limit_before_opening_an_operand() {
    let segments = vork_limits::MAX_BEVEL_SEGMENTS + 1;
    let op = json!({"geo":"bevel","input":"absent","width":0.1,"segments":segments});
    let error = serde_json::from_value::<Modelling>(op).unwrap_err();
    assert!(error.to_string().contains(&format!("use at most {} segments", vork_limits::MAX_BEVEL_SEGMENTS)));
}

#[test]
fn a_geometry_array_is_refused_before_inline_operations_are_hoisted() {
    let (wall, indices) = box_geometry([1., 1., 1.]);
    let mut document = json!({"version":2,
        "buffers":{"wall":wall,"indices":indices},
        "geometry":[],
        "nodes":[{"type":"mesh","geometry":{"geo":"bevel","input":"wall","width":0.05}}]});
    let error = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        crate::expand_standard_geometry(&mut document, Path::new("."))
    }))
    .expect("a malformed geometry table must not panic")
    .expect_err("a geometry array is not a table");
    assert!(
        format!("{error:#}").contains("geometry must be a table of named geometry, found an array"),
        "{error:#}"
    );
}

#[test]
fn image_coordinates_are_required_only_where_the_material_reads_them() -> Result<()> {
    let image = json!({"image":"checker"});
    let program = json!({"source":"import vork;\nstruct Inputs { Image map; };\nClosure surface(ShadingContext ctx, Inputs inputs) { return lambert(sample(inputs.map, ctx.POSITION.xy, ctx).rgb); }"});
    let materials = json!({
        "projected":{"program":"projected","inputs":{"map":image}},
        "charted":{"inputs":{"base_color":image}}});
    for (material, needs_uv) in [("projected", false), ("charted", true)] {
        let mut document = window(materials.clone(), material);
        document["images"] = json!({"checker":{"file":"checker.png"}});
        document["programs"] = json!({"projected":program});
        let result = crate::expand_standard_geometry(&mut document, Path::new("."));
        match (needs_uv, result) {
            (false, result) => { result.with_context(|| format!("material {material}"))?; }
            (true, Ok(_)) => anyhow::bail!("std/openpbr samples its image at TEXCOORD_0, which no operand supplies"),
            (true, Err(error)) => assert!(format!("{error:#}").contains("material charted, slot 0: missing TEXCOORD_0"), "{error:#}"),
        }
    }
    Ok(())
}

#[test]
fn a_subdivided_operand_is_admitted_against_limits_before_it_is_baked() {
    // A tetrahedron at level 14 needs 4.8 billion triangle indices, past the
    // u32 draw limit even before welding determines the refined vertex count.
    let mut document = window(json!({"m":{}}), "m");
    document["buffers"]["tet"] = json!({"type":"vec3","data":[[1,1,1],[1,-1,-1],[-1,1,-1],[-1,-1,1]]});
    document["buffers"]["tet_indices"] = json!({"type":"u32","data":[0,1,2, 0,3,1, 0,2,3, 1,3,2]});
    document["geometry"]["opening"] = json!({"attributes":{"POSITION":"tet"},"indices":"tet_indices",
        "subdivision":{"render_levels":14}});
    let start = std::time::Instant::now();
    let error = crate::expand_standard_geometry(&mut document, Path::new("."))
        .expect_err("the refined operand exceeds the u32 index type");
    let error = format!("{error:#}");
    for expected in [
        "geometry cut: operand opening: subdivision needs",
        "4831838208 triangle indices; topology/draw u32 index limit",
        "requested subdivision level 14; use at most level",
    ] {
        assert!(error.contains(expected), "{error}");
    }
    assert!(start.elapsed() < std::time::Duration::from_secs(10), "refused after {:?}", start.elapsed());
}

#[test]
fn a_boolean_operand_subdivision_uses_the_sampled_host_budget() -> Result<()> {
    let mut document = window(json!({"m":{}}), "m");
    document["buffers"]["tet"] = json!({"type":"vec3","data":[[1,1,1],[1,-1,-1],[-1,1,-1],[-1,-1,1]]});
    document["buffers"]["tet_indices"] = json!({"type":"u32","data":[0,1,2, 0,3,1, 0,2,3, 1,3,2]});
    document["geometry"]["opening"] = json!({"attributes":{"POSITION":"tet"},"indices":"tet_indices",
        "subdivision":{"render_levels":6}});
    let store = tempfile::tempdir()?;
    let result = expand_with_budget(&mut document, Path::new("."),
        |_, _, _| Ok(Expansion::default()), || 1 << 20, || disk_cache::Store::for_test(store.path().into()));
    let error = result.err().context("subdivision exceeded the injected host budget")?;
    assert!(format!("{error:#}").contains("subdivision needs at least"), "{error:#}");
    Ok(())
}

/// An identified export reads a file-backed operand once: expansion cuts from
/// the export's capture of the file and admission takes that same capture, so
/// the export identifies the bytes the cut was made from even if the file
/// changes in between. A cutter alone in its file, and one whose positions
/// and indices share it.
#[test]
fn an_identified_export_cuts_and_identifies_one_capture_of_an_operand_file() -> Result<()> {
    let (positions, indices) = box_columns([1., 1., 1.]);
    let mut bytes: Vec<u8> = bytemuck::cast_slice(&positions).to_vec();
    let indices_offset = bytes.len();
    bytes.extend_from_slice(bytemuck::cast_slice(&indices));
    for shared in [false, true] {
        let dir = tempfile::tempdir()?;
        let file = dir.path().join("opening.bin");
        std::fs::write(&file, &bytes)?;
        let mut document = window(json!({"m":{}}), "m");
        document["buffers"]["opening"] = json!({"type":"vec3","file":"opening.bin","count":8});
        if shared {
            document["buffers"]["opening_indices"] = json!({"type":"u32","file":"opening.bin","offset":indices_offset,"count":36});
            document["geometry"]["opening"]["indices"] = json!("opening_indices");
        }
        let path = dir.path().join("scene.json");
        std::fs::write(&path, serde_json::to_vec(&document)?)?;
        let inputs = vork_inputs::ExportBytes::default();
        let receipt = vork_inputs::Receipt::for_export(inputs.clone());
        let _scope = receipt.enter();
        let scene = crate::load_scene_document(&path).with_context(|| format!("shared file {shared}: expansion"))?;
        // A second read of the file would see these bytes.
        let mut changed = bytes.clone();
        changed[0] ^= 1;
        std::fs::write(&file, &changed)?;
        let mut scene = std::sync::Arc::new(scene);
        crate::capture_export_inputs(&mut scene, dir.path(), &inputs, &Default::default())
            .with_context(|| format!("shared file {shared}: admission"))?;
        let snapshot = scene.export_snapshot.as_ref().unwrap();
        assert_eq!(snapshot.files[&std::path::absolute(&file)?].digest, *blake3::hash(&bytes).as_bytes(), "shared file {shared}");
        assert_eq!(*snapshot.numeric["opening"], bytemuck::cast_slice::<_, u32>(&positions), "shared file {shared}");
    }
    Ok(())
}

/// Each file-backed operand column already names its source. Identifying it
/// must not allocate a grouping of every file view in the scene.
#[test]
fn operand_columns_do_not_group_unselected_files() -> Result<()> {
    let (positions, indices) = box_columns([1., 1., 1.]);
    let mut bytes: Vec<u8> = bytemuck::cast_slice(&positions).to_vec();
    let indices_offset = bytes.len();
    bytes.extend_from_slice(bytemuck::cast_slice(&indices));
    let dir = tempfile::tempdir()?;
    std::fs::write(dir.path().join("opening.bin"), &bytes)?;
    std::fs::write(dir.path().join("wall.bin"), bytemuck::cast_slice::<_, u8>(&box_columns([4., 3., 0.3]).0))?;
    let mut document = window(json!({"m":{}}), "m");
    document["buffers"]["opening"] = json!({"type":"vec3","file":"opening.bin","count":8});
    document["buffers"]["opening_indices"] = json!({"type":"u32","file":"opening.bin","offset":indices_offset,"count":36});
    document["buffers"]["wall"] = json!({"type":"vec3","file":"wall.bin","count":8});
    document["geometry"]["opening"]["indices"] = json!("opening_indices");
    let path = dir.path().join("scene.json");
    std::fs::write(&path, serde_json::to_vec(&document)?)?;
    let inputs = vork_inputs::ExportBytes::default();
    let receipt = vork_inputs::Receipt::for_export(inputs.clone());
    let _scope = receipt.enter();
    crate::BUFFER_FILE_GROUPINGS.with(|count| count.set(0));
    crate::load_scene_document(&path)?;
    assert_eq!(crate::BUFFER_FILE_GROUPINGS.with(std::cell::Cell::get), 0, "three file-backed operand columns");
    Ok(())
}

/// A subdivided table operand keeps its authored tangent frame: the cage's
/// tangents refine with it rather than being rebuilt from its UVs.
#[test]
fn a_subdivided_table_operand_keeps_its_authored_tangents() -> Result<()> {
    let (positions, indices) = box_columns([2., 2., 2.]);
    // UVs run along Z, so a frame rebuilt from them lies along Z on top; the
    // authored frame lies along X, left-handed.
    let uv: Vec<[f32; 2]> = positions.iter().map(|p| [p[2], p[0]]).collect();
    let mut document = window(json!({"m":{}}), "m");
    document["buffers"]["opening"] = json!({"type":"vec3","data":positions});
    document["buffers"]["opening_uv"] = json!({"type":"vec2","data":uv});
    document["buffers"]["opening_tangents"] = json!({"type":"vec4","data":vec![[1., 0., 0., -1.]; 8]});
    document["buffers"]["opening_indices"] = json!({"type":"u32","data":indices});
    document["geometry"]["opening"] = json!({"attributes":{"POSITION":"opening","TEXCOORD_0":"opening_uv","TANGENT":"opening_tangents"},
        "indices":"opening_indices","subdivision":{"render_levels":2}});
    // Cut the subdivided box with the wall's corner so its top survives.
    document["geometry"]["cut"] = json!({"geo":"boolean","operation":"difference","inputs":["opening",{"geometry":"wall","translation":[2.5,0,0]}]});
    crate::expand_standard_geometry(&mut document, Path::new("."))?;
    let result = &document["geometry"]["cut"]["attributes"];
    let normals: Vec<[f32; 3]> = serde_json::from_value(result["NORMAL"]["data"].clone())?;
    let tangents: Vec<[f32; 4]> = serde_json::from_value(result["TANGENT"]["data"].clone())?;
    let mut top = 0;
    for (n, t) in normals.iter().zip(&tangents) {
        if n[1] > 0.99 {
            assert!(t[0] > 0.98 && t[3] == -1., "tangent {t:?} at normal {n:?}");
            top += 1;
        }
    }
    assert!(top >= 6, "{top} top vertices");
    Ok(())
}

#[test]
fn a_cached_operation_builds_no_operand_mesh() -> Result<()> {
    let build = || -> Result<(Value, usize)> {
        let mut document = window(json!({"m":{}}), "m");
        RESOLVED.with(|count| count.set(0));
        crate::expand_standard_geometry(&mut document, Path::new("."))?;
        Ok((document["geometry"]["cut"].take(), RESOLVED.with(std::cell::Cell::get)))
    };
    let (first, _) = build()?;
    let (warm, resolved) = build()?;
    assert_eq!(resolved, 0, "a cache hit must not build its operands");
    assert_eq!(first, warm);
    Ok(())
}

#[test]
fn dense_bevel_identity_refuses_before_decoding_the_first_column() -> Result<()> {
    let mut document = json!({"version":2,"nodes":[],
        "buffers":{"p":{"type":"vec3","file":"dense.bin","count":3000000}},
        "geometry":{"dense":{"attributes":{"POSITION":"p"}},
            "result":{"geo":"bevel","input":"dense","width":0.05}}
    });
    let store = tempfile::tempdir()?;
    let budget = 256 * 1024;
    RESOLVED.with(|count| count.set(0));
    let (result, peak) = test_heap::peak(|| {
        expand_with_budget(&mut document, Path::new("."), |_, _, _| Ok(Expansion::default()), || budget, || disk_cache::Store::for_test(store.path().into()))
    });
    let error = result.err().context("dense operand passed admission")?;
    assert!(format!("{error:#}").contains("36000000 host bytes"), "{error:#}");
    assert_eq!(RESOLVED.with(std::cell::Cell::get), 0);
    assert!(peak <= budget, "refusal allocated {peak} bytes");
    Ok(())
}

#[test]
fn bevel_cache_miss_refuses_dense_vertex_packing_before_resolution() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let position_file = std::fs::File::create(dir.path().join("positions.bin"))?;
    position_file.set_len(9_000 * 12)?;
    let mut document = json!({"version":2,"nodes":[],
        "buffers":{"p":{"type":"vec3","file":"positions.bin","count":9000}},
        "geometry":{"dense":{"attributes":{"POSITION":"p"}},
            "result":{"geo":"bevel","input":"dense","width":0.05}}});
    let budget = 512 * 1024;
    RESOLVED.with(|count| count.set(0));
    let (result, peak) = test_heap::peak(|| {
        expand_with_budget(&mut document, dir.path(), |_, _, _| Ok(Expansion::default()),
            || budget, || disk_cache::Store::for_test(dir.path().join("cache")))
    });
    let error = result.err().context("dense operand reached the bevel")?;
    assert!(format!("{error:#}").contains("operand dense: operand vertex decoding"), "{error:#}");
    assert_eq!(RESOLVED.with(std::cell::Cell::get), 0);
    assert!(peak <= budget, "cache miss allocated {peak} bytes");
    Ok(())
}

#[test]
fn bevel_identity_bounds_a_file_view_extending_to_eof() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("positions.bin");
    std::fs::File::create(&path)?.set_len(36_000_012)?;
    let mut document = json!({"version":2,"nodes":[],
        "buffers":{"p":{"type":"vec3","file":"positions.bin","offset":12}},
        "geometry":{"dense":{"attributes":{"POSITION":"p"}},
            "result":{"geo":"bevel","input":"dense","width":0.05}}});
    let snapshot = vork_inputs::ExportBytes::default();
    let receipt = vork_inputs::Receipt::for_export(snapshot.clone());
    let _scope = receipt.enter();
    let budget = 512 * 1024;
    RESOLVED.with(|count| count.set(0));
    let (result, peak) = crate::test_heap::peak(|| {
        expand_with_budget(&mut document, dir.path(), |_, _, _| Ok(Expansion::default()),
            || budget, || disk_cache::Store::for_test(dir.path().join("cache")))
    });
    let error = result.err().context("full-file operand passed admission")?;
    assert!(format!("{error:#}").contains("operand identity decoding needs 36000000 new bytes"), "{error:#}");
    assert_eq!(RESOLVED.with(std::cell::Cell::get), 0);
    assert!(peak <= budget, "file-backed refusal allocated {peak} bytes");
    snapshot.seal();
    assert!(snapshot.pin_private_file(&path).is_err(), "refusal copied the operand file");
    Ok(())
}

#[test]
fn flat_operand_admits_all_corner_channels_before_packing() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let corners = 9000usize;
    let indices: Vec<u32> = (0..corners).map(|i| (i % 3) as u32).collect();
    std::fs::write(dir.path().join("indices.bin"), bytemuck::cast_slice(&indices))?;
    let mut document = json!({"version":2,"nodes":[],
        "buffers":{"p":{"type":"vec3","data":[[0,0,0],[1,0,0],[0,1,0]]},
                   "i":{"type":"u32","file":"indices.bin","count":corners}},
        "geometry":{"part":{"attributes":{"POSITION":"p"},"indices":"i"},
                    "result":{"geo":"bevel","input":"part","width":0.05}}});
    for i in 0..12 {
        let id = format!("color{i}");
        document["buffers"][&id] = json!({"type":"vec4","data":[[1,0,0,1],[0,1,0,1],[0,0,1,1]]});
        document["geometry"]["part"]["attributes"][&id] = json!(id);
    }
    // The packed vertices alone fit. The twelve expanded streams exceed
    // headroom even though their indexed sources contain only three rows.
    let budget = 2 << 20;
    RESOLVED.with(|count| count.set(0));
    let (result, peak) = crate::test_heap::peak(|| {
        expand_with_budget(&mut document, dir.path(), |_, _, _| Ok(Expansion::default()),
            || budget, || disk_cache::Store::for_test(dir.path().join("cache")))
    });
    let error = result.err().context("corner attributes passed admission")?;
    assert!(format!("{error:#}").contains("operand vertex decoding"), "{error:#}");
    assert_eq!(RESOLVED.with(std::cell::Cell::get), 0);
    assert!(peak <= budget, "flat operand allocated {peak} bytes");
    Ok(())
}

#[test]
fn bevel_after_boolean_reports_self_intersection_and_open_edge() {
    // Ephyra's sphere/cylinder intersection and torus subtraction witnesses.
    let cases = [
        (
            json!({
                "version": 2,
                "nodes": [
                    {"type": "mesh", "name": "m", "geometry": "bev7", "materials": [{}, {}]},
                    {"type": "camera", "translation": [0, 1, 5], "target": [0, 0, 0]}
                ],
                "geometry": {
                    "g4": {"std": "sphere", "radius": 0.4335},
                    "g5": {"std": "cylinder", "radius": 0.2939},
                    "op6": {"geo": "boolean", "operation": "intersection", "inputs": [
                        "g4", {"geometry": "g5", "translation": [0.1103, -0.0542, 0.0728]}
                    ]},
                    "bev7": {"geo": "bevel", "input": "op6", "width": 0.0058, "segments": 2}
                }
            }),
            "bev7",
            "geometry bev7: operand op6:",
            "the strip along the edge",
            "runs into itself",
        ),
        (
            json!({
                "version": 2,
                "nodes": [
                    {"type": "mesh", "name": "m", "geometry": "bev18"},
                    {"type": "camera", "translation": [0, 0, 4], "target": [0, 0, 0]}
                ],
                "geometry": {
                    "g14": {"std": "torus", "radius": 0.4538, "tube": 0.1459},
                    "g15": {"std": "sphere", "radius": 0.8569},
                    "g16": {"std": "cylinder", "radius": 0.2663},
                    "op17": {"geo": "boolean", "operation": "difference", "inputs": [
                        "g14",
                        {"geometry": "g15", "translation": [-0.3, -0.2962, -0.2195]},
                        {"geometry": "g16", "translation": [0.2655, 0, -0.203]}
                    ]},
                    "bev18": {"geo": "bevel", "input": "op17", "width": 0.0029}
                }
            }),
            "bev18",
            "geometry bev18: operand op17:",
            "bevel could not close its result at the bevelled surface: edge",
            "has 1 forward and 0 reverse faces",
        ),
    ];
    for (mut scene, bevel, operand, edge, reason) in cases {
        let error = crate::expand_standard_geometry(&mut scene, Path::new("."))
            .expect_err("the invalid bevel must refuse");
        let diagnostic = format!("{error:#}");
        for expected in [operand, edge, reason] {
            assert!(diagnostic.contains(expected), "{diagnostic}");
        }
        assert!(scene["geometry"][bevel].get("attributes").is_none());
    }
}

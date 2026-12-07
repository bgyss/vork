//! Smoke boundary reconstruction from sampled mesh endpoints.
use super::{collider_boundary::{self, Boundary}, collider_mesh::refit_levels, Assembly};
use anyhow::{Context, Result};
use serde_json::{json, Value};

const REFIT_SOURCE: &str = include_str!("../../../../libraries/sim/sparse/programs/collider_union.slang");
const REFIT_BUFFERS: [&str; 4] = ["refit_order", "nodes", "lower", "upper"];

pub(super) fn install(
    assembly: &mut Assembly,
    names: &[String],
    grid: super::smoke_collider_admission::Grid,
    tile_dims:[u32;3],
    shape: &mut Value,
    admit_fire: impl Fn() -> Result<()>,
) -> Result<(Vec<String>,Vec<String>)> {
    if names.is_empty() {
        if !matches!(assembly.source, super::Source::Names(_)) {
            admit_fire()?;
        }
        return Ok((Vec::new(),Vec::new()));
    }
    let super::smoke_collider_admission::Grid { origin, cell, open, .. } = grid;
    let meshes = match assembly.source.collider_scene(names.iter().map(|n| Ok(n.as_str())),
        |scene, words| {
            let candidates = super::smoke_collider_admission::admit(scene, words, names, &grid)?;
            admit_fire()?;
            Ok((collider_boundary::build(scene, words, names)?, candidates))
        })? {
        Some((meshes, candidates)) => {
            assembly.part.smoke_column_candidates = candidates.map(|count| (assembly.resource("substeps"), count));
            meshes
        },
        None => {
            let super::Source::Names(scene) = assembly.source else { unreachable!() };
            let mut meshes = Vec::new();
            for index in 0..names.len() {
                let key = |field: &str| assembly.resource(&format!("collider_{index}_{field}"));
                let fixed = scene["materials"][key("refit")]["inputs"]["start"]["buffer"] == key("fixed_positions");
                meshes.push(Boundary { index, nodes: vec![[0,1,1]], vertices: 1, triangles: vec![[0;3]], order: vec![0],
                    fixed_positions: fixed.then(Vec::new) });
            }
            meshes
        }
    };
    assembly.add_json_buffer("any_jump",&json!({"type":"u32","data":[0]}))?;
    assembly.add_json_buffer("collider_clock_budget",&json!({"type":"u32","data":[0,0]}))?;
    let budget=assembly.resource("collider_clock_budget");
    assembly.part.state.push(budget.clone());
    let jumps=assembly.resource("any_jump");
    assembly.part.state.push(jumps.clone());
    assembly.add("programs","clear_jump",json!({"schedule":"simulation","dispatch":1,"program":"sim/sparse_collider_clock"}))?;
    assembly.add("materials","clear_jump",json!({"program":assembly.resource("clear_jump"),"inputs":{"any_jump":{"buffer":jumps},"budget":{"buffer":budget}}}))?;
    assembly.part.init.push(assembly.resource("clear_jump"));
    assembly.part.steps.push(assembly.resource("clear_jump"));
    let mut cells = Vec::new();
    let mut resets=Vec::new();
    // The clear-mask bindings record whether this expansion used the signed
    // crossing layout. Earlier expansions leave those column names available.
    let crossing_layout = match assembly.source {
        super::Source::Names(scene) => scene["materials"][assembly.resource("collider_0_clear_mask")]["inputs"]
            .get("incoming_crossings").is_some(),
        _ => true,
    };
    let joint = meshes.len() > 1 && crossing_layout;
    let mut vertex_offset = 0u32;
    let mut ranges = Vec::new();
    let mut faces = Vec::new();
    let mut forest = Vec::new();
    for Boundary { index: i, vertices, triangles: tri, order, nodes, fixed_positions } in meshes {
        let name = &names[i];
        let prefix = format!("collider_{i}");
        let column = |local: &str| format!("{prefix}_{local}");
        let fixed = fixed_positions.is_some();
        if joint {
            let first = u32::try_from(faces.len())?;
            let end = vertex_offset.checked_add(vertices).context("too many collider vertices")?;
            faces.extend(order.iter().map(|&id| tri[id as usize].map(|v| vertex_offset + v)));
            let root = u32::try_from(forest.len())?;
            let stop = root.checked_add(u32::try_from(nodes.len())?).context("too many collider nodes")?;
            forest.extend(nodes.iter().map(|&[offset, count, escape]| [first+offset, count, root+escape]));
            ranges.push([root, stop]);
            let pass = column("joint_pose");
            let pos = |field: &str| assembly.resource(&column(if fixed {"fixed_positions"} else {field}));
            let inputs = json!({"first":vertex_offset,"root":root,"owner":i,"incoming":{"buffer":pos("incoming")},
                "end":{"buffer":pos("end")},"motion":{"buffer":assembly.resource(&column("motion"))},
                "pose":{"buffer":assembly.resource("joint_pose")},"post":{"buffer":assembly.resource("joint_post")},
                "moving":{"buffer":assembly.resource("joint_moving")},"bounds":{"buffer":assembly.resource("joint_bounds")},
                "lower":{"buffer":assembly.resource(&column("lower"))},"upper":{"buffer":assembly.resource(&column("upper"))}});
            assembly.add("programs",&pass,json!({"schedule":"simulation","dispatch":vertices.max(stop-root),"source":
                include_str!("../../../../libraries/sim/smoke/programs/joint_pose.slang")}))?;
            assembly.add("materials",&pass,json!({"program":assembly.resource(&pass),"inputs":inputs}))?;
            vertex_offset=end;
        }
        if let Some(positions) = fixed_positions {
            let field = column("fixed_positions");
            assembly.add_json_buffer(&field, &json!({"type":"vec3","data":positions}))?;
            assembly.part.state.push(assembly.resource(&field));
        }
        let levels = if let super::Source::Names(scene) = assembly.source {
            let refit = assembly.resource(&column("refit"));
            let prefix = assembly.resource(&column("refit_level_"));
            let columns = assembly.resource(&column("columns"));
            let mut candidates = std::collections::BTreeMap::new();
            for key in ["init", "steps"] {
                let schedule = scene["simulation"][key].as_array().map(Vec::as_slice).unwrap_or_default();
                let refit_index = schedule.iter().position(|pass| *pass == refit);
                let block = refit_index.and_then(|at| {
                    let start = at + 1;
                    schedule[start..].iter().position(|pass| *pass == columns)
                        .map(|length| start..start + length)
                });
                // Only the uninterrupted generated run can identify a missing definition.
                let run_length = refit_index.map_or(0, |at| schedule[at+1..].iter().enumerate()
                    .take_while(|(depth, pass)| **pass == format!("{prefix}{depth}")).count());
                for (index, entry) in schedule.iter().enumerate() {
                    let Some(pass) = entry.as_str() else { continue };
                    let Some(suffix) = pass.strip_prefix(&prefix) else { continue };
                    let Ok(depth) = suffix.parse::<usize>() else { continue };
                    if suffix != depth.to_string() { continue; }
                    let in_run = refit_index.is_some_and(|at| index > at && index - at <= run_length);
                    let in_block = block.as_ref().is_some_and(|range| range.contains(&index));
                    if key == "steps" && !in_block { continue; }
                    let program_matches = scene["programs"].get(pass).map_or(in_run, |program|
                        program["schedule"] == "simulation" && program["source"] == REFIT_SOURCE);
                    let material_matches = scene["materials"].get(pass).map_or(in_run, |material|
                        material["program"] == pass && REFIT_BUFFERS.iter().all(|field|
                            material["inputs"][*field]["buffer"] == assembly.resource(&column(field))));
                    if program_matches && material_matches {
                        let recorded_block = candidates.entry(depth).or_insert(false);
                        *recorded_block |= in_block;
                    }
                }
            }
            let order = assembly.resource(&column("refit_order"));
            let capacity = scene["buffers"][order]["data"].as_array().map(Vec::len);
            let mut levels = Vec::new();
            let mut next_depth = 0;
            let mut next_offset = 0u64;
            for (depth, in_block) in candidates {
                let pass = format!("{prefix}{depth}");
                let offset = scene["materials"][&pass]["inputs"]["offset"].as_u64();
                let count = scene["programs"][&pass]["dispatch"].as_u64();
                let prefix = depth == levels.len();
                // The consecutive prefix can repair missing definitions and an empty
                // order buffer. Its surviving ranges must still be disjoint and nonempty.
                let (start, width) = if prefix {
                    (offset.unwrap_or(next_offset), count.unwrap_or(1))
                } else {
                    if !in_block { continue; }
                    let (Some(start), Some(width)) = (offset, count) else { continue };
                    (start, width)
                };
                // Each omitted level used at least one entry in refit_order.
                let Some(minimum) = next_offset.checked_add((depth - next_depth) as u64) else { continue };
                let Some(end) = start.checked_add(width) else { continue };
                if start < minimum || width == 0 { continue; }
                if !prefix && capacity.is_some_and(|size| end > size as u64) { continue; }
                levels.push((depth, Vec::new()));
                next_depth = depth + 1;
                next_offset = end;
            }
            levels
        } else {
            refit_levels(&nodes).with_context(|| format!("collider {name} hierarchy"))?
                .into_iter().enumerate().collect()
        };
        if !levels.is_empty() {
            let order: Vec<_> = levels.iter().flat_map(|(_, level)| level.iter().copied()).collect();
            let name = column("refit_order");
            assembly.add_json_buffer(&name, &json!({"type":"u32","data":order}))?;
            assembly.part.state.push(assembly.resource(&name));
        }
        for (local, desc) in [
            ("incoming_crossings",json!({"type":"u32","dims":tile_dims})),
            ("end_crossings",json!({"type":"u32","dims":tile_dims})),
            ("mask",json!({"type":"u32","dims":tile_dims})),
            ("start", json!({"type":"vec3","dims":[vertices,1,1]})),
            ("midpoint", json!({"type":"vec3","dims":[vertices,1,1]})),
            ("incoming", json!({"type":"vec3","dims":[vertices,1,1]})),
            ("motion", json!({"type":"u32","data":[0,0]})),
            ("end", json!({"type":"vec3","dims":[vertices,1,1]})),
            ("nodes", json!({"type":"uvec3","data":nodes})),
            ("order", json!({"type":"u32","data":order})),
            ("lower", json!({"type":"vec3","dims":[nodes.len(),1,1]})),
            ("upper", json!({"type":"vec3","dims":[nodes.len(),1,1]})),
            ("triangles", json!({"type":"uvec3","data":tri})),
        ] {
            if !crossing_layout && matches!(local, "incoming_crossings" | "end_crossings") { continue; }
            if fixed && matches!(local, "start" | "end" | "incoming" | "midpoint") { continue; }
            assembly.add_json_buffer(&column(local), &desc)?;
            assembly.part.state.push(assembly.resource(&column(local)));
        }
        for (local, source, dispatch, mut inputs, slots) in [
            (
                "clear_mask",
                "struct Inputs {}; void compute(ComputeContext tick, Inputs i){mask_store(tick.id.x,0u);incoming_crossings_store(tick.id.x,0u);end_crossings_store(tick.id.x,0u);}",
                tile_dims.into_iter().product(),
                json!({}),
                &["mask","incoming_crossings","end_crossings"][..],
            ),
            (
                "midpoint_vertices",
                "sim/sparse_collider_midpoint",
                vertices,
                json!({"collider":{"geometry":name},"incoming":{"buffer":assembly.resource(&column("midpoint"))}}),
                &[][..],
            ),
            (
                "incoming_vertices",
                "sim/sparse_collider_incoming",
                vertices,
                json!({"collider":{"geometry":name}}),
                &["incoming"][..],
            ),
            (
                "vertices",
                "sim/sparse_collider_vertices",
                vertices,
                json!({"collider":{"geometry":name},"any_jump":{"buffer":jumps}}),
                &["start","end","motion"],
            ),
            (
                "support",
                include_str!("../../../../libraries/sim/sparse/collider_support.slang"),
                tri.len() as u32,
                json!({"origin":origin,"cell":cell,"substeps":{"buffer":assembly.resource("substeps")},"support":{"buffer":assembly.resource("support")}}),
                &["start","midpoint","incoming","end","motion","triangles","mask","incoming_crossings","end_crossings"],
            ),
            (
                "refit",
                include_str!("../../../../libraries/sim/sparse/programs/collider_refit.slang"),
                nodes.len() as u32,
                json!({}),
                &["start","incoming","end","triangles","order","nodes","lower","upper"],
            ),
            (
                "columns",
                include_str!("../../../../libraries/sim/sparse/programs/collider_columns.slang"),
                tile_dims[0]*tile_dims[1],
                json!({"support":{"buffer":assembly.resource("support")}}),
                &["mask","incoming_crossings","end_crossings"],
            ),
            (
                "cells",
                include_str!("../../../../libraries/sim/smoke/programs/collider_cells.slang"),
                1,
                json!({"origin":origin,"cell":cell,"solid":{"buffer":assembly.resource("solid")},
                       "wall_velocity":{"buffer":assembly.resource("wall_velocity")},"covered":{"buffer":assembly.resource("covered")}}),
                &["start","incoming","triangles","mask","order","nodes","lower","upper"],
            ),
        ] {
            if fixed && matches!(local, "vertices" | "incoming_vertices" | "midpoint_vertices") { continue; }
            let pass = column(local);
            for slot in slots {
                let field = if fixed && matches!(*slot, "start" | "end" | "incoming" | "midpoint") { "fixed_positions" } else { slot };
                inputs[slot] = json!({"buffer":assembly.resource(&column(field))});
            }
            let mut program = json!({"schedule":"simulation","dispatch":dispatch});
            if local == "cells" && open {
                inputs["covered_high"] = json!({"buffer":assembly.resource("covered_high")});
                inputs["wall_high"] = json!({"buffer":assembly.resource("wall_high")});
                program["source"] = format!("#define SMOKE_OPEN\n{source}").into();
            } else if matches!(local,"vertices"|"incoming_vertices"|"midpoint_vertices") {
                program["program"] = source.into();
            } else {
                program["source"] = source.into();
            }
            if local=="cells" && joint {
                program["source"]=format!("#define SMOKE_JOINT\n{}",program["source"].as_str().unwrap()).into();
                inputs["motion"]=json!({"buffer":assembly.resource(&column("motion"))});
            }
            if local=="cells" {
                if fixed {
                    program["source"]=format!("#define SMOKE_FIXED\n{}",program["source"].as_str().unwrap()).into();
                }
                let post=column("reset_cells");
                let mut point=inputs.clone();
                for slot in ["start","incoming"] {point[slot]=json!({"buffer":assembly.resource(&column(if fixed {"fixed_positions"} else {"end"}))});}
                point["any_jump"]=json!({"buffer":jumps});
                let mut reset=program.clone();
                reset["source"]=format!("#define SMOKE_RESET_POSE\n{}",program["source"].as_str().unwrap()).into();
                assembly.add("programs",&post,reset)?;
                assembly.add("materials",&post,json!({"program":assembly.resource(&post),"inputs":point}))?;
                resets.push(post);
            }
            assembly.add("programs", &pass, program)?;
            assembly.add(
                "materials",
                &pass,
                json!({"program":assembly.resource(&pass),"inputs":inputs}),
            )?;
            if local == "cells" {
                cells.push(pass);
            } else {
                assembly.part.init.push(assembly.resource(&pass));
                if !fixed || local == "columns" { assembly.part.steps.push(assembly.resource(&pass)); }
            }
            if local == "refit" {
                let mut offset = 0;
                for (depth, level) in &levels {
                    let name = column(&format!("refit_level_{depth}"));
                    let pass = assembly.resource(&name);
                    assembly.add("programs", &name, json!({"schedule":"simulation","dispatch":level.len(),
                        "source":REFIT_SOURCE}))?;
                    let mut inputs = json!({"offset":offset});
                    for field in REFIT_BUFFERS {
                        inputs[field] = json!({"buffer":assembly.resource(&column(field))});
                    }
                    assembly.add("materials", &name, json!({"program":pass,"inputs":inputs}))?;
                    assembly.part.init.push(pass.clone());
                    if !fixed { assembly.part.steps.push(pass); }
                    offset += level.len();
                }
            }
        }
        if joint {
            let pack = assembly.resource(&column("joint_pose"));
            assembly.part.init.push(pack.clone());
            if !fixed { assembly.part.steps.push(pack); }
        }
    }
    if joint {
        for (field,desc) in [
            ("joint_faces",json!({"type":"uvec3","data":faces})),
            ("joint_nodes",json!({"type":"uvec3","data":forest})),
            ("joint_ranges",json!({"type":"uvec2","data":ranges})),
            ("joint_pose",json!({"type":"vec3","dims":[vertex_offset,1,1]})),
            ("joint_post",json!({"type":"vec3","dims":[vertex_offset,1,1]})),
            ("joint_bounds",json!({"type":"vec3","dims":[2*forest.len(),1,1]})),
            ("joint_moving",json!({"type":"u32","dims":[names.len(),1,1]})),
        ] {
            assembly.add_json_buffer(field,&desc)?;
            assembly.part.state.push(assembly.resource(field));
        }
        for (list,pass,pose,reset) in [(&mut cells,"stationary_faces","joint_pose",false),
                                      (&mut resets,"stationary_reset_faces","joint_post",true)] {
            let mut source = String::new();
            let mut inputs = json!({"cell":cell,"origin":origin,"status":{"buffer":assembly.resource("outlet_status")}});
            for field in ["solid","covered"] { inputs[field]=json!({"buffer":assembly.resource(field)}); }
            for (slot,field) in [("ranges","joint_ranges"),("faces","joint_faces"),("pose",pose),("bounds","joint_bounds"),("tree","joint_nodes")] {
                inputs[slot]=json!({"buffer":assembly.resource(field)});
            }
            if reset {
                source.push_str("#define SMOKE_RESET_POSE\n#define moving_load(m) 0u\n");
                inputs["any_jump"]=json!({"buffer":jumps});
            } else {
                inputs["moving"]=json!({"buffer":assembly.resource("joint_moving")});
            }
            if open {
                source.push_str("#define SMOKE_OPEN\n");
                for field in ["covered_high","wall_high"] {inputs[field]=json!({"buffer":assembly.resource(field)});}
            }
            source.push_str(include_str!("../../../../libraries/sim/smoke/programs/stationary_faces.slang"));
            assembly.add("programs",pass,json!({"schedule":"simulation","dispatch":1,"source":source}))?;
            assembly.add("materials",pass,json!({"program":assembly.resource(pass),"inputs":inputs}))?;
            list.insert(0,pass.to_owned());
        }
    }
    shape["solid"] = json!({"type":"u32"});
    shape["covered"] = json!({"type":"vec3"});
    if open { shape["covered_high"]=json!({"type":"vec3"}); }
    shape["wall_velocity"] = json!({"type":"vec3"});
    Ok((cells,resets))
}

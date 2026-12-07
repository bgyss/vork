//! Rig inputs through the shared pose sampler: goal presence across reused
//! storage, and goals named after the complete scene name table exists.
use super::*;
use glam::Vec3;

const CHAIN: &str = r#"{"asset":{"version":"2.0"},"scene":0,"scenes":[{"nodes":[0]}],
    "nodes":[{"name":"hip","children":[1]},{"name":"knee","translation":[1,0,0],"children":[2]},
    {"name":"foot","translation":[1,0,0],"children":[3]},
    {"name":"toe","translation":[0.5,0,0]}]}"#;
const PROP: &str = r#"{"asset":{"version":"2.0"},"scene":0,"scenes":[{"nodes":[0]}],
    "nodes":[{"name":"lens","camera":0,"translation":[1,1,0]}],
    "cameras":[{"type":"perspective","perspective":{"yfov":0.8,"znear":0.1}}]}"#;

fn cpu(dir: &Path, scene: Value) -> Result<CpuScene> {
    std::fs::write(dir.join("actor.gltf"), CHAIN)?;
    std::fs::write(dir.join("prop.gltf"), PROP)?;
    let path = dir.join("scene.json");
    std::fs::write(&path, serde_json::to_vec(&scene)?)?;
    CpuScene::new(Arc::new(load(&path)?), dir, Default::default(), None)
}

fn index(cpu: &CpuScene, name: &str) -> usize {
    cpu.nodes.iter().position(|n| n.node.name == name).unwrap_or_else(|| panic!("no node {name}"))
}

fn characters() -> [(Value, &'static str); 2] {
    [
        (
            json!({"name":"actor","children":[{"name":"hip","children":[{"name":"knee",
                "translation":[1,0,0],"children":[{"name":"foot","translation":[1,0,0],
                    "children":[{"name":"toe","translation":[0.5,0,0]}]}]}]}],
                "rig":[{"ik":["hip","knee","foot"],"target":"mark"}]}),
            "foot",
        ),
        (
            json!({"type":"asset","name":"actor","file":"actor.gltf",
                "rig":[{"ik":["hip","knee","foot"],"target":"mark"}]}),
            "actor/foot",
        ),
    ]
}

#[test]
fn an_inactive_goal_never_feeds_a_stale_world_to_the_solve() -> Result<()> {
    for (actor, tip) in characters() {
        let dir = tempfile::tempdir()?;
        let cpu = cpu(dir.path(), json!({"version":2,"nodes":[
            {"type":"camera","name":"camera","translation":[0,0,10]},
            actor,
            {"name":"mark","translation":[1,1,0],"active":[0,1]}],
            "animation":[{"tracks":[{"path":["nodes","mark","translation"],
                "keys":[[0,[1,1,0]],[1,[1,-1,0]]]}]}]}))?;
        let tip = index(&cpu, tip);
        // One storage reused across samples, as playback and the frame slots do.
        let mut samples = cpu.animation.samples();
        let mut values = values::sample_storage(&cpu.nodes);
        let mut worlds: Vec<_> = cpu.nodes.iter().map(|n| n.world).collect();
        for (time, expected) in [
            (0.5, Vec3::X),
            (1.5, Vec3::X * 2.),
            (0.25, Vec3::new(1., 0.5, 0.)),
            (1.25, Vec3::X * 2.),
        ] {
            values::sample_pose_inputs(
                &cpu.nodes,
                &cpu.assets,
                &cpu.animation,
                &cpu.targets,
                vork_time::Request::Numeric(time),
                &mut samples,
                &mut values,
                &mut worlds,
            )?;
            let reused = worlds[tip].w_axis.truncate();
            assert!(reused.distance(expected) < 1e-4, "reused at {time}: {reused}");
            // A fresh storage (a seek) poses the same frame identically.
            let fresh = cpu.sample(&vork_time::Request::Numeric(time))?.worlds[tip].w_axis.truncate();
            assert!(fresh.distance(expected) < 1e-4, "fresh at {time}: {fresh}");
        }
    }
    Ok(())
}

#[test]
fn an_imported_goal_on_another_assets_camera_binds() -> Result<()> {
    for (mut actor, tip) in characters() {
        actor["rig"][0]["target"] = json!("prop/lens");
        let dir = tempfile::tempdir()?;
        let cpu = cpu(dir.path(), json!({"version":2,"nodes":[
            {"type":"camera","name":"camera","translation":[0,0,10]},
            actor,
            {"type":"asset","name":"prop","file":"prop.gltf"}]}))?;
        let tip = cpu.sample(&vork_time::Request::Numeric(0.))?.worlds[index(&cpu, tip)];
        assert!(tip.w_axis.truncate().distance(Vec3::new(1., 1., 0.)) < 1e-4, "{tip:?}");
    }
    Ok(())
}

fn ask(cpu: &CpuScene, questions: Value) -> Result<Value> {
    super::super::answer(cpu, super::super::questions(&questions)?, Default::default())
}

fn assert_miss(row: &Value, expected: f64) {
    let miss = row["miss_distance"]
        .as_f64()
        .unwrap_or_else(|| panic!("{row}"));
    assert!((miss - expected).abs() < 1e-5, "{row}, expected {expected}");
    assert_eq!(row["reached"], expected <= 0.001, "{row}");
}

#[test]
fn rig_reach_uses_the_full_weight_pose_and_world_metres() -> Result<()> {
    for (mut actor, tip) in characters() {
        actor["scale"] = json!([2, 3, 1]);
        actor["rig"] = json!([
            {"ik":["hip","knee","foot"],"target":"mark","weight":0.25},
            {"name":"far","ik":["hip","knee","foot"],"target":"far"},
            {"name":"limited","ik":["hip","knee","foot"],"target":"mark","limits":{
                "hip":{"axis":[1,0,0],"swing":0,"twist":[0,0]},
                "knee":{"axis":[1,0,0],"swing":0,"twist":[0,0]}}},
            {"name":"disabled","ik":["hip","knee","foot"],"target":"mark","weight":0},
            {"name":"invalid","ik":["hip","knee","foot"],"target":"missing"},
            {"name":"absent","ik":["hip","knee","foot"],"target":"far","pole":"pole"}
        ]);
        let dir = tempfile::tempdir()?;
        let cpu = cpu(
            dir.path(),
            json!({"version":2,"nodes":[
            actor, {"name":"mark","translation":[2,3,0]},
            {"name":"far","translation":[5,0,0]},
            {"name":"pole","active":[1,2]}]}),
        )?;
        let result = ask(
            &cpu,
            json!([
                {"node":"actor","read":"rig"},
                {"node":tip,"read":"rig"}
            ]),
        )?;
        let rows = result[0].as_array().unwrap();
        assert_eq!(rows.len(), 6);
        assert_eq!(rows[0]["name"], Value::Null);
        assert_eq!(rows[0]["ik"], json!(["hip", "knee", "foot"]));
        assert_eq!(rows[0]["weight"], 0.25);
        assert_miss(&rows[0], 0.);
        assert_miss(&rows[1], 1.);
        assert_miss(&rows[2], 13_f64.sqrt());
        for (row, name) in rows[3..].iter().zip(["disabled", "invalid", "absent"]) {
            assert_eq!(row["name"], name);
            assert_eq!(row["weight"], if name == "disabled" { 0. } else { 1. });
            assert!(
                row["reached"].is_null() && row["miss_distance"].is_null(),
                "{row}"
            );
        }
        assert_eq!(result[1], json!([]));
        let mut scene = (*cpu.scene).clone();
        scene.nodes[0].rig.truncate(1);
        let blended =
            crate::ask::scene(scene, dir.path(), &json!([{"node":tip,"read":"transform"}]))?;
        let transform: [f32; 16] = serde_json::from_value(blended[0].clone())?;
        let tip = glam::Mat4::from_cols_array(&transform).w_axis.truncate();
        assert!(tip.distance(Vec3::new(2., 3., 0.)) > 0.1, "{tip}");
    }
    Ok(())
}

#[test]
fn rig_reach_answers_in_authored_record_order_and_requested_time_order() -> Result<()> {
    for (mut actor, tip) in characters() {
        actor["rig"] = json!([
            {"name":"lower","ik":["knee","foot","toe"],"target":"lower"},
            {"name":"upper","ik":["hip","knee","foot"],"target":"mark","weight":0.5}
        ]);
        let foot_path = if actor["file"].is_null() {
            json!(["nodes", "foot", "translation"])
        } else {
            json!(["nodes", "actor", "nodes", "foot", "translation"])
        };
        let knee = if actor["file"].is_null() {
            "knee"
        } else {
            "actor/knee"
        };
        let dir = tempfile::tempdir()?;
        let cpu = cpu(
            dir.path(),
            json!({"version":2,"nodes":[
            actor, {"name":"mark"}, {"name":"lower","translation":[4,0,0]}],
            "animation":[{"tracks":[
                {"path":foot_path,"keys":[[0,[0.5,0,0]]]},
                {"path":["nodes","actor","rig","upper","weight"],"keys":[[0,0.5],[1,1]]},
                {"path":["nodes","mark","translation"],"keys":[[0,[0.1,0,0]],[1,[1,0.5,0]],[2,[3,0,0]]]}
            ]}]}),
        )?;
        let batch = ask(
            &cpu,
            json!([
                {"node":tip,"read":"transform","at":1},
                {"node":"actor","read":"rig","at":[2,0,1,0]},
                {"node":knee,"read":"transform","at":1}
            ]),
        )?;
        let rows = &batch[1];
        assert_miss(&rows[0][1], 1.5);
        assert_miss(&rows[1][1], 0.4);
        assert_miss(&rows[2][1], 0.);
        assert_eq!(rows[1][1]["weight"], 0.5);
        assert_eq!(rows[2][1]["weight"], 1.);
        assert_eq!(rows[2][0]["name"], "lower");
        assert_eq!(rows[2][1]["name"], "upper");

        let mut samples = cpu.animation.samples();
        let mut storage = values::sample_storage(&cpu.nodes);
        let mut worlds = cpu.nodes.iter().map(|node| node.world).collect::<Vec<_>>();
        let owner = index(&cpu, "actor");
        for (time, batch_index) in [(0, 1), (1, 2), (2, 0), (0, 3)] {
            let request = vork_time::Request::Numeric(time as f32);
            let mut misses = animation::ik::Misses::from([(owner, vec![None; 2])]);
            values::sample_pose_inputs_with_rig_misses(
                &cpu.nodes,
                &cpu.assets,
                &cpu.animation,
                &cpu.targets,
                &request,
                &mut samples,
                &mut storage,
                &mut worlds,
                Some(&mut misses),
            )?;
            let direct = ask(&cpu, json!([{"node":"actor","read":"rig","at":time}]))?;
            for (record, miss) in misses[&owner].iter().enumerate() {
                let expected = f64::from(miss.unwrap());
                assert_miss(&direct[0][record], expected);
                assert_miss(&rows[batch_index][record], expected);
            }
        }
        let transform: [f32; 16] = serde_json::from_value(batch[2].clone())?;
        let lower_root = glam::Mat4::from_cols_array(&transform).w_axis.truncate();
        assert_miss(
            &rows[2][0],
            f64::from(lower_root.distance(4. * Vec3::X) - 1.),
        );
        let transform: [f32; 16] = serde_json::from_value(batch[0].clone())?;
        let final_tip = glam::Mat4::from_cols_array(&transform).w_axis.truncate();
        assert!(
            final_tip.distance(Vec3::new(1., 0.5, 0.)) > 0.1,
            "{final_tip}"
        );
    }
    Ok(())
}

#[test]
fn node_and_rig_reads_agree_between_exact_seeks_and_time_lists() -> Result<()> {
    for (actor, tip) in characters() {
        let dir = tempfile::tempdir()?;
        let cpu = cpu(
            dir.path(),
            json!({"version":2,"nodes":[actor, {"name":"mark"}],
                "animation":[{"tracks":[{"path":["nodes","mark","translation"],
                    "keys":[[0,[1,1,0]],[1,[3,1,0]]]}]}]}),
        )?;
        let batch = ask(
            &cpu,
            json!([
                {"node":tip,"read":"transform","at":["1/2",0,"1/2"]},
                {"node":"actor","read":"rig","at":["1/2",0,"1/2"]}
            ]),
        )?;
        for (index, (at, goal)) in [
            (json!("1/2"), Vec3::new(2., 1., 0.)),
            (json!(0), Vec3::new(1., 1., 0.)),
            (json!("1/2"), Vec3::new(2., 1., 0.)),
        ].into_iter().enumerate() {
            let seek_tip = ask(&cpu, json!([{"node":tip,"read":"transform","at":at}]))?;
            let matrix: [f32; 16] = serde_json::from_value(seek_tip[0].clone())?;
            let batched: [f32; 16] = serde_json::from_value(batch[0][index].clone())?;
            for (seek, batched) in matrix.iter().zip(batched) {
                assert!((seek - batched).abs() < 1e-5, "at {at}: {seek} vs {batched}");
            }
            let distance = f64::from((goal.length() - 2.).max(0.));
            let seek_rig = ask(&cpu, json!([{"node":"actor","read":"rig","at":at}]))?;
            assert_miss(&seek_rig[0][0], distance);
            assert_miss(&batch[1][index][0], distance);
        }
    }
    Ok(())
}

#[test]
fn rig_reach_is_null_when_the_chain_collapses() -> Result<()> {
    for (mut actor, _) in characters() {
        actor["scale"] = json!([1, 0, 1]);
        let dir = tempfile::tempdir()?;
        let cpu = cpu(
            dir.path(),
            json!({"version":2,"nodes":[actor, {"name":"mark","translation":[1,1,0]}]}),
        )?;
        let rows = ask(&cpu, json!([{"node":"actor","read":"rig"}]))?;
        assert!(rows[0][0]["reached"].is_null() && rows[0][0]["miss_distance"].is_null());
    }
    Ok(())
}

#[test]
fn rig_reach_reports_unsupported_addresses() -> Result<()> {
    let scene = serde_json::from_value(
        json!({"version":2,"composition":{"space":"2d"},"nodes":[{"name":"actor"}]}),
    )?;
    let error = crate::ask::scene(
        scene,
        Path::new("."),
        &json!([{"node":"actor","read":"rig"}]),
    )
    .unwrap_err();
    assert!(format!("{error:#}").contains("rig reads require a 3D scene"));
    let error = super::super::questions(&json!([{"node":"actor","read":"rig","instance":0}]))
        .err()
        .unwrap();
    assert!(format!("{error:#}").contains("rig reads do not accept instance"));
    Ok(())
}

#[test]
fn mirrored_placements_reaching_one_mark_agree_with_separately_evaluated_actors() -> Result<()> {
    // Rig transforms, instancing: each placement composes once, and solved
    // poses are never shared between placements. A mirrored and an ordinary
    // actor reach one world mark, each exactly as it does alone.
    let actor = |name: &str, placement: Value| {
        let mut node = json!({"type":"asset","name":name,"file":"actor.gltf",
            "rig":[{"ik":["hip","knee","foot"],"target":"mark"}]});
        for (key, value) in placement.as_object().unwrap() {
            node[key] = value.clone();
        }
        node
    };
    let mirrored = json!({"translation":[2.5,0,0],"scale":[-1,1,1]});
    let turned = json!({"translation":[0,0.2,0],"scale":[1,-1,-1]});
    let mark = json!({"name":"mark","translation":[1.2,0.8,0]});
    let camera = json!({"type":"camera","name":"camera","translation":[0,0,10]});
    let together = {
        let dir = tempfile::tempdir()?;
        let cpu = cpu(dir.path(), json!({"version":2,"nodes":[camera.clone(), actor("a", mirrored.clone()), actor("b", turned.clone()), mark.clone()]}))?;
        let pose = cpu.sample(&vork_time::Request::Numeric(0.))?;
        [index(&cpu, "a/foot"), index(&cpu, "b/foot")].map(|i| pose.worlds[i])
    };
    for (name, placement, together) in [("a", mirrored, together[0]), ("b", turned, together[1])] {
        let dir = tempfile::tempdir()?;
        let cpu = cpu(dir.path(), json!({"version":2,"nodes":[camera.clone(), actor(name, placement), mark.clone()]}))?;
        let alone = cpu.sample(&vork_time::Request::Numeric(0.))?.worlds[index(&cpu, &format!("{name}/foot"))];
        assert!(together.abs_diff_eq(alone, 1e-5), "{name}: {together} vs {alone}");
        let reached = together.w_axis.truncate();
        assert!(reached.distance(Vec3::new(1.2, 0.8, 0.)) < 1e-4, "{name}: {reached}");
    }
    Ok(())
}

const SKIN_JOINT_TIMES: [f32; 3] = [0., 0.5, 1.];

fn skin_joint_scene() -> Result<(std::path::PathBuf, vork_scene::Scene)> {
    let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/camera-joint");
    let scene = load(&base.join("scene.json"))?;
    Ok((base, scene))
}

fn asked_foot_positions(cpu: &CpuScene) -> Result<[Vec3; 3]> {
    let result = ask(
        cpu,
        json!([{"node":"actor/foot","read":"transform","at":SKIN_JOINT_TIMES}]),
    )?;
    let transforms: [[f32; 16]; 3] = serde_json::from_value(result[0].clone())?;
    Ok(transforms.map(|transform| glam::Mat4::from_cols_array(&transform).w_axis.truncate()))
}

fn check_skin_joint_camera(base: &Path, scene: vork_scene::Scene) -> Result<[Vec3; 3]> {
    let mut cpu = CpuScene::new(Arc::new(scene), base, Default::default(), None)?;
    let positions = asked_foot_positions(&cpu)?;
    let doc = &cpu.imports[0].document;
    assert!(
        doc.skins()
            .flat_map(|skin| skin.joints())
            .any(|joint| joint.name() == Some("foot"))
    );

    // Ask materializes every imported node. Use the renderer's selective
    // expansion for the camera pose so the old skin-joint exclusion fails here.
    let mut nodes: Vec<_> = cpu.nodes
        .iter()
        .filter(|node| node.embedded.is_none())
        .cloned()
        .collect();
    let camera = index(&cpu, "cam");
    let actor = index(&cpu, "actor");
    let names = crate::import::identity::scene_names(doc, false, "actor")?;
    lights::import(
        doc,
        actor,
        0,
        nodes[actor].world,
        &names,
        &["actor/foot"].into_iter().collect(),
        &Default::default(),
        &mut nodes,
        &mut Default::default(),
    )?;
    for node in &mut nodes {
        if let Some((asset, _, _, _)) = node.embedded {
            node.dynamic |= cpu.assets[asset].animated();
        }
    }
    let (source, origin) = programs::material_source(&cpu.scene, base, "std/camera")?;
    let program = vork_slang::Compiler::discover()
        .compile_camera(&programs::abi(), &source, &origin, "askcamera")?;
    nodes[camera].camera = Some(crate::camera_program::State {
        node: "cam".into(),
        program: Arc::new(program),
        standard_camera: true,
        raster: None,
        words: Vec::new(),
        offset: 0,
        focus: f32::MAX,
        time: None,
        evaluated: Default::default(),
    });
    cpu.animation.mark_nodes(&mut nodes, camera)?;
    let targets = crate::targets::Plan::compile(&mut nodes)?;
    for asset in &mut cpu.assets {
        asset.bind_rig_inputs(&targets);
    }
    let mut samples = cpu.animation.samples();
    let mut values = values::sample_storage(&nodes);
    let mut worlds: Vec<_> = nodes.iter().map(|node| node.world).collect();
    for (time, foot) in SKIN_JOINT_TIMES.into_iter().zip(positions) {
        values::sample_pose_inputs(
            &nodes,
            &cpu.assets,
            &cpu.animation,
            &targets,
            vork_time::Request::Numeric(time),
            &mut samples,
            &mut values,
            &mut worlds,
        )?;
        let world = worlds[camera];
        let to_foot = foot - world.w_axis.truncate();
        let direction = to_foot.normalize();
        let forward = world.transform_vector3(Vec3::NEG_Z).normalize();
        let angle = forward.cross(direction).length().atan2(forward.dot(direction));
        assert!(angle < 1e-5, "aim error at {time}: {angle} rad");
        let focus = values[camera].as_ref().unwrap().camera.as_ref().unwrap().focus;
        let expected_focus = to_foot.length();
        assert!((focus - expected_focus).abs() < 1e-5, "focus at {time}: {focus}, expected {expected_focus}");
    }
    assert!(
        positions.windows(2).all(|pair| pair[0].distance(pair[1]) > 0.1),
        "expected animated foot positions, got {positions:?}"
    );
    Ok(positions)
}

#[test]
fn skin_joint_camera_aim_and_focus_follow_ik() -> Result<()> {
    let (base, mut scene) = skin_joint_scene()?;
    let posed = check_skin_joint_camera(&base, scene.clone())?;
    scene.nodes[1].rig[0].weight = 0.;
    let control = CpuScene::new(Arc::new(scene), &base, Default::default(), None)?;
    for (ik, rest) in posed.into_iter().zip(asked_foot_positions(&control)?) {
        assert!(ik.distance(rest) > 0.1, "IK foot {ik} vs zero-weight foot {rest}");
    }
    Ok(())
}

#[test]
fn skin_joint_camera_aim_and_focus_follow_retargeting() -> Result<()> {
    let (base, mut document) = skin_joint_scene()?;
    document.nodes[1].rig.clear();
    document.animation = serde_json::from_value(json!([{"clip":{
        "target":"actor","file":"motion.gltf","name":"turn",
        "retarget":{"root":"pelvis","bone_map":{"pelvis":"hip","shin":"knee","ankle":"foot"}}
    }}]))?;
    check_skin_joint_camera(&base, document)?;
    Ok(())
}

/// An imported hierarchy far deeper than a thread stack reads like a shallow
/// one: `vork ask`, session asks and character export build this scene.
#[test]
fn deep_asset_hierarchies_build_on_an_ordinary_stack() -> Result<()> {
    const DEPTH: usize = 20_000;
    let dir = tempfile::tempdir()?;
    let nodes: Vec<Value> = (0..DEPTH)
        .map(|i| if i + 1 < DEPTH { json!({"name": format!("n{i}"), "children": [i + 1]}) } else { json!({"name": format!("n{i}")}) })
        .collect();
    std::fs::write(
        dir.path().join("chain.gltf"),
        serde_json::to_vec(&json!({"asset": {"version": "2.0"}, "scene": 0, "scenes": [{"nodes": [0]}], "nodes": nodes}))?,
    )?;
    let path = dir.path().join("scene.json");
    std::fs::write(&path, serde_json::to_vec(&json!({"version": 2, "nodes": [
        {"type": "camera", "name": "camera", "translation": [0, 0, 10]},
        {"type": "asset", "name": "chain", "file": "chain.gltf"}]}))?)?;
    let scene = Arc::new(load(&path)?);
    let base = dir.path().to_owned();
    // The recursive walk this replaced overflowed a stack of this size at a few thousand levels.
    let names = std::thread::Builder::new().stack_size(1 << 20).spawn(move || -> Result<Vec<String>> {
        let cpu = CpuScene::new(scene, &base, Default::default(), None)?;
        Ok(cpu.nodes.iter().map(|n| n.node.name.clone()).collect())
    })?.join().expect("the scene builds without overflowing its stack")?;
    assert_eq!(names.iter().filter(|name| name.starts_with("chain/n")).count(), DEPTH);
    Ok(())
}

/// Each imported node reads its own parent's world: siblings, a later root,
/// an imported camera, and a grandchild that follows a sibling's subtree.
#[test]
fn branched_asset_hierarchies_read_each_nodes_own_parent() -> Result<()> {
    let dir = tempfile::tempdir()?;
    std::fs::write(dir.path().join("tree.gltf"), serde_json::to_vec(&json!({
        "asset": {"version": "2.0"}, "scene": 0, "scenes": [{"nodes": [0, 4]}],
        "cameras": [{"type": "perspective", "perspective": {"yfov": 0.8, "znear": 0.1}}],
        "nodes": [
            {"name": "a", "translation": [1, 0, 0], "children": [1, 2]},
            {"name": "b", "translation": [0, 1, 0], "children": [5]},
            {"name": "c", "translation": [0, 0, 1], "children": [3]},
            {"name": "d", "translation": [0, 2, 0]},
            {"name": "e", "translation": [0, 0, 3]},
            {"name": "lens", "camera": 0, "translation": [0, 0, 4]}]}))?)?;
    let path = dir.path().join("scene.json");
    std::fs::write(&path, serde_json::to_vec(&json!({"version": 2, "nodes": [
        {"type": "camera", "name": "camera", "translation": [0, 0, 10]},
        {"type": "asset", "name": "tree", "file": "tree.gltf", "translation": [100, 0, 0]}]}))?)?;
    let cpu = CpuScene::new(Arc::new(load(&path)?), dir.path(), Default::default(), None)?;
    for (name, expected) in [("a", [101., 0., 0.]), ("b", [101., 1., 0.]), ("lens", [101., 1., 4.]),
        ("c", [101., 0., 1.]), ("d", [101., 2., 1.]), ("e", [100., 0., 3.])] {
        let answer = ask(&cpu, json!([{"node": format!("tree/{name}"), "read": "transform", "at": 0}]))?;
        let matrix: [f32; 16] = serde_json::from_value(answer[0].clone())?;
        assert_eq!(matrix[12..15], expected, "tree/{name}: {matrix:?}");
    }
    Ok(())
}

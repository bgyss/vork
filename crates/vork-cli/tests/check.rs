use serde_json::{Value, json};
use std::{io::Write, process::{Command, Output, Stdio}};

mod support;

fn check(scene: &Value) -> Output {
    check_with(scene, "std/path")
}
fn check_with(scene: &Value, profile: &str) -> Output {
    check_with_settings(scene, profile, &[])
}
fn check_with_settings(scene: &Value, profile: &str, settings: &[&str]) -> Output {
    let mut child = Command::new(support::binary())
        .args(["check", "-", "--profile", profile]).args(settings)
        // A check must not consult device selection or try this invalid ICD.
        .env("VORK_GPU", "not-a-device")
        .env("VK_ICD_FILENAMES", "/missing/check-must-not-open-vulkan.json")
        .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped())
        .spawn().unwrap();
    child.stdin.take().unwrap().write_all(scene.to_string().as_bytes()).unwrap();
    child.wait_with_output().unwrap()
}
fn starter() -> Value {
    serde_json::from_str(vork_scene::STARTER_SCENE).unwrap()
}

#[test]
fn program_bindings_refusal_names_the_replacement() {
    let mut scene = starter();
    scene["programs"] = json!({"wind": {"file": "wind.slang", "bindings": {"base": "positions"}}});
    let output = check(&scene);
    let error = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success(), "{error}");
    assert_eq!(error.lines().count(), 1, "{error}");
    assert!(error.contains("program wind: program.bindings was removed"), "{error}");
    assert!(error.contains(r#"use material.inputs.NAME = {"buffer": "..."}"#), "{error}");
    assert!(error.contains("vork help upgrade --all"), "{error}");
}

fn failure(scene: &Value, code: i32, text: &str) {
    let output = check(scene);
    let error = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(code), "{error}");
    assert!(error.contains(text), "expected {text:?}: {error}");
}

#[test]
fn incomplete_installed_final_recipe_is_refused_before_rendering() {
    let dir = tempfile::tempdir().unwrap();
    let source = support::binary();
    let bin = dir.path().join(std::path::Path::new(&source).file_name().unwrap());
    if std::fs::hard_link(&source, &bin).is_err() {
        std::fs::copy(&source, &bin).unwrap();
    }
    let installed = dir.path().join("libraries/std/profiles/final.json");
    std::fs::create_dir_all(installed.parent().unwrap()).unwrap();
    let scene = dir.path().join("scene.json");
    std::fs::write(&scene, vork_scene::STARTER_SCENE).unwrap();
    let custom = dir.path().join("custom.json");
    std::fs::write(&custom, r#"{"version":1,"base":"std/final","settings":{"samples":128}}"#).unwrap();
    let recipe: Value = serde_json::from_str(vork_scene::libraries::profile("std/final").unwrap()).unwrap();
    for (section, key, diagnostic) in [
        (Some("settings"), "samples", "settings.samples"),
        (None, "raster", "raster recipe"),
    ] {
        let mut broken = recipe.clone();
        let field_map = match section {
            Some(section) => broken[section].as_object_mut().unwrap(),
            None => broken.as_object_mut().unwrap(),
        };
        field_map.remove(key).unwrap();
        std::fs::write(&installed, broken.to_string()).unwrap();
        for profile in ["std/final", custom.to_str().unwrap()] {
            for command in ["check", "render"] {
                let mut child = Command::new(&bin);
                child.arg(command).arg(&scene).args(["--profile", profile, "--set", "samples=8"]);
                if command == "render" {
                    child.arg("--out").arg(dir.path().join("frame.png"));
                }
                let output = child.output().unwrap();
                let error = String::from_utf8_lossy(&output.stderr);
                assert_eq!(output.status.code(), Some(2), "{command} {profile}: {error}");
                assert!(error.contains("final.json") && error.contains(diagnostic), "{error}");
                assert!(!error.contains("panicked"), "{error}");
            }
        }
    }
}

#[test]
fn removed_node_clock_pitch_names_the_edit() {
    let scene = json!({"version":2, "nodes":[{"type":"camera","name":"cam","time":{"pitch":"follow"}}]});
    failure(&scene, 3, "remove time.pitch; audio pitch follows clock speed; see vork help upgrade");
}

#[test]
fn check_uses_scene_delivery_rate_unless_overridden() {
    let scene = json!({"version":2, "nodes":[{"type":"camera"}],
        "render":{"resolution":[64,48], "fps":30, "duration":150_000_000}});
    // This shot exceeds the output frame index at 30 fps and fits at 24.
    let output = check_with(&scene, "std/previs");
    assert_eq!(output.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&output.stderr).contains("output frame count exceeds u32"));
    let output = check_with_settings(&scene, "std/previs", &["--set", "fps=24"]);
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
}

#[test]
fn authored_programs_can_use_retired_dotted_names() {
    for name in ["std.particles", "post.white_balance"] {
        let scene = json!({"version":2,"nodes":[{"type":"camera"}],
            "programs":{name:{"source":"import vork; struct Inputs {}; import std.view; ViewResult view(ViewContext c, Inputs i) { return finish_view(float3(1, 0, 0),c,1.); }"}},
            "composition":{"space":"3d","view":{"program":name}},"render":{}});
        let output = check(&scene);
        assert!(output.status.success(), "{name}: {}", String::from_utf8_lossy(&output.stderr));
    }
}

#[test]
fn retired_modules_refuse_in_one_line() {
    for (module, replacement) in [("post/white_balance", "std.white_balance"), ("std/particles", "fluid.particles")] {
        for imported in [false, true] {
            let mut scene = starter();
            let program = if imported {
                json!({"source": format!("import {}; struct Inputs {{}}; import std.view; ViewResult view(ViewContext c, Inputs i) {{return finish_view(float3(0.25),c,1.);}}", module.replace('/', "."))})
            } else { json!(module) };
            scene["composition"] = json!({"space":"3d","view":{"program":program}});
            let output = check(&scene);
            let error = String::from_utf8_lossy(&output.stderr);
            assert_eq!(output.status.code(), Some(3), "{error}");
            assert_eq!(error.lines().count(), 1, "{error}");
            assert!(error.contains(replacement) && error.contains("vork help upgrade"), "{error}");
        }
    }
}

#[test]
fn renamed_math_member_refuses_in_one_line() {
    let mut scene = starter();
    scene["nodes"][0]["materials"] = json!([{"program": {"source":
        "import blender.nodes; struct Inputs {}; Closure surface(ShadingContext c, Inputs i) { return unlit(float3(Math(MathOperation.FRACTION, 1.25, 0., 0., false))); }"
    }}]);
    let output = check(&scene);
    let error = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(3), "{error}");
    assert_eq!(error.lines().count(), 1, "{error}");
    assert!(error.contains("FRACTION"), "{error}");
    assert!(error.split(|c: char| !c.is_ascii_alphanumeric()).any(|token| token == "FRACT"), "{error}");
}

#[test]
fn check_expands_and_installs_without_a_gpu() {
    let mut scene = starter();
    for name in ["box", "sphere", "grid", "cylinder", "cone", "torus", "capsule", "revolve"] {
        let geometry = if name == "revolve" {
            json!({"std":name,"profile":[[0,0],[1,0],[1,1],[0,1]]})
        } else { json!({"std":name}) };
        scene["nodes"].as_array_mut().unwrap().push(json!({"type":"mesh","geometry":geometry}));
    }
    let output = check(&scene);
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "Scene checked successfully");
}

#[test]
fn check_accepts_the_curve_basis_upgrade() {
    let mut scene = json!({
        "version": 2,
        "buffers": {
            "keys": {"type": "vec3", "data": [[0, 0, 0], [1, 1, 0], [2, 0, 0]]},
            "diameters": {"type": "f32", "data": [0.1, 0.1, 0.1]},
            "counts": {"type": "u32", "data": [3]}
        },
        "geometry": {"strand": {
            "topology": "curves", "attributes": {"POSITION": "keys"},
            "widths": "diameters", "curve_vertex_counts": "counts"
        }},
        "nodes": [{"type": "camera"}, {"type": "mesh", "geometry": "strand"}]
    });
    for basis in [None, Some("linear"), Some("centripetal")] {
        if let Some(basis) = basis {
            scene["geometry"]["strand"]["basis"] = json!(basis);
        }
        let output = check(&scene);
        assert!(output.status.success(), "{basis:?}: {}", String::from_utf8_lossy(&output.stderr));
    }
    scene["geometry"]["strand"]["basis"] = json!("catmull_rom");
    failure(&scene, 3, "curve basis catmull_rom was renamed to centripetal; see vork help upgrade");
    scene["geometry"]["strand"]["basis"] = json!("bezier");
    failure(&scene, 3, "unknown value \"bezier\"");
    scene["geometry"]["strand"] = json!({"attributes": {"POSITION": "keys"}, "basis": "linear"});
    failure(&scene, 3, "basis requires curves topology");
}

#[test]
fn check_rejects_schema_program_assets_and_timeline() {
    let mut scene = starter();
    scene["render"]["typo"] = json!(true);
    failure(&scene, 3, "typo");
    let mut scene = starter();
    scene["composition"] = json!({"space":"3d","view":{"program":"std/missing"}});
    failure(&scene, 3, "std/missing");
    let mut scene = starter();
    scene["render"]["duration"] = json!(-1);
    failure(&scene, 3, "render requires positive dimensions/time");
    let mut scene = starter();
    scene["nodes"].as_array_mut().unwrap().push(json!({"type":"asset","file":"missing-check-asset.glb"}));
    failure(&scene, 5, "missing-check-asset.glb");
}

#[test]
fn height_fog_retired_inputs_name_the_replacement() {
    let mut scene = starter();
    scene["materials"]["mist"] = json!({"program":"std/height_fog"});
    scene["nodes"].as_array_mut().unwrap().push(json!({"type":"light","shape":"environment","medium":"mist"}));
    for (old, new) in [("absorption","absorption_color"), ("scattering","color"),
                       ("absorption2","absorption_color2"), ("scattering2","color2")] {
        scene["materials"]["mist"]["inputs"] = json!({(old): [0.1,0.2,0.3]});
        failure(&scene, 3, &format!("height fog input {old} was renamed to {new}; see vork help upgrade"));
        scene["materials"]["mist"]["inputs"] = json!({(new): [0.1,0.2,0.3]});
        let output = check(&scene);
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    }
}

#[test]
fn check_uses_fog_feature_admission() {
    let mut scene = starter();
    scene["materials"] = json!({"fog":{"program":{"source":"import vork; struct Inputs {}; MediumCoefficients medium(MediumContext ctx, Inputs inputs) { MediumCoefficients m = {}; m.scattering = float3(0.02); return m; }"}}});
    scene["nodes"].as_array_mut().unwrap().push(json!({"type":"light", "shape":"environment", "medium":"fog"}));
    // Implicit geometry is admitted without opening a GPU or compiling native shaders.
    scene["buffers"]["grid"] = json!({"type":"f32", "dims":[2,2,2], "data":[-1,-1,-1,-1,1,1,1,1]});
    scene["geometry"] = json!({"field":{"topology":"implicit", "attributes":{"density":"grid"}}});
    let output = check(&scene);
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    scene["materials"]["custom"] = json!({"program":{"source":"import vork; struct Inputs {}; Closure surface(ShadingContext c, Inputs i) { Closure s = {}; s.geometry_opacity=1; s.base_weight=1; s.base_color=float3(.65,.12,.04); return s; }"}});
    scene["nodes"].as_array_mut().unwrap().push(json!({"type":"mesh", "geometry":"field", "translation":[0,1,1.3], "materials":["custom"]}));
    let output = check(&scene);
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
}

#[test]
fn file_base_and_optional_shader_compilation_share_render_installation() {
    let dir = std::env::temp_dir().join(format!("vork-check-files-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("display.slang"), "import vork; struct Inputs {}; import std.view; ViewResult view(ViewContext ctx, Inputs inputs) { return finish_view(ctx.color,ctx,1.); }").unwrap();
    let mut scene = starter();
    scene["composition"] = json!({"space":"3d","view":{"program":{"file":"display.slang"}}});
    std::fs::write(dir.join("scene.json"), scene.to_string()).unwrap();
    for shaders in [false, true] {
        let mut command = Command::new(env!("CARGO_BIN_EXE_vork"));
        command.arg("check").arg(dir.join("scene.json"))
            .env("VORK_CACHE_DIR", dir.join("cache"))
            .env("VORK_GPU", "not-a-device");
        if shaders { command.arg("--shaders"); }
        let output = command.output().unwrap();
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
        for file in std::fs::read_dir(dir.join("cache")).unwrap() {
            let name = file.unwrap().file_name().to_string_lossy().into_owned();
            assert!(!name.contains("pipeline-keys") && !name.contains("shader-warm"), "check wrote driver cache ledger {name}");
            if !shaders { assert!(!name.contains("slang-variant"), "default check generated native shader {name}"); }
        }
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn environment_fragment_survives_a_scene_bundle_move() {
    let dir = std::env::temp_dir().join(format!("vork-check-environment-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("bundle/scene")).unwrap();
    std::fs::create_dir_all(dir.join("bundle/art")).unwrap();
    let mut hdr = b"#?RADIANCE\nFORMAT=32-bit_rle_rgbe\n\n-Y 2 +X 4\n".to_vec();
    hdr.extend([128, 128, 128, 129].repeat(8));
    std::fs::write(dir.join("bundle/art/sky.hdr"), &hdr).unwrap();
    for frame in 0..2 {
        std::fs::write(dir.join(format!("bundle/art/sky.{frame:02}.hdr")), &hdr).unwrap();
    }

    #[cfg(unix)]
    let (working_dir, assets) = {
        std::os::unix::fs::symlink("bundle", dir.join("working")).unwrap();
        std::os::unix::fs::symlink("art", dir.join("bundle/env")).unwrap();
        (dir.join("working"), "env")
    };
    #[cfg(not(unix))]
    let (working_dir, assets) = (dir.join("bundle"), "art");

    let prepare = |options: Value| {
        Command::new(env!("CARGO_BIN_EXE_vork"))
            .current_dir(&working_dir)
            .env("VORK_CACHE_DIR", dir.join("cache"))
            .args(["std", "environment", &options.to_string()])
            .output()
            .unwrap()
    };
    let input = format!("{assets}/sky.hdr");
    let output_path = format!("{assets}/weight.exr");
    let mut options = json!({"file":input, "output":output_path});
    let output = prepare(json!({"file":input, "output":output_path, "scene_dir":"missing"}));
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("scene_dir"));
    assert!(!working_dir.join(&output_path).exists());

    let write_scene = |output: Output, path: &str, source: &std::path::Path, weight: &std::path::Path| {
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
        let mut scene: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(scene["images"]["environment_image"]["file"], json!(source));
        assert_eq!(scene["images"]["environment_lighting_weight"]["file"], json!(weight));
        scene["version"] = json!(2);
        scene["nodes"].as_array_mut().unwrap().push(json!({"type":"camera"}));
        std::fs::write(working_dir.join(path), scene.to_string()).unwrap();
    };
    let output = prepare(options.clone());
    use std::path::Path;
    write_scene(output, "default.json", &Path::new(assets).join("sky.hdr"), &Path::new(assets).join("weight.exr"));

    let output = prepare(json!({"file":format!("{assets}/sky.%02d.hdr"), "output":format!("{assets}/animated.exr")}));
    write_scene(output, "animated.json", &Path::new(assets).join("animated.source.%06d.exr"), &Path::new(assets).join("animated.%06d.exr"));

    options["scene_dir"] = json!("scene");
    options["output"] = json!("scene/weight.exr");
    let source = Path::new("..").join("art").join("sky.hdr");
    write_scene(prepare(options), "scene/explicit.json", &source, Path::new("weight.exr"));
    std::fs::rename(dir.join("bundle"), dir.join("moved")).unwrap();

    for path in ["default.json", "animated.json", "scene/explicit.json"] {
        let output = Command::new(env!("CARGO_BIN_EXE_vork"))
            .arg("check")
            .arg(dir.join("moved").join(path))
            .env("VORK_CACHE_DIR", dir.join("cache"))
            .env("VORK_GPU", "not-a-device")
            .output()
            .unwrap();
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn water_example_checks_without_a_gpu() {
    let output = Command::new(env!("CARGO_BIN_EXE_vork"))
        .arg("check")
        .arg(concat!(env!("CARGO_MANIFEST_DIR"), "/../../examples/water/scene.json"))
        .env("VORK_GPU", "not-a-device")
        .env("VK_ICD_FILENAMES", "/missing/check-must-not-open-vulkan.json")
        .output().unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "Scene checked successfully");
}

#[test]
fn missing_fonts_are_reported_together() {
    let scene = json!({"version":2,"nodes":[{"type":"camera"}],"geometry":{
        "one":{"std":"text","body":"first","font":"missing-first.ttf"},
        "two":{"std":"text","body":"second","font":"missing-second.otf"}}});
    let output = check(&scene);
    let error = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success());
    for name in ["missing-first.ttf", "missing-second.otf", "restore the font file or correct its path"] {assert!(error.contains(name), "{error}");}
    assert_eq!(error.lines().count(), 1, "{error}");
    assert_eq!(error.matches("read font").count(), 2, "{error}");
}

#[test]
fn gaussian_default_material_names_do_not_depend_on_asset_paths() {
    let dir=std::env::temp_dir().join(format!("vork-check-splats-{}",std::process::id()));
    std::fs::create_dir_all(dir.join("captures with spaces")).unwrap();
    let mut ply=String::from("ply\nformat ascii 1.0\nelement vertex 1\n");
    for name in ["x","y","z","scale_0","scale_1","scale_2","opacity","rot_0","rot_1","rot_2","rot_3","f_dc_0","f_dc_1","f_dc_2"] {
        ply.push_str(&format!("property float {name}\n"));
    }
    ply.push_str("end_header\n0 0 0 0 0 -2 0 1 0 0 0 0.1 0.2 0.3\n");
    let relative="captures with spaces/point.ply";
    std::fs::write(dir.join(relative),ply).unwrap();
    let scene=json!({"version":2,"materials":{"Gaussian radiance":{},"Gaussian radiance_":{}},
        "nodes":[{"type":"asset","name":"relative","file":relative},
            {"type":"asset","name":"absolute","file":dir.join(relative)},
            {"type":"camera","translation":[0,0,3]}],"render":{"resolution":[8,8]}});
    std::fs::write(dir.join("scene.json"),scene.to_string()).unwrap();
    let output=Command::new(env!("CARGO_BIN_EXE_vork")).arg("check").arg(dir.join("scene.json")).args(["--profile","std/path"])
        .env("VORK_GPU","not-a-device").env("VK_ICD_FILENAMES","/missing/check-must-not-open-vulkan.json")
        .output().unwrap();
    assert!(output.status.success(),"{}",String::from_utf8_lossy(&output.stderr));
    // Splats need path transport: the default raster profile uses proxies, naming both assets.
    let output=Command::new(env!("CARGO_BIN_EXE_vork")).arg("check").arg(dir.join("scene.json"))
        .env("VORK_GPU","not-a-device").env("VK_ICD_FILENAMES","/missing/check-must-not-open-vulkan.json")
        .output().unwrap();
    let error=String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{error}");
    for name in ["absolute", "relative"] {
        assert_eq!(error.matches(&format!("Gaussian splats on `{name}`")).count(), 1, "{error}");
    }
    // Geometry-dependent closures must refuse before a shader can read a
    // triangle boundary that point geometry does not have.
    for (inputs,message) in [
        (json!({"transmission_weight":1}),"no closed dielectric boundary"),
        (json!({"subsurface_weight":1}),"no solid interior for subsurface scattering"),
    ] {
        let mut replacement=scene.clone();
        replacement["materials"]=json!({"surface":{"inputs":inputs}});
        for node in replacement["nodes"].as_array_mut().unwrap().iter_mut().take(2) {
            node["materials"]=json!({"*":"surface"});
        }
        std::fs::write(dir.join("refused.json"),replacement.to_string()).unwrap();
        let output=Command::new(env!("CARGO_BIN_EXE_vork")).arg("check").arg(dir.join("refused.json")).args(["--profile","std/path"])
            .env("VORK_GPU","not-a-device").env("VK_ICD_FILENAMES","/missing/check-must-not-open-vulkan.json")
            .output().unwrap();
        let error=String::from_utf8_lossy(&output.stderr);
        assert!(!output.status.success() && error.contains(message),"{error}");
        assert_eq!(error.lines().filter(|line|line.starts_with("Error:")).count(),1,"one refusal line");
    }
    // Program trace reports triangle boundaries only, so a scene with splats
    // refuses it instead of tracing straight through the points.
    std::fs::write(dir.join("probe.slang"),"import vork;\npublic struct Inputs {};\npublic Closure surface(ShadingContext ctx,Inputs i) {\n    let h=trace(ctx.POSITION,float3(0.,1.,0.),0.001,10.);\n    Closure c;c.base_color=h.hit ? float3(0.) : float3(1.);return c;\n}\n").unwrap();
    let mut traced=scene.clone();
    traced["programs"]=json!({"probe":{"file":"probe.slang"}});
    traced["materials"]=json!({"probe":{"program":"probe"}});
    traced["nodes"].as_array_mut().unwrap().push(json!({"type":"mesh","geometry":{"std":"sphere","radius":0.5},"materials":["probe"]}));
    std::fs::write(dir.join("traced.json"),traced.to_string()).unwrap();
    let output=Command::new(env!("CARGO_BIN_EXE_vork")).arg("check").arg(dir.join("traced.json")).args(["--profile","std/path"])
        .env("VORK_GPU","not-a-device").env("VK_ICD_FILENAMES","/missing/check-must-not-open-vulkan.json")
        .output().unwrap();
    let error=String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success() && error.contains("trace does not support Gaussian splats"),"{error}");
    assert_eq!(error.lines().filter(|line|line.starts_with("Error:")).count(),1,"one refusal line");
    // The same program on the mesh alone remains valid.
    traced["nodes"].as_array_mut().unwrap().drain(0..2);
    std::fs::write(dir.join("traced-mesh.json"),traced.to_string()).unwrap();
    let output=Command::new(env!("CARGO_BIN_EXE_vork")).arg("check").arg(dir.join("traced-mesh.json")).args(["--profile","std/path"])
        .env("VORK_GPU","not-a-device").env("VK_ICD_FILENAMES","/missing/check-must-not-open-vulkan.json")
        .output().unwrap();
    assert!(output.status.success(),"{}",String::from_utf8_lossy(&output.stderr));
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn image_stroke_agrees_with_its_schema() {
    let image = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../vork-render/tests/fixtures/shape-labels.png");
    let output = check(&json!({
        "version": 2, "composition": {"space": "2d"},
        "images": {"picture": {"file": image}},
        "nodes": [{"type": "path", "d": "M8 8H56V56H8Z", "stroke": {"image": "picture"}}],
        "render": {"resolution": [64, 64]}
    }));
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
}

/// Each profile reports the affected feature and object when it simplifies or refuses it.
#[test]
fn raster_reports_each_simplification_with_its_object() {
    let hair = |mut scene: Value| {
        scene["buffers"]["strand"] = json!({"type":"vec3","data":[[0,0,0],[0,0.5,0],[0,1,0],[0,1.5,0]]});
        scene["buffers"]["widths"] = json!({"type":"f32","data":[0.02,0.02,0.01,0.01]});
        scene["buffers"]["counts"] = json!({"type":"u32","data":[4]});
        scene["geometry"]["strands"] = json!({"topology":"curves","attributes":{"POSITION":"strand"},"widths":"widths","curve_vertex_counts":"counts"});
        scene["nodes"].as_array_mut().unwrap().push(json!({"type":"node","name":"Hero","children":[
            {"type":"mesh","name":"Scalp","geometry":"strands","materials":[{"program":"std/hair"}]}]}));
        scene
    };
    let fog = |mut scene: Value| {
        scene["materials"]["mist"] = json!({"program":{"source":"import vork; struct Inputs {}; MediumCoefficients medium(MediumContext ctx, Inputs inputs) { MediumCoefficients m = {}; m.scattering = float3(0.02); return m; }"}});
        scene["nodes"].as_array_mut().unwrap().push(json!({"type":"light","name":"Mist","shape":"environment","medium":"mist"}));
        scene
    };
    // An unnamed object is named by what it is.
    let world_fog = |scene: Value| {
        let mut scene = fog(scene);
        scene["nodes"].as_array_mut().unwrap().last_mut().unwrap().as_object_mut().unwrap().remove("name");
        scene
    };
    let catcher = |mut scene: Value| {
        scene["nodes"].as_array_mut().unwrap().push(json!({"type":"mesh","name":"Floor","geometry":{"std":"grid"},"is_shadow_catcher":true}));
        scene
    };
    let curved = |mut scene: Value| {
        scene["programs"]["bend"] = json!({"source":"import vork; struct Inputs {}; PropagationStep propagation(PropagationContext c, Inputs i) { PropagationStep s; s.direction=c.direction; s.distance=0.125; return s; }"});
        scene["propagation"] = json!({"program":"bend","bounds":[[-20,-20,-20],[20,20,20]]});
        scene
    };
    let fisheye = |mut scene: Value| {
        scene["programs"]["fisheye"] = json!({"source":"import vork; struct Inputs {}; CameraRay camera(CameraContext c, Inputs i) { CameraRay r; r.origin=c.origin; float2 p=c.uv*2.-1.; r.direction=normalize(c.forward+p.x*c.right+p.y*c.up+0.3*dot(p,p)*c.forward); return r; }"});
        let camera = scene["nodes"].as_array_mut().unwrap().iter_mut().find(|node| node["type"] == "camera").unwrap();
        camera["name"] = "Fisheye".into();
        camera["material"] = json!({"program":"fisheye"});
        scene["render"]["camera"] = "Fisheye".into();
        scene
    };
    let cases: [(&str, &dyn Fn(Value) -> Value, &str, &str, &str); 6] = [
        ("hair", &hair, "`Hero/Scalp`", "physical hair", "drawn as lit curves"),
        ("fog", &fog, "`Mist`", "participating media", "omitted"),
        ("unnamed world fog", &world_fog, "the World medium `mist`", "participating media", "omitted"),
        ("catcher", &catcher, "`Floor`", "shadow catchers", "drawn as ordinary geometry"),
        ("curved propagation", &curved, "program `bend`", "curved propagation", "drawn with straight rays"),
        ("uncalibrated camera", &fisheye, "`Fisheye`", "camera without a projective calibration", "drawn with a standard perspective lens"),
    ];
    for (name, build, object, feature, fallback) in cases {
        let scene = build(starter());
        for profile in ["std/previs", "std/draft", "std/final"] {
            let output = check_with(&scene, profile);
            let diagnostic = String::from_utf8_lossy(&output.stderr);
            assert!(output.status.success(), "{name} {profile}: {diagnostic}");
            let warnings: Vec<_> = diagnostic.lines().filter(|line| line.contains("raster:") && line.contains(object)).collect();
            assert_eq!(warnings.len(), 1, "{diagnostic}");
            assert!(warnings[0].contains(&format!("raster: {feature} on {object}")) && warnings[0].ends_with(fallback), "{diagnostic}");
        }
        let output = check(&scene);
        assert!(output.status.success(), "{name} std/path: {}", String::from_utf8_lossy(&output.stderr));
    }
    // Every feature is named at once, so one edit or one profile change settles the scene.
    let output = check_with(&catcher(hair(starter())), "std/final");
    let error = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{error}");
    assert!(error.contains("physical hair on `Hero/Scalp`") && error.contains("shadow catchers on `Floor`"), "{error}");
}

#[test]
fn unnamed_inline_world_medium_reports_omission() {
    let mut scene = starter();
    scene["nodes"].as_array_mut().unwrap().push(json!({
        "type":"light","shape":"environment","medium":{"program":{
            "source":include_str!("../../vork-scene/tests/fixtures/medium.slang")
        }}
    }));
    let output = check_with(&scene, "std/final");
    let error = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{error}");
    for expected in ["participating media", ".medium", "omitted"] {
        assert!(error.contains(expected), "{error}");
    }
    assert!(!error.contains('~'), "{error}");
}

fn obstruction_scene() -> Value {
    json!({"version":2,"render":{"resolution":[16,16],"duration":1,"background":[0,0,0]},
        "nodes":[{"name":"view","children":[{"type":"camera","name":"cam"}]},
            {"type":"mesh","name":"shell","geometry":{"std":"box","size":[4,4,4]}}]})
}

fn assert_obstruction(output: Output, expected: bool) {
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{stderr}");
    assert_eq!(
        stderr.contains("inside solid mesh \"shell\""),
        expected,
        "{stderr}"
    );
}

#[test]
fn camera_obstruction_only_reports_shells_present_in_the_main_view() {
    let scene = obstruction_scene();
    assert_obstruction(check_with(&scene, "std/final"), true);
    let mut excluded = scene.clone();
    excluded["render"]["root"] = json!("view");
    let excluded_result = check_with(&excluded, "std/final");
    let mut absent = scene;
    absent["nodes"][1]["active"] = json!([0.5, 1]);
    let absent_result = check_with(&absent, "std/final");
    for output in [&excluded_result, &absent_result] {
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
    assert_eq!(
        [excluded_result, absent_result].map(|output| {
            String::from_utf8_lossy(&output.stderr).contains("inside solid mesh")
        }),
        [false, false],
        "excluded and time-inactive shells"
    );
}

#[test]
fn camera_obstruction_reports_authored_and_imported_stock_cameras() {
    let mut scene = obstruction_scene();
    assert_obstruction(check_with(&scene, "std/final"), true);
    let dir = tempfile::tempdir().unwrap();
    let camera = json!({"asset":{"version":"2.0"},"scenes":[{"nodes":[0]}],
        "nodes":[{"camera":0,"name":"cam"}],
        "cameras":[{"type":"perspective","perspective":{"yfov":0.6,"znear":0.01,"zfar":100}}]});
    std::fs::write(dir.path().join("camera.gltf"), camera.to_string()).unwrap();
    scene["nodes"][0] = json!({"type":"asset","name":"rig","file":"camera.gltf"});
    scene["render"]["camera"] = json!("rig/cam");
    let path = dir.path().join("scene.json");
    std::fs::write(&path, scene.to_string()).unwrap();
    assert_obstruction(
        Command::new(support::binary())
            .arg("check")
            .arg(path)
            .args(["--profile", "std/final"])
            .env("VORK_GPU", "not-a-device")
            .env(
                "VK_ICD_FILENAMES",
                "/missing/check-must-not-open-vulkan.json",
            )
            .output()
            .unwrap(),
        true,
    );
}

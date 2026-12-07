mod support;

#[test]
#[ignore = "requires a supported GPU, pinned Slang and Pillow"]
fn material_bindings_on_shared_imported_meshes() {
    run_case(&[]);
}

#[test]
#[ignore = "requires a supported GPU, pinned Slang and Pillow"]
fn session_rebind_ignores_matching_node_name() {
    run_case(&["name-collision"]);
}

fn run_case(args: &[&str]) {
    let script = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/asset_node_materials.py");
    assert!(std::process::Command::new("python3")
        .arg(script)
        .args(args)
        .env("VORK_BIN", support::binary())
        .status()
        .expect("run shared mesh material comparison")
        .success());
}

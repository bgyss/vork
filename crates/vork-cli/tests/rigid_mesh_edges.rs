mod support;

#[test]
#[ignore = "requires a supported GPU and pinned Slang"]
fn sphere_rolls_across_triangle_mesh_seams_without_losing_energy() {
    let test = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/rigid_mesh_edges.py");
    assert!(std::process::Command::new("python3")
        .arg(test)
        .env("VORK_BIN", support::binary())
        .status()
        .expect("run mesh edge check")
        .success());
}

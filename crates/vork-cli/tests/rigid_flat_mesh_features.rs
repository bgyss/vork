mod support;

#[test]
#[ignore = "requires a supported GPU and pinned Slang"]
fn sphere_rolls_over_flat_mesh_seams_and_vertices_without_a_sideways_kick() {
    let test = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/rigid_flat_mesh_features.py");
    assert!(std::process::Command::new("python3")
        .arg(test)
        .env("VORK_BIN", support::binary())
        .status()
        .expect("run flat mesh feature check")
        .success());
}

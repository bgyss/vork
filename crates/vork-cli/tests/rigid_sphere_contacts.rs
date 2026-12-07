mod support;

#[test]
#[ignore = "requires a supported GPU and pinned Slang"]
fn sphere_contacts_count_once_and_bound_edge_rebound() {
    let test = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/rigid_sphere_contacts.py");
    assert!(std::process::Command::new("python3")
        .arg(test)
        .env("VORK_BIN", support::binary())
        .status()
        .expect("run sphere contact check")
        .success());
}

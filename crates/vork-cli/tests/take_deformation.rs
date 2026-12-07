mod support;

#[test]
#[ignore = "requires a supported GPU and pinned Slang"]
fn publication_refuses_deformed_columns_missing_from_compute() {
    let test = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/take_deformation.py");
    assert!(std::process::Command::new("python3")
        .arg(test)
        .env("VORK_BIN", support::binary())
        .status()
        .expect("run take deformation check")
        .success());
}

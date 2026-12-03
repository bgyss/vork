mod support;

#[test]
#[ignore = "requires a supported GPU, pinned Slang and FFmpeg"]
fn solver_intermediate_drives_surface_at_each_shutter_time() {
    let test = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/solver_surface_shutter.py");
    assert!(std::process::Command::new("python3")
        .arg(test)
        .env("VORK_BIN", support::binary())
        .status()
        .expect("run solver shutter radiance check")
        .success());
}

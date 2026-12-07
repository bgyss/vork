mod support;

#[test]
#[ignore = "requires a supported GPU and pinned Slang"]
fn resting_stacks_sleep_and_friction_follows_coulomb() {
    let test = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/rigid_resting_contact.py");
    assert!(std::process::Command::new("python3")
        .arg(test)
        .env("VORK_BIN", support::binary())
        .status()
        .expect("run resting contact check")
        .success());
}

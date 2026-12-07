mod support;

#[test]
#[ignore = "requires a supported GPU and pinned Slang"]
fn rigid_stages_agree_on_cached_pairs_after_row_moves() {
    use vork_scene::libraries::{RIGID_RECIPE, compute_program};

    // Supply the registered stage sources directly so the fixture can bind
    // synthetic snapshots without a rigid solver record replacing its buffers.
    let mut recipe: serde_json::Value = serde_json::from_str(RIGID_RECIPE).unwrap();
    for stage in ["convex_axes", "advance_limit", "prepare_contacts", "wake_changes"] {
        let source = compute_program(&format!("sim/rigid_{stage}")).unwrap();
        recipe["programs"][stage]["source"] = source.into();
    }
    let work = tempfile::tempdir().unwrap();
    let recipe_path = work.path().join("recipe.json");
    serde_json::to_writer(std::fs::File::create(&recipe_path).unwrap(), &recipe).unwrap();
    let test = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/rigid_cached_pairs.py");
    assert!(std::process::Command::new("python3")
        .arg(test)
        .arg(recipe_path)
        .env("VORK_BIN", support::binary())
        .status()
        .expect("run rigid cached-pair check")
        .success());
}

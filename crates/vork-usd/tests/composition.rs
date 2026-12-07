use std::{fs, path::Path};

#[test]
#[ignore = "requires the prebuilt USD component beside the test executable"]
fn captures_composition_and_preserves_physics_provenance() -> anyhow::Result<()> {
    // The source directory is deliberately empty. Both layers must come from
    // the captured bytes even after the corresponding authored files disappear.
    let root = tempfile::tempdir()?;
    let path = root.path().join("shot.usda");
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("../vork-render/native/usd/tests");
    let bytes = fs::read(fixture.join("composed.usda"))?;
    let stage = vork_usd::Scene::read(&path, &bytes, |dependency| {
        assert_eq!(dependency, root.path().join("reference.usda"));
        Ok(fs::read(fixture.join("reference.usda"))?)
    })?;
    let mut warnings = Vec::new();
    let intent =
        stage.physics(|path, field, _| warnings.push((path.to_string(), field.to_string())))?;
    let root = &intent.prims["/Asset"];
    let mass = &root.fields["physics:mass"];
    assert!(mass.authored);
    assert!((mass.value.as_f64().unwrap() - 2.).abs() < 1e-6);
    let fallback = &root.fields["omniphysics:mass"];
    assert!(!fallback.authored);
    assert!(fallback.value.as_f64().unwrap().abs() < 1e-6);
    assert_eq!(
        root.fields["physxDeformableBody:cookingSourceMesh"].value[0],
        "/Asset/Visual"
    );
    assert_eq!(root.physics_material.as_deref(), Some("/Asset/Soft"));
    assert_eq!(
        warnings
            .iter()
            .filter(|(p, f)| p == "/Asset" && f == "FuturePhysicsAPI")
            .count(),
        1
    );
    assert!(
        stage
            .layer_paths()
            .all(|p| p.starts_with(path.parent().unwrap()))
    );
    Ok(())
}

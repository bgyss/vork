#![cfg(target_os = "linux")]

use std::process::Command;

fn terrain_without_adapter(input: &str) -> serde_json::Value {
    let output = Command::new(env!("CARGO_BIN_EXE_vork"))
        .args(["geo", "terrain", input])
        .env("VK_DRIVER_FILES", "/dev/null")
        .env("VK_ICD_FILENAMES", "/dev/null")
        .env_remove("VK_ADD_DRIVER_FILES")
        .env_remove("VORK_GPU")
        .env("__EGL_VENDOR_LIBRARY_FILENAMES", "/dev/null")
        .env("LIBGL_DRIVERS_PATH", "/dev/null")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}

#[test]
fn wet_terrain_bakes_without_a_compute_adapter() {
    let terrain = terrain_without_adapter(
        r#"{"scene":{"version":2,"nodes":[]},"name":"slope","spacing":1,"height":[[0,8,16],[0,8,16],[0,8,16]],"erode":{"steps":3,"rain":0.2}}"#,
    );
    let flow = terrain["buffers"]["slope_mesh__FLOW"]["data"][4]
        .as_f64()
        .unwrap();
    assert!(flow > 0.1, "flow {flow}");
}

#[test]
fn dry_terrain_weathers_without_a_compute_adapter() {
    let terrain = terrain_without_adapter(
        r#"{"scene":{"version":2,"nodes":[]},"name":"slope","spacing":1,"height":[[0,80,160],[0,80,160],[0,80,160]],"erode":{"steps":1,"rain":0}}"#,
    );
    let wear = terrain["buffers"]["slope_mesh__WEAR"]["data"][4]
        .as_f64()
        .unwrap();
    let talus = terrain["buffers"]["slope_mesh__TALUS"]["data"][3]
        .as_f64()
        .unwrap();
    assert!(wear > 1. && talus > 1., "wear {wear}, talus {talus}");
}

#[test]
fn wet_terrain_surfaces_renderer_configuration_errors() {
    let output = Command::new(env!("CARGO_BIN_EXE_vork"))
        .args([
            "geo",
            "terrain",
            r#"{"scene":{"version":2,"nodes":[]},"name":"wet","spacing":1,"height":[[1,0],[1,0]],"erode":{"steps":2,"rain":0.2}}"#,
        ])
        .env("WGPU_BACKEND", "invalid")
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        !output.status.success() && stderr.contains("unsupported WGPU_BACKEND"),
        "{stderr}"
    );
}

#[test]
fn check_keeps_wet_terrain_on_the_host() {
    let work = tempfile::tempdir().unwrap();
    let scene = work.path().join("scene.json");
    std::fs::write(
        &scene,
        r#"{
        "version": 2, "render": {"resolution": [32, 32], "camera": "cam"},
        "geometry": {"ground": {
            "geo": "terrain", "spacing": 1, "height": [[0, 1], [1, 2]],
            "erode": {"steps": 2, "rain": 0.2}
        }},
        "nodes": [
            {"type": "mesh", "name": "terrain", "geometry": "ground"},
            {"type": "camera", "name": "cam", "translation": [0, 2, 5]}
        ]
    }"#,
    )
    .unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_vork"))
        .arg("check")
        .arg(scene)
        .env("VORK_CACHE_DIR", work.path().join("cache"))
        .env("WGPU_BACKEND", "invalid")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

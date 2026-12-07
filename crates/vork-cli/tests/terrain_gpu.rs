use serde_json::{Value, json};
use std::{path::Path, process::Command};

fn vork() -> Command {
    Command::new(env!("CARGO_BIN_EXE_vork"))
}

fn run(command: &mut Command) -> Vec<u8> {
    let output = command.output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    output.stdout
}

#[test]
#[ignore = "requires a render-capable GPU"]
fn thin_resistant_bed_at_cycle_seam() {
    let options = json!({
        "scene": {"version": 2, "nodes": []},
        "name": "seam", "spacing": 1,
        "height": [[56, 4, -48], [56, 4, -48], [56, 4, -48]],
        "erode": {"steps": 1, "rain": 1e-10},
        "strata": {"beds": [
            {"thickness": 1024, "erodibility": 1},
            {"thickness": 0.00001, "erodibility": 0.000001}
        ]}
    });
    let result: Value =
        serde_json::from_slice(&run(vork().args(["geo", "terrain", &options.to_string()])))
            .unwrap();
    let expected = 0.25 * (0.32 * (52. - 34_f64.to_radians().tan()) - 4.) * 1e-6;
    for field in ["WEAR", "HARD_WEAR"] {
        let actual = result["buffers"][format!("seam_mesh__{field}")]["data"][4]
            .as_f64()
            .unwrap();
        assert!(
            (actual - expected).abs() < 2e-7,
            "{field}: {actual} m, expected {expected} m"
        );
    }
}

fn fragment(cache: &Path) -> (String, Value) {
    let entries: Vec<_> = std::fs::read_dir(cache)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.to_string_lossy().ends_with(".std-geometry-v1.entry"))
        .collect();
    assert_eq!(entries.len(), 1, "{entries:?}");
    let path = &entries[0];
    (
        path.file_name().unwrap().to_string_lossy().into_owned(),
        serde_json::from_slice(&vork_render::disk_cache::read(path).unwrap()).unwrap(),
    )
}

#[test]
#[ignore = "requires a render-capable GPU"]
fn layered_expansion_uses_the_same_cache_entry_in_both_command_orders() {
    let work = tempfile::tempdir().unwrap();
    let scene = work.path().join("scene.json");
    let height: Vec<_> = (0..17)
        .map(|z| {
            (0..17)
                .map(|x| 24. * (0.7 * x as f64 + 0.13 * z as f64).sin() + 0.5 * z as f64)
                .collect::<Vec<_>>()
        })
        .collect();
    std::fs::write(&scene, json!({
        "version": 2, "render": {"resolution": [32,32], "camera": "cam"},
        "geometry": {"ground": {"geo": "terrain", "spacing": 1, "height": height,
            "erode": {"steps": 32, "rain": 0.41},
            "strata": {"beds": [{"thickness": 2.7, "erodibility": 0.14}, {"thickness": 4.9, "erodibility": 1.8}]} }},
        "nodes": [
            {"type": "mesh", "name": "terrain", "geometry": "ground"},
            {"type": "camera", "name": "cam", "translation": [8,45,8], "rotation": [-0.707106781,0,0,0.707106781]},
            {"type": "light", "name": "sun", "shape": "sun", "energy": 3}
        ]
    }).to_string()).unwrap();
    let mut results = Vec::new();
    for expand_first in [true, false] {
        let cache = work.path().join(if expand_first {
            "expand-first"
        } else {
            "render-first"
        });
        let expand = || {
            run(vork()
                .env("VORK_CACHE_DIR", &cache)
                .args(["std", "expand"])
                .arg(&scene));
        };
        let render = || {
            run(vork()
                .env("VORK_CACHE_DIR", &cache)
                .arg("render")
                .arg(&scene)
                // An identified render uses complete JSON expansion. Ordinary
                // picture loads pack the same terrain directly into words.
                .args([
                    "--profile",
                    "std/previs",
                    "--frame-start",
                    "0",
                    "--frame-end",
                    "0",
                    "--no-audio",
                    "--out",
                ])
                .arg(work.path().join("frame.mp4")));
        };
        if expand_first {
            expand();
        } else {
            render();
        }
        results.push(fragment(&cache));
        if expand_first {
            render();
        } else {
            expand();
        }
        assert_eq!(fragment(&cache).0, results.last().unwrap().0);
    }
    assert_eq!(results[0].0, results[1].0);
    for field in ["_WEAR", "_FLOW", "_HARD_WEAR", "_SOIL"] {
        let values = |index: usize| {
            results[index].1["buffers"][format!("shape_mesh_{field}")]["data"]
                .as_array()
                .unwrap()
        };
        assert_eq!(values(0).len(), values(1).len());
        for (i, (a, b)) in values(0).iter().zip(values(1)).enumerate() {
            let (a, b) = (a.as_f64().unwrap(), b.as_f64().unwrap());
            assert!((a - b).abs() < 1e-7, "{field} cell {i}: {a} vs {b}");
        }
    }
}

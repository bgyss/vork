use serde_json::{Value, json};
use std::{
    fmt::Write,
    fs,
    path::Path,
    process::{Command, Output},
};

mod support;

fn path(d: &str) -> Value {
    json!({"type":"path", "d":d, "fill":"#ff0000"})
}

fn separated_paths(separator: &str) -> Vec<Value> {
    let mut paths = vec![path("M0 0H4V4H0Z"); 70];
    paths[35] = path(separator);
    paths[35]["name"] = json!("separator");
    paths[35]["translation"] = json!([8, 0, 0]);
    for p in &mut paths[36..] {
        p["fill"] = json!("#00ff00");
        p["translation"] = json!([16, 0, 0]);
    }
    paths[0]["name"] = json!("first");
    paths[69]["name"] = json!("last");
    paths
}

fn write_scene(root: &Path, paths: Vec<Value>, width: usize) {
    let scene = json!({
        "version":2, "composition":{"space":"2d"},
        "render":{"resolution":[width,16], "background":"#000000"},
        "nodes":[{"name":"group", "children":paths}]
    });
    fs::write(root.join("scene.json"), serde_json::to_vec(&scene).unwrap()).unwrap();
}

fn vork(root: &Path, args: &[&str]) -> Output {
    Command::new(support::binary())
        .current_dir(root)
        .args(args)
        .output()
        .unwrap()
}

fn ask_bounds(root: &Path, names: &[&str]) -> Output {
    let queries: Vec<_> = names
        .iter()
        .map(|name| json!({"node":name, "read":"bounds"}))
        .collect();
    vork(
        root,
        &[
            "ask",
            "scene.json",
            &serde_json::to_string(&queries).unwrap(),
        ],
    )
}

fn render(root: &Path, output: &str) -> Output {
    vork(
        root,
        &["render", "scene.json", "--at", "0", "--out", output],
    )
}

fn assert_success(run: &Output) {
    assert!(
        run.status.success(),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
}

fn assert_dropped_fill(run: &Output) {
    let stderr = String::from_utf8_lossy(&run.stderr);
    assert!(!run.status.success(), "{stderr}");
    assert!(
        stderr
            .lines()
            .any(|line| line.starts_with("Error:") && line.contains("(path): fill dropped:")),
        "{stderr}"
    );
}

fn assert_pixels(root: &Path, image: &str, width: usize, samples: &[([usize; 2], [u8; 3])]) {
    let decoded = Command::new("ffmpeg")
        .current_dir(root)
        .args([
            "-v", "error", "-i", image, "-threads", "1", "-f", "rawvideo", "-pix_fmt", "rgba",
            "pipe:1",
        ])
        .output()
        .unwrap();
    assert_success(&decoded);
    assert_eq!(decoded.stdout.len(), width * 16 * 4);
    for &([x, y], expected) in samples {
        let start = (y * width + x) * 4;
        let actual = &decoded.stdout[start..start + 4];
        assert!(
            actual[3] >= 252
                && actual
                    .iter()
                    .zip(expected)
                    .all(|(&a, b)| a.abs_diff(b) <= 3),
            "pixel ({x}, {y}) was {actual:?}, expected {expected:?}"
        );
    }
}

#[test]
#[ignore = "renders canvas PNGs and decodes them with ffmpeg"]
fn packed_paths_keep_pixels_and_bounds_across_partitions() {
    let root = tempfile::tempdir().unwrap();
    let root = root.path();
    write_scene(root, separated_paths("M0 0L4 0"), 24);
    assert_success(&render(root, "degenerate.png"));
    assert_pixels(
        root,
        "degenerate.png",
        24,
        &[
            ([2, 2], [255, 0, 0]),
            ([10, 2], [0, 0, 0]),
            ([18, 2], [0, 255, 0]),
        ],
    );

    // Each distinct mesh has 168 rectangles. Their combined vertices exceed
    // the packing budget. Repeating the last mesh gives the suffix its own run.
    let mut common = String::new();
    for i in 0..167 {
        write!(common, "M{} 1h1v1h-1Z", 3 * i).unwrap();
    }
    let mut paths: Vec<_> = (600..=1640)
        .map(|x| path(&format!("{common}M{x} 2h1v1h-1Z")))
        .collect();
    paths[0]["name"] = json!("first");
    let suffix = paths.last_mut().unwrap();
    suffix["name"] = json!("suffix");
    suffix["fill"] = json!("#0000ff");
    suffix["translation"] = json!([0, 4, 0]);
    let mut repeat = suffix.clone();
    repeat.as_object_mut().unwrap().remove("name");
    paths.extend(std::iter::repeat_n(repeat, 31));
    let mut last = paths.last().unwrap().clone();
    last["name"] = json!("last");
    last["fill"] = json!("#00ff00");
    last["translation"] = json!([0, 8, 0]);
    paths.push(last);
    write_scene(root, paths, 1650);

    let bounds = ask_bounds(root, &["first", "suffix", "last", "group"]);
    assert_success(&bounds);
    let actual: [[[f64; 2]; 2]; 4] = serde_json::from_slice(&bounds.stdout).unwrap();
    let expected = [
        [[0., 1.], [601., 3.]],
        [[0., 5.], [1641., 7.]],
        [[0., 9.], [1641., 11.]],
        [[0., 1.], [1641., 11.]],
    ];
    for (coord, expected) in actual
        .into_iter()
        .flatten()
        .flatten()
        .zip(expected.into_iter().flatten().flatten())
    {
        assert!((coord - expected).abs() < 0.01, "{actual:?}");
    }

    assert_success(&render(root, "budget.png"));
    assert_pixels(
        root,
        "budget.png",
        1650,
        &[
            ([600, 2], [255, 0, 0]),
            ([1640, 6], [0, 0, 255]),
            ([1640, 10], [0, 255, 0]),
        ],
    );
}

#[test]
#[ignore = "checks refusal from the canvas render command on a supported GPU"]
fn packed_paths_report_rejected_fill_without_publishing_a_still() {
    let root = tempfile::tempdir().unwrap();
    let root = root.path();
    // Distinct edges cross inside a region smaller than the tessellator
    // can subdivide, so the fill reaches the production sweep-work limit.
    let mut rejected = String::from("M0 0");
    for i in 0..256 {
        let y = f64::from(i) / 16384.;
        let opposite = f64::from(255 - i) / 16384.;
        if i != 0 {
            write!(rejected, "L0 {y}").unwrap();
        }
        write!(rejected, "L0.125 {opposite}").unwrap();
    }
    rejected.push('Z');
    write_scene(root, separated_paths(&rejected), 24);

    assert_dropped_fill(&ask_bounds(root, &["first", "separator", "last", "group"]));
    assert_dropped_fill(&render(root, "still.png"));
    assert!(!root.join("still.png").exists());
    assert!(!root.join("still.png.meta.json").exists());
}

//! Compare the same straight, emissive edge under two exposure scrambles.
use serde_json::{Value, json};
use std::{fs, process::Command};

#[test]
#[ignore = "requires a ray-query GPU, pinned Slang and ffmpeg"]
fn animated_shutter_preserves_edge_stratification() {
    let dir = tempfile::tempdir().unwrap();
    // Vertical motion blurs the horizontal boundaries. The vertical edge
    // still covers half of each centre pixel throughout the shutter.
    fs::write(
        dir.path().join("edge.json"),
        include_str!("fixtures/path_profile_emissive_edge.json"),
    )
    .unwrap();
    let mut profile: Value = serde_json::from_str(include_str!("../../../libraries/std/profiles/path.json")).unwrap();
    profile["settings"]["samples"] = json!(64);
    profile["settings"]["denoise"] = json!(false);
    profile["path"]["adaptive"]["enabled"] = json!(false);

    let mut render = |animated: bool, time: &str| {
        profile["path"]["animated_seed"] = json!(animated);
        fs::write(dir.path().join("profile.json"), profile.to_string()).unwrap();
        let binary = std::env::var_os("VORK_BIN").unwrap_or_else(|| env!("CARGO_BIN_EXE_vork").into());
        let result = Command::new(binary).current_dir(dir.path())
            .args(["render", "edge.json", "--profile", "profile.json", "--at", time, "--out", "edge.%06d.exr"])
            .output().unwrap();
        assert!(result.status.success(), "{}", String::from_utf8_lossy(&result.stderr));
        let picture = fs::read_dir(dir.path()).unwrap().map(|entry| entry.unwrap().path())
            .find(|path| path.extension().is_some_and(|ext| ext == "exr")).unwrap();
        let result = Command::new("ffmpeg").current_dir(dir.path())
            .args(["-v","error","-i"]).arg(&picture)
            .args(["-frames:v","1","-pix_fmt","gbrpf32le","-f","rawvideo","-"])
            .output().unwrap();
        assert!(result.status.success(), "{}", String::from_utf8_lossy(&result.stderr));
        fs::remove_file(picture).unwrap();
        assert_eq!(result.stdout.len(), 97 * 97 * 12);
        result.stdout[..97 * 97 * 4].chunks_exact(4)
            .map(|v| f32::from_le_bytes(v.try_into().unwrap()) as f64).collect::<Vec<_>>()
    };
    let variance = |image: &[f64]| {
        let rows: Vec<_> = image.chunks_exact(97).skip(32).take(33).collect();
        let contrast = rows[0][64] - rows[0][32];
        assert!(contrast > 0.);
        let edge: Vec<_> = rows.iter().map(|row| (row[48] - row[32]) / contrast).collect();
        let mean = edge.iter().sum::<f64>() / edge.len() as f64;
        assert!((mean - 0.5).abs() < 0.05, "edge coverage {mean}");
        edge.iter().map(|v| (v - mean).powi(2)).sum::<f64>() / (edge.len() - 1) as f64
    };
    let fixed = render(false, "0.25");
    let animated = render(true, "0.25");
    // Allow one hit per pixel of RMS error, in units of full edge contrast.
    assert!(variance(&animated) <= variance(&fixed) + 1. / 64_f64.powi(2));
    let next = render(true, "0.30");
    assert_ne!(animated[32 * 97..65 * 97], next[32 * 97..65 * 97], "successive nominal frames repeated a scramble");
}

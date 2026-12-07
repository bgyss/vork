mod support;

use serde_json::{Value, json};
use std::{
    io::Write,
    process::{Command, Stdio},
};

fn build(mut scene: Value, bodies: Value, colliders: Value) -> String {
    scene["version"] = 2.into();
    scene["geometry"]["box"] = json!({"std":"box"});
    let mut options = json!({"name":"rig","body":bodies});
    if !colliders.is_null() {
        options["collider"] = colliders;
    }
    let request = json!({"scene":scene,"options":options});
    let mut child = Command::new(support::binary())
        .args(["sim", "rigid", "-", "--inline"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    write!(child.stdin.take().unwrap(), "{request}").unwrap();
    let result = child.wait_with_output().unwrap();
    let warnings = String::from_utf8(result.stderr).unwrap();
    assert!(result.status.success(), "{warnings}");
    let result: Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(
        result["result"]["added"]["pieces"][0]["node"],
        "rig_pieces_0"
    );
    warnings
}

fn sphere(at: [f64; 3]) -> Value {
    json!({"geometry":"box","translation":at,"shape":{"type":"sphere","radius":0.25}})
}

fn cube(at: [f64; 3]) -> Value {
    json!({"geometry":"box","translation":at,"shape":{"type":"box","size":[1,1,1]}})
}

#[test]
fn reports_one_pair_for_a_sphere_crossing_two_triangles_of_the_same_node() {
    let scene = json!({"nodes":[{"type":"mesh","name":"bowl","geometry":{
        "attributes":{"POSITION":{"type":"vec3","data":[[-1,0,-1],[-1,0,1],[1,0,1],[1,0,-1]]}},
        "indices":{"type":"u32","data":[0,1,2,0,2,3]}}}]});
    let colliders = json!([{"node":"bowl","shape":{"type":"triangle_mesh"}}]);
    let warning = build(
        scene.clone(),
        json!([sphere([0., 0.247, 0.])]),
        colliders.clone(),
    );
    assert_eq!(warning.lines().count(), 1, "{warning}");
    assert!(warning.contains(r#"1 initially penetrating pair(s); "rig_pieces_0" (instance ID 0) and "bowl" by 3.000 mm"#), "{warning}");
    // Coplanar with the triangles, outside their finite edges.
    let clean = build(
        scene,
        json!([sphere([1.2, 0., 1.2]), sphere([0., 0.25, 0.])]),
        colliders,
    );
    assert!(clean.is_empty(), "{clean}");
}

#[test]
fn touching_at_decimal_dimensions_is_silent() {
    let scene = json!({"nodes":[{"type":"mesh","name":"floor","geometry":"box",
        "translation":[0,-0.02,0]}]});
    let mut body = sphere([0., 0.008, 0.]);
    body["shape"]["radius"] = json!(0.008);
    let warning = build(
        scene,
        json!([body]),
        json!([{"node":"floor","shape":{"type":"box","size":[1,0.04,1]}}]),
    );
    assert!(warning.is_empty(), "{warning}");
}

#[test]
fn reports_a_paddle_at_its_animated_parents_start_pose() {
    let scene = json!({"nodes":[{"name":"wheel","translation":[10,0,0],"children":[
        {"type":"mesh","name":"paddle","geometry":"box","translation":[0.75,0,0]}]}],
        "animation":[{"tracks":[{"path":["nodes","wheel","translation"],"keys":[[0,[0,0,0]],[1,[10,0,0]]]}]}]});
    let warnings = build(
        scene,
        json!([cube([0., 0., 0.])]),
        json!([{"node":"paddle","shape":{"type":"box","size":[1,1,1]}}]),
    );
    assert_eq!(warnings.lines().count(), 1, "{warnings}");
    assert!(
        warnings.contains(r#""rig_pieces_0" (instance ID 0) and "paddle" by 250.000 mm"#),
        "{warnings}"
    );
}

#[test]
fn ranks_and_caps_warnings_for_a_rotated_cube_lattice() {
    let mut bodies: Vec<_> = (0..8)
        .flat_map(|pair| {
            let x = f64::from(pair * 4);
            let mut a = cube([x, 0., 0.]);
            let half_angle = std::f64::consts::FRAC_PI_8;
            a["rotation"] = json!([0., half_angle.sin(), 0., half_angle.cos()]);
            [a, cube([x + 1.2 - f64::from(pair) / 100., 0., 0.])]
        })
        .collect();
    // The broad phase finds these parallel bars, but an oriented axis separates them.
    for (x, z) in [(40., 0.), (40.2, 0.2)] {
        let angle = std::f64::consts::FRAC_PI_8;
        bodies.push(json!({"geometry":"box","translation":[x,0.,z],
            "rotation":[0.,angle.sin(),0.,angle.cos()],"shape":{"type":"box","size":[2.,0.1,0.1]}}));
    }
    let warning = build(json!({"nodes":[]}), json!(bodies), json!([]));
    assert_eq!(warning.lines().count(), 1, "{warning}");
    assert!(
        warning.contains("8 initially penetrating pair(s)"),
        "{warning}"
    );
    assert_eq!(warning.matches(" by ").count(), 5, "{warning}");
    assert!(warning.contains("3 more"), "{warning}");
    let worst = warning.find("(instance ID 14)").unwrap();
    assert!(
        worst < warning.find("(instance ID 12)").unwrap(),
        "{warning}"
    );
}

#[test]
fn sphere_inside_convex_hull_reports_the_distance_to_exit() {
    let hull = json!({"geometry":"box","shape":{"type":"convex_hull",
        "vertices":[[0,0,0],[1,0,0],[0,1,0],[0,0,1]]}});
    let warning = build(
        json!({"nodes":[]}),
        json!([hull, sphere([0.2, 0.2, 0.2])]),
        Value::Null,
    );
    assert!(warning.contains(r#"1 initially penetrating pair(s); "rig_pieces_0" (instance ID 0) and "rig_pieces_0" (instance ID 1) by 450.000 mm"#), "{warning}");
}

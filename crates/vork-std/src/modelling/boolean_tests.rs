//! Booleans stored at f32: ordinary placements whose exact result has
//! features finer than f32, coincident faces cut into charts, and operands
//! that only touch.
use super::wall_tests::{name, placed, shape};
use super::*;

fn volume(mesh: &Mesh) -> f64 {
    if mesh.faces.is_empty() {
        0.
    } else {
        mesh.solid().unwrap().volume()
    }
}

fn op(operation: BooleanOperation) -> Operation {
    match operation {
        BooleanOperation::Union => Operation::Union,
        BooleanOperation::Difference => Operation::Difference,
        BooleanOperation::Intersection => Operation::Intersection,
    }
}

/// The boolean, checked against the kernel's f64 result: the stored solid
/// validates and its volume differs by no more than moving the whole
/// surface by one f32 spacing at the result's extent.
fn stored(operation: BooleanOperation, operands: &[(GeometryOperand, Mesh)]) -> Mesh {
    let mesh = boolean(
        operation,
        operands.iter().map(|(o, m)| (o, m.clone())).collect(),
    )
    .unwrap_or_else(|e| panic!("{e:#}"));
    let solids: Vec<_> = operands
        .iter()
        .map(|(o, m)| {
            let mut m = m.clone();
            m.transform(o).unwrap();
            m.solid().unwrap()
        })
        .collect();
    let kernel = Solid::combine(&solids, op(operation)).unwrap();
    let extent = mesh
        .positions
        .iter()
        .flatten()
        .fold(0f64, |m, &x| m.max(x.abs() as f64));
    let area: f64 = mesh
        .faces
        .iter()
        .map(|f| {
            let [a, b, c] = f.map(|v| DVec3::from_array(mesh.positions[v as usize].map(f64::from)));
            (b - a).cross(c - a).length() / 2.
        })
        .sum();
    let allowed = area * extent * f32::EPSILON as f64;
    let error = (volume(&mesh) - kernel.volume()).abs();
    assert!(
        error <= allowed,
        "volume {} against the kernel's {}: off by {error:e}, allowed {allowed:e}",
        volume(&mesh),
        kernel.volume()
    );
    mesh
}

fn std_shape(function: &str) -> Mesh {
    shape(function, json!({}))
}

fn turned(n: &str, translation: [f64; 3], rotation: [f64; 4]) -> GeometryOperand {
    placed(n, translation, Some(rotation))
}

/// Curved operands crossing at ordinary placements: their exact result has
/// edges and slivers shorter than one f32 step, which rounding folded into
/// crossings (Sizzle's random boolean set refused 63 of 288). The sphere
/// difference at 1 m is the reported case; the others are campaign
/// placements of every operand pair that refused.
#[test]
fn ordinary_curved_placements_store_at_f32() {
    let cases: [(&str, &str, BooleanOperation, [f64; 3], [f64; 4]); 8] = [
        (
            "sphere",
            "sphere",
            BooleanOperation::Difference,
            [1., 0., 0.],
            [0., 0., 0., 1.],
        ),
        (
            "sphere",
            "sphere",
            BooleanOperation::Difference,
            [-0.08571680368232648, 0.1075902949448927, 0.7635790512427129],
            [
                -0.6396696798015522,
                0.14024231999388295,
                -0.29976069704995156,
                0.6937566698269936,
            ],
        ),
        (
            "cylinder",
            "sphere",
            BooleanOperation::Union,
            [0.8223571407847808, 0.7621537203154479, -0.4154151779167398],
            [
                -0.2882266298513924,
                0.04907003342044738,
                -0.9435648899647928,
                0.15557261998935906,
            ],
        ),
        (
            "cylinder",
            "box",
            BooleanOperation::Difference,
            [0.5027199175887148, -0.8589853088250404, -0.5506081157926299],
            [
                0.11370305137451385,
                0.790349553913855,
                -0.21480261076622353,
                0.5623869105378516,
            ],
        ),
        (
            "cylinder",
            "cylinder",
            BooleanOperation::Intersection,
            [0.32828964772565417, 0.7404713517260048, 0.8430808741627785],
            [
                -0.13456583994531351,
                0.6877118631917841,
                0.6094572310799589,
                0.37081843458685626,
            ],
        ),
        (
            "torus",
            "sphere",
            BooleanOperation::Intersection,
            [0.2875702152478422, 0.1252359757388416, 0.05954341842458499],
            [
                -0.6976974682175014,
                0.5801892069070886,
                -0.20723962861709014,
                0.36558236194059257,
            ],
        ),
        (
            "torus",
            "box",
            BooleanOperation::Union,
            [
                -0.45895893235166124,
                -0.8230067794070641,
                -0.6181426351081551,
            ],
            [
                -0.6278370473178222,
                0.022224189290647015,
                -0.7613460161430653,
                0.1602465947491412,
            ],
        ),
        (
            "torus",
            "cylinder",
            BooleanOperation::Difference,
            [0.3330699123824826, 0.11680274202131746, 0.16501514719459653],
            [
                -0.6607293322078189,
                -0.7316601041006692,
                0.1646082679884163,
                0.03184901470158413,
            ],
        ),
    ];
    for (a, b, operation, translation, rotation) in cases {
        let options = |s: &str| match s {
            "cylinder" => json!({"radius": 0.5, "height": 2}),
            _ => json!({}),
        };
        let operands = [
            (name("a"), shape(a, options(a))),
            (turned("b", translation, rotation), shape(b, options(b))),
        ];
        let mesh = stored(operation, &operands);
        assert!(!mesh.faces.is_empty(), "{a} {b} {operation:?}");
    }
}

/// Area of the triangles in the plane y = 0 facing -y, by slot.
fn floor_area(mesh: &Mesh) -> BTreeMap<u32, f64> {
    let mut area = BTreeMap::new();
    for (f, &slot) in mesh.faces.iter().zip(&mesh.slots) {
        let p = f.map(|v| mesh.positions[v as usize]);
        if p.iter().all(|p| p[1] == 0.) {
            let [a, b, c] = p.map(|p| DVec3::from_array(p.map(f64::from)));
            let n = (b - a).cross(c - a);
            if n.y < 0. {
                *area.entry(slot).or_insert(0.) += n.length() / 2.;
            }
        }
    }
    area
}

/// Text standing on a plinth: the letters' feet and the plinth's underside
/// share the plane y = 0. The coincident region is cut into charts of the
/// earlier operand, and the cut points used to round together into
/// collapsed edges. Either operand order keeps the earlier operand's face
/// whole and covers the same floor.
#[test]
fn coincident_charts_store_at_f32_in_either_order() {
    let font = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../examples/2d/assets/Aileron-Bold.otf"
    );
    let text = shape(
        "text",
        json!({"body": "AB", "font": font, "size": 1, "extrude": 0.1}),
    );
    let plinth = shape("box", json!({"size": [3, 0.2, 0.1]}));
    let feet: f64 = floor_area(&Mesh {
        slots: vec![0; text.faces.len()],
        ..text.clone()
    })
    .values()
    .sum();
    assert!(feet > 0.01, "the letters stand on y = 0: {feet}");
    let at = placed("b", [0.7, 0.1, 0.], None);
    let text_first = floor_area(&stored(
        BooleanOperation::Union,
        &[(name("t"), text.clone()), (at.clone(), plinth.clone())],
    ));
    let plinth_first = floor_area(&stored(
        BooleanOperation::Union,
        &[(at, plinth), (name("t"), text)],
    ));
    assert!(
        (text_first[&0] - feet).abs() < 1e-6,
        "{text_first:?}, feet {feet}"
    );
    assert!((plinth_first[&0] - 0.3).abs() < 1e-6, "{plinth_first:?}");
    let total = |m: &BTreeMap<u32, f64>| m.values().sum::<f64>();
    assert!(
        (total(&text_first) - total(&plinth_first)).abs() < 1e-6,
        "{text_first:?} {plinth_first:?}"
    );
}

/// Coplanar faces whose edges nearly meet at one point: ten unit boxes
/// turned about one axis share their top and bottom planes, where three
/// edges pass within an f32 step of one point.
#[test]
fn nearly_concurrent_coplanar_edges_store_at_f32() {
    let turns: Vec<_> = (0..10)
        .map(|k| {
            let half = k as f64 * std::f64::consts::PI / 40.;
            (
                turned("b", [0.; 3], [0., half.sin(), 0., half.cos()]),
                std_shape("box"),
            )
        })
        .collect();
    stored(BooleanOperation::Union, &turns);
}

/// A grid of overlapping boxes: their faces share planes, translations round
/// independently, and the chart cuts of each earlier box land within an f32
/// step of the kernel's edges.
#[test]
fn a_grid_of_overlapping_boxes_stores_at_f32() {
    let cube = shape("box", json!({"size": [0.12, 0.12, 0.12]}));
    let grid: Vec<_> = (0..4)
        .flat_map(|i| (0..10).map(move |k| [i as f64 * 0.1, 0., k as f64 * 0.1]))
        .map(|t| (placed("b", t, None), cube.clone()))
        .collect();
    let mesh = stored(BooleanOperation::Union, &grid);
    assert!((volume(&mesh) - (0.12 + 0.1 * 3.) * (0.12 + 0.1 * 9.) * 0.12).abs() < 1e-6);
}

/// Chart cuts are repaired where they are made: a cut point is looked up
/// only by the triangles that share it, so separate groups of overlapping
/// boxes cost each other nothing. Coordinates are dyadic, so every group
/// is cut exactly alike.
#[test]
fn separate_chart_cuts_cost_each_other_nothing() {
    let cube = shape("box", json!({"size": [0.125, 0.125, 0.125]}));
    let inspections = |groups: usize| {
        let boxes: Vec<_> = (0..groups)
            .flat_map(|g| {
                (0..2).flat_map(move |i| {
                    (0..3)
                        .map(move |k| [g as f64 * 2. + i as f64 * 0.09375, 0., k as f64 * 0.09375])
                })
            })
            .map(|t| (placed("b", t, None), cube.clone()))
            .collect();
        priority::INSPECTIONS.with(|count| count.set(0));
        let mesh = stored(BooleanOperation::Union, &boxes);
        let one = (0.125 + 0.09375) * (0.125 + 2. * 0.09375) * 0.125;
        assert!((volume(&mesh) - groups as f64 * one).abs() < 1e-9);
        priority::INSPECTIONS.with(|count| count.get())
    };
    let one = inspections(1);
    assert!(one > 0, "the group's charts are cut");
    assert_eq!(inspections(16), 16 * one);
}

/// Many charts cut one triangle: small boxes standing inside a slab share
/// its floor, whose two triangles are cut into a piece per box. Each rim
/// edge looks only at the cut points on its own line, so the work grows
/// with the number of boxes, not with its square.
#[test]
fn many_charts_in_one_triangle_cost_each_a_constant() {
    let cube = shape("box", json!({"size": [0.0625, 0.0625, 0.0625]}));
    let slab = shape("box", json!({"size": [8, 0.25, 1]}));
    let inspections = |boxes: usize| {
        let mut operands: Vec<_> = (0..boxes)
            .map(|i| {
                let at = placed("b", [-3.5 + i as f64 * 0.125, 0.03125, 0.], None);
                (at, cube.clone())
            })
            .collect();
        operands.push((placed("s", [0., 0.125, 0.], None), slab.clone()));
        priority::INSPECTIONS.with(|count| count.set(0));
        let mesh = stored(BooleanOperation::Union, &operands);
        assert!((volume(&mesh) - 2.).abs() < 1e-9);
        let floor = floor_area(&mesh);
        let charts: f64 = floor.range(..boxes as u32).map(|(_, a)| a).sum();
        assert!(
            (charts - boxes as f64 * 0.0625 * 0.0625).abs() < 1e-9,
            "{floor:?}"
        );
        priority::INSPECTIONS.with(|count| count.get())
    };
    let few = inspections(12);
    let many = inspections(48);
    eprintln!("inspections: 12 boxes {few}, 48 boxes {many}");
    assert!(few > 0, "the floor's charts are cut");
    assert!(many <= 5 * few, "12 boxes {few}, 48 boxes {many}");
}

fn refusal(operation: BooleanOperation, operands: &[(GeometryOperand, Mesh)]) -> String {
    format!(
        "{:#}",
        boolean(
            operation,
            operands.iter().map(|(o, m)| (o, m.clone())).collect()
        )
        .err()
        .expect("the boolean was built")
    )
}

/// Two unit boxes (2 m wide) meeting at a face, an edge or a point. The
/// intersection of operands that only touch is empty; a union joined along
/// a face is one solid; a union joined only along an edge or at a point
/// would pinch its boundary and is refused naming both operands; touching
/// a cutter removes nothing.
#[test]
fn touching_operands_follow_solid_set_algebra() {
    let cube = std_shape("box");
    for (contact, offset) in [
        ("face", [2., 0., 0.]),
        ("edge", [2., 2., 0.]),
        ("point", [2., 2., 2.]),
    ] {
        let operands = [
            (name("a"), cube.clone()),
            (placed("b", offset, None), cube.clone()),
        ];
        let meet = stored(BooleanOperation::Intersection, &operands);
        assert!(
            meet.faces.is_empty(),
            "{contact}: {} triangles",
            meet.faces.len()
        );
        let cut = stored(BooleanOperation::Difference, &operands);
        assert!((volume(&cut) - 8.).abs() < 1e-9, "{contact}");
        if contact == "face" {
            let joined = stored(BooleanOperation::Union, &operands);
            assert!((volume(&joined) - 16.).abs() < 1e-9);
            assert!(
                !joined
                    .faces
                    .iter()
                    .any(|f| f.iter().all(|&v| joined.positions[v as usize][0] == 1.)),
                "the shared face is interior"
            );
        } else {
            let error = refusal(BooleanOperation::Union, &operands);
            assert!(
                error.contains("inputs[0] (a) and inputs[1] (b) touch without overlapping")
                    && error.contains("Overlap them by a visible amount or move them apart"),
                "{contact}: {error}"
            );
        }
    }
}

/// A touch beside a true overlap: the overlap is kept and the touching
/// face leaves nothing behind.
#[test]
fn a_touch_beside_an_overlap_keeps_only_the_overlap() {
    let mut pair = std_shape("box");
    let second = std_shape("box");
    let base = pair.positions.len() as u32;
    pair.positions
        .extend(second.positions.iter().map(|p| [p[0] + 4., p[1], p[2]]));
    pair.faces
        .extend(second.faces.iter().map(|f| f.map(|v| v + base)));
    pair.slots.extend(&second.slots);
    for (name, channel) in pair.channels.0.iter_mut() {
        channel
            .values
            .extend(&second.channels.get(name).unwrap().values);
    }
    // x from 0.5 to 3: overlaps the first box by 0.5 m, touches the second.
    let slab = shape("box", json!({"size": [2.5, 2, 2]}));
    let mesh = stored(
        BooleanOperation::Intersection,
        &[
            (name("pair"), pair),
            (placed("slab", [1.75, 0., 0.], None), slab),
        ],
    );
    assert!((volume(&mesh) - 2.).abs() < 1e-9, "{}", volume(&mesh));
}

/// Operands one representable step apart either way: a gap leaves two
/// solids and an empty intersection; an overlap one step thick is a thin
/// but valid solid.
#[test]
fn one_step_from_touching() {
    let cube = std_shape("box");
    let apart = f64::from(f32::from_bits(2f32.to_bits() + 1));
    let into = f64::from(f32::from_bits(2f32.to_bits() - 1));
    let pair = |x: f64| {
        [
            (name("a"), cube.clone()),
            (placed("b", [x, 0., 0.], None), cube.clone()),
        ]
    };
    assert!((volume(&stored(BooleanOperation::Union, &pair(apart))) - 16.).abs() < 1e-6);
    assert!(
        stored(BooleanOperation::Intersection, &pair(apart))
            .faces
            .is_empty()
    );
    let sliver = stored(BooleanOperation::Intersection, &pair(into));
    let thickness = 2. - into;
    assert!(
        (volume(&sliver) - 4. * thickness).abs() < 1e-12,
        "{}",
        volume(&sliver)
    );
}

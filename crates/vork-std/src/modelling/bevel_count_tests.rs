//! The bevel preflight counts exactly the vertices construction emits, so it
//! refuses exactly the bevels that do not fit.
use super::bevel::{Bevelled, INDEX_LIMIT, Room, Stop, within};
use crate::test_heap as heap;
use super::wall_tests::{name, placed, shape};
use super::*;
use std::f64::consts::FRAC_PI_6;

fn count(mesh: &Mesh, width: f64, segments: u32) -> u128 {
    match within(
        mesh,
        &name("part"),
        width,
        segments,
        FRAC_PI_6,
        Room {
            index: INDEX_LIMIT,
            host: &vork_limits::host::Budget::new(usize::MAX),
        },
        Stop::Count,
    )
    .unwrap()
    {
        Bevelled::Counted(n) => n,
        Bevelled::Built(..) => unreachable!(),
    }
}

fn build(mesh: &Mesh, width: f64, segments: u32, limit: u128) -> Result<Mesh> {
    match within(
        mesh,
        &name("part"),
        width,
        segments,
        FRAC_PI_6,
        Room {
            index: limit,
            host: &vork_limits::host::Budget::new(usize::MAX),
        },
        Stop::Build,
    )? {
        Bevelled::Built(mesh, _charge) => Ok(mesh),
        Bevelled::Counted(_) => unreachable!(),
    }
}

/// Real parts with spherical corners (a box), shared continuations (a
/// cylinder rim, a bore), smooth folds (a cone, a revolve) and ruled
/// concave corners (an L from a union).
fn parts() -> Vec<(&'static str, Mesh, f64)> {
    let bored = boolean(
        BooleanOperation::Difference,
        vec![
            (&name("a"), shape("box", json!({"size": [1, 1, 1]}))),
            (
                &name("b"),
                shape("cylinder", json!({"radius": 0.3, "height": 2})),
            ),
        ],
    )
    .unwrap();
    let ell = boolean(
        BooleanOperation::Union,
        vec![
            (&name("a"), shape("box", json!({"size": [1, 0.4, 0.4]}))),
            (
                &placed("b", [0.3, 0.3, 0.], None),
                shape("box", json!({"size": [0.4, 1, 0.4]})),
            ),
        ],
    )
    .unwrap();
    vec![
        ("box", shape("box", json!({"size": [1, 1, 1]})), 0.1),
        (
            "cylinder",
            shape("cylinder", json!({"radius": 0.5, "height": 1})),
            0.05,
        ),
        ("bored box", bored, 0.01),
        (
            "cone",
            shape(
                "cone",
                json!({"radius": 0.075, "height": 0.13, "segments": 72}),
            ),
            0.004,
        ),
        (
            "revolve",
            shape(
                "revolve",
                json!({"profile": [[0, 0.13], [0.02, 0.128], [0.075, 0.0], [0.071, 0.0], [0.017, 0.121], [0, 0.123]], "segments": 72}),
            ),
            0.0012,
        ),
        ("ell", ell, 0.02),
        (
            "hexagonal prism",
            shape(
                "cylinder",
                json!({"radius": 0.5, "height": 1, "segments": 6}),
            ),
            0.05,
        ),
    ]
}

#[test]
fn the_preflight_counts_what_construction_emits() {
    for (part, mesh, width) in parts() {
        for segments in [1, 2, 3, 4, 7, 8] {
            let built = build(&mesh, width, segments, INDEX_LIMIT)
                .unwrap_or_else(|e| panic!("{part} at {segments}: {e:#}"));
            assert_eq!(
                count(&mesh, width, segments),
                built.positions.len() as u128,
                "{part} at {segments} segments"
            );
        }
    }
}

/// A bevel whose output is exactly the limit builds; with one vertex less
/// room it refuses, naming the largest segment count that fits, which builds.
#[test]
fn a_bevel_at_the_limit_builds_and_one_vertex_over_refuses() {
    for (part, mesh, width) in parts() {
        let segments = 6;
        let exact = count(&mesh, width, segments);
        let built = build(&mesh, width, segments, exact)
            .unwrap_or_else(|e| panic!("{part} at its own count: {e:#}"));
        assert_eq!(built.positions.len() as u128, exact, "{part}");
        let error = format!(
            "{:#}",
            build(&mesh, width, segments, exact - 1)
                .err()
                .unwrap_or_else(|| panic!("{part} built past its limit"))
        );
        assert!(
            error.contains(&format!(
                "needs {exact} vertices, past the mesh index limit of {}; use at most 5 segments",
                exact - 1
            )),
            "{part}: {error}"
        );
        build(&mesh, width, 5, exact - 1).unwrap_or_else(|e| panic!("{part} at 5: {e:#}"));
    }
}

/// At the real index limit, without building billions of vertices: the
/// refusal one segment past the largest fitting count names that count, and
/// that count's output fits.
#[test]
fn the_suggested_segment_count_is_the_largest_that_fits_the_index_limit() {
    for (part, mesh, width) in parts() {
        let (mut fits, mut over) = (1u32, 1u32 << 31);
        assert!(count(&mesh, width, over) > INDEX_LIMIT, "{part}");
        while over - fits > 1 {
            let mid = fits + (over - fits) / 2;
            if count(&mesh, width, mid) <= INDEX_LIMIT {
                fits = mid;
            } else {
                over = mid;
            }
        }
        let error = format!(
            "{:#}",
            build(&mesh, width, over, INDEX_LIMIT)
                .err()
                .unwrap_or_else(|| panic!("{part} built past the index limit"))
        );
        assert!(
            error.contains(&format!(
                "needs {} vertices, past the mesh index limit of 4294967295; use at most {fits} segments",
                count(&mesh, width, over)
            )),
            "{part}: {error}"
        );
    }
}

/// A hexagonal prism's corners join a 90 degree rim with a 60 degree side
/// edge: no common sphere, so each is a ruled cap of one layer. At 6,400
/// segments its output is 1.4 million vertices: 18 strips of six per
/// segment and 12 corners of three arcs per segment, three vertices each.
/// The old preflight charged every corner a spherical cap (4.4 billion)
/// and refused it. Building it is covered at small counts in `parts`.
#[test]
fn ruled_corners_are_not_charged_as_spheres() {
    let prism = shape(
        "cylinder",
        json!({"radius": 0.5, "height": 1, "segments": 6}),
    );
    let held = count(&prism, 0.05, 1) - (18 * 6 + 36 * 3);
    assert_eq!(
        count(&prism, 0.05, 6400),
        held + 18 * 6 * 6400 + 36 * 6400 * 3
    );
}

/// Measure the normal entry with the operand already live, including native validation.
#[test]
#[cfg(all(target_os = "linux", target_env = "gnu"))]
fn the_host_admission_bounds_the_peak() {
    process_heap::isolated("modelling::bevel_count_tests::the_host_admission_bounds_the_peak", |heap| {
        let mut all = parts();
        let mut channels = all[0].1.clone();
        let n = channels.positions.len();
        channels.channels.insert(
            "COLOR_0".into(),
            Channel {
                width: 4,
                values: vec![[1.; 4]; n],
            },
        );
        channels.channels.insert(
            "TEXCOORD_1".into(),
            Channel {
                width: 2,
                values: vec![[0.; 4]; n],
            },
        );
        all.push(("box with five channels", channels, 0.1));
        for (part, mesh, width) in all {
            let operand = name(part);
            for segments in [2, 8, 24, 40, 48] {
                let run = |s, budget| super::test_bevel(&mesh, &operand, width, s, FRAC_PI_6, &vork_limits::host::Budget::new(usize::try_from(budget).unwrap_or(usize::MAX)));
                let baseline = heap.baseline();
                let output = run(segments, u64::MAX).unwrap();
                let measured = (heap.read().1 - baseline) as u64;
                drop(output);
                assert_eq!(heap.read().0, baseline);
                let baseline = heap.baseline();
                let output = run(segments, measured).unwrap();
                assert!(heap.read().1 - baseline <= measured as usize);
                drop(output);
                let baseline = heap.baseline();
                let refusal = run(segments, measured - 1).err().unwrap_or_else(|| {
                    panic!("{part} at {segments} segments built one byte below its {measured}-byte peak")
                });
                assert!(heap.read().1 - baseline < measured as usize, "{part} at {segments}");
                let message = refusal.to_string();
                let suggestion = message.split("use at most ").last().unwrap()
                    .split_whitespace().next().and_then(|s| s.parse::<u32>().ok())
                    .unwrap_or_else(|| panic!("{part} at {segments}: {message}"));
                assert!(suggestion < segments);
                drop(run(suggestion, measured - 1).unwrap());
                assert!(run(suggestion + 1, measured - 1).is_err());
            }
        }
    });
}

#[test]
fn box_with_256_segments_refuses_before_building_under_a_small_host_budget() {
    let mesh = shape("box", json!({"size":[1,1,1]}));
    let operand = name("box");
    let budget = vork_limits::host::Budget::new(1 << 20);
    let (result, peak) = heap::peak(|| super::test_bevel(&mesh, &operand, 0.2, 256, FRAC_PI_6, &budget));
    let error = result.err().expect("admitted 256 segments").to_string();
    assert!(error.contains("use at most") && error.contains("bytes"), "{error}");
    assert!(peak < 1 << 20);
}

/// The large planar fixture exercises the diagnostic without constructing
/// the suggested mesh. Small fixtures above exercise the suggestion itself.
#[test]
fn index_legal_planar_bevel_reports_a_smaller_setting_without_building_it() {
    let mesh = shape("box", json!({"size": [1, 1, 1]}));
    let operand = name("part");
    let segments = 7722;
    assert!(count(&mesh, 0.1, segments) <= INDEX_LIMIT);
    let (result, peak) = heap::peak(|| {
        within(&mesh, &operand, 0.1, segments, FRAC_PI_6, Room { index: INDEX_LIMIT, host: &vork_limits::host::Budget::new(64usize << 30) }, Stop::Build).map(drop)
    });
    let error = result.err().expect("large mesh passed host admission").to_string();
    assert!(error.contains("bytes") && error.contains("use at most"), "{error}");
    assert!(peak < 1 << 20, "segment-dependent geometry allocated during diagnosis: {peak}");
}

#[test]
fn index_legal_bevel_refuses_one_byte_below_emission_and_suggests_a_working_setting() {
    let mesh = shape("box", json!({"size": [1, 1, 1]}));
    let attempt = |segments, bytes| {
        within(
            &mesh,
            &name("box"),
            0.1,
            segments,
            FRAC_PI_6,
            Room { index: INDEX_LIMIT, host: &vork_limits::host::Budget::new(bytes as usize) },
            Stop::Build,
        ).map(drop)
    };
    // Discover the measured decision boundary without assuming which
    // planning phase a zero-byte request reaches.
    let (mut low, mut bytes) = (0usize, 1usize << 20);
    assert!(attempt(3, bytes).is_ok());
    while bytes - low > 1 {
        let trial = low + (bytes - low) / 2;
        if attempt(3, trial).is_ok() {
            bytes = trial;
        } else {
            low = trial;
        }
    }
    assert!(attempt(3, bytes).is_ok());
    let refusal = attempt(3, bytes - 1).err().unwrap().to_string();
    assert!(refusal.contains("use at most 2 segments"), "{refusal}");
    assert!(attempt(2, bytes - 1).is_ok());
}

#[cfg(all(target_os = "linux", target_env = "gnu"))]
#[path = "../../../vork-mesh/tests/support/host-allocation/measure.rs"]
pub(super) mod process_heap;

#[cfg(all(target_os = "linux", target_env = "gnu"))]
thread_local! {
    static EMISSION: std::cell::RefCell<Option<(process_heap::Heap, usize, usize, bool)>> = const { std::cell::RefCell::new(None) };
}

#[cfg(all(target_os = "linux", target_env = "gnu"))]
pub(super) fn observe_emission(bytes: Option<usize>) {
    EMISSION.with_borrow_mut(|state| {
        let Some((heap, baseline, declared, seen)) = state else {
            return;
        };
        match bytes {
            Some(bytes) => {
                *declared = bytes;
                *baseline = heap.baseline();
            }
            None => {
                let (live, peak) = heap.read();
                assert_eq!((live - *baseline, peak - *baseline), (*declared, *declared));
                *seen = true;
            }
        }
    });
}

#[test]
#[cfg(all(target_os = "linux", target_env = "gnu"))]
fn emission_reservations_match_the_process_allocator() {
    process_heap::isolated(
        "modelling::bevel_count_tests::emission_reservations_match_the_process_allocator",
        |heap| {
            let mesh = shape("box", json!({"size": [1, 1, 1]}));
            EMISSION.set(Some((heap, 0, 0, false)));
            build(&mesh, 0.1, 3, INDEX_LIMIT).unwrap();
            assert!(EMISSION.take().unwrap().3);
        },
    );
}

#[test]
#[cfg(all(target_os = "linux", target_env = "gnu"))]
fn cage_topology_matches_the_process_allocator() {
    use vork_limits::host::{Budget, Error};
    process_heap::isolated(
        "modelling::bevel_count_tests::cage_topology_matches_the_process_allocator",
        |heap| {
            let mesh = shape("box", json!({"size": [1, 1, 1]}));
            let unlimited = Budget::new(usize::MAX);
            let baseline = heap.baseline();
            let (points, triangles) = connectivity::topology_in(&mesh, &unlimited).unwrap();
            let (live, high) = heap.read();
            assert_eq!((points.len(), triangles.len()), (8, 12));
            assert_eq!(usize::MAX - unlimited.available(), live - baseline);
            drop((points, triangles));
            assert_eq!(heap.read().0, baseline);
            let peak = high - baseline;
            let exact = Budget::new(peak);
            drop(connectivity::topology_in(&mesh, &exact).unwrap());
            let short = Budget::new(peak - 1);
            let refused = connectivity::topology_in(&mesh, &short)
                .err()
                .expect("one byte below peak");
            assert!(matches!(
                refused.downcast_ref::<Error>(),
                Some(Error::Capacity { .. })
            ));
            drop(refused);
            assert_eq!(short.available(), peak - 1);
            assert_eq!(heap.read().0, baseline);
        },
    );
}

#[test]
fn placed_operand_refuses_before_copying_and_restores_its_source() {
    let mesh = shape("box", json!({"size": [1, 1, 1]}));
    let operand = placed("box", [0.3, 0.3, 0.], None);
    let original = serde_json::to_value(&mesh).unwrap();
    let (result, peak) = heap::peak(|| super::test_bevel(&mesh, &operand, 0.1, 2, FRAC_PI_6, &vork_limits::host::Budget::new(0)));
    let error = result.err().expect("placed input requires additional streams");
    assert!(error.to_string().contains("placed bevel operand"), "{error}");
    assert!(peak < std::mem::size_of_val(mesh.positions.as_slice()) as u64);
    assert_eq!(serde_json::to_value(&mesh).unwrap(), original);
    let output = super::test_bevel(&mesh, &operand, 0.1, 2, FRAC_PI_6, &vork_limits::host::Budget::new(usize::MAX)).unwrap();
    assert!(output.faces.len() > mesh.faces.len());
    assert_eq!(serde_json::to_value(mesh).unwrap(), original);
}

#[test]
#[cfg(all(target_os = "linux", target_env = "gnu"))]
fn normal_bevel_fits_its_measured_boundary() {
    process_heap::isolated(
        "modelling::bevel_count_tests::normal_bevel_fits_its_measured_boundary",
        |heap| {
            let mesh = shape("box", json!({"size": [1, 1, 1]}));
            let operand = name("box");
            let build = |segments, bytes| super::test_bevel(&mesh, &operand, 0.1, segments, FRAC_PI_6, &vork_limits::host::Budget::new(usize::try_from(bytes).unwrap_or(usize::MAX)));
            let baseline = heap.baseline();
            let budget = vork_limits::host::Budget::new(usize::MAX);
            let (output, charge) = super::bevel(&mesh, &operand, 0.1, 3, FRAC_PI_6, &budget).unwrap();
            let (live, peak) = heap.read();
            let bytes = (peak - baseline) as u64;
            assert_eq!(live - baseline, usize::MAX - budget.available());
            let resident = vork_limits::host::Budget::new(live - baseline);
            let adopted = output.admit_resident(&resident).unwrap();
            assert_eq!(resident.available(), 0);
            drop(adopted);
            assert!(output.admit_resident(&vork_limits::host::Budget::new(live - baseline - 1)).is_err());
            assert!(output.faces.len() > 12);
            drop((output, charge));
            assert_eq!(budget.available(), usize::MAX);
            assert_eq!(heap.read().0, baseline);
            drop(build(3, bytes).unwrap());
            let error = build(3, bytes - 1).err().unwrap_or_else(|| panic!("bevel succeeded one byte below its measured {bytes}-byte peak"));
            assert!(error.to_string().contains("use at most 2 segments"), "{error}");
            drop(error);
            assert_eq!(heap.read().0, baseline);
            drop(build(2, bytes - 1).unwrap());
            assert_eq!(heap.read().0, baseline);
        },
    );
}

/// Dense parts, with and without eight more attribute channels: a cylinder
/// whose fan caps are remeshed by any bevel of their rims (as many
/// triangles as vertices), a sphere (twice as many) and a cone (two thirds
/// as many).
fn dense() -> Vec<(String, Mesh)> {
    let mut all = vec![];
    for (function, options) in [
        ("cylinder", json!({"radius": 0.5, "height": 1, "segments": 1000})),
        ("sphere", json!({"radius": 0.5, "segments": 96, "rings": 48})),
        ("cone", json!({"radius": 0.5, "height": 1, "segments": 500})),
    ] {
        let mut mesh = shape(function, options);
        all.push((function.to_string(), mesh.clone()));
        let n = mesh.positions.len();
        for k in 0..8 {
            mesh.channels.insert(
                format!("COLOR_{k}"),
                Channel {
                    width: 4,
                    values: vec![[0.5; 4]; n],
                },
            );
        }
        all.push((format!("{function} with eight more channels"), mesh));
    }
    all
}

/// Audit 328-3. A dense source is borrowed until its first topology
/// allocation fits. Exercise both positions and extra attribute channels.
#[test]
fn a_dense_input_refuses_before_allocating() {
    for (part, mesh) in dense() {
        let budget = 1024;
        let operand = name(&part);
        let (result, peak) = heap::peak(|| {
            super::test_bevel(&mesh, &operand, 0.001, 1, FRAC_PI_6, &vork_limits::host::Budget::new(usize::try_from(budget).unwrap_or(usize::MAX)))
        });
        let error = result.err().expect("dense topology exceeds the injected budget");
        assert!(error.to_string().contains("mesh vertex components"), "{part}: {error:#}");
        assert!(peak <= budget, "{part}: held {peak} bytes while refusing");
    }
}

#[cfg(all(target_os = "linux", target_env = "gnu"))]
#[test]
fn validator_fits_the_process_allocator_boundary() {
    use vork_limits::host::{Budget, Error};

    process_heap::isolated(
        "modelling::bevel_count_tests::validator_fits_the_process_allocator_boundary",
        |heap| {
            let faces = [[0, 2, 1], [0, 1, 3], [1, 2, 3], [2, 0, 3]];
            for x in [1.0_f64, 1e-250] {
                let points = [[0.; 3], [x, 0., 0.], [0., x.recip(), 0.], [0., 0., 1.]];
                let run = |bytes| {
                    let room = Budget::new(bytes);
                    let result = vork_manifold::validate(&points, &faces, &room);
                    assert_eq!(room.available(), bytes);
                    result
                };
                let baseline = heap.baseline();
                run(usize::MAX).unwrap();
                let (live, peak) = heap.read();
                assert_eq!(live, baseline);
                let bytes = peak - baseline;

                assert_eq!(heap.baseline(), baseline);
                run(bytes).unwrap();
                assert_eq!(heap.read(), (baseline, peak));

                let error = run(bytes - 1).unwrap_err();
                assert!(matches!(error.downcast_ref::<Error>(),
                    Some(Error::Capacity { requested, available, .. }) if *requested == available + 1));
                drop(error);
                assert_eq!(heap.read().0, baseline);
            }
        },
    );
}

#[cfg(all(target_os = "linux", target_env = "gnu"))]
#[test]
fn planar_native_workspace_fits_its_measured_boundary() {
    use vork_limits::host::{Budget, Error};
    process_heap::isolated("modelling::bevel_count_tests::planar_native_workspace_fits_its_measured_boundary", |heap| {
        let ring = |radius: f64, n: usize, direction: f64| (0..n).map(|i| {
            let angle = direction * std::f64::consts::TAU * i as f64 / n as f64;
            [radius * angle.cos(), radius * angle.sin()]
        }).collect::<Vec<_>>();
        for rings in [vec![ring(3., 64, 1.)], vec![ring(3., 64, 1.), ring(1., 32, -1.)]] {
            let run = |limit| {
                let room = Budget::new(limit);
                let result = vork_manifold::triangulate(&rings, &room).map(|v| v.len());
                assert_eq!(room.available(), limit);
                result
            };
            let baseline = heap.baseline();
            let faces = run(usize::MAX).unwrap();
            assert_eq!(faces, if rings.len() == 1 { 62 } else { 96 });
            let (live, high) = heap.read();
            assert_eq!(live, baseline);
            let limit = high - baseline;
            assert_eq!(run(limit).unwrap(), faces);
            let error = run(limit - 1).unwrap_err();
            assert!(matches!(error.downcast_ref::<Error>(), Some(Error::Capacity { requested, available, .. }) if *requested == available + 1), "{error:#}");
            drop(error);
            assert_eq!(heap.read().0, baseline);
        }
    });
}

#[cfg(all(target_os = "linux", target_env = "gnu"))]
#[test]
fn native_solid_import_owns_its_measured_bytes() {
    use vork_limits::host::{Budget, Error};
    process_heap::isolated("modelling::bevel_count_tests::native_solid_import_owns_its_measured_bytes", |heap| {
        let mesh = shape("box", json!({"size":[1,1,1]}));
        let run = |limit| {
            let room = Budget::new(limit);
            let baseline = heap.baseline();
            let (solid, charge) = mesh.solid_in(&room)?;
            let (live, peak) = heap.read();
            assert_eq!(charge.bytes(), live - baseline, "retained native solid");
            drop((solid, charge));
            assert_eq!(heap.read().0, baseline);
            assert_eq!(room.available(), limit);
            Ok::<_, anyhow::Error>(peak - baseline)
        };
        let bytes = run(usize::MAX).unwrap();
        assert_eq!(run(bytes).unwrap(), bytes);
        let error = run(bytes - 1).unwrap_err();
        assert!(matches!(error.downcast_ref::<Error>(), Some(Error::Capacity { requested, available, .. }) if *requested == available + 1), "{error:#}");
    });
}

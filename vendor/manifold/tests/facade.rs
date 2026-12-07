use vork_manifold::{Operation, Solid};

fn cuboid(lo: [f64; 3], hi: [f64; 3]) -> Solid {
    let p: [[f64; 3]; 8] = std::array::from_fn(|i| {
        std::array::from_fn(|k| if i & (1 << k) == 0 { lo[k] } else { hi[k] })
    });
    let mut tris = vec![];
    for axis in 0..3 {
        let u = 1 << ((axis + 1) % 3);
        let v = 1 << ((axis + 2) % 3);
        for top in [false, true] {
            let o = if top { 1 << axis } else { 0 };
            let (a, b) = if top { (u, v) } else { (v, u) };
            tris.extend([[o, o + a, o + a + b], [o, o + a + b, o + b]]);
        }
    }
    Solid::import(&p, &tris).unwrap()
}

#[test]
fn twelve_through_apertures_preserve_wall_volume_and_cutter_provenance() {
    let mut solids = vec![cuboid([0.; 3], [12., 0.30, 6.])];
    for row in 0..3 {
        for column in 0..4 {
            let x = 1. + column as f64 * 3.;
            let z = 0.25 + row as f64 * 2.;
            solids.push(cuboid([x, -1., z], [x + 1., 1., z + 1.5]));
        }
    }
    let cut = Solid::combine(&solids, Operation::Difference).unwrap();
    assert!((cut.volume() - 16.2).abs() < 1e-9);
    let mesh = vork_manifold::pack(cut.exact().unwrap()).unwrap();
    let cutters: std::collections::BTreeSet<_> = mesh
        .sources
        .iter()
        .filter(|f| f.backside)
        .map(|f| f.original)
        .collect();
    assert_eq!(cutters.len(), 12);
}

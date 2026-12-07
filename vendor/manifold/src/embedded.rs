mod broad_phase;
mod projection;

// Exact signs for contact classification. Each finite binary64 coordinate is a
// dyadic rational. Scaling all coordinates by one power of two preserves signs.
use super::{centroid, Defect, Invalid};
use bnum::BInt;
use std::cmp::Ordering::{self, Equal, Greater, Less};

type Point<const N: usize> = [BInt<N>; 3];

struct Coordinates<'a> {
    rows: &'a [[f64; 3]],
    exponent: i32,
}

impl Coordinates<'_> {
    fn point<const N: usize>(&self, i: u64) -> Point<N> {
        self.rows[i as usize].map(|x| {
            let (mantissa, power) = parts(x);
            if mantissa == 0 {
                BInt::ZERO
            } else {
                BInt::from(mantissa) << (power - self.exponent) as u32
            }
        })
    }
}
type Triangle = [u64; 3];

fn parts(value: f64) -> (i64, i32) {
    let bits = value.to_bits();
    let exponent = ((bits >> 52) & 2047) as i32;
    let mut mantissa = (bits & ((1 << 52) - 1)) as i64;
    if exponent != 0 {
        mantissa |= 1 << 52;
    }
    if bits >> 63 != 0 {
        mantissa = -mantissa;
    }
    let zeros = mantissa.trailing_zeros().min(52);
    (mantissa >> zeros, exponent.max(1) - 1075 + zeros as i32)
}

fn delta<const N: usize>(a: &Point<N>, b: &Point<N>) -> Point<N> {
    std::array::from_fn(|i| &a[i] - &b[i])
}
fn cross<const N: usize>(a: &Point<N>, b: &Point<N>) -> Point<N> {
    std::array::from_fn(|i| {
        let j = (i + 1) % 3;
        let k = (i + 2) % 3;
        &a[j] * &b[k] - &a[k] * &b[j]
    })
}
fn dot<const N: usize>(a: &Point<N>, b: &Point<N>) -> BInt<N> {
    (0..3).map(|i| &a[i] * &b[i]).sum()
}

fn side<const N: usize>(x: &BInt<N>) -> Ordering {
    x.cmp(&BInt::ZERO)
}

// Separating axes for two triangles include both plane normals and edge cross
// products. In-plane edge normals complete the coplanar case. If a supporting
// plane separates the relative interiors, only its contact features can meet.
// For a shared simplex, certifying that either contact feature belongs wholly
// to that simplex proves there is no additional intersection.
fn improper<const N: usize>(points: &Coordinates, a: Triangle, b: Triangle) -> bool {
    let pa = a.map(|i| points.point::<N>(i));
    let pb = b.map(|i| points.point::<N>(i));
    let ea: [Point<N>; 3] = std::array::from_fn(|i| delta(&pa[(i + 1) % 3], &pa[i]));
    let eb: [Point<N>; 3] = std::array::from_fn(|i| delta(&pb[(i + 1) % 3], &pb[i]));
    let na = cross(&ea[0], &ea[1]);
    let nb = cross(&eb[0], &eb[1]);
    let separates = |axis: &Point<N>| {
        let x = pa.each_ref().map(|p| dot(p, axis));
        let y = pb.each_ref().map(|p| dot(p, axis));
        let gap = |x: &[BInt<N>; 3], y: &[BInt<N>; 3], u: Triangle, v: Triangle| {
            let hi = x.iter().max().unwrap();
            let lo = y.iter().min().unwrap();
            match hi.cmp(lo) {
                Less => true,
                Greater => false,
                Equal => {
                    (0..3).all(|i| &x[i] != hi || v.contains(&u[i]))
                        || (0..3).all(|i| &y[i] != lo || u.contains(&v[i]))
                }
            }
        };
        gap(&x, &y, a, b) || gap(&y, &x, b, a)
    };
    if a.iter().all(|id| b.contains(id)) {
        return true;
    }
    if separates(&na) || separates(&nb) {
        return false;
    }
    for e in &ea {
        if separates(&cross(&na, e)) {
            return false;
        }
        for f in &eb {
            if separates(&cross(e, f)) {
                return false;
            }
        }
    }
    !eb.iter().any(|f| separates(&cross(&nb, f)))
}

/// All finite f32 positions take the projected contact path. Its live workspace
/// dominates the corner permutation and the shell forest for a closed triangle mesh.
pub fn plan_packed_contact(phase: &mut vork_limits::host::Phase, faces: usize) -> Result<(), vork_limits::host::Error> {
    projection::Projection::plan(phase, faces)?;
    if faces >= 2 { broad_phase::plan(phase, faces)?; }
    Ok(())
}

/// The coordinates as integers in units of their smallest binary exponent,
/// and the bits the largest of them needs.
fn integers(coords: &[[f64; 3]]) -> (Coordinates<'_>, u32) {
    let exponent = coords
        .iter()
        .flatten()
        .copied()
        .filter(|&x| x != 0.)
        .map(|x| parts(x).1)
        .min()
        .unwrap_or(0);
    let bits = coords
        .iter()
        .flatten()
        .copied()
        .filter(|&x| x != 0.)
        .map(|x| {
            let (mantissa, power) = parts(x);
            (power - exponent) as u32 + 64 - mantissa.unsigned_abs().leading_zeros()
        })
        .max()
        .unwrap_or(0);
    (
        Coordinates {
            rows: coords,
            exponent,
        },
        bits,
    )
}

/// Refuse crossings and shells wound against their nesting.
pub(super) fn check(
    coords: &[[f64; 3]],
    faces: &[Triangle],
    room: &vork_limits::host::Budget,
) -> anyhow::Result<()> {
    if faces.is_empty() {
        return Ok(());
    }
    let (points, bits) = integers(coords);
    // Exact signed widths: projected separating axes have degree at most
    // four. A volume sums at most usize::MAX degree-three terms. The ray
    // contributes at most 128 bits to a degree-two edge predicate.
    let required = (4 * bits + 12).max(3 * bits + 72).max(2 * bits + 136);
    match required {
        0..=256 => check_exact::<4>(&points, faces, room),
        257..=512 => check_exact::<8>(&points, faces, room),
        513..=1024 => check_exact::<16>(&points, faces, room),
        // A finite binary64 spans at most 2098 bits in units of 2^-1074.
        _ => check_exact::<132>(&points, faces, room),
    }
}

/// Every pair of faces that intersect or touch outside their shared
/// topology, each reported once: the crossings [`check`] refuses, all of
/// them in one pass rather than the first.
pub(super) fn crossings(
    coords: &[[f64; 3]],
    faces: &[Triangle],
    room: &vork_limits::host::Budget,
    mut found: impl FnMut(usize, usize),
) -> anyhow::Result<()> {
    if faces.is_empty() {
        return Ok(());
    }
    let (points, bits) = integers(coords);
    let mut each = |i, j| {
        found(i, j);
        false
    };
    // Projected separating axes have degree at most four.
    match 4 * bits + 12 {
        0..=256 => contact::<4>(&points, faces, room, &mut each),
        257..=512 => contact::<8>(&points, faces, room, &mut each),
        513..=1024 => contact::<16>(&points, faces, room, &mut each),
        _ => contact::<132>(&points, faces, room, &mut each),
    }?;
    Ok(())
}

/// Whether each face belongs to a shell that encloses volume: one whose
/// exact signed volume is not zero. Shells are faces joined by shared
/// vertex indices.
pub(super) fn enclosing(
    coords: &[[f64; 3]],
    faces: &[Triangle],
    room: &vork_limits::host::Budget,
) -> anyhow::Result<Vec<bool>> {
    if faces.is_empty() {
        return Ok(vec![]);
    }
    let (points, bits) = integers(coords);
    // A volume sums at most usize::MAX degree-three terms.
    match 3 * bits + 72 {
        0..=256 => enclosing_exact::<4>(&points, faces, room),
        257..=512 => enclosing_exact::<8>(&points, faces, room),
        513..=1024 => enclosing_exact::<16>(&points, faces, room),
        _ => enclosing_exact::<132>(&points, faces, room),
    }
}

fn enclosing_exact<const N: usize>(
    points: &Coordinates,
    faces: &[Triangle],
    room: &vork_limits::host::Budget,
) -> anyhow::Result<Vec<bool>> {
    let shell = shells(points.rows.len(), faces, room)?;
    let mut volume: std::collections::BTreeMap<usize, BInt<N>> = Default::default();
    for (f, &root) in faces.iter().zip(shell.iter()) {
        let [a, b, c] = f.map(|j| points.point::<N>(j));
        *volume.entry(root).or_insert(BInt::ZERO) += dot(&a, &cross(&b, &c));
    }
    Ok(shell.iter().map(|root| volume[root] != BInt::ZERO).collect())
}

/// The root face of each face's shell: faces joined by shared vertices.
pub(super) fn shells<'a>(
    vertices: usize,
    faces: &[Triangle],
    room: &'a vork_limits::host::Budget,
) -> anyhow::Result<vork_limits::host::Array<'a, usize>> {
    fn root(parent: &mut [usize], mut i: usize) -> usize {
        while parent[i] != i {
            parent[i] = parent[parent[i]];
            i = parent[i];
        }
        i
    }
    let mut phase = vork_limits::host::Phase::default();
    let vertex = phase.array(vertices)?;
    let forest = phase.array(faces.len())?;
    let mut reservation = phase.reserve(room, "Manifold shell connectivity")?;
    let mut first = reservation.fill(vertex, |_| usize::MAX)?;
    let mut parent = reservation.fill(forest, |i| i)?;
    for (i, triangle) in faces.iter().enumerate() {
        for &v in triangle {
            let other = &mut first[v as usize];
            if *other == usize::MAX {
                *other = i;
            } else {
                let a = root(&mut parent, i);
                let b = root(&mut parent, *other);
                parent[a.max(b)] = a.min(b);
            }
        }
    }
    drop(first);
    for i in 0..parent.len() {
        parent[i] = root(&mut parent, i);
    }
    Ok(parent)
}

/// The first pair of faces that cross and that `stop` accepts.
fn contact<const N: usize>(
    points: &Coordinates,
    faces: &[Triangle],
    room: &vork_limits::host::Budget,
    stop: &mut impl FnMut(usize, usize) -> bool,
) -> anyhow::Result<Option<[usize; 2]>> {
    let coords = points.rows;
    let projections = projection::Projection::for_mesh(coords, faces, room)?;
    Ok(broad_phase::first_contact(coords, faces, room, |i, j| {
        if let Some(projections) = &projections {
            if projections[i].separates(coords, faces[j])
                || projections[j].separates(coords, faces[i])
            {
                return false;
            }
        }
        improper::<N>(points, faces[i], faces[j]) && stop(i, j)
    })?)
}

fn check_exact<const N: usize>(
    points: &Coordinates,
    faces: &[Triangle],
    room: &vork_limits::host::Budget,
) -> anyhow::Result<()> {
    let coords = points.rows;
    if let Some([i, j]) = contact::<N>(points, faces, room, &mut |_, _| true)? {
        return Err(Invalid::new(
            Defect::Crossing,
            format!(
                "triangles at {} and {} intersect or touch outside their shared topology",
                centroid(coords, faces[i]),
                centroid(coords, faces[j])
            ),
            "separate the sheets or remove the crossing before baking",
            vec![i, j],
        )
        .into());
    }
    check_orientation::<N>(points, faces, room)
}

// Classify a representative vertex against every other connected shell. Try
// integer ray directions until no ray hits an edge or lies in a face plane.
fn inside<const N: usize>(
    origin: &Point<N>,
    points: &Coordinates,
    shell: &[usize],
    faces: &[Triangle],
) -> bool {
    for seed in 1u64.. {
        let t = BInt::from(seed);
        let ray = [BInt::from(1), t.clone(), &t * &t];
        let mut hits = 0;
        let mut ambiguous = false;
        for &i in shell {
            let [a, b, c] = faces[i].map(|j| points.point::<N>(j));
            let ab = delta(&b, &a);
            let ac = delta(&c, &a);
            let n = cross(&ab, &ac);
            let denom = dot(&n, &ray);
            let offset = dot(&n, &delta(&a, origin));
            if denom == BInt::ZERO {
                if offset == BInt::ZERO {
                    ambiguous = true;
                    break;
                }
                continue;
            }
            if side(&denom) != side(&offset) {
                continue;
            }
            let local = [a, b, c].map(|p| delta(&p, origin));
            let signs: [Ordering; 3] =
                std::array::from_fn(|k| side(&dot(&ray, &cross(&local[k], &local[(k + 1) % 3]))));
            if signs.contains(&Less) && signs.contains(&Greater) {
                continue;
            }
            if signs.contains(&Equal) {
                ambiguous = true;
                break;
            }
            hits += 1;
        }
        if !ambiguous {
            return hits % 2 == 1;
        }
    }
    unreachable!()
}

fn check_orientation<const N: usize>(
    points: &Coordinates,
    faces: &[Triangle],
    room: &vork_limits::host::Budget,
) -> anyhow::Result<()> {
    // Rows for each shell stay in their original face order. Choosing the
    // minimum face as its representative preserves winding diagnostics.
    let parent = shells(points.rows.len(), faces, room)?;
    let mut order = room.array("Manifold shell face order", faces.len(), |i| i)?;
    order.sort_unstable_by_key(|&i| (parent[i], i));
    let shells = || order.chunk_by(|&a, &b| parent[a] == parent[b]);
    for shell in shells() {
        let p = points.point::<N>(faces[shell[0]][0]);
        let depth = shells()
            .filter(|s| s[0] != shell[0] && inside(&p, points, s, faces))
            .count();
        let volume: BInt<N> = shell
            .iter()
            .map(|&f| {
                let [a, b, c] = faces[f].map(|j| points.point::<N>(j));
                dot(&a, &cross(&b, &c))
            })
            .sum();
        if side(&volume) != if depth % 2 == 0 { Greater } else { Less } {
            return Err(Invalid::new(
                Defect::Winding,
                format!(
                    "shell containing the triangle at {} has invalid winding at nesting depth {depth}",
                    centroid(points.rows, faces[shell[0]])
                ),
                "orient outer shells outward and cavities inward",
                vec![shell[0]],
            ).into());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    const TETRA: [Triangle; 4] = [[0, 2, 1], [0, 1, 3], [1, 2, 3], [2, 0, 3]];
    #[test]
    fn exact_predicates_cover_widely_separated_binary_exponents() {
        let coords = [[0.; 3], [1e-250, 0., 0.], [0., 1e250, 0.], [0., 0., 1.]];
        let room = vork_limits::host::Budget::new(usize::MAX);
        super::super::validate(&coords, &TETRA, &room).unwrap();
        let reversed = TETRA.map(|[a, b, c]| [a, c, b]);
        assert_eq!(
            super::super::validate(&coords, &reversed, &room)
                .unwrap_err()
                .downcast::<Invalid>()
                .unwrap()
                .defect,
            Defect::Winding
        );
    }

    fn nested(offset: f64, inward: bool) -> (Vec<[f64; 3]>, Vec<Triangle>) {
        let mut points = vec![[0.; 3], [4., 0., 0.], [0., 4., 0.], [0., 0., 4.]];
        points.extend(
            [[0.; 3], [1., 0., 0.], [0., 1., 0.], [0., 0., 1.]].map(|p| p.map(|x| x + offset)),
        );
        let mut faces = TETRA.to_vec();
        faces.extend(TETRA.map(|t| {
            let mut t = t.map(|i| i + 4);
            if inward {
                t.swap(1, 2);
            }
            t
        }));
        (points, faces)
    }
    #[test]
    fn refuses_crossings_and_coincident_shell_contacts() {
        for offset in [1.25, 0.] {
            let (points, faces) = nested(offset, false);
            assert!(
                check(&points, &faces, &vork_limits::host::Budget::new(usize::MAX))
                    .unwrap_err()
                    .to_string()
                    .contains("outside their shared topology")
            );
        }
    }
    #[test]
    fn refuses_overlapping_faces_that_share_an_edge() {
        // A flattened tetrahedron with its fourth point strictly inside
        // the base. It has closed indexed topology and nonzero face areas.
        let coords = [[0., 0., 0.], [4., 0., 0.], [0., 4., 0.], [1., 1., 0.]];
        let room = vork_limits::host::Budget::new(usize::MAX);
        let error = super::super::validate(&coords, &TETRA, &room)
            .unwrap_err()
            .downcast::<Invalid>()
            .unwrap();
        assert_eq!(error.defect, Defect::Crossing);
    }

    #[test]
    fn cavity_winding_follows_shell_nesting() {
        let (points, faces) = nested(0.5, true);
        check(&points, &faces, &vork_limits::host::Budget::new(usize::MAX)).unwrap();
        let (points, faces) = nested(0.5, false);
        assert!(
            check(&points, &faces, &vork_limits::host::Budget::new(usize::MAX))
                .unwrap_err()
                .to_string()
                .contains("depth 1")
        );
        let (points, faces) = nested(5., true);
        assert!(
            check(&points, &faces, &vork_limits::host::Budget::new(usize::MAX))
                .unwrap_err()
                .to_string()
                .contains("depth 0")
        );
    }
}

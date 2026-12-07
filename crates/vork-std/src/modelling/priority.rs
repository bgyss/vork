//! Repartition only coincident boundary patches whose source charts overlap.
//! Exact dyadic input planes and rational clipping avoid welding nearby sheets.
use super::*;
use num_bigint::BigInt;
use num_integer::Integer;
use num_rational::BigRational as R;
use num_traits::{Signed, ToPrimitive, Zero};
use vork_manifold::{Boundary, SourceFace};

type Point = [R; 3];
type Plane = [BigInt; 4];
type Polygon = Vec<Point>;
type Sources = BTreeMap<u32, (u32, Mesh)>;

fn scaled(x: f32) -> BigInt {
    let bits = x.to_bits();
    let exp = (bits >> 23) & 255;
    let mut m = (bits & 0x7fffff) as i32;
    if exp != 0 {
        m |= 1 << 23;
    }
    if bits >> 31 != 0 {
        m = -m;
    }
    BigInt::from(m) << exp.saturating_sub(1)
}

fn plane(p: [[f32; 3]; 3], flip: bool) -> Plane {
    let [a, b, c] = p.map(|p| p.map(scaled));
    let u: [BigInt; 3] = std::array::from_fn(|i| &b[i] - &a[i]);
    let v: [BigInt; 3] = std::array::from_fn(|i| &c[i] - &a[i]);
    let n: [BigInt; 3] = std::array::from_fn(|i| {
        let j = (i + 1) % 3;
        let k = (i + 2) % 3;
        &u[j] * &v[k] - &u[k] * &v[j]
    });
    let d: BigInt = (0..3).map(|i| -(&n[i] * &a[i])).sum();
    let [x, y, z] = n;
    let coefficients = [x, y, z, d];
    let mut gcd = coefficients.iter().fold(BigInt::ZERO, |a, b| a.gcd(b));
    if flip {
        gcd = -gcd;
    }
    coefficients.map(|n| n / &gcd)
}

fn exact(p: DVec3) -> Point {
    p.to_array()
        .map(|x| R::from_float(x).expect("validated finite input"))
}
fn approx(p: &Point) -> DVec3 {
    DVec3::from_array(std::array::from_fn(|i| p[i].to_f64().unwrap()))
}
fn side(a: &Point, b: &Point, p: &Point, axis: usize) -> R {
    let i = (axis + 1) % 3;
    let j = (axis + 2) % 3;
    (&b[i] - &a[i]) * (&p[j] - &a[j]) - (&b[j] - &a[j]) * (&p[i] - &a[i])
}

#[cfg(test)]
thread_local! {
    /// Cut points read for a rim edge.
    pub(super) static INSPECTIONS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

fn edge(u: u64, v: u64) -> (u64, u64) {
    (u.min(v), u.max(v))
}

/// Each edge of a polygon, from a vertex to the next distinct one.
fn rim(poly: &Polygon) -> impl Iterator<Item = (&Point, &Point)> {
    poly.iter()
        .zip(poly.iter().cycle().skip(1))
        .filter(|(a, b)| a != b)
}

/// A line as its direction scaled to 1 on its first nonzero axis and its
/// moment (any point on it × that direction), which every pair of its
/// points gives alike; the coordinate on that axis orders points along it.
type Line = ([R; 3], [R; 3]);

fn line(a: &Point, b: &Point) -> (Line, usize) {
    let d: [R; 3] = std::array::from_fn(|k| &b[k] - &a[k]);
    let axis = (0..3)
        .find(|&k| !d[k].is_zero())
        .expect("rim edges have length");
    let scale = d[axis].clone();
    let d = d.map(|x| x / &scale);
    let m = std::array::from_fn(|i| {
        let j = (i + 1) % 3;
        let k = (i + 2) % 3;
        &a[j] * &d[k] - &a[k] * &d[j]
    });
    ((d, m), axis)
}

/// Points of one triangle by supporting line, ordered along it.
#[derive(Default)]
struct Lines(BTreeMap<Line, BTreeMap<R, Point>>);

impl Lines {
    /// Record `a` and `b` on the line through them.
    fn insert(&mut self, a: &Point, b: &Point) {
        let (key, axis) = line(a, b);
        let along = self.0.entry(key).or_default();
        for p in [a, b] {
            along.entry(p[axis].clone()).or_insert_with(|| p.clone());
        }
    }

    /// The points strictly between `a` and `b`, ordered from `a`.
    fn between<'s>(&'s self, a: &Point, b: &Point) -> Box<dyn Iterator<Item = &'s Point> + 's> {
        use std::ops::Bound::Excluded;
        let (key, axis) = line(a, b);
        let Some(along) = self.0.get(&key) else {
            return Box::new(std::iter::empty());
        };
        let (from, to) = (a[axis].clone(), b[axis].clone());
        let forward = from < to;
        let span = if forward {
            (Excluded(from), Excluded(to))
        } else {
            (Excluded(to), Excluded(from))
        };
        let inner = along.range(span).map(|(_, p)| p).inspect(|_| {
            #[cfg(test)]
            INSPECTIONS.with(|count| count.set(count.get() + 1));
        });
        if forward {
            Box::new(inner)
        } else {
            Box::new(inner.rev())
        }
    }
}

fn split(poly: &Polygon, a: &Point, b: &Point, axis: usize, positive: bool) -> (Polygon, Polygon) {
    let mut inside = vec![];
    let mut outside = vec![];
    let signed = |p: &Point| {
        let d = side(a, b, p, axis);
        if positive { d } else { -d }
    };
    let mut prev = poly.last().unwrap();
    let mut dp = signed(prev);
    for p in poly {
        let d = signed(p);
        if (dp.is_positive() && d.is_negative()) || (dp.is_negative() && d.is_positive()) {
            let t = &dp / (&dp - &d);
            let q: Point = std::array::from_fn(|k| &prev[k] + &t * (&p[k] - &prev[k]));
            inside.push(q.clone());
            outside.push(q);
        }
        if !d.is_negative() {
            inside.push(p.clone());
        }
        if !d.is_positive() {
            outside.push(p.clone());
        }
        prev = p;
        dp = d;
    }
    (inside, outside)
}

fn area(poly: &Polygon, axis: usize) -> bool {
    poly.len() >= 3
        && (2..poly.len()).any(|i| !side(&poly[0], &poly[i - 1], &poly[i], axis).is_zero())
}

fn clip(poly: &Polygon, tri: &[Point; 3], axis: usize) -> Option<(Polygon, Vec<Polygon>)> {
    let positive = side(&tri[0], &tri[1], &tri[2], axis).is_positive();
    let mut remainder = poly.clone();
    let mut rejected = vec![];
    for k in 0..3 {
        let (inside, outside) = split(&remainder, &tri[k], &tri[(k + 1) % 3], axis, positive);
        if !area(&inside, axis) {
            return None;
        }
        if area(&outside, axis) {
            rejected.push(outside);
        }
        remainder = inside;
    }
    Some((remainder, rejected))
}

struct Donor {
    id: SourceFace,
    offset: u32,
    p: [DVec3; 3],
    lo: DVec3,
    hi: DVec3,
}

/// Assign each coincident patch of a packed, validated boundary to its
/// earliest contributing operand, and say whether any triangle was split.
/// Clipping is exact, so on an embedded boundary the pieces of neighbouring
/// triangles agree. Pieces are fan triangulated; their constructed points
/// are appended to the boundary's points, at f64, and shared by index with
/// every patch whose edge they lie on, so the split boundary packs as one.
pub(super) fn resolve(
    sources: &Sources,
    op: BooleanOperation,
    mut boundary: Boundary,
) -> Result<(Boundary, bool)> {
    let mut planes: BTreeMap<Plane, Vec<Donor>> = BTreeMap::new();
    let mut by_face = BTreeMap::new();
    for (&id, (offset, m)) in sources {
        let flip = matches!(op, BooleanOperation::Difference) && *offset != 0;
        for (i, t) in m.faces.iter().enumerate() {
            let p = t.map(|v| m.positions[v as usize]);
            let plane = plane(p, flip);
            by_face.insert((id, i as u64), plane.clone());
            let p = p.map(|x| DVec3::from_array(x.map(f64::from)));
            planes.entry(plane).or_default().push(Donor {
                id: SourceFace {
                    original: id,
                    triangle: i as u64,
                    backside: flip,
                },
                offset: *offset,
                lo: p[0].min(p[1]).min(p[2]),
                hi: p[0].max(p[1]).max(p[2]),
                p,
            });
        }
    }

    // Triangles kept as the kernel made them, and pieces of split ones with
    // the kernel triangle they came from.
    let mut kept = vec![];
    let mut cut = vec![];
    for (&tri, &rel) in boundary.triangles.iter().zip(&boundary.sources) {
        let p = tri.map(|v| DVec3::from_array(boundary.points[v as usize]));
        let source = by_face
            .get(&(rel.original, rel.triangle))
            .context("unknown source triangle")?;
        let axis = (0..3).max_by_key(|&i| source[i].abs()).unwrap();
        let lo = p[0].min(p[1]).min(p[2]);
        let hi = p[0].max(p[1]).max(p[2]);
        let earlier = planes[source]
            .iter()
            .take_while(|d| d.offset < sources[&rel.original].0)
            .filter(|d| {
                (0..3)
                    .filter(|&i| i != axis)
                    .all(|i| lo[i] < d.hi[i] && d.lo[i] < hi[i])
            });
        let mut open: Option<Vec<Polygon>> = None;
        let mut assigned = vec![];
        for donor in earlier {
            let pieces = open.get_or_insert_with(|| vec![p.map(exact).to_vec()]);
            let t = donor.p.map(exact);
            let mut next = vec![];
            for piece in pieces.drain(..) {
                if let Some((inside, mut rest)) = clip(&piece, &t, axis) {
                    assigned.push((inside, donor.id));
                    next.append(&mut rest);
                } else {
                    next.push(piece);
                }
            }
            *pieces = next;
            if pieces.is_empty() {
                break;
            }
        }
        if assigned.is_empty() {
            kept.push((tri, rel));
            continue;
        }
        assigned.extend(open.into_iter().flatten().map(|piece| (piece, rel)));
        if assigned.len() == 1 {
            kept.push((tri, assigned[0].1));
            continue;
        }
        cut.push((tri, assigned));
    }
    if cut.is_empty() {
        for (source, (_, id)) in boundary.sources.iter_mut().zip(kept) {
            *source = id;
        }
        return Ok((boundary, false));
    }
    let mut points = std::mem::take(&mut boundary.points);
    let corners = |tri: [u64; 3], points: &[[f64; 3]]| {
        tri.map(|v| exact(DVec3::from_array(points[v as usize])))
    };
    // A point strictly inside a piece's edge is a corner of a piece across
    // that edge: inside the triangle, of one of its own pieces, ending an
    // edge on the same line; on the triangle's edge, of a piece of the
    // neighbouring triangle, which on the closed packed boundary is the one
    // sharing that edge's vertex pair. So each triangle indexes its pieces'
    // corners by supporting line and takes its neighbours' points on its
    // three edges; a rim edge reads the ordered interval of its own line.
    let mut cut: Vec<_> = cut
        .into_iter()
        .map(|(tri, pieces)| {
            let mut lines = Lines::default();
            for (poly, _) in &pieces {
                for (a, b) in rim(poly) {
                    lines.insert(a, b);
                }
            }
            (tri, pieces, lines)
        })
        .collect();
    let mut on_edge: BTreeMap<(u64, u64), Vec<Point>> = BTreeMap::new();
    for (tri, _, lines) in &cut {
        let c = corners(*tri, &points);
        for k in 0..3 {
            let inner: Vec<Point> = lines.between(&c[k], &c[(k + 1) % 3]).cloned().collect();
            if !inner.is_empty() {
                on_edge
                    .entry(edge(tri[k], tri[(k + 1) % 3]))
                    .or_default()
                    .extend(inner);
            }
        }
    }
    let mut triangles = vec![];
    let mut faces = vec![];
    for (tri, id) in kept {
        if (0..3).any(|k| on_edge.contains_key(&edge(tri[k], tri[(k + 1) % 3]))) {
            cut.push((
                tri,
                vec![(corners(tri, &points).to_vec(), id)],
                Lines::default(),
            ));
        } else {
            triangles.push(tri);
            faces.push(id);
        }
    }
    // A rim point is a corner of its triangle, keeping that vertex, or a
    // constructed point, numbered once for every patch it touches.
    let mut constructed: BTreeMap<Point, u64> = BTreeMap::new();
    for (tri, pieces, mut lines) in cut {
        let c = corners(tri, &points);
        for k in 0..3 {
            let (a, b) = (&c[k], &c[(k + 1) % 3]);
            lines.insert(a, b);
            for q in on_edge
                .get(&edge(tri[k], tri[(k + 1) % 3]))
                .into_iter()
                .flatten()
            {
                lines.insert(a, q);
            }
        }
        for (poly, id) in pieces {
            let ring: Vec<&Point> = rim(&poly)
                .flat_map(|(a, b)| std::iter::once(a).chain(lines.between(a, b)))
                .collect();
            let indices: Vec<u64> = ring
                .iter()
                .map(|&q| match c.iter().position(|corner| corner == q) {
                    Some(k) => tri[k],
                    None => *constructed.entry(q.clone()).or_insert_with(|| {
                        points.push(approx(q).to_array());
                        points.len() as u64 - 1
                    }),
                })
                .collect();
            if indices.len() == 3 {
                triangles.push([indices[0], indices[1], indices[2]]);
                faces.push(id);
                continue;
            }
            // Pieces are convex, so the centroid of the ring is inside each one.
            let center: Point = std::array::from_fn(|k| {
                ring.iter().map(|p| &p[k]).sum::<R>() / BigInt::from(ring.len())
            });
            points.push(approx(&center).to_array());
            let center = points.len() as u64 - 1;
            for i in 0..indices.len() {
                triangles.push([indices[i], indices[(i + 1) % indices.len()], center]);
                faces.push(id);
            }
        }
    }
    Ok((
        Boundary {
            points,
            triangles,
            sources: faces,
        },
        true,
    ))
}

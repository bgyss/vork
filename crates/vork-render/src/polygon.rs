//! Install-time ear clipping of simple planar polygon cages. Vertex channels stay indexed.
use anyhow::{Result, ensure};
use vork_limits::host::{Array, Budget, Error as HostError, Growth, Phase, Reservation};
#[cfg(test)]
use glam::Vec2;
use glam::{DVec2, DVec3, Vec3};

pub(crate) fn validate_index_range(indices: &[u32], vertices: usize, kind: &str) -> Result<()> {
    if let Some((slot, index)) = indices.iter().enumerate().find(|(_, index)| (**index as usize) >= vertices) {
        anyhow::bail!("expected {kind} indices in 0..{vertices}, found index {index} at element {slot}");
    }
    Ok(())
}

pub(crate) fn triangulate(
    positions: &[[f32; 3]],
    indices: &[u32],
    sizes: &[u32],
) -> Result<Vec<u32>> {
    let room = Budget::new(usize::MAX);
    let mut kept = Phase::default().reserve(&room, "polygon triangles")?;
    Ok(triangulate_in(positions, indices, sizes, &room)?.retain(&mut kept))
}

pub(crate) fn triangulate_in<'a>(positions: &[[f32;3]], indices: &[u32], sizes: &[u32],
    room: &'a Budget) -> Result<Array<'a, u32>> {
    let corners = sizes.iter().map(|&n| u64::from(n)).sum::<u64>();
    ensure!(
        corners == indices.len() as u64,
        "expected {corners} polygon indices from face_vertex_counts, found {}", indices.len()
    );
    validate_index_range(indices, positions.len(), "polygon")?;
    ensure!(sizes.iter().all(|&n| n >= 3), "polygon requires at least three corners");
    let length = usize::try_from(corners - 2 * sizes.len() as u64)?.checked_mul(3)
        .ok_or(HostError::Layout)?;
    let mut owner = Phase::default().reserve(room, "polygon triangles")?;
    let mut out = room.buffer("polygon triangles", length)?.retain(&mut owner);
    let mut offset = 0;
    for &size in sizes {
        ensure!(size >= 3, "polygon requires at least three corners");
        let face = &indices[offset..offset + size as usize];
        offset += size as usize;
        clip_in(positions, face, &mut out, 4, room, &Work::default())?;
    }
    Ok(owner.take_vec(out)?)
}

/// Why one polygon has no triangles.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Unusable {
    /// No area: its corners coincide or lie on one line.
    Degenerate(&'static str),
    /// No triangulation keeps one facing: a twisted or self-intersecting outline.
    Twisted,
    Storage(HostError),
}
impl std::fmt::Display for Unusable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Degenerate(message) => message,
            Self::Storage(error) => return std::fmt::Display::fmt(error, f),
            Self::Twisted => "polygon cannot be triangulated with consistent facing; remove duplicate or collinear corners and ensure a simple planar outline",
        })
    }
}
impl std::error::Error for Unusable {}
impl From<HostError> for Unusable {
    fn from(error: HostError) -> Self { Self::Storage(error) }
}


/// Ear-clip one polygon of at least three corners, appending its triangles'
/// indices to `out`; nothing is appended when it is unusable.
pub(crate) fn clip(positions: &[[f32; 3]], face: &[u32], out: &mut Vec<u32>) -> Result<(), Unusable> {
    clip_from(positions, face, out, 4, &Work::default())
}

/// The clipper's work on one polygon: ears put in order (pushed on the heap
/// or sorted by the search) and corners tested for containment in an ear.
#[derive(Default)]
struct Work {
    ordered: std::cell::Cell<usize>,
    tested: std::cell::Cell<usize>,
}
impl Work {
    fn add(counter: &std::cell::Cell<usize>, n: usize) {
        counter.set(counter.get() + n);
    }
}

/// `clip`, keeping its ears in a heap while more than `search` corners
/// remain and searching every ear in order below that. Both pick the same ear.
fn clip_from(positions: &[[f32; 3]], face: &[u32], out: &mut Vec<u32>, search: usize, work: &Work) -> Result<(), Unusable> {
    clip_in(positions, face, out, search, &Budget::new(usize::MAX), work)
}

fn clip_in(positions: &[[f32;3]], face: &[u32], out: &mut Vec<u32>, search: usize, room: &Budget, work: &Work) -> Result<(), Unusable> {
    let degenerate = |ok: bool, message| if ok { Ok(()) } else { Err(Unusable::Degenerate(message)) };
    // Center before accumulating: absolute-coordinate cross products lose area
    // under translation. Stored f32 corners need not remain exactly coplanar.
    let origin = Vec3::from(positions[face[0] as usize]).as_dvec3();
    let vertices = room.array("polygon projection vertices", face.len(), |i|
        Vec3::from(positions[face[i] as usize]).as_dvec3() - origin)?;
    let mut normal = DVec3::ZERO;
    for i in 0..face.len() {
        normal += vertices[i].cross(vertices[(i + 1) % face.len()]);
    }
    degenerate(normal.is_finite() && normal.length_squared() > 0., "degenerate polygon")?;
    let axis = normal.abs().max_element();
    let project = |p: &DVec3| {
        if normal.x.abs() == axis {
            DVec2::new(p[1], p[2])
        } else if normal.y.abs() == axis {
            DVec2::new(p[2], p[0])
        } else {
            DVec2::new(p[0], p[1])
        }
    };
    let points = room.array("projected polygon points", vertices.len(), |i| project(&vertices[i]))?;
    let area: f64 = (0..points.len())
        .map(|i| points[i].perp_dot(points[(i + 1) % points.len()]))
        .sum();
    degenerate(area.is_finite() && area != 0., "degenerate polygon projection")?;
    let sign = area.signum();
    let cross =
        |u: usize, v: usize, p: DVec2| (points[v] - points[u]).perp_dot(p - points[u]) * sign;
    // Projection alone does not establish facing for rounded, nearly
    // collinear corners. Check both the full normal and the f32 geometry
    // consumed by the renderer, without discarding any authored corners.
    let valid = |a: usize, b: usize, c: usize| {
        let n = (vertices[b] - vertices[a]).cross(vertices[c] - vertices[a]);
        let [a32, b32, c32] = [a, b, c].map(|i| Vec3::from(positions[face[i] as usize]));
        let n32 = (b32 - a32).cross(c32 - a32);
        cross(a, b, points[c]) > 0.
            && n.dot(normal) > 0.
            && n32.is_finite()
            && n32.as_dvec3().dot(normal) > 0.
    };
    let start = out.len();
    let n = face.len();
    // Prefer broad ears so nearly collinear residual diagonals do not
    // amplify the slight nonplanarity introduced by stored f32 corners: each
    // step clips the broadest valid ear, ties to the lowest corner. Above four
    // corners a heap keeps that order without sorting every ear at every step
    // (audit 090b-6: a dense cap took quadratic time). An ear that fails stays
    // out of the heap until it can change: a neighbour is clipped (its
    // triangle changes) or the corner found inside it is clipped. The last
    // four corners take the search, which also checks the final diagonal.
    let search = search.max(4);
    let mut remaining = room.buffer("polygon terminal corners", n.min(search))?;
    if n > search {
        let mut prev = room.array("polygon previous corners", n, |i| (i + n - 1) % n)?;
        let mut next = room.array("polygon next corners", n, |i| (i + 1) % n)?;
        let mut alive = room.array("polygon live corners", n, |_| true)?;
        let mut version = room.array("polygon corner versions", n, |_| 0u32)?;
        let mut parked = room.array("polygon blocked ears", n, |_| Vec::<(usize, u32)>::new())?;
        let mut parked_charge = Phase::default().reserve(room, "polygon blocked ears")?;
        // A strictly convex outline that turns once is simple, and so is every
        // outline left after clipping its ears: no corner ever lies in an ear.
        let convex = (0..n).all(|i| cross(prev[i], i, points[next[i]]) > 0.) && {
            let turning: f64 = (0..n)
                .map(|i| {
                    let (incoming, outgoing) = (points[i] - points[prev[i]], points[next[i]] - points[i]);
                    (incoming.perp_dot(outgoing) * sign).atan2(incoming.dot(outgoing))
                })
                .sum();
            turning < 3. * std::f64::consts::PI
        };
        let mut grid = (!convex).then(|| Grid::new(&points, room)).transpose()?;
        let ear = |u: usize, prev: &[usize], next: &[usize], version: u32| {
            Work::add(&work.ordered, 1);
            Ear { area: cross(prev[u], u, points[next[u]]), corner: u, version }
        };
        let mut heap_charge = Phase::default().reserve(room, "polygon candidate ears")?;
        let initial = room.array("polygon candidate ears", n, |u| ear(u, &prev, &next, 0))?;
        let mut heap = std::collections::BinaryHeap::from(initial.retain(&mut heap_charge));
        let mut push_ear = |heap: &mut std::collections::BinaryHeap<Ear>, candidate| -> Result<(), HostError> {
            if heap.len() == heap.capacity() {
                let mut rows = std::mem::take(heap).into_vec();
                grow_one(&mut rows, room, &mut heap_charge)?;
                *heap = rows.into();
            }
            heap.push(candidate);
            Ok(())
        };
        let mut count = n;
        while count > search {
            let Some(top) = heap.pop() else {
                out.truncate(start);
                return Err(Unusable::Twisted);
            };
            let b = top.corner;
            if !alive[b] || version[b] != top.version {
                continue;
            }
            let (a, c) = (prev[b], next[b]);
            if !valid(a, b, c) {
                continue;
            }
            let inside = |p: usize| {
                Work::add(&work.tested, 1);
                p != a
                    && p != b
                    && p != c
                    && cross(a, b, points[p]) >= 0.
                    && cross(b, c, points[p]) >= 0.
                    && cross(c, a, points[p]) >= 0.
            };
            if let Some(blocker) = grid.as_ref().and_then(|grid| grid.find([a, b, c], &points, inside)) {
                grow_one(&mut parked[blocker], room, &mut parked_charge)?;
                parked[blocker].push((b, top.version));
                continue;
            }
            out.extend([face[a], face[b], face[c]]);
            alive[b] = false;
            if let Some(grid) = &mut grid {
                grid.remove(b, points[b]);
            }
            next[a] = c;
            prev[c] = a;
            count -= 1;
            for u in [a, c] {
                version[u] += 1;
                push_ear(&mut heap, ear(u, &prev, &next, version[u]))?;
            }
            let unblocked = parked_charge.take_vec(std::mem::take(&mut parked[b]))?;
            for &(u, parked_version) in &unblocked {
                if alive[u] && version[u] == parked_version {
                    push_ear(&mut heap, ear(u, &prev, &next, parked_version))?;
                }
            }
        }
        remaining.extend((0..n).filter(|&u| alive[u]));
    } else {
        remaining.extend(0..n);
    }
    while remaining.len() > 3 {
        let area = |k: usize| {
            cross(
                remaining[(k + remaining.len() - 1) % remaining.len()],
                remaining[k],
                points[remaining[(k + 1) % remaining.len()]],
            )
        };
        let mut candidates = room.array("polygon final ear selection", remaining.len(), |i| i)?;
        Work::add(&work.ordered, candidates.len());
        candidates
            .sort_unstable_by(|&i, &j| area(j).total_cmp(&area(i)).then_with(|| i.cmp(&j)));
        // Test containment only until the first valid ear in this order.
        let ear = candidates.iter().copied().find(|&i| {
            let a = remaining[(i + remaining.len() - 1) % remaining.len()];
            let b = remaining[i];
            let c = remaining[(i + 1) % remaining.len()];
            valid(a, b, c)
                    // Do not leave an invalid last triangle when another
                    // diagonal of this quadrilateral can preserve facing.
                    && (remaining.len() != 4 || {
                        valid(a, c, remaining[(i + 2) % remaining.len()])
                    })
                    && !remaining.iter().any(|&p| {
                        Work::add(&work.tested, 1);
                        p != a
                            && p != b
                            && p != c
                            && cross(a, b, points[p]) >= 0.
                            && cross(b, c, points[p]) >= 0.
                            && cross(c, a, points[p]) >= 0.
                    })
        });
        let Some(ear) = ear else {
            out.truncate(start);
            return Err(Unusable::Twisted);
        };
        out.extend([
            face[remaining[(ear + remaining.len() - 1) % remaining.len()]],
            face[remaining[ear]],
            face[remaining[(ear + 1) % remaining.len()]],
        ]);
        remaining.remove(ear);
    }
    if !valid(remaining[0], remaining[1], remaining[2]) {
        out.truncate(start);
        return Err(Unusable::Degenerate("degenerate polygon triangle; remove duplicate or collinear corners and ensure a simple planar outline"));
    }
    out.extend(remaining.iter().map(|&i| face[i]));
    Ok(())
}

/// A candidate ear in the clipper's heap: broadest first, ties to the lowest
/// corner. `version` goes stale when a neighbour of `corner` is clipped.
struct Ear {
    area: f64,
    corner: usize,
    version: u32,
}
impl PartialEq for Ear {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other).is_eq()
    }
}
impl Eq for Ear {}
impl PartialOrd for Ear {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}
impl Ord for Ear {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.area
            .total_cmp(&other.area)
            .then_with(|| other.corner.cmp(&self.corner))
            .then_with(|| self.version.cmp(&other.version))
    }
}

/// Projected corners bucketed in a square grid of about one corner per cell,
/// so an ear's containment test reads only the live corners under its bounds.
fn grow_one<'a, T>(values: &mut Vec<T>, room: &'a Budget, owner: &mut Reservation<'a>) -> Result<(), HostError> {
    if values.len() == values.capacity() {
        let capacity = values.len().checked_mul(2).ok_or(HostError::Layout)?.max(1);
        let mut phase = Phase::default();
        let layout = phase.include(Growth::to(values, capacity)?)?;
        phase.reserve(room, "polygon corner lists")?.grow(values, layout, owner)?;
    }
    Ok(())
}

struct Grid<'a> {
    min: DVec2,
    scale: DVec2,
    size: usize,
    cells: Array<'a, Vec<u32>>,
    storage: Reservation<'a>,
}
impl<'a> Grid<'a> {
    fn new(points: &[DVec2], room: &'a Budget) -> Result<Self, HostError> {
        let min = points.iter().copied().fold(DVec2::INFINITY, DVec2::min);
        let max = points.iter().copied().fold(DVec2::NEG_INFINITY, DVec2::max);
        let size = (points.len() as f64).sqrt().ceil().max(1.) as usize;
        // A cell index is monotonic in each coordinate, so every corner inside
        // a box lies in the cells spanned by the box's corners.
        let scale = (DVec2::splat(size as f64) / (max - min))
            .map(|s| if s.is_finite() { s } else { 0. });
        let mut grid = Self { min, scale, size, cells: room.array("polygon grid cells", size.checked_mul(size).ok_or(HostError::Layout)?, |_| Vec::new())?, storage: Phase::default().reserve(room, "polygon grid corners")? };
        for (i, p) in points.iter().enumerate() {
            let k = grid.cell(*p);
            grow_one(&mut grid.cells[k], room, &mut grid.storage)?;
            grid.cells[k].push(i as u32);
        }
        Ok(grid)
    }

    fn axes(&self, p: DVec2) -> [usize; 2] {
        // A float-to-integer cast saturates, and NaN casts to zero.
        let cell = ((p - self.min) * self.scale).floor();
        [cell.x, cell.y].map(|c| (c as usize).min(self.size - 1))
    }

    fn cell(&self, p: DVec2) -> usize {
        let [x, y] = self.axes(p);
        y * self.size + x
    }

    fn remove(&mut self, corner: usize, p: DVec2) {
        let k = self.cell(p);
        let cell = &mut self.cells[k];
        if let Some(slot) = cell.iter().position(|&i| i as usize == corner) {
            cell.swap_remove(slot);
        }
    }

    /// A corner that `inside` accepts, among those under the bounds of
    /// `triangle`.
    fn find(&self, triangle: [usize; 3], points: &[DVec2], inside: impl Fn(usize) -> bool) -> Option<usize> {
        let [a, b, c] = triangle.map(|i| points[i]);
        let [x0, y0] = self.axes(a.min(b).min(c));
        let [x1, y1] = self.axes(a.max(b).max(c));
        (y0..=y1)
            .flat_map(|y| (x0..=x1).map(move |x| y * self.size + x))
            .find_map(|k| self.cells[k].iter().map(|&i| i as usize).find(|&i| inside(i)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    mod process_heap {
        include!(concat!(env!("CARGO_MANIFEST_DIR"), "/../vork-mesh/tests/support/host-allocation/measure.rs"));
    }

    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    #[test]
    fn ear_clipping_fits_its_measured_boundary() {
        process_heap::isolated(
            concat!(module_path!(), "::ear_clipping_fits_its_measured_boundary").split_once("::").unwrap().1,
            |heap| {
                let vertices: Vec<_> = (0..64).map(|i| {
                    let angle = i as f32 * std::f32::consts::TAU / 64.;
                    [angle.cos(), angle.sin(), 0.]
                }).collect();
                let indices: Vec<_> = (0..64).collect();
                let run = |limit| {
                    let budget = Budget::new(limit);
                    let output = triangulate_in(&vertices, &indices, &[64], &budget)?;
                    Ok::<_, anyhow::Error>(output.len())
                };
                let baseline = heap.baseline();
                assert_eq!(run(usize::MAX).unwrap(), 3 * 62);
                let (live, peak) = heap.read();
                assert_eq!(live, baseline);
                let bytes = peak - baseline;
                assert_eq!(run(bytes).unwrap(), 3 * 62);
                assert!(run(bytes - 1).is_err());
            },
        );
    }

    #[test]
    fn clips_concave_polygons_with_both_windings() -> Result<()> {
        let p = [
            [0., 0., 0.],
            [2., 0., 0.],
            [2., 2., 0.],
            [1., 1., 0.],
            [0., 2., 0.],
        ];
        for i in [vec![0, 1, 2, 3, 4], vec![4, 3, 2, 1, 0]] {
            let triangles = triangulate(&p, &i, &[5])?;
            assert_eq!(triangles.len(), 9);
            let area: f32 = triangles
                .chunks_exact(3)
                .map(|t| {
                    (Vec3::from(p[t[1] as usize]) - Vec3::from(p[t[0] as usize]))
                        .cross(Vec3::from(p[t[2] as usize]) - Vec3::from(p[t[0] as usize]))
                        .z
                })
                .sum();
            assert!((area.abs() - 6.).abs() < 1e-6);
            assert_eq!(area.signum(), if i[0] == 0 { 1. } else { -1. });
        }
        assert!(triangulate(&p, &[0, 1, 2], &[4]).is_err());
        assert!(triangulate(&p, &[0, 1, 8], &[3]).is_err());
        Ok(())
    }

    #[test]
    fn clips_nearly_collinear_terminal_polygons() {
        for count in [3, 4, 7] {
            for offset in [Vec3::ZERO, Vec3::new(8., -16., 32.)] {
                for axis in [Vec3::X, Vec3::Y, Vec3::new(1., 2., 3.).normalize()] {
                    let rotation = glam::Quat::from_axis_angle(axis, 0.7);
                    let outline = [
                        [0., 0.],
                        [1., 0.00001],
                        [2., 0.],
                        [3., 0.00001],
                        [4., 0.],
                        [4., 2.],
                        [0., 2.],
                    ];
                    let selected: &[usize] = match count {
                        3 => &[0, 1, 6],
                        4 => &[0, 1, 2, 6],
                        _ => &[0, 1, 2, 3, 4, 5, 6],
                    };
                    let positions: Vec<_> = selected
                        .iter()
                        .map(|&i| {
                            (rotation * Vec2::from(outline[i]).extend(0.) + offset).to_array()
                        })
                        .collect();
                    for reverse in [false, true] {
                        let mut indices: Vec<_> = (0..count).collect();
                        if reverse {
                            indices.reverse();
                        }
                        let triangles = triangulate(&positions, &indices, &[count]).unwrap();
                        assert_eq!(triangles.len(), 3 * (count as usize - 2));
                        let facing = rotation * Vec3::Z * if reverse { -1. } else { 1. };
                        for t in triangles.chunks_exact(3) {
                            let [a, b, c] = [0, 1, 2].map(|k| Vec3::from(positions[t[k] as usize]));
                            assert!((b - a).cross(c - a).dot(facing) > 0.);
                        }
                        assert!(indices.iter().all(|i| triangles.contains(i)));
                    }
                }
            }
        }
        for indices in [&[0, 1, 2][..], &[0, 1, 2, 1][..]] {
            assert!(
                triangulate(
                    &[[0., 0., 0.], [1., 0., 0.], [2., 0., 0.]],
                    indices,
                    &[indices.len() as u32]
                )
                .is_err()
            );
        }
    }

    #[test]
    fn refuses_duplicate_boundary_corners() {
        let mut positions: Vec<_> = (0..32)
            .map(|i| {
                Vec2::from_angle(i as f32 * std::f32::consts::TAU / 32.)
                    .extend(0.)
                    .to_array()
            })
            .collect();
        positions.insert(1, positions[0]);
        let indices: Vec<_> = (0..positions.len() as u32).collect();
        assert!(triangulate(&positions, &indices, &[indices.len() as u32]).is_err());
    }

    #[test]
    fn clips_rounded_nearly_collinear_polygon() {
        let points = vec![
            Vec2::new(0.18372832, 0.07901839),
            Vec2::new(0.14397466, 0.1388211),
            Vec2::new(0.08366115, 0.18166126),
            Vec2::new(0.034287248, 0.19703905),
            Vec2::new(-0.037972543, 0.19636212),
            Vec2::new(-0.10727817, 0.16879395),
            Vec2::new(-0.14928702, 0.13309166),
            Vec2::new(-0.18076341, 0.08558381),
            Vec2::new(-0.19819614, 0.026800955),
            Vec2::new(-0.19673105, -0.036012486),
            Vec2::new(-1.4309818, -0.6859125),
            Vec2::new(-1.1546293, -1.0620306),
            Vec2::new(-0.85554606, -1.7945865),
            Vec2::new(-0.0358887, -0.6737665),
            Vec2::new(0.0989302, -0.41140997),
            Vec2::new(0.42885885, -0.67896396),
            Vec2::new(0.20025675, -0.14865503),
            Vec2::new(1.07707, -0.2887231),
            Vec2::new(0.65160775, 1.1393072e-7),
        ];
        let rotation = glam::Quat::from_axis_angle(
            Vec3::new(-0.91170937, 0.8981672, 0.51308775).normalize(),
            -0.63403845,
        );
        let positions: Vec<_> = points
            .iter()
            .map(|p| (rotation * p.extend(0.) + Vec3::new(0., 3.958028, 7.6756897)).to_array())
            .collect();
        let indices: Vec<u32> = (0..points.len() as u32).collect();
        let out = triangulate(&positions, &indices, &[points.len() as u32]).unwrap();
        assert_eq!(out.len(), 3 * (points.len() - 2));
        assert!(out.chunks_exact(3).all(|t| {
            let [a, b, c] = [0, 1, 2].map(|k| Vec3::from(positions[t[k] as usize]));
            (b - a).cross(c - a).dot(rotation * Vec3::Z) > 0.
        }));
    }

    #[test]
    fn dense_caps_preserve_boundary_and_area() {
        let n = 10_000;
        let outline = |radius: fn(usize) -> f64| -> Vec<[f32; 3]> {
            (0..n)
                .map(|i| {
                    let angle = i as f64 / n as f64 * std::f64::consts::TAU;
                    let p = glam::DVec2::from_angle(angle) * radius(i);
                    [p.x as f32, 2., p.y as f32]
                })
                .collect()
        };
        for positions in [outline(|_| 1.), outline(|i| if i % 2 == 0 { 1. } else { 0.8 })] {
            let indices: Vec<u32> = (0..n as u32).collect();
            let work = Work::default();
            let mut triangles = Vec::new();
            clip_from(&positions, &indices, &mut triangles, 4, &work).unwrap();
            assert_eq!(triangles.len(), 3 * (n - 2));
            // Audit 090b-6: ordering every ear at every step took quadratic
            // time. The heap orders each corner once and each clip's two
            // neighbours again. Containment tests stay far below the n²/2 of
            // testing every corner against every ear (1.1 million here for
            // the uneven outline; they grow about n^1.8 on such rings).
            assert!(work.ordered.get() <= 3 * n, "{} ears ordered for {n} corners", work.ordered.get());
            assert!(work.tested.get() <= n * n / 32, "{} containment tests for {n} corners", work.tested.get());
            let mut boundary = vec![0usize; n];
            let mut area = 0.;
            for t in triangles.chunks_exact(3) {
                for (a, b) in [(t[0], t[1]), (t[1], t[2]), (t[2], t[0])] {
                    if (a as usize + 1) % n == b as usize {
                        boundary[a as usize] += 1;
                    }
                }
                let [a, b, c] = [0, 1, 2].map(|k| Vec3::from(positions[t[k] as usize]).as_dvec3());
                let normal = (b - a).cross(c - a);
                assert!(normal.y < 0., "triangle {t:?} faces away");
                area -= normal.y / 2.;
            }
            assert!(boundary.iter().all(|&count| count == 1));
            let outline_area: f64 = (0..n)
                .map(|i| {
                    let [p, q] = [i, (i + 1) % n].map(|k| glam::DVec2::new(positions[k][2] as f64, positions[k][0] as f64));
                    p.perp_dot(q) / 2.
                })
                .sum();
            assert!((area - outline_area.abs()).abs() < 1e-6, "area {area} != {outline_area}");
        }
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(2048))]

        /// The heap clips the same ears in the same order as searching every ear
        /// at every step, refusals included, on simple and twisted outlines.
        #[test]
        fn heap_clips_the_searched_ears(
            corners in prop::collection::vec((-3i32..4, -3i32..4, -1i32..2), 5..14),
            star in prop::collection::vec((0.05f32..1., 0.1f32..2.), 5..64),
            duplicate in any::<prop::sample::Index>(),
        ) {
            let twisted: Vec<[f32; 3]> =
                corners.iter().map(|&(x, y, z)| [x as f32, y as f32, z as f32 * 0.01]).collect();
            let total: f32 = star.iter().map(|c| c.0).sum();
            let mut angle = 0.;
            let mut simple: Vec<[f32; 3]> = star
                .iter()
                .map(|&(gap, radius)| {
                    angle += gap / total * std::f32::consts::TAU;
                    (Vec2::from_angle(angle) * radius).extend(0.).to_array()
                })
                .collect();
            let repeated = duplicate.index(simple.len());
            let doubled = {
                let mut doubled = simple.clone();
                doubled.insert(repeated, simple[repeated]);
                doubled
            };
            simple.reverse();
            for positions in [twisted, simple, doubled] {
                let face: Vec<u32> = (0..positions.len() as u32).collect();
                let (mut heap, mut search) = (Vec::new(), Vec::new());
                let heap_result = clip_from(&positions, &face, &mut heap, 4, &Work::default());
                let search_result = clip_from(&positions, &face, &mut search, usize::MAX, &Work::default());
                prop_assert_eq!(heap_result, search_result);
                prop_assert_eq!(heap, search);
            }
        }
    }

    /// A simple polygon star-shaped about its centre: increasing angles with every gap below
    /// half a turn (each under 1 / 2.2 of the total), and positive radii.
    fn star() -> impl Strategy<Value = Vec<Vec2>> {
        prop::collection::vec((0.6f32..1., 0.2f32..2.), 3..24).prop_map(|corners| {
            let total: f32 = corners.iter().map(|c| c.0).sum();
            let mut angle = 0.;
            corners
                .iter()
                .map(|&(gap, radius)| {
                    angle += gap / total * std::f32::consts::TAU;
                    Vec2::from_angle(angle) * radius
                })
                .collect()
        })
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(256))]

        /// Simple polygons in any plane and winding clip into n - 2 nondegenerate triangles
        /// that keep the polygon's corners, area and facing.
        #[test]
        fn clips_star_polygons_in_any_plane(
            polygons in prop::collection::vec((star(), any::<bool>()), 1..4),
            axis in prop::array::uniform3(-1f32..1.),
            angle in -std::f32::consts::PI..std::f32::consts::PI,
            offset in prop::array::uniform3(-10f32..10.),
        ) {
            let rotation = glam::Quat::from_axis_angle(
                Vec3::from(axis).try_normalize().unwrap_or(Vec3::Z),
                angle,
            );
            let (mut positions, mut indices, mut sizes) = (Vec::new(), Vec::new(), Vec::new());
            for (points, reversed) in &polygons {
                let first = positions.len() as u32;
                let mut face: Vec<u32> = (first..first + points.len() as u32).collect();
                if *reversed {
                    face.reverse();
                }
                positions.extend(
                    points
                        .iter()
                        .map(|p| (rotation * p.extend(0.) + Vec3::from(offset)).to_array()),
                );
                indices.extend(face);
                sizes.push(points.len() as u32);
            }
            let triangles = triangulate(&positions, &indices, &sizes).unwrap();
            let mut start = 0;
            let mut corner = 0;
            for (points, reversed) in &polygons {
                let n = points.len();
                let face = &indices[corner..corner + n];
                let own = &triangles[start..start + 3 * (n - 2)];
                prop_assert!(own.iter().all(|i| face.contains(i)));
                let area = (0..n)
                    .map(|i| points[i].perp_dot(points[(i + 1) % n]))
                    .sum::<f32>()
                    / 2.;
                let facing = rotation * Vec3::Z * if *reversed { -1. } else { 1. };
                let mut clipped = 0.;
                for t in own.chunks_exact(3) {
                    let [a, b, c] = [0, 1, 2].map(|k| Vec3::from(positions[t[k] as usize]));
                    let normal = (b - a).cross(c - a);
                    prop_assert!(normal.dot(facing) > 0., "triangle {:?} faces away", t);
                    clipped += normal.length() / 2.;
                }
                // Rounding grows with the offset plane's coordinates and the triangle count.
                let tolerance = 1e-5 * n as f32 * area.max(1.);
                prop_assert!((clipped - area).abs() <= tolerance, "area {} != {}", clipped, area);
                start += 3 * (n - 2);
                corner += n;
            }
            prop_assert_eq!(start, triangles.len());
        }
    }
}
